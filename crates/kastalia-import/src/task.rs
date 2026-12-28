/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// Logseq's task syntax in Markdown block text, read into Kastalia's task properties: a leading marker
// such as `TODO` or `NOW`, a `[#A]` priority, `SCHEDULED:` and `DEADLINE:` lines, and the `:LOGBOOK:`
// drawer's `CLOCK:` lines, which become time log entries.

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports

// Third Party Imports
use time::{Date, Month, PrimitiveDateTime, Time, UtcOffset};

// Local Imports
use kastalia_domain::edits::Entry;
use kastalia_domain::task::{Clock, DEADLINE, LOGBOOK, PRIORITY, Priority, REPEAT, Repeat, SCHEDULED, STATUS, Status, strip_marker};
use kastalia_domain::{NodeId, Property, PropertyKind};

/* === Constants === */

/// The principal imported time log entries are attributed to.
pub const PRINCIPAL: &str = "import:logseq";

/* === Macros === */

/* === Type Aliases === */

/* === Structs === */

/// A block's text with its task syntax taken out, and the task properties it described.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Parsed {
    pub text: String,
    pub properties: Vec<Entry>,
}

/* === Enums === */

/* === Traits === */

/* === Implementations === */

/* === Public Functions === */

/// Reads Logseq's Markdown task syntax out of `text`. `source` keeps imported time log entry ids the
/// same on every import of the same block. Text without task syntax comes back unchanged.
pub fn from_markdown(text: &str, source: &str) -> Parsed {
    let mut properties = Vec::new();
    let mut lines: Vec<String> = Vec::new();
    let mut in_logbook = false;
    let mut ends = text.lines().filter(|line| line.trim().eq_ignore_ascii_case(":END:")).count();
    for line in text.lines() {
        let trimmed = line.trim();
        if in_logbook {
            if trimmed.eq_ignore_ascii_case(":END:") {
                in_logbook = false;
                ends -= 1;
            } else if let Some(clock) = trimmed.strip_prefix("CLOCK:").and_then(clock) {
                properties.push(clock_entry(source, &clock));
            }
            continue;
        }
        // A Log That Never Ends Is Text, or Everything After It Would Be Lost.
        if ends > 0 && trimmed.eq_ignore_ascii_case(":LOGBOOK:") {
            in_logbook = true;
            continue;
        }
        // The Line Without Its Stamps, Which Logseq Writes on Lines of Their Own but People Put Anywhere.
        let mut left = line.to_owned();
        for (marker, key) in [("SCHEDULED:", SCHEDULED), ("DEADLINE:", DEADLINE)] {
            if let Some(at) = trimmed.find(marker)
                && let Some(date) = stamp_date(&trimmed[at + marker.len()..])
            {
                properties.push(Entry {
                    key: key.to_owned(),
                    value: Property { kind: PropertyKind::Date, value: date },
                });
                // A Repeater in the Stamp, Such as `.+1d`, Makes the Task Repeat.
                if let Some(repeat) = stamp_repeat(&trimmed[at + marker.len()..])
                    && !properties.iter().any(|entry| entry.key == REPEAT)
                {
                    properties.push(text_entry(REPEAT, &repeat.to_text()));
                }
                let stamp = left.find(marker).and_then(|at| Some((at, at + left[at..].find(['>', ']'])? + 1)));
                if let Some((start, end)) = stamp {
                    left.replace_range(start..end, "");
                }
            }
        }
        if left == line || !left.trim().is_empty() {
            lines.push(left.trim_end().to_owned());
        }
    }
    let mut text = lines.join("\n");
    if let Some((status, rest)) = strip_marker(&text) {
        properties.push(text_entry(STATUS, status.as_str()));
        text = rest.to_owned();
    }
    if let Some(rest) = text.strip_prefix("[#")
        && let Some((letter, rest)) = rest.split_once(']')
        && let Some(priority) = Priority::parse(letter)
    {
        properties.push(text_entry(PRIORITY, priority.as_str()));
        text = rest.trim_start().to_owned();
    }
    Parsed { text, properties }
}

