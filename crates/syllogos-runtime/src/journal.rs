/* ***
 *
 * Syllogos
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// Daily journal pages: one page per local calendar day, titled like `Dec 12th, 2026`.

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports

// Third Party Imports
use time::{Date, Month, OffsetDateTime};

// Local Imports

/* === Constants === */

/* === Macros === */

/* === Type Aliases === */

/* === Structs === */

/* === Enums === */

/* === Traits === */

/* === Implementations === */

/* === Public Functions === */

/// Today in the local time zone, falling back to UTC where the offset is unavailable.
pub fn today() -> Date {
    OffsetDateTime::now_local().unwrap_or_else(|_| OffsetDateTime::now_utc()).date()
}

/// The `YYYYMMDD` key stored on journal pages.
pub fn key(date: Date) -> u32 {
    u32::try_from(date.year()).unwrap_or(0) * 10_000 + u32::from(u8::from(date.month())) * 100 + u32::from(date.day())
}

/// The journal page title for `date`, such as `Dec 12th, 2026`.
pub fn title(date: Date) -> String {
    let day = date.day();
    let suffix = match (day % 10, day % 100) {
        (1, 11) | (2, 12) | (3, 13) => "th",
        (1, _) => "st",
        (2, _) => "nd",
        (3, _) => "rd",
        _ => "th",
    };
    format!("{} {day}{suffix}, {}", month(date.month()), date.year())
}

/* === Private Functions === */

fn month(month: Month) -> &'static str {
    match month {
        Month::January => "Jan",
        Month::February => "Feb",
        Month::March => "Mar",
        Month::April => "Apr",
        Month::May => "May",
        Month::June => "Jun",
        Month::July => "Jul",
        Month::August => "Aug",
        Month::September => "Sep",
        Month::October => "Oct",
        Month::November => "Nov",
        Month::December => "Dec",
    }
}

/* === Tests === */

#[cfg(test)]
mod tests {
    use super::*;
    use time::macros::date;

    #[test]
    fn titles_and_keys_follow_the_calendar_day() {
        assert_eq!(title(date!(2026 - 12 - 12)), "Dec 12th, 2026");
        assert_eq!(title(date!(2026 - 03 - 01)), "Mar 1st, 2026");
        assert_eq!(title(date!(2026 - 03 - 22)), "Mar 22nd, 2026");
        assert_eq!(title(date!(2026 - 03 - 11)), "Mar 11th, 2026");
        assert_eq!(key(date!(2026 - 12 - 12)), 20_261_212);
    }
}
