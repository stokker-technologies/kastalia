/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// The sync state in the top bar: a small pill, tinted by state and always as wide, and a tooltip
// with when each server link last synced and what it has exchanged since the app opened.

/* === Imports === */

// Standard Library Imports
use std::time::{Duration, SystemTime, UNIX_EPOCH};

// Third Party Imports
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use kastalia_engine::sync::{Role, Stats, Status};

// Local Imports
use crate::files::size_text;
use crate::theme::{Palette, ui};

/* === Constants === */

/// How often the report is redrawn, so "2 minutes ago" keeps up while nothing else changes.
pub(crate) const REFRESH: Duration = Duration::from_secs(20);

/// The pill's width at normal size, with room for the longest label.
const PILL_WIDTH: f32 = 80.;

/* === Structs === */

/// The top bar's sync pill and the tooltip behind it.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct SyncReport {
    pub state: State,
    pub sections: Vec<Section>,
}

/// One server link's details in the tooltip.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Section {
    pub title: Option<String>,
    pub rows: Vec<(&'static str, String)>,
}

/* === Enums === */

/// What the pill says. Ordered by how much it matters: with several links, the greatest shows.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub(crate) enum State {
    /// Shared from this device, with this many others here.
    Shared(usize),

    Synced,
    Syncing,
    Connecting,
    Offline,
    Disconnected,
    Refused,
}

/* === Implementations === */

impl From<&Status> for State {
    fn from(status: &Status) -> Self {
        match status {
            Status::Connecting => Self::Connecting,
            Status::Online { refusal: Some(_), .. } | Status::Refused { .. } => Self::Refused,
            Status::Online { pending: 0, .. } => Self::Synced,
            Status::Online { .. } => Self::Syncing,
            Status::Waiting { .. } => Self::Offline,
            Status::SignIn => Self::Disconnected,
        }
    }
}

impl State {
    /// The pill's text, short enough for its fixed width.
    fn label(self) -> String {
        match self {
            Self::Shared(0) => "Shared".into(),
            Self::Shared(others) => format!("Shared · {others}"),
            Self::Synced => "Synced".into(),
            Self::Syncing => "Syncing".into(),
            Self::Connecting => "Connecting".into(),
            Self::Offline => "Offline".into(),
            Self::Disconnected => "Disconnected".into(),
            Self::Refused => "Refused".into(),
        }
    }

    /// The color the pill is tinted with. Passing states stay gray, so that typing does not flash.
    fn tone(self, palette: &Palette) -> Hsla {
        match self {
            Self::Shared(_) => palette.callouts.info,
            Self::Synced => palette.callouts.success,
            Self::Syncing | Self::Connecting => palette.callouts.note,
            Self::Offline | Self::Disconnected => palette.callouts.warning,
            Self::Refused => palette.danger,
        }
    }
}

/* === Public Functions === */

/// The pill: the state's label on a faint tint of its color.
pub(crate) fn pill(state: State, palette: &Palette) -> Div {
    let tone = state.tone(palette);
    div()
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .w(ui(PILL_WIDTH))
        .h(ui(20.))
        .rounded_full()
        .bg(tone.opacity(0.12))
        .text_size(ui(11.))
        .text_color(palette.muted.blend(tone.opacity(0.5)))
        .whitespace_nowrap()
        .child(state.label())
}

