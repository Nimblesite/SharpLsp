//! `EventPipe` CPU sampling through the engine. Implements [PROF-DOTNET-CPU].
//!
//! The engine records in segments and streams each segment's ticks once it is
//! symbolized, until stop or EOF on stdin. Live ticks arrive a segment behind;
//! an explicit snapshot closes the current segment and waits for its final tick.
//! A target that exits keeps every finished segment.

use std::time::Duration;

use async_trait::async_trait;
use lsp_profiler::runtime::{CpuBackend, SamplerConfig};
use lsp_profiler::sampler::{SampleBatch, SamplerError, SamplerHandle, SamplerSink};
use lsp_profiler::wire::{AttachErrorKind, CpuCapabilities, StackFrame, ThreadSample};
use tokio::sync::{mpsc, oneshot};
use tracing::{debug, error, info};

use crate::profiler::dotnet::RUNTIME_DISPLAY_NAME;
use crate::profiler::dotnet::engine::{Engine, EngineError, RunningEngine, StopSignal};
use crate::profiler::dotnet::protocol::{EngineMessage, ErrorKind, FrameRecord, TickRecord};

/// Symbolizing a long trace takes a while; `stop` waits this long for the last tick.
const FINISH_TIMEOUT: Duration = Duration::from_secs(120);
/// How often the forwarder checks whether the session asked to stop.
const STOP_POLL: Duration = Duration::from_millis(100);

/// The .NET CPU backend.
#[derive(Debug)]
pub struct DotNetCpu {
    /// Launches a fresh engine for each sampling session.
    engine: Engine,
}

impl DotNetCpu {
    /// A backend driving `engine`.
    #[must_use]
    pub fn new(engine: Engine) -> Self {
        Self { engine }
    }

    /// Start this runtime's engine with the requested sampling mode.
    fn start_engine(&self, config: &SamplerConfig) -> Result<RunningEngine, SamplerError> {
        let mut args = vec!["cpu".to_owned(), "--pid".to_owned(), config.pid.to_string()];
        if config.include_native {
            args.push("--native".to_owned());
        }
        self.engine
            .spawn(&args)
            .map_err(|error| sampler_error(error, config.pid))
    }
}

#[async_trait]
impl CpuBackend for DotNetCpu {
    fn capabilities(&self) -> CpuCapabilities {
        CpuCapabilities {
            live_progress: true,
            line_level: true,
            native_frames: true,
            cooperative: false,
        }
    }

    async fn attach(&self, config: &SamplerConfig) -> Result<SamplerHandle, SamplerError> {
        let mut running = self.start_engine(config)?;
        let version = await_attached(&mut running, config.pid).await?;
        info!(pid = config.pid, "attached to .NET process");
        let mut parts = SamplerHandle::channel(config.pid, version, FINISH_TIMEOUT);
        let snapshots = parts.handle.snapshot_requests();
        let forwarder = tokio::spawn(forward(
            running,
            parts.sink,
            config.duration,
            parts.done,
            snapshots,
        ));
        parts.handle.own_producer(&forwarder);
        Ok(parts.handle)
    }
}

/// Consume the attach handshake before exposing the sampler to its session.
async fn await_attached(running: &mut RunningEngine, pid: u32) -> Result<String, SamplerError> {
    match running
        .next()
        .await
        .map_err(|error| sampler_error(error, pid))?
    {
        Some(EngineMessage::Attached {
            runtime_version, ..
        }) => Ok(runtime_version.unwrap_or_default()),
        Some(EngineMessage::Failure {
            error_kind,
            message,
        }) => Err(sampler_error(
            EngineError::Failed {
                kind: error_kind,
                message,
            },
            pid,
        )),
        Some(other) => Err(SamplerError::AttachFailed(format!(
            "unexpected engine message before attach: {other:?}"
        ))),
        None => Err(SamplerError::AttachFailed(
            "the .NET profiling engine exited before attaching".to_owned(),
        )),
    }
}

/// Forward every tick the engine streams while it records; stop it when the
/// session asks or the duration ends.
async fn forward(
    mut running: RunningEngine,
    sink: SamplerSink,
    limit: Option<Duration>,
    done: oneshot::Sender<()>,
    snapshots: mpsc::UnboundedReceiver<oneshot::Sender<()>>,
) {
    let (acknowledge, barriers) = mpsc::unbounded_channel();
    let control = CpuControl {
        signal: running.stop_signal(),
        snapshots,
        barriers: acknowledge,
    };
    let stopper = tokio::spawn(control.run(sink.clone(), limit));
    relay(&mut running, &sink, barriers).await;
    stopper.abort();
    running.finish().await;
    done.send(()).unwrap_or_default();
}

