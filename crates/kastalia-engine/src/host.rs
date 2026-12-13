/* ***
 *
 * kastalia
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

/// A call that runs on the graph, or answers that it was declined when given none.
type Call = Box<dyn for<'w> FnOnce(Option<&mut Graph<'w>>) + Send>;

/* === Structs === */

/// Sends calls to whoever owns the graph.
#[derive(Clone)]
pub struct Host {
    jobs: mpsc::UnboundedSender<Job>,
}

/// The queue of calls the graph's owner runs, in order.
pub struct Jobs {
    jobs: mpsc::UnboundedReceiver<Job>,
}

/// One call for the graph's owner: run it on the graph, or decline it, which answers the caller
/// with [`Outcome::Declined`].
pub struct Job {
    principal: String,
    access: Access,
    call: Call,
}

/* === Enums === */

/// Whether a call only reads the graph or may change it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Access {
    Read,
    Write,
}

/// How the graph's owner answered a call.
#[derive(Debug)]
pub enum Outcome<R> {
    Ran(R),
    /// The owner refused to run it, such as when the person declined an agent's edits.
    Declined,
}

/* === Implementations === */

impl Host {
    pub fn channel() -> (Host, Jobs) {
        let (sender, receiver) = mpsc::unbounded_channel();
        (Host { jobs: sender }, Jobs { jobs: receiver })
    }

    /// Runs every call on `graph` on a thread of its own, declining none; the thread ends, handing
    /// the graph back, once every `Host` is dropped.
    pub fn spawn(graph: Graph<'static>) -> std::io::Result<(Host, JoinHandle<Graph<'static>>)> {
        let (host, mut jobs) = Self::channel();
        let thread = std::thread::Builder::new().name("kastalia-graph".into()).spawn(move || {
            let mut graph = graph;
            while let Some(job) = jobs.blocking_next() {
                job.run(&mut graph);
            }
            graph
        })?;
        Ok((host, thread))
    }

    /// Runs `call` on the graph as `principal`. `None` when the owner has gone.
    pub async fn run<R, F>(&self, principal: String, access: Access, call: F) -> Option<Outcome<R>>
    where
        R: Send + 'static,
        F: for<'w> FnOnce(&mut Graph<'w>) -> R + Send + 'static,
    {
        let (reply, answer) = oneshot::channel();
        let job = Job {
            principal: principal.clone(),
            access,
            call: Box::new(move |graph: Option<&mut Graph<'_>>| {
                let outcome = match graph {
                    Some(graph) => {
                        graph.set_principal(&principal);
                        Outcome::Ran(call(graph))
                    }
                    None => Outcome::Declined,
                };
                let _ = reply.send(outcome);
            }),
        };
        self.jobs.send(job).ok()?;
        answer.await.ok()
    }
}

impl Job {
    /// Who asked.
    pub fn principal(&self) -> &str {
        &self.principal
    }

    pub fn access(&self) -> Access {
        self.access
    }

    /// Runs the call on `graph` and answers the caller.
    pub fn run(self, graph: &mut Graph<'_>) {
        (self.call)(Some(graph));
    }

    /// Answers the caller that the call was declined, without running it.
    pub fn decline(self) {
        (self.call)(None);
    }
}

impl Jobs {
    pub async fn next(&mut self) -> Option<Job> {
        self.jobs.recv().await
    }

    pub fn try_next(&mut self) -> Option<Job> {
        self.jobs.try_recv().ok()
    }

    pub fn blocking_next(&mut self) -> Option<Job> {
        self.jobs.blocking_recv()
    }
}

/* === Public Functions === */

/* === Private Functions === */

/* === Tests === */
