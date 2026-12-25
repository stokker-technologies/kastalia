/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// Writes a graph's saves on a thread of its own, in order, so the thread that draws the window
// never waits for the disk.

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports
use std::collections::VecDeque;
use std::path::Path;
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::thread::JoinHandle;
use std::time::Duration;

// Third Party Imports
use rusqlite::Connection;

// Local Imports
use crate::{Error, Result, Save, Written, schema};

/* === Constants === */

/// How long a failed save waits before the writer tries it again by itself.
const RETRY: Duration = Duration::from_secs(5);

/* === Macros === */

/* === Type Aliases === */

/* === Structs === */

/// A graph's writing thread. Dropping it writes what still waits, then ends the thread.
pub struct Writer {
    progress: Progress,
    thread: Option<JoinHandle<()>>,
}

/// How far a [`Writer`] has come, for a thread that must not wait for it.
#[derive(Clone)]
pub struct Progress(Arc<Shared>);

struct Shared {
    state: Mutex<State>,
    changed: Condvar,
}

#[derive(Default)]
struct State {
    waiting: VecDeque<Save>,
    writing: bool,
    written: Vec<Written>,
    problem: Option<String>,
    retry: bool,
    closing: bool,
}

/* === Enums === */

/* === Traits === */

/* === Implementations === */

impl State {
    fn is_empty(&self) -> bool {
        self.waiting.is_empty() && !self.writing
    }
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The next save, once there is one to try; `None` when the writer closes.
    fn next(&self) -> Option<Save> {
        let mut state = self.lock();
        loop {
            let held = state.problem.is_some() && !state.retry;
            if !held && let Some(save) = state.waiting.pop_front() {
                state.writing = true;
                state.retry = false;
                return Some(save);
            }
            if state.closing {
                return None;
            }
            if held {
                let (next, waited) = self.changed.wait_timeout(state, RETRY).unwrap_or_else(PoisonError::into_inner);
                state = next;
                state.retry |= waited.timed_out();
            } else {
                state = self.changed.wait(state).unwrap_or_else(PoisonError::into_inner);
            }
        }
    }

    fn run(&self, mut connection: Connection, wake: impl Fn()) {
        while let Some(save) = self.next() {
            let result = save.write(&mut connection);
            let mut state = self.lock();
            state.writing = false;
            match result {
                Ok(written) => {
                    state.written.push(written);
                    state.problem = None;
                }
                Err(error) => {
                    state.waiting.push_front(save);
                    state.problem = Some(error.to_string());
                }
            }
            drop(state);
            self.changed.notify_all();
            wake();
        }
    }
}

impl Progress {
    /// Whether nothing is on its way to the disk: every save is written, or the last try failed.
    pub fn is_settled(&self) -> bool {
        let state = self.0.lock();
        state.is_empty() || (state.problem.is_some() && !state.writing && !state.retry)
    }

    /// Why the last try failed, until one succeeds.
    pub fn problem(&self) -> Option<String> {
        self.0.lock().problem.clone()
    }
}

impl Writer {
    /// Starts writing to the open graph at `path`. `wake` runs on the writing thread after each try.
    pub fn start(path: &Path, wake: impl Fn() + Send + 'static) -> Result<Self> {
        let connection = Connection::open(path)?;
        schema::prepare(&connection)?;
        let shared = Arc::new(Shared {
            state: Mutex::default(),
            changed: Condvar::new(),
        });
        let progress = Progress(Arc::clone(&shared));
        let thread = std::thread::Builder::new().name("kastalia-save".into()).spawn(move || shared.run(connection, wake))?;
        Ok(Self { progress, thread: Some(thread) })
    }

    pub fn progress(&self) -> &Progress {
        &self.progress
    }

    /// Hands over a save, to be written after the ones before it. A failed one is tried again first.
    pub fn push(&self, save: Save) {
        let mut state = self.progress.0.lock();
        state.waiting.push_back(save);
        state.retry = state.problem.is_some();
        drop(state);
        self.progress.0.changed.notify_all();
    }

    /// What the saves found, once all of them are written; empty while any still waits.
    pub fn take_written(&self) -> Vec<Written> {
        let mut state = self.progress.0.lock();
        if state.is_empty() { std::mem::take(&mut state.written) } else { Vec::new() }
    }

    /// Blocks until every save is written, trying a failed one again once.
    pub fn wait(&self) -> Result<()> {
        let shared = &self.progress.0;
        let mut state = shared.lock();
        state.retry = state.problem.is_some();
        shared.changed.notify_all();
        while !state.is_empty() {
            if !state.writing
                && !state.retry
                && let Some(problem) = &state.problem
            {
                return Err(Error::Unsaved(problem.clone()));
            }
            state = shared.changed.wait(state).unwrap_or_else(PoisonError::into_inner);
        }
        Ok(())
    }
}

impl Drop for Writer {
    fn drop(&mut self) {
        self.progress.0.lock().closing = true;
        self.progress.0.changed.notify_all();
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/* === Public Functions === */

/* === Private Functions === */

/* === Tests === */
