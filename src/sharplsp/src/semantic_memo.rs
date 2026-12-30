//! The one memo of semantic answers: hover, definition, type definition,
//! declaration, references and document highlights. Implements [HOVER-CACHING],
//! [DEFINITION-CACHE] and [REFERENCES-SALSA].
//!
//! Only Salsa keeps an answer. A question is an input: its document, version,
//! position and method. The workspace generation is the other input, and it
//! moves on any document edit or close, a solution or target-framework switch,
//! a compiler workspace change and a compiler respawn, because an answer can
//! point into any file. Invalidation is a counter bump that never waits behind
//! a running compiler request; the next question applies it.
//!
//! This mirrors `lspkit_server::pull::PullStore`, which memoizes diagnostics
//! only. A memo for any request belongs in `lspkit-server`.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, PoisonError};

use anyhow::Result;
use salsa::Setter;
use serde_json::Value;

use crate::signal::Signal;

/// Questions kept before the database is replaced, so hovering across a large
/// file cannot grow the input table for the host's whole life.
const QUESTION_LIMIT: usize = 4096;

/// What a question is asked about; the memo's identity for one answer.
#[derive(Clone, Debug, Hash, PartialEq, Eq)]
pub struct Key {
    /// The document the position is in.
    pub uri: String,
    /// The request method, with any option that changes the answer.
    pub method: &'static str,
    /// Zero-based line of the position.
    pub line: u32,
    /// Zero-based character of the position.
    pub character: u32,
}

/// One computed answer and whether it may be reused.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Outcome {
    /// The LSP result; `null` when the compiler could not answer.
    value: Arc<Value>,
    /// Empty, unsettled and failed answers are asked again next time.
    keep: bool,
}

/// The compiler round trip of the question being answered: its LSP result and
/// whether that result is settled.
type Ask = Box<dyn FnOnce() -> Result<(Value, bool)> + Send>;

/// The execution context of the query being stored in Salsa; cleared as soon as
/// `answer` returns and never a second result store.
#[derive(Default)]
struct Flight {
    /// The settled answer handed into Salsa for this miss.
    pending: Option<Value>,
}

#[salsa::db]
/// The database surface a query needs: take the settled answer being stored.
trait SemanticDb: salsa::Database {
    /// Take the settled answer of the query being stored, or mark unanswered.
    fn ask(&self) -> Outcome;
}

#[salsa::db]
#[derive(Clone)]
/// Owns the memo storage and the single answer hand-off into Salsa.
struct Database {
    /// Salsa's memo storage; no parallel map of answers exists.
    storage: salsa::Storage<Self>,
    /// The answer hand-off for a store in flight.
    flight: Arc<Mutex<Flight>>,
}

#[salsa::db]
impl salsa::Database for Database {}

#[salsa::db]
impl SemanticDb for Database {
    fn ask(&self) -> Outcome {
        let pending = self
            .flight
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .pending
            .take();
        pending.map_or_else(unanswered, |value| Outcome {
            keep: !is_empty(&value),
            value: Arc::new(value),
        })
    }
}

/// The answer of a round trip that did not happen or failed: never reused.
fn unanswered() -> Outcome {
    Outcome {
        value: Arc::new(Value::Null),
        keep: false,
    }
}

#[salsa::input]
/// Everything outside the asked document that an answer depends on.
struct Workspace {
    generation: u64,
}

#[salsa::input]
/// One question; its handle is reused so a repeat is a memo hit.
struct Question {
    version: i32,
    retry: u64,
}

#[salsa::tracked(returns(clone))]
fn answer(db: &dyn SemanticDb, question: Question, workspace: Workspace) -> Outcome {
    let _generation = workspace.generation(db);
    let _version = question.version(db);
    let _retry = question.retry(db);
    db.ask()
}

/// The database with its input handles; dropped whole to release them.
struct State {
    /// The memo database.
    database: Database,
    /// The workspace generation input.
    workspace: Workspace,
    /// Reusable question inputs; handles only, never answers.
    questions: HashMap<Key, Question>,
}

impl State {
    /// An empty database at `generation`.
    fn new(generation: u64) -> Self {
        let database = Database {
            storage: salsa::Storage::default(),
            flight: Arc::default(),
        };
        let workspace = Workspace::new(&database, generation);
        Self {
            database,
            workspace,
            questions: HashMap::new(),
        }
    }