/// Canonical task properties from Logseq DB's own: its status and priority titles, such as `In Review`
/// or `Urgent`, as Kastalia's values; other properties pass through.
pub fn normalize(entry: Entry) -> Entry {
    let canonical = match entry.key.as_str() {
        STATUS => Some(Status::parse(&entry.value.value).unwrap_or(Status::Todo).as_str()),
        PRIORITY => Priority::parse(&entry.value.value).map(Priority::as_str),
        _ => None,
    };
    match canonical {
        Some(value) => text_entry(&entry.key, value),
        None => entry,
    }
}

/// Time log entries from a block's status history: each stretch in Doing, from the change that
/// entered it to the next change, as `(time in Unix milliseconds, status)` pairs in any order. A
/// stretch still open stays running when the block is still Doing, and is dropped otherwise.
pub fn clocks_from_history(source: &str, mut history: Vec<(i64, Status)>, current: Option<Status>) -> Vec<Entry> {
    history.sort_by_key(|(at, _)| *at);
    let mut entries = Vec::new();
    let mut started = None;
    for (at, status) in history {
        match (started, status) {
            (None, Status::Doing) => started = Some(at),
            (Some(start), status) if status != Status::Doing => {
                entries.push(clock_entry(
                    source,
                    &Clock {
                        start,
                        end: Some(at),
                        principal: PRINCIPAL.to_owned(),
                    },
                ));
                started = None;
            }
            _ => {}
        }
    }
    if let Some(start) = started.filter(|_| current == Some(Status::Doing)) {
        entries.push(clock_entry(source, &Clock::started(start, PRINCIPAL)));
    }
    entries
}

/* === Private Functions === */

fn text_entry(key: &str, value: &str) -> Entry {
    Entry {
        key: key.to_owned(),
        value: Property {
            kind: PropertyKind::Text,
            value: value.to_owned(),
        },
    }
}

/// A time log member keyed by a UUIDv5 of the block and the start, so importing again finds it.
fn clock_entry(source: &str, clock: &Clock) -> Entry {
    let id = NodeId::derive(NodeId::default(), &format!("logseq/{source}/clock/{}", clock.start));
    Entry {
        key: format!("{LOGBOOK}/{id}"),
        value: clock.to_property(),
    }
}

/// A `CLOCK:` line's span: `[2024-01-01 Mon 10:00:00]--[2024-01-01 Mon 10:30:00] =>  00:30:00`, or a
/// start alone for a clock left running. Times are local, read with today's offset.
fn clock(line: &str) -> Option<Clock> {
    let mut stamps = line.split("--");
    let start = stamp_ms(stamps.next()?)?;
    let end = match stamps.next() {
        Some(end) => Some(stamp_ms(end.split("=>").next()?)?),
        None => None,
    };
    Some(Clock {
        start,
        end,
        principal: PRINCIPAL.to_owned(),
    })
}

/// The date and time an Org timestamp such as `[2024-01-01 Mon 10:00:00]` or `<2024-01-05 Fri>`
/// names, in Unix milliseconds.
fn stamp_ms(text: &str) -> Option<i64> {
    let (date, time) = stamp(text)?;
    let offset = UtcOffset::current_local_offset().unwrap_or(UtcOffset::UTC);
    let at = PrimitiveDateTime::new(date, time).assume_offset(offset);
    i64::try_from(at.unix_timestamp_nanos() / 1_000_000).ok()
}

/// An Org timestamp's date as `YYYY-MM-DD`.
/// The repeater inside a stamp, such as the `.+1w` of `<2024-01-05 Fri .+1w>`.
fn stamp_repeat(text: &str) -> Option<Repeat> {
    let inner = text.trim().strip_prefix(['[', '<'])?;
    let inner = &inner[..inner.find([']', '>'])?];
    inner.split_whitespace().skip(1).find_map(Repeat::parse)
}

fn stamp_date(text: &str) -> Option<String> {
    let (date, _) = stamp(text)?;
    Some(format!("{:04}-{:02}-{:02}", date.year(), u8::from(date.month()), date.day()))
}