/// One owner serializes snapshot barriers and stop on the engine's input.
struct CpuControl {
    /// Writes snapshot and stop commands to the engine's standard input.
    signal: StopSignal,
    /// Receives snapshot requests from the public sampler handle.
    snapshots: mpsc::UnboundedReceiver<oneshot::Sender<()>>,
    /// Queues acknowledgements for the relay to release after each flush.
    barriers: mpsc::UnboundedSender<oneshot::Sender<()>>,
}

impl CpuControl {
    /// Serialize snapshot commands with the duration or caller-initiated stop.
    async fn run(mut self, sink: SamplerSink, limit: Option<Duration>) {
        let stopped = wait_for_stop(&sink, limit);
        tokio::pin!(stopped);
        loop {
            tokio::select! {
                () = &mut stopped => { self.signal.send().await; break; }
                Some(done) = self.snapshots.recv() => {
                    if let Err(error) = self.signal.snapshot().await {
                        error!(%error, "cannot flush the .NET profiling engine");
                        break;
                    }
                    drop(self.barriers.send(done));
                }
            }
        }
    }
}

/// Hand every tick to the session until the engine has delivered the last one.
async fn relay(
    running: &mut RunningEngine,
    sink: &SamplerSink,
    barriers: mpsc::UnboundedReceiver<oneshot::Sender<()>>,
) {
    let mut relay = Relay {
        frames: FrameTable::default(),
        barriers,
    };
    while relay.receive(running, sink).await {}
}

/// Symbolized frames and barrier acknowledgements share one ordered engine stream.
struct Relay {
    /// Resolves engine frame IDs against all symbolized frames received so far.
    frames: FrameTable,
    /// Holds snapshot callers until their corresponding flush arrives.
    barriers: mpsc::UnboundedReceiver<oneshot::Sender<()>>,
}

impl Relay {
    /// Read one engine message and report whether relaying should continue.
    async fn receive(&mut self, running: &mut RunningEngine, sink: &SamplerSink) -> bool {
        match running.next().await {
            Ok(Some(message)) => self.deliver(sink, message).await,
            Ok(None) => false,
            Err(error) => {
                error!(%error, "reading the .NET profiling engine failed");
                false
            }
        }
    }

    /// Apply one message to the frame table, sample sink, or snapshot waiters.
    async fn deliver(&mut self, sink: &SamplerSink, message: EngineMessage) -> bool {
        match message {
            EngineMessage::Frames { items } => {
                self.frames.extend(items);
                true
            }
            EngineMessage::Ticks { items } => deliver(sink, &self.frames, items).await,
            EngineMessage::Flushed => self.acknowledge().await,
            EngineMessage::Failure { message, .. } => {
                error!(message, "the .NET profiling engine failed while sampling");
                false
            }
            EngineMessage::Stopped { tick_count } => {
                debug!(tick_count, "the .NET profiling engine delivered every tick");
                false
            }
            _ => true,
        }
    }

    /// Release the oldest snapshot caller after the engine flushes its segment.
    async fn acknowledge(&mut self) -> bool {
        let Some(done) = self.barriers.recv().await else {
            return false;
        };
        done.send(()).unwrap_or_default();
        true
    }
}

/// Wait until the session requests stop or its optional duration elapses.
async fn wait_for_stop(sink: &SamplerSink, limit: Option<Duration>) {
    let started = tokio::time::Instant::now();
    while !sink.stop_requested() && limit.is_none_or(|limit| started.elapsed() < limit) {
        tokio::time::sleep(STOP_POLL).await;
    }
}

/// Convert ticks in stream order, stopping early if the sample consumer closes.
async fn deliver(sink: &SamplerSink, frames: &FrameTable, ticks: Vec<TickRecord>) -> bool {
    for tick in ticks {
        if sink.sender.send(frames.batch(tick)).await.is_err() {
            return false;
        }
    }
    true
}

/// The engine's frame table: IDs are positions in arrival order.
#[derive(Debug, Default)]
struct FrameTable {
    /// Keeps each frame at the index assigned by its arrival order.
    frames: Vec<StackFrame>,
}

impl FrameTable {
    /// Append newly symbolized frames without disturbing existing frame IDs.
    fn extend(&mut self, items: Vec<FrameRecord>) {
        self.frames.extend(items.into_iter().map(|f| StackFrame {
            name: f.name,
            file: f.file,
            line: f.line,
            module: f.module,
        }));
    }

