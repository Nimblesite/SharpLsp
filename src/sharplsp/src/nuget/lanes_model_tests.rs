//! Every row of the proved write-queue table, replayed on the shipped queue.
//! `docs/models/write-queue-conformance.json` is what
//! `src/proofs/WriteQueue.lean` prints (`make _proofs-lean` diffs the two), so
//! a model that changes without the queue, or a queue without the model, fails
//! here. [SHARPLSP-ARCHITECTURE-ROUTING]
use std::sync::mpsc;
use std::time::Duration;

use anyhow::{Context, Result, ensure};
use serde_json::Value;
use tokio::sync::oneshot::Sender;

use super::super::{WriteTurn, queue_write};
use crate::host_state::Host;

/// The proved table.
const PROVED: &str = include_str!("../../../../docs/models/write-queue-conformance.json");

/// How many states three writes have: one, three, five and seven.
const STATES: usize = 16;

/// How long a write the model lets start may take to start.
const PATIENCE: Duration = Duration::from_secs(10);

/// How long the writes the model holds back are watched staying back. The
/// check is one-sided: a write that wrongly starts shows up well within it,
/// and a correct queue can never fail on it.
const QUIET: Duration = Duration::from_millis(40);

/// A row's count under `name`.
fn count(row: &Value, name: &str) -> Result<usize> {
    let count = row[name].as_u64();
    Ok(usize::try_from(
        count.with_context(|| format!("{row}: {name}"))?,
    )?)
}

/// A row's writes under `name`.
fn writes(row: &Value, name: &str) -> Result<Vec<usize>> {
    let listed = row[name].as_array();
    let listed = listed.with_context(|| format!("{row}: {name}"))?;
    let number = |write: &Value| Ok(usize::try_from(write.as_u64().context("a write")?)?);
    listed.iter().map(number).collect()
}

/// Start a write the model allows: `wait` hands over its hold in time.
fn start(turn: WriteTurn) -> Result<Sender<()>> {
    let (started, hold) = mpsc::channel();
    drop(std::thread::spawn(move || started.send(turn.wait())));
    Ok(hold.recv_timeout(PATIENCE)?)
}

/// The shipped queue in a row's state: the holds of the writes that run, and
/// the turns of the writes that have not started.
struct Replayed {
    /// Each running write and the hold that ends it.
    running: Vec<(usize, Sender<()>)>,
    /// Each write that has not started, in arrival order.
    waiting: Vec<(usize, WriteTurn)>,
}

/// Bring the shipped queue to `row`'s state by the model's own path: every
/// write arrives, each started one starts in arrival order, and each ended
/// one drops its hold.
fn replay(host: &Host, row: &Value) -> Result<Replayed> {
    let (started, ended) = (count(row, "started")?, count(row, "ended")?);
    let arrive = |write| (write, queue_write(host));
    let mut turns: Vec<_> = (0..count(row, "arrived")?).map(arrive).collect();
    let waiting = turns.split_off(started);
    let mut running = Vec::new();
    for (write, turn) in turns {
        let hold = start(turn).with_context(|| format!("{row}: write {write} starts"))?;
        if write >= ended {
            running.push((write, hold));
        }
    }
    Ok(Replayed { running, waiting })
}

/// Let every waiting write contend for its turn: each reports its number once
/// `wait` returns, then keeps its hold until its end is sent or dropped.
fn contend(waiting: Vec<(usize, WriteTurn)>) -> (mpsc::Receiver<usize>, Vec<mpsc::Sender<()>>) {
    let (report, heard) = mpsc::channel();
    let contender = |(write, turn): (usize, WriteTurn)| {
        let (end, ended) = mpsc::channel();
        let report = report.clone();
        drop(std::thread::spawn(move || {
            let hold = turn.wait();
            let reported = report.send(write).is_ok();
            let told = ended.recv().is_ok();
            drop(hold);
            reported && told
        }));
        end
    };
    (heard, waiting.into_iter().map(contender).collect())
}

/// Exactly the writes `row` says may start do start; the list comes back.
fn only_the_allowed_start(row: &Value, begun: &mpsc::Receiver<usize>) -> Result<Vec<usize>> {
    let allowed = writes(row, "mayStart")?;
    for expected in &allowed {
        let started = begun.recv_timeout(PATIENCE);
        let started = started.with_context(|| format!("{row}: write {expected} may start"))?;
        ensure!(started == *expected, "{row}: write {started} started");
    }
    let early = begun.recv_timeout(QUIET).ok();
    ensure!(early.is_none(), "{row}: write {early:?} started early");
    Ok(allowed)
}

/// One row: the running writes, the writes that may start, and then the rest
/// of the queue in arrival order, each only after the write before it ended.
fn holds_on_the_shipped_queue(row: &Value) -> Result<()> {
    let host = Host::default();
    let Replayed { running, waiting } = replay(&host, row)?;
    let held: Vec<usize> = running.iter().map(|(write, _)| *write).collect();
    ensure!(held == writes(row, "mayFinish")?, "{row}: {held:?} run");
    let order: Vec<usize> = waiting.iter().map(|(write, _)| *write).collect();
    let (begun, ends) = contend(waiting);
    let started = only_the_allowed_start(row, &begun)?;
    drop(running);
    for (write, end) in order.into_iter().zip(ends) {
        if !started.contains(&write) {
            let next = begun.recv_timeout(PATIENCE);
            let next = next.with_context(|| format!("{row}: write {write} never starts"))?;
            ensure!(
                next == write,
                "{row}: write {next} ran before write {write}"
            );
        }
        end.send(()).context("the write is still there to end")?;
    }
    Ok(())
}

#[test]
fn every_state_of_the_proved_queue_holds_on_the_shipped_queue() -> Result<()> {
    let rows: Vec<Value> = serde_json::from_str(PROVED)?;
    ensure!(rows.len() == STATES, "every state of up to three writes");
    rows.iter().try_for_each(holds_on_the_shipped_queue)
}
