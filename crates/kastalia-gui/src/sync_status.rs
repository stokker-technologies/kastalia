/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// The sync state in the top bar: one short line saying how long ago the open graph last synced,
// and a tooltip with what each server link has exchanged since the app opened.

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

/// How often the line is redrawn, so "2 minutes ago" keeps up while nothing else changes.
pub(crate) const REFRESH: Duration = Duration::from_secs(20);

/* === Structs === */

/// The top bar's sync line and the tooltip behind it.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct SyncReport {
    pub line: String,
    pub sections: Vec<Section>,
}

/// One server link's details in the tooltip.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Section {
    pub title: Option<String>,
    pub rows: Vec<(&'static str, String)>,
}

/* === Public Functions === */

/// The short state of one link, with how long ago it last synced.
pub(crate) fn line(status: &Status, stats: &Stats, now: SystemTime) -> String {
    let last = stats.synced_at.map(|at| ago(now, at));
    match (status, last) {
        (Status::Online { pending: 0, refusal: None, .. }, Some(last)) => format!("Synced {last}"),
        (Status::Waiting { .. }, Some(last)) => format!("Offline · Synced {last}"),
        (Status::Connecting, Some(last)) => format!("Connecting · Synced {last}"),
        _ => status.describe(),
    }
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
    if report.sections.is_empty() {
        return div().child(report.line.clone()).into_any_element();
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
    fn the_line_says_how_long_ago_the_graph_last_synced() {
        let now = UNIX_EPOCH + Duration::from_secs(1_000_000);
        let stats = Stats {
            synced_at: Some(now - Duration::from_secs(5 * 60)),
            ..Stats::default()
        };
        assert_eq!(line(&online(0), &stats, now), "Synced 5 minutes ago");
        assert_eq!(line(&online(2), &stats, now), "2 pending");
        let offline = Status::Waiting {
            host_name: "notes.example.com".into(),
            reason: "connection refused".into(),
        };
        assert_eq!(line(&offline, &stats, now), "Offline · Synced 5 minutes ago");
        assert_eq!(line(&offline, &Stats::default(), now), "Offline");
        assert_eq!(line(&online(0), &Stats::default(), now), "Synced");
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
