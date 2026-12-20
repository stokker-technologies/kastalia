/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// Device-local resume points shared by the windows of this application.

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports
use std::cell::RefCell;
use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::Duration;

// Third Party Imports
use gpui_kit::{App, Global, Task};

// Local Imports
use crate::settings::write_atomic;

/* === Constants === */

const LIMIT: usize = 500;
const MARGIN: Duration = Duration::from_secs(5);

/* === Macros === */

/* === Type Aliases === */

type Entries = VecDeque<(String, u64)>;

/* === Structs === */

#[derive(Clone)]
pub(super) struct Positions(Rc<RefCell<History>>);

struct History {
    path: Option<PathBuf>,
    enabled: bool,
    entries: Entries,
    pending: Option<Task<()>>,
}

/* === Enums === */

/* === Traits === */

impl Global for Positions {}

/* === Implementations === */

impl Positions {
    pub(super) fn shared(path: Option<PathBuf>, enabled: bool, cx: &mut App) -> Self {
        if let Some(positions) = cx.try_global::<Self>() {
            return positions.clone();
        }
        let entries = path.as_deref().map(load).unwrap_or_default();
        let positions = Self(Rc::new(RefCell::new(History { path, enabled, entries, pending: None })));
        if !enabled {
            positions.enable(false, cx);
        }
        cx.set_global(positions.clone());
        let history = positions.clone();
        cx.on_app_quit(move |_| {
            let history = history.clone();
            async move {
                // All Windows Have Submitted Their Final Positions Before GPUI Polls This Future.
                let pending = history.0.borrow_mut().pending.take();
                if let Some(task) = pending {
                    task.await;
                }
            }
        })
        .detach();
        positions
    }

    pub(super) fn enable(&self, enabled: bool, cx: &App) {
        let mut history = self.0.borrow_mut();
        history.enabled = enabled;
        if !enabled {
            history.entries.clear();
            history.save(cx);
        }
    }

    pub(super) fn get(&self, hash: &str) -> Duration {
        self.0.borrow().entries.iter().find(|(key, _)| key == hash).map_or(Duration::ZERO, |(_, at)| Duration::from_millis(*at))
    }

    pub(super) fn remember(&self, hash: &str, at: Duration, length: Option<Duration>, cx: &App) {
        let mut history = self.0.borrow_mut();
        if !history.enabled {
            return;
        }
        let before = history.entries.len();
        history.entries.retain(|(key, _)| key != hash);
        if at.as_millis() > MARGIN.as_millis() && length.is_none_or(|end| end.saturating_sub(at) > MARGIN) {
            history.entries.push_front((hash.to_owned(), at.as_millis() as u64));
            history.entries.truncate(LIMIT);
        } else if history.entries.len() == before {
            return;
        }
        history.save(cx);
    }
}

impl History {
    fn save(&mut self, cx: &App) {
        let Some(path) = self.path.clone() else { return };
        let entries = self.entries.clone();
        let previous = self.pending.take();
        self.pending = Some(cx.background_executor().spawn(async move {
            if let Some(task) = previous {
                task.await;
            }
            let result = if entries.is_empty() {
                std::fs::remove_file(&path).or_else(|error| if error.kind() == std::io::ErrorKind::NotFound { Ok(()) } else { Err(error) })
            } else {
                write_atomic(&path, &serde_json::to_string(&entries).unwrap())
            };
            if let Err(error) = result {
                tracing::warn!(%error, path = %path.display(), "cannot save playback positions");
            }
        }));
    }
}

/* === Public Functions === */

/* === Private Functions === */

fn load(path: &Path) -> Entries {
    let mut entries = std::fs::read(path).ok().and_then(|bytes| serde_json::from_slice::<Entries>(&bytes).ok()).unwrap_or_default();
    entries.truncate(LIMIT);
    if entries
        .iter()
        .any(|(hash, at)| hash.len() != 64 || !hash.bytes().all(|b| b.is_ascii_hexdigit()) || u128::from(*at) <= MARGIN.as_millis())
    {
        entries.clear();
    }
    entries
}

/* === Tests === */

#[cfg(test)]
mod tests {
    use super::*;
    use gpui_kit::TestAppContext;

    #[gpui_kit::test]
    fn windows_share_ordered_writes_and_forget_the_edges(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("positions.json");
        assert!(load(&path).is_empty());
        std::fs::write(&path, "[broken").unwrap();
        assert!(load(&path).is_empty());
        let first = cx.update(|cx| Positions::shared(Some(path.clone()), true, cx));
        let second = cx.update(|cx| Positions::shared(Some(path.clone()), true, cx));
        let a = "ab".repeat(32);
        let b = "cd".repeat(32);
        let end = Some(Duration::from_secs(30));
        cx.update(|cx| {
            first.remember(&a, Duration::from_secs(10), end, cx);
            second.remember(&b, Duration::from_secs(12), end, cx);
            second.remember(&a, Duration::from_millis(14500), end, cx);
        });
        cx.run_until_parked();
        assert_eq!(load(&path), [(a.clone(), 14500), (b.clone(), 12000)]);
        cx.update(|cx| {
            first.remember(&a, MARGIN, end, cx);
            second.remember(&b, Duration::from_secs(25), end, cx);
        });
        cx.run_until_parked();
        assert!(!path.exists());
        cx.update(|cx| {
            first.0.borrow_mut().entries = (0..LIMIT).map(|i| (format!("{i:064x}"), 8000)).collect();
            second.remember(&a, Duration::from_secs(9), end, cx);
        });
        cx.run_until_parked();
        assert_eq!(load(&path).len(), LIMIT);
        assert_eq!(load(&path)[0], (a.clone(), 9000));
        cx.update(|cx| {
            first.enable(false, cx);
            second.remember(&a, Duration::from_secs(11), end, cx);
        });
        cx.run_until_parked();
        assert!(!path.exists());
        assert_eq!(second.get(&a), Duration::ZERO);
    }
}
