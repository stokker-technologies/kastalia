/* ***
 *
 * kastalia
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
use kastalia_domain::template::Variables;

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

/// What template variables stand for now, for a template inserted into the page titled `page`.
pub fn variables(page: &str) -> Variables {
    let now = OffsetDateTime::now_local().unwrap_or_else(|_| OffsetDateTime::now_utc());
    variables_at(now, page)
}

/// What template variables stand for at `now`, for a template inserted into the page titled `page`.
pub fn variables_at(now: OffsetDateTime, page: &str) -> Variables {
    let today = now.date();
    Variables {
        today: title(today),
        yesterday: title(today.previous_day().unwrap_or(today)),
        tomorrow: title(today.next_day().unwrap_or(today)),
        time: format!("{:02}:{:02}", now.hour(), now.minute()),
        page: page.to_owned(),
    }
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

    #[test]
    fn template_variables_name_the_days_around_now_and_the_minute() {
        let variables = variables_at(time::macros::datetime!(2026-12-31 09:05 UTC), "Acme");
        assert_eq!(variables.today, "Dec 31st, 2026");
        assert_eq!(variables.yesterday, "Dec 30th, 2026");
        assert_eq!(variables.tomorrow, "Jan 1st, 2027");
        assert_eq!((variables.time.as_str(), variables.page.as_str()), ("09:05", "Acme"));
    }
}