fn stamp(text: &str) -> Option<(Date, Time)> {
    let inner = text.trim().strip_prefix(['[', '<'])?;
    let inner = &inner[..inner.find([']', '>'])?];
    let mut words = inner.split_whitespace();
    let mut parts = words.next()?.splitn(3, '-').map(str::parse::<u32>);
    let (year, month, day) = (parts.next()?.ok()?, parts.next()?.ok()?, parts.next()?.ok()?);
    let date =
        Date::from_calendar_date(i32::try_from(year).ok()?, Month::try_from(u8::try_from(month).ok()?).ok()?, u8::try_from(day).ok()?)
            .ok()?;
    let time = words
        .find(|word| word.contains(':'))
        .and_then(|word| {
            let mut parts = word.splitn(3, ':').map(str::parse::<u8>);
            let (hour, minute) = (parts.next()?.ok()?, parts.next()?.ok()?);
            let second = parts.next().and_then(Result::ok).unwrap_or(0);
            Time::from_hms(hour, minute, second).ok()
        })
        .unwrap_or(Time::MIDNIGHT);
    Some((date, time))
}

/* === Tests === */

#[cfg(test)]
mod tests {
    use super::*;

    fn value<'a>(parsed: &'a Parsed, key: &str) -> Option<&'a str> {
        parsed.properties.iter().find(|entry| entry.key == key).map(|entry| entry.value.value.as_str())
    }

    #[test]
    fn markers_priorities_dates_and_logbooks_become_properties() {
        let text = "DONE [#A] write the report\nSCHEDULED: <2024-01-05 Fri>\nDEADLINE: <2024-01-09 Tue>\n:LOGBOOK:\nCLOCK: [2024-01-01 Mon 10:00:00]--[2024-01-01 Mon 10:30:00] =>  00:30:00\n:END:";
        let parsed = from_markdown(text, "abc");
        assert_eq!(parsed.text, "write the report");
        assert_eq!(value(&parsed, STATUS), Some("done"));
        assert_eq!(value(&parsed, PRIORITY), Some("high"));
        assert_eq!(value(&parsed, SCHEDULED), Some("2024-01-05"));
        assert_eq!(value(&parsed, DEADLINE), Some("2024-01-09"));
        let clock = parsed.properties.iter().find(|entry| entry.key.starts_with("logbook/")).unwrap();
        let clock = Clock::parse(&clock.value.value).unwrap();
        assert_eq!(clock.end.unwrap() - clock.start, 30 * 60 * 1000);
        assert_eq!(from_markdown(text, "abc"), parsed, "ids are stable");
        assert_eq!(value(&parsed, REPEAT), None);
        let repeating = from_markdown("TODO water plants\nSCHEDULED: <2024-01-05 Fri .+3d>", "abc");
        assert_eq!(value(&repeating, REPEAT), Some(".+3d"), "a stamp's repeater makes the task repeat");
        let inline = from_markdown("TODO pay rent DEADLINE: <2024-01-05 Fri>\n:LOGBOOK:\nnever ended", "abc");
        assert_eq!(inline.text, "pay rent\n:LOGBOOK:\nnever ended", "a stamp takes only itself out of the text");
        assert_eq!(value(&inline, DEADLINE), Some("2024-01-05"));
    }

    #[test]
    fn plain_text_is_left_alone() {
        let parsed = from_markdown("NOTE this is not a task\nsecond line", "x");
        assert_eq!(parsed.text, "NOTE this is not a task\nsecond line");
        assert!(parsed.properties.is_empty());
        assert_eq!(from_markdown("LATER read", "x").properties[0].value.value, "todo");
    }

    #[test]
    fn database_values_and_history_read_as_tasks() {
        let entry = normalize(text_entry(STATUS, "In Review"));
        assert_eq!(entry.value.value, "doing");
        assert_eq!(normalize(text_entry(PRIORITY, "Urgent")).value.value, "urgent");
        let history = vec![(5_000, Status::Done), (1_000, Status::Doing), (9_000, Status::Doing)];
        let entries = clocks_from_history("b", history.clone(), Some(Status::Doing));
        let clocks: Vec<Clock> = entries.iter().map(|entry| Clock::parse(&entry.value.value).unwrap()).collect();
        assert_eq!(
            clocks[0],
            Clock {
                start: 1_000,
                end: Some(5_000),
                principal: PRINCIPAL.into()
            }
        );
        assert_eq!(clocks[1], Clock::started(9_000, PRINCIPAL));
        assert_eq!(clocks_from_history("b", history, Some(Status::Done)).len(), 1);
    }
}
