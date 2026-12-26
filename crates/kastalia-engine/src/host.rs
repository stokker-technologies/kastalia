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
//
// The host is also the graph's one change signal. Every write job bumps it, and a follower thread
// bumps it when another connection commits to the database, so waiters for changes sleep until a
// change instead of polling the graph.

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports
use std::path::Path;
use std::sync::{Arc, OnceLock, Weak};
use std::thread::JoinHandle;
use std::time::Duration;

// Third Party Imports
use kastalia_runtime::workspace::PluginSettings;
use kastalia_storage::Log;
use tokio::sync::{mpsc, oneshot, watch};
use tokio_util::sync::CancellationToken;

// Local Imports
use crate::graph::Graph;

/* === Constants === */

/// The most calls that wait for the graph's owner. Past it, callers wait for room, and the services
/// turn new requests away with `ResourceExhausted` rather than queue without bound.
const QUEUE: usize = 1_024;

/// How often the follower asks SQLite whether another connection committed, while someone waits
/// for changes. The check reads a counter in shared memory, so it costs no disk access.
const FOLLOW: Duration = Duration::from_millis(25);

/// How often the follower looks for waiters while nobody waits; a new subscriber wakes it sooner.
const IDLE: Duration = Duration::from_millis(250);

/* === Macros === */

/* === Type Aliases === */

/// A call that runs on the graph, or answers that it was declined when given none.
type Call = Box<dyn for<'w> FnOnce(Option<&mut Graph<'w>>) -> bool + Send>;

/* === Structs === */

/// Sends calls to whoever owns the graph.
#[derive(Clone)]
pub struct Host {
    jobs: mpsc::Sender<Job>,
    signal: Arc<Signal>,

    /// What the graph's pages are exported with; none where nothing is exported.
    #[cfg(feature = "export")]
    exporter: Option<crate::export::Exporter>,
}

/// The queue of calls the graph's owner runs, in order.
pub struct Jobs {
    jobs: mpsc::Receiver<Job>,
}

/// A counter bumped after every change to the graph, and the follower that watches the database.
struct Signal {
    changes: watch::Sender<u64>,
    cancelled: CancellationToken,

    /// The follower thread, woken when someone subscribes so it starts checking at once, and
    /// joined when the signal goes, so the graph's files are closed once its last host is.
    follower: OnceLock<JoinHandle<()>>,
}

/// One call for the graph's owner: run it on the graph, or decline it, which answers the caller
/// with [`Outcome::Declined`].
pub struct Job {
    origin: JobOrigin,
    principal: String,
    access: Access,
    call: Call,
    signal: Arc<Signal>,
}

/// The plugin adapter supplies the authenticated package and a live grant check.
/// This is never reconstructed from a service header or guest payload.
pub struct PluginOrigin {
    pub session: Arc<PluginSettings>,
    pub package: String,
    pub generation: u64,
    pub authorized: Box<dyn Fn(u64) -> bool + Send>,
}

/* === Enums === */

