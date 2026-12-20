/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// Watch directories so replacing a file by rename keeps the watch alive.

/* === Imports === */

use std::path::Path;
use std::sync::mpsc::{self, RecvTimeoutError};
use std::thread;
use std::time::Duration;

use notify::{Config, Event, EventKind, RecommendedWatcher, RecursiveMode, Watcher};

use crate::{Result, directory};

/* === Structs === */

/// Drop the handle to stop watching.
pub struct Watch {
    stop: mpsc::Sender<()>,
}

/* === Implementations === */

impl Drop for Watch {
    fn drop(&mut self) {
        let _ = self.stop.send(());
    }
}

/* === Public Functions === */

/// Calls `changed` off the UI thread after a burst of writes. Missing roots are retried.
pub fn watch(root: &Path, mut changed: impl FnMut() + Send + 'static) -> Result<Watch> {
    let root = std::path::absolute(root)?;
    let (send, events) = mpsc::sync_channel(1);
    let (stop, stopped) = mpsc::channel();
    let start = move |path: &Path| -> notify::Result<RecommendedWatcher> {
        let send = send.clone();
        let mut watcher = RecommendedWatcher::new(
            move |event: notify::Result<Event>| {
                if let Ok(event) = &event
                    && (matches!(event.kind, EventKind::Access(_))
                        || (!event.paths.is_empty()
                            && event
                                .paths
                                .iter()
                                .all(|path| path.components().any(|part| part.as_os_str().to_string_lossy().starts_with(".kastalia-")))))
                {
                    return;
                }
                let _ = send.try_send(());
            },
            Config::default().with_follow_symlinks(false),
        )?;
        watcher.watch(path, RecursiveMode::Recursive)?;
        Ok(watcher)
    };
    // An Editor Can Replace the Directory Between Two Polls.
    let created = |path: &Path| std::fs::symlink_metadata(path).and_then(|meta| meta.created()).ok();
    let mut stamp = created(&root);
    let mut watcher = if directory(&root)? { Some(start(&root)?) } else { None };
    thread::Builder::new().name("typst-project".into()).spawn(move || {
        let mut dirty = false;
        loop {
            let event = events.recv_timeout(Duration::from_millis(180));
            if stopped.try_recv().is_ok() {
                break;
            }
            let exists = directory(&root).unwrap_or(false);
            let current = created(&root);
            if exists != watcher.is_some() || stamp != current {
                stamp = current;
                watcher = if exists { start(&root).ok() } else { None };
                dirty = true;
            }
            match event {
                Ok(()) => dirty = true,
                Err(RecvTimeoutError::Timeout) if dirty => {
                    dirty = false;
                    changed();
                }
                Err(RecvTimeoutError::Disconnected) => break,
                _ => {}
            }
        }
    })?;
    Ok(Watch { stop })
}

/* === Tests === */

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn replacement_and_recreation() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("typst");
        let (tx, rx) = mpsc::channel();
        let _watch = watch(&root, move || {
            let _ = tx.send(());
        })
        .unwrap();
        let next = || rx.recv_timeout(Duration::from_secs(8)).unwrap();
        std::fs::create_dir(&root).unwrap();
        next();
        let staging = dir.path().join("save");
        std::fs::write(&staging, "hello").unwrap();
        std::fs::rename(&staging, root.join("lib.typ")).unwrap();
        next();
        std::fs::remove_file(root.join("lib.typ")).unwrap();
        std::fs::remove_dir(&root).unwrap();
        next();
        std::fs::create_dir(&root).unwrap();
        next();
    }
}
