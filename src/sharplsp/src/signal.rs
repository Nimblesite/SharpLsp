//! The one mutable cell of the host. Implements [SHARPLSP-ARCHITECTURE-STATE].
//!
//! Every piece of state is a signal inside [`crate::host_state::HostState`]: it is read and
//! changed only through a closure, so no lock guard escapes, and each change is announced
//! to whoever waits on it.

use std::sync::{Mutex, PoisonError};

use tokio::sync::watch;

/// A value whose changes can be awaited.
#[derive(Debug)]
pub struct Signal<T> {
    /// The current value.
    value: Mutex<T>,
    /// Bumped by every change, after the value holds it.
    revision: watch::Sender<u64>,
}

impl<T> Signal<T> {
    /// A signal holding `value`.
    pub fn new(value: T) -> Self {
        Self {
            value: Mutex::new(value),
            revision: watch::Sender::new(0),
        }
    }

    /// What `view` sees in the current value.
    pub fn read<R>(&self, view: impl FnOnce(&T) -> R) -> R {
        // A change that panicked left the last value it wrote, which is still the state.
        view(&self.value.lock().unwrap_or_else(PoisonError::into_inner))
    }

    /// Apply `change`, then wake every waiter.
    pub fn update<R>(&self, change: impl FnOnce(&mut T) -> R) -> R {
        let outcome = change(&mut self.value.lock().unwrap_or_else(PoisonError::into_inner));
        self.revision
            .send_modify(|revision| *revision = revision.wrapping_add(1));
        outcome
    }

    /// Replace the value, returning the one it replaces.
    pub fn set(&self, value: T) -> T {
        self.update(|current| std::mem::replace(current, value))
    }

    /// Wait until `settled` holds. No change between the check and the wait is missed.
    pub async fn until(&self, settled: impl Fn() -> bool) {
        let mut changes = self.revision.subscribe();
        while !settled() {
            if changes.changed().await.is_err() {
                return;
            }
        }
    }
}

impl<T: Clone> Signal<T> {
    /// A copy of the current value.
    pub fn get(&self) -> T {
        self.read(T::clone)
    }
}

impl<T: Default> Default for Signal<T> {
    fn default() -> Self {
        Self::new(T::default())
    }
}

impl Signal<u64> {
    /// Count one more, returning the new count.
    pub fn advance(&self) -> u64 {
        self.update(|count| {
            *count = count.wrapping_add(1);
            *count
        })
    }
}

#[cfg(test)]
#[path = "signal_tests.rs"]
mod tests;