enum JobOrigin {
    External,
    Plugin(PluginOrigin),
}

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
        let (sender, receiver) = mpsc::channel(QUEUE);
        let signal = Arc::new(Signal {
            changes: watch::channel(0).0,
            cancelled: CancellationToken::new(),
            follower: OnceLock::new(),
        });
        let host = Host {
            jobs: sender,
            signal,
            #[cfg(feature = "export")]
            exporter: None,
        };
        (host, Jobs { jobs: receiver })
    }

    /// This host, exporting pages with `exporter` when asked.
    #[cfg(feature = "export")]
    pub fn exporting(self, exporter: crate::export::Exporter) -> Self {
        Self { exporter: Some(exporter), ..self }
    }

    #[cfg(feature = "export")]
    pub(crate) fn exporter(&self) -> Option<&crate::export::Exporter> {
        self.exporter.as_ref()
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

    /// Runs `call` on the graph as `principal`, waiting for room in the queue. `None` when the
    /// owner has gone, or could not store the change.
    pub async fn run<R, F>(&self, principal: String, access: Access, call: F) -> Option<Outcome<R>>
    where
        R: Send + 'static,
        F: for<'w> FnOnce(&mut Graph<'w>) -> R + Send + 'static,
    {
        if principal.starts_with("plugin:") {
            return Some(Outcome::Declined);
        }
        self.enqueue(principal, JobOrigin::External, access, call).await
    }

    /// Retire the workspace synchronously, even if its owner task still holds the receiver.
    pub fn cancel(&self) {
        self.signal.cancelled.cancel();
    }

    pub async fn closed(&self) {
        tokio::select! {
            _ = self.signal.cancelled.cancelled() => {},
            _ = self.jobs.closed() => {},
        }
    }

    pub fn is_closed(&self) -> bool {
        self.signal.cancelled.is_cancelled() || self.jobs.is_closed()
    }

    pub async fn run_plugin<R, F>(&self, origin: PluginOrigin, access: Access, call: F) -> Option<Outcome<R>>
    where
        R: Send + 'static,
        F: for<'w> FnOnce(&mut Graph<'w>) -> R + Send + 'static,
    {
        self.enqueue(format!("plugin:{}", origin.package), JobOrigin::Plugin(origin), access, call).await
    }

    async fn enqueue<R, F>(&self, principal: String, origin: JobOrigin, access: Access, call: F) -> Option<Outcome<R>>
    where
        R: Send + 'static,
        F: for<'w> FnOnce(&mut Graph<'w>) -> R + Send + 'static,
    {
        let plugin = matches!(origin, JobOrigin::Plugin(_));
        let (reply, answer) = oneshot::channel();
        let job = Job {
            origin,
            principal: principal.clone(),
            access,
            signal: Arc::clone(&self.signal),
            call: Box::new(move |graph: Option<&mut Graph<'_>>| {
                if plugin && reply.is_closed() {
                    return false;
                }
                let answer = match graph {
                    Some(graph) => {
                        graph.set_principal(&principal);
                        let outcome = Outcome::Ran(call(graph));
                        (outcome, graph.settling().filter(|_| access == Access::Write))
                    }
                    None => (Outcome::Declined, None),
                };
                let _ = reply.send(answer);
                true
            }),
        };
        tokio::select! {
            biased;
            _ = self.signal.cancelled.cancelled() => None,
            result = async {
                self.jobs.send(job).await.ok()?;
                let (outcome, settling) = answer.await.ok()?;
                // The Owner Goes On While the Disk Works; the Caller Hears of a Change Once It Is Stored.
                match settling {
                    Some(settling) => settling.wait().await.then_some(outcome),
                    None => Some(outcome),
                }
            } => result,
        }
    }

    /// Whether the queue to the owner is full, so a new call would wait for room.
    pub fn is_full(&self) -> bool {
        self.jobs.capacity() == 0
    }

    /// A receiver that wakes after the graph may have changed. Read what changed after waking;
    /// a wake can come with nothing new.
    pub fn subscribe(&self) -> watch::Receiver<u64> {
        let receiver = self.signal.changes.subscribe();
        if let Some(follower) = self.signal.follower.get() {
            follower.thread().unpark();
        }
        receiver
    }

    /// Wakes every subscriber, for an owner that changed the graph outside a job, such as the
    /// person editing in the app.
    pub fn changed(&self) {
        self.signal.bump();
    }

    /// Also wakes subscribers when another connection, such as another process, commits to the
    /// graph's `database`. Starts one follower thread per host, however often it is called; the
    /// thread ends once every `Host` and `Job` is dropped.
    pub fn follow(&self, database: &Path) -> std::io::Result<()> {
        if self.signal.follower.get().is_some() {
            return Ok(());
        }
        let log = Log::open(database).map_err(std::io::Error::other)?;
        let signal = Arc::downgrade(&self.signal);
        let thread = std::thread::Builder::new().name("kastalia-follow".into()).spawn(move || follow(&log, &signal))?;
        // A Second Follower From a Racing Call Ends on Its Own Once the Host Is Dropped.
        let _ = self.signal.follower.set(thread);
        Ok(())
    }
}

impl Drop for Signal {
    fn drop(&mut self) {
        // The Follower Holds the Graph's Database Open; Windows Cannot Move a Folder Until It Ends.
        if let Some(follower) = self.follower.take() {
            follower.thread().unpark();
            if follower.thread().id() != std::thread::current().id() {
                let _ = follower.join();
            }
        }
    }
}

impl Signal {
    fn bump(&self) {
        self.changes.send_modify(|count| *count = count.wrapping_add(1));
    }
}

impl Job {
    pub fn is_plugin(&self) -> bool {
        matches!(self.origin, JobOrigin::Plugin(_))
    }

    /// Who asked.
    pub fn principal(&self) -> &str {
        &self.principal
    }

    pub fn access(&self) -> Access {
        self.access
    }

    /// Runs the call on `graph` and answers the caller.
    pub fn run(self, graph: &mut Graph<'_>) {
        if self.signal.cancelled.is_cancelled() {
            return self.decline();
        }
        if let JobOrigin::Plugin(origin) = &self.origin
            && (!graph.workspace_mut().is_ok_and(|workspace| origin.session.belongs_to(workspace))
                || !(origin.authorized)(origin.generation))
        {
            return self.decline();
        }
        if (self.call)(Some(graph)) && self.access == Access::Write {
            self.signal.bump();
        }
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

/// Bumps `signal` whenever SQLite reports a commit by another connection, until the host is gone.
fn follow(log: &Log, signal: &Weak<Signal>) {
    let mut seen = log.data_version().ok();
    loop {
        let Some(strong) = signal.upgrade() else { return };
        let waiting = strong.changes.receiver_count() > 0;
        if waiting {
            let now = log.data_version().ok();
            if now != seen {
                seen = now;
                strong.bump();
            }
        }
        drop(strong);
        std::thread::park_timeout(if waiting { FOLLOW } else { IDLE });
    }
}

/* === Tests === */

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn a_full_queue_is_reported_and_drains() {
        let (host, mut jobs) = Host::channel();
        let waiting: Vec<_> = (0..QUEUE)
            .map(|_| {
                let host = host.clone();
                tokio::spawn(async move { host.run("agent:test".into(), Access::Read, |_| ()).await })
            })
            .collect();
        while !host.is_full() {
            tokio::task::yield_now().await;
        }
        for _ in 0..QUEUE {
            jobs.next().await.expect("a queued job").decline();
        }
        assert!(!host.is_full());
        for answer in waiting {
            assert!(matches!(answer.await.unwrap(), Some(Outcome::Declined)));
        }
    }
}
