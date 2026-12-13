/* ***
 *
 * syllogos
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// The queue between the graph service and whoever owns the graph. The service never touches the
// graph itself: it sends each call as a job, and the owner runs jobs where the graph lives, on the
// app's thread or on the headless server's graph thread, one at a time.

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports
use std::thread::JoinHandle;

// Third Party Imports
use tokio::sync::{mpsc, oneshot};

// Local Imports
use crate::graph::Graph;

/* === Constants === */

/* === Macros === */

/* === Type Aliases === */

/// One call to run on the graph.
pub type Job = Box<dyn for<'w> FnOnce(&mut Graph<'w>) + Send>;

/* === Structs === */

/// The sending side: cheap to clone, shared by every service call.
#[derive(Clone)]
pub struct Host {
    jobs: mpsc::UnboundedSender<Job>,
}

/// The receiving side, held by the graph's owner.
pub struct Jobs {
    jobs: mpsc::UnboundedReceiver<Job>,
}

/* === Enums === */

/* === Traits === */

/* === Implementations === */

impl Host {
    /// A new queue: the host for the service, the jobs for the graph's owner.
    pub fn channel() -> (Host, Jobs) {
        let (sender, receiver) = mpsc::unbounded_channel();
        (Host { jobs: sender }, Jobs { jobs: receiver })
    }

    /// Owns `graph` on a thread of its own and runs jobs on it until every host is dropped.
    pub fn spawn(graph: Graph<'static>) -> std::io::Result<(Host, JoinHandle<Graph<'static>>)> {
        let (host, mut jobs) = Self::channel();
        let thread = std::thread::Builder::new().name("syllogos-graph".into()).spawn(move || {
            let mut graph = graph;
            while let Some(job) = jobs.blocking_next() {
                job(&mut graph);
            }
            graph
        })?;
        Ok((host, thread))
    }

    /// Runs `call` on the graph for `principal` and returns its result, or `None` when the owner
    /// has stopped.
    pub async fn run<R, F>(&self, principal: String, call: F) -> Option<R>
    where
        R: Send + 'static,
        F: for<'w> FnOnce(&mut Graph<'w>) -> R + Send + 'static,
    {
        let (reply, answer) = oneshot::channel();
        let job: Job = Box::new(move |graph: &mut Graph<'_>| {
            graph.set_principal(&principal);
            let _ = reply.send(call(graph));
        });
        self.jobs.send(job).ok()?;
        answer.await.ok()
    }
}

impl Jobs {
    /// The next job, waiting for one; `None` once every host is dropped.
    pub async fn next(&mut self) -> Option<Job> {
        self.jobs.recv().await
    }

    /// The next job if one is waiting.
    pub fn try_next(&mut self) -> Option<Job> {
        self.jobs.try_recv().ok()
    }

    /// The next job, blocking the thread; for an owner outside any async runtime.
    pub fn blocking_next(&mut self) -> Option<Job> {
        self.jobs.blocking_recv()
    }
}

/* === Public Functions === */

/* === Private Functions === */

/* === Tests === */