/// The tooltip rows for one link.
pub(crate) fn section(title: Option<String>, status: &Status, stats: &Stats, role: Option<Role>, now: SystemTime) -> Section {
    let mut rows = Vec::new();
    let state = match status {
        Status::Waiting { reason, .. } => format!("Offline: {reason}"),
        Status::SignIn => "Not connected. Press Reconnect on the Graphs page.".to_owned(),
        status => status.describe(),
    };
    rows.push(("Status", state));
    rows.push((
        "Last Synced",
        match stats.synced_at {
            Some(at) => format!("{} ({})", ago(now, at), clock(at)),
            None => format!("Not yet since {} opened", crate::pack::label()),
        },
    ));
    if let Some(at) = stats.connected_at {
        rows.push(("Connected", format!("For {}", span(now.duration_since(at).unwrap_or_default()))));
    }
    if let Status::Online { pending, .. } = status
        && *pending > 0
    {
        rows.push(("Waiting to Send", count(*pending as u64, "change")));
    }
    for (label, moving) in [("Sending Files", stats.sending), ("Receiving Files", stats.receiving)] {
        if moving.total > 0 {
            rows.push((label, crate::adding::progress_text(moving.done, moving.total)));
        }
    }
    rows.push(("Sent", exchanged(stats.sent, stats.sent_at, now)));
    rows.push(("Received", exchanged(stats.received, stats.received_at, now)));
    if stats.uploaded > 0 || stats.downloaded > 0 {
        rows.push((
            "Files",
            format!(
                "{} up ({}), {} down ({})",
                stats.uploaded,
                size_text(stats.uploaded_bytes),
                stats.downloaded,
                size_text(stats.downloaded_bytes)
            ),
        ));
    }
    if stats.connections > 1 {
        rows.push(("Reconnected", count(stats.connections - 1, "time")));
    }
    // A Refused Link Gives No Access Now, Whatever the Role Was.
    if let Some(role) = role
        && !matches!(status, Status::Refused { .. })
    {
        rows.push(("Access", crate::server_settings::role_name(role).to_owned()));
    }
    Section { title, rows }
}

/// The tooltip's body: a block of label and value rows per link.
pub(crate) fn render(report: &SyncReport, palette: &Palette) -> AnyElement {
    if let State::Shared(others) = report.state {
        let text = match others {
            0 => "Shared From This Device".to_owned(),
            1 => "Shared From This Device · 1 Other Here".to_owned(),
            others => format!("Shared From This Device · {others} Others Here"),
        };
        return div().child(text).into_any_element();
    }
    let palette = *palette;
    div()
        .flex()
        .flex_col()
        .gap_2()
        .py_1()
        .text_size(ui(12.))
        .children(report.sections.iter().map(|section| {
            div()
                .flex()
                .flex_col()
                .gap(px(2.))
                .when_some(section.title.clone(), |column, title| column.child(div().font_weight(FontWeight::SEMIBOLD).child(title)))
                .children(section.rows.iter().map(|(label, value)| {
                    div()
                        .flex()
                        .gap_3()
                        .child(div().w(ui(104.)).flex_shrink_0().text_color(palette.muted).child(*label))
                        .child(div().max_w(ui(320.)).child(value.clone()))
                }))
        }))
        .child(div().text_color(palette.muted).child(format!("Counts since {} opened.", crate::pack::label())))
        .into_any_element()
}

/* === Private Functions === */

/// How long before `now` the moment `at` was: "just now", "5 minutes ago".
fn ago(now: SystemTime, at: SystemTime) -> String {
    let seconds = |time: SystemTime| time.duration_since(UNIX_EPOCH).unwrap_or_default().as_secs();
    crate::updates::ago(seconds(now), seconds(at))
}

/// A stretch of time: "less than a minute", "12 minutes", "3 hours", "2 days".
fn span(duration: Duration) -> String {
    match duration.as_secs() {
        seconds if seconds < 60 => "less than a minute".into(),
        seconds if seconds < 60 * 60 => count(seconds / 60, "minute"),
        seconds if seconds < 24 * 60 * 60 => count(seconds / (60 * 60), "hour"),
        seconds => count(seconds / (24 * 60 * 60), "day"),
    }
}

/// The local wall-clock time of `at`: `14:31` today, else `2026-12-19 14:31`.
fn clock(at: SystemTime) -> String {
    let offset = time::UtcOffset::current_local_offset().unwrap_or(time::UtcOffset::UTC);
    let local = time::OffsetDateTime::from(at).to_offset(offset);
    let hour = format!("{:02}:{:02}", local.hour(), local.minute());
    if local.date() == time::OffsetDateTime::now_utc().to_offset(offset).date() {
        return hour;
    }
    format!("{:04}-{:02}-{:02} {hour}", local.year(), u8::from(local.month()), local.day())
}