    /// Apply the pending generation and the document's version, then return
    /// the question's input.
    fn sync(&mut self, key: &Key, version: i32, generation: u64) -> Question {
        if *self.workspace.generation(&self.database) != generation {
            let _previous = self
                .workspace
                .set_generation(&mut self.database)
                .to(generation);
        }
        let question = *self
            .questions
            .entry(key.clone())
            .or_insert_with(|| Question::new(&self.database, version, 0));
        if *question.version(&self.database) != version {
            let _previous = question.set_version(&mut self.database).to(version);
        }
        question
    }

    /// Return the memoized answer when `key` already has one at `version` and
    /// `generation`, without asking a compiler. Replaces a full input table.
    fn lookup(&mut self, key: &Key, version: i32, generation: u64) -> Option<Value> {
        if self.questions.len() >= QUESTION_LIMIT {
            *self = Self::new(generation);
            return None;
        }
        if *self.workspace.generation(&self.database) != generation {
            return None;
        }
        let question = *self.questions.get(key)?;
        if *question.version(&self.database) != version {
            return None;
        }
        let outcome = answer(&self.database, question, self.workspace);
        if outcome.keep {
            return Some(Value::clone(&outcome.value));
        }
        let next = question.retry(&self.database).wrapping_add(1);
        let _previous = question.set_retry(&mut self.database).to(next);
        None
    }

    /// Record a settled non-empty `value` for `key` at `(version, generation)`
    /// inside Salsa. Never overwrites a newer document version.
    fn store(&mut self, key: &Key, version: i32, generation: u64, value: Value) {
        if self
            .questions
            .get(key)
            .is_some_and(|existing| *existing.version(&self.database) > version)
        {
            return;
        }
        let question = self.sync(key, version, generation);
        let next = question.retry(&self.database).wrapping_add(1);
        let _previous = question.set_retry(&mut self.database).to(next);
        self.flight().pending = Some(value);
        let _outcome = answer(&self.database, question, self.workspace);
        let _unused = self.flight().pending.take();
    }

    /// The answer hand-off in flight; a poisoned lock still holds a usable context.
    fn flight(&self) -> std::sync::MutexGuard<'_, Flight> {
        self.database
            .flight
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }
}

/// The memo of one connection.
pub struct Memo {
    /// The Salsa database; locked only for brief lookups and stores, never
    /// across a compiler round trip (#237).
    state: Signal<State>,
    /// Bumped without waiting for the database; applied by the next question.
    generation: Signal<u64>,
}

impl Default for Memo {
    fn default() -> Self {
        Self {
            state: Signal::new(State::new(1)),
            generation: Signal::new(1),
        }
    }
}

impl Memo {
    /// Every memoized answer is stale: an input outside its question changed.
    pub fn invalidate(&self) {
        let _generation = self.generation.advance();
    }

    /// The generation an answer is computed under.
    pub fn generation(&self) -> u64 {
        self.generation.get()
    }

    /// Drop every input and answer. Salsa inputs cannot be deleted one by one,
    /// so the database is replaced. [REFERENCES-SALSA]
    pub fn release(&self) {
        self.invalidate();
        drop(self.state.set(State::new(self.generation())));
    }

    /// Answer `key` at the document's `version`, running `ask` without holding
    /// the memo lock so concurrent requests to another compiler never stall
    /// (#237). The flag is whether the memo answered.
    ///
    /// # Errors
    /// The round trip's own failure, which is never memoized.
    pub fn answer(&self, key: &Key, version: i32, ask: Ask) -> Result<(Value, bool)> {
        let generation = self.generation();
        if let Some(value) = self
            .state
            .update(|state| state.lookup(key, version, generation))
        {
            return Ok((value, true));
        }
        let (value, settled) = ask()?;
        if settled && !is_empty(&value) {
            self.remember(key, version, generation, &value);
        }
        Ok((value, false))
    }

    /// Memoize a settled answer only when no invalidation occurred while `ask`
    /// was in flight.
    fn remember(&self, key: &Key, version: i32, generation: u64, value: &Value) {
        self.state.update(|state| {
            if self.generation() != generation {
                return;
            }
            if state.questions.len() >= QUESTION_LIMIT {
                *state = State::new(generation);
            }
            state.store(key, version, generation, value.clone());
        });
    }

    /// How many questions the memo holds answers or inputs for.
    #[cfg(test)]
    pub fn held(&self) -> usize {
        self.state.read(|state| state.questions.len())
    }
}

/// Whether an answer is empty: `null` or `[]`. An empty answer means "the
/// compiler had nothing yet", never "definitively nothing" — the memo and the
/// cross-language fallback both ask again. [GitHub #110]
pub fn is_empty(value: &Value) -> bool {
    value.is_null() || value.as_array().is_some_and(Vec::is_empty)
}

#[cfg(test)]
#[path = "semantic_memo_tests.rs"]
mod tests;