    /// Resolve one tick's thread stacks into the runtime-neutral sample model.
    fn batch(&self, tick: TickRecord) -> SampleBatch {
        let samples = tick
            .threads
            .into_iter()
            .map(|thread| ThreadSample {
                thread_id: thread.tid,
                thread_name: None,
                active: thread.active,
                frames: thread
                    .stack
                    .iter()
                    .filter_map(|id| self.frames.get(*id).cloned())
                    .collect(),
            })
            .collect();
        SampleBatch {
            samples,
            weight_secs: Some(tick.weight_ms / 1000.0),
        }
    }
}

/// Map an engine failure onto the sampler's classified errors.
fn sampler_error(error: EngineError, pid: u32) -> SamplerError {
    match error {
        EngineError::Missing(message) => SamplerError::ToolMissing(message),
        EngineError::Failed { kind, message } => match attach_kind(kind) {
            Some(kind) => SamplerError::from_kind(&kind, pid, RUNTIME_DISPLAY_NAME, message),
            None => SamplerError::AttachFailed(message),
        },
        other => SamplerError::AttachFailed(other.to_string()),
    }
}

/// The attach failure an engine error kind classifies, if any.
pub(crate) fn attach_kind(kind: ErrorKind) -> Option<AttachErrorKind> {
    match kind {
        ErrorKind::ProcessNotFound => Some(AttachErrorKind::ProcessNotFound),
        ErrorKind::UnsupportedRuntime => Some(AttachErrorKind::UnsupportedRuntime),
        ErrorKind::PermissionDenied => Some(AttachErrorKind::PermissionDenied),
        ErrorKind::AttachFailed => Some(AttachErrorKind::AttachFailed),
        ErrorKind::Failed => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::profiler::dotnet::protocol::TickThread;

    #[test]
    fn ticks_resolve_frame_ids_leaf_first_and_carry_their_weight() {
        let mut table = FrameTable::default();
        table.extend(vec![
            FrameRecord {
                name: "Main".to_owned(),
                file: Some("/a.cs".to_owned()),
                line: Some(3),
                module: Some("App".to_owned()),
            },
            FrameRecord {
                name: "Hot".to_owned(),
                file: Some("/a.cs".to_owned()),
                line: Some(9),
                module: Some("App".to_owned()),
            },
        ]);
        let batch = table.batch(TickRecord {
            weight_ms: 2.0,
            threads: vec![TickThread {
                tid: 4,
                active: true,
                stack: vec![1, 0, 7],
            }],
        });
        assert_eq!(batch.weight_secs, Some(0.002));
        let names: Vec<&str> = batch.samples.first().map_or_else(Vec::new, |s| {
            s.frames.iter().map(|f| f.name.as_str()).collect()
        });
        assert_eq!(
            names,
            vec!["Hot", "Main"],
            "unknown IDs are dropped, order kept leaf first"
        );
    }

    #[test]
    fn engine_failures_classify_like_every_other_backend() {
        let missing = sampler_error(EngineError::Missing("nope".to_owned()), 1);
        assert_eq!(missing, SamplerError::ToolMissing("nope".to_owned()));
        let gone = sampler_error(
            EngineError::Failed {
                kind: ErrorKind::ProcessNotFound,
                message: "x".to_owned(),
            },
            42,
        );
        assert_eq!(gone, SamplerError::ProcessNotFound(42));
        let other = sampler_error(
            EngineError::Failed {
                kind: ErrorKind::Failed,
                message: "boom".to_owned(),
            },
            42,
        );
        assert_eq!(other, SamplerError::AttachFailed("boom".to_owned()));
    }

    /// Virtual time a dropped session may take to release its engine.
    const ABANDON_BOUND: Duration = Duration::from_secs(60);

    /// [PROF-DOTNET-CPU] The forwarder is spawned unowned, so it must
    /// end with its consumer: a session dropped without `stop` (a dropped
    /// service, an aborted request) signals stop from `SamplerHandle::drop`.
    #[tokio::test(start_paused = true)]
    async fn a_dropped_session_ends_the_wait_for_stop() -> Result<(), String> {
        let parts = SamplerHandle::channel(42, String::new(), FINISH_TIMEOUT);
        drop(parts.handle);
        tokio::time::timeout(ABANDON_BOUND, wait_for_stop(&parts.sink, None))
            .await
            .map_err(|_elapsed| {
                "the forwarder keeps the engine sampling for a session that was dropped".to_owned()
            })
    }
}