/// "12 changes, last 3 minutes ago", or "None yet".
fn exchanged(total: u64, last: Option<SystemTime>, now: SystemTime) -> String {
    match (total, last) {
        (0, _) | (_, None) => "None yet".into(),
        (total, Some(at)) => format!("{}, last {}", count(total, "change"), ago(now, at)),
    }
}

/// `count` of `unit`, with an s when there is more than one.
fn count(count: u64, unit: &str) -> String {
    format!("{count} {unit}{}", if count == 1 { "" } else { "s" })
}

/* === Tests === */

#[cfg(test)]
mod tests {
    use super::*;

    fn online(pending: i64) -> Status {
        Status::Online {
            host_name: "notes.example.com".into(),
            role: Role::Editor,
            pending,
            refusal: None,
        }
    }

    #[::core::prelude::v1::test]
    fn the_pill_names_each_state_in_a_word_or_two() {
        let label = |status: &Status| State::from(status).label();
        assert_eq!(label(&online(0)), "Synced");
        assert_eq!(label(&online(1200)), "Syncing");
        assert_eq!(label(&Status::Connecting), "Connecting");
        assert_eq!(label(&Status::SignIn), "Disconnected");
        let offline = Status::Waiting {
            host_name: "notes.example.com".into(),
            reason: "connection refused".into(),
        };
        assert_eq!(label(&offline), "Offline");
        let refused = Status::Online {
            host_name: "notes.example.com".into(),
            role: Role::Viewer,
            pending: 2,
            refusal: Some("viewers cannot edit".into()),
        };
        assert_eq!(label(&refused), "Refused");
        assert_eq!(State::Shared(0).label(), "Shared");
        assert_eq!(State::Shared(3).label(), "Shared · 3");
    }

    #[::core::prelude::v1::test]
    fn the_link_in_most_trouble_decides_the_pill() {
        let states = [State::Synced, State::Offline, State::Connecting];
        assert_eq!(states.into_iter().max(), Some(State::Offline));
        assert_eq!([State::Synced, State::Syncing].into_iter().max(), Some(State::Syncing));
        assert_eq!([State::Refused, State::Disconnected].into_iter().max(), Some(State::Refused));
    }

    #[::core::prelude::v1::test]
    fn the_tooltip_counts_what_moved_each_way() {
        let now = UNIX_EPOCH + Duration::from_secs(1_000_000);
        let stats = Stats {
            synced_at: Some(now),
            connected_at: Some(now - Duration::from_secs(2 * 60 * 60)),
            sent: 12,
            sent_at: Some(now - Duration::from_secs(3 * 60)),
            received: 1,
            received_at: Some(now - Duration::from_secs(60)),
            uploaded: 2,
            uploaded_bytes: 2048,
            sending: kastalia_engine::sync::Moving {
                done: 312 * 1024 * 1024,
                total: 700 * 1024 * 1024,
            },
            connections: 3,
            ..Stats::default()
        };
        let rows = section(None, &online(4), &stats, Some(Role::Editor), now).rows;
        let value = |label: &str| rows.iter().find(|(l, _)| *l == label).map(|(_, v)| v.as_str());
        assert_eq!(value("Connected"), Some("For 2 hours"));
        assert_eq!(value("Waiting to Send"), Some("4 changes"));
        assert_eq!(value("Sent"), Some("12 changes, last 3 minutes ago"));
        assert_eq!(value("Received"), Some("1 change, last 1 minute ago"));
        assert_eq!(value("Files"), Some("2 up (2.0 KB), 0 down (0 B)"));
        assert_eq!(value("Sending Files"), Some("312 MB of 700 MB"));
        assert_eq!(value("Receiving Files"), None);
        assert_eq!(value("Reconnected"), Some("2 times"));
        assert_eq!(value("Access"), Some("Editor"));
        let removed = Status::Refused { reason: "no such graph".into() };
        assert!(section(None, &removed, &stats, Some(Role::Editor), now).rows.iter().all(|(label, _)| *label != "Access"));
        assert!(value("Last Synced").is_some_and(|text| text.starts_with("just now (")));
    }
}
