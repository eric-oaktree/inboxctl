//! The clock the Folders title bar carries: a `strftime` format from
//! `[ui] clock_format`, and the wait until the minute it shows runs out.
//!
//! The format is parsed once, when the settings are read, so a frame only
//! writes the fields out; a format the parser rejects leaves the title bar
//! without a clock rather than costing the window a frame. A blank format
//! is how the settings turn the clock off, and it parses to the same
//! nothing, so both answer `None` here and the window asks for no ticks.

use std::fmt::{Display, Write as _};
use std::time::Duration;

use chrono::format::{Item, StrftimeItems};
use chrono::{DateTime, Local, TimeZone, Timelike};

/// Seconds in the minute the clock counts in.
const MINUTE: u32 = 60;

pub struct Clock {
    /// The parsed format, or `None` when no clock is drawn.
    items: Option<Vec<Item<'static>>>,
}

impl Clock {
    /// The clock `[ui] clock_format` asks for. A blank or unreadable
    /// format gives a clock that draws nothing.
    pub fn new(format: &str) -> Self {
        if format.trim().is_empty() {
            return Self { items: None };
        }
        match StrftimeItems::new(format).parse_to_owned() {
            Ok(items) => Self { items: Some(items) },
            Err(error) => {
                crate::debug_log!("{}", crate::labels::diagnostics::warning_clock_format_not_time_format(format, error));
                Self { items: None }
            }
        }
    }

    /// Whether the window has a clock to keep up to date.
    pub fn is_set(&self) -> bool {
        self.items.is_some()
    }

    /// What the clock reads now, in the local time zone.
    pub fn label(&self) -> Option<String> {
        self.label_at(Local::now())
    }

    /// [`Clock::label`] at a given instant.
    fn label_at<Tz: TimeZone>(&self, at: DateTime<Tz>) -> Option<String>
    where
        Tz::Offset: Display,
    {
        let items = self.items.as_ref()?;
        let mut label = String::new();
        match write!(label, "{}", at.format_with_items(items.iter())) {
            Ok(()) => Some(label),
            // A format the parser accepted but this instant cannot fill.
            Err(_) => None,
        }
    }
}

/// How long the minute `at` falls in has left to run — what the ticker
/// sleeps so the clock changes with the minute rather than a minute after
/// the window opened.
pub fn until_next_minute(at: DateTime<Local>) -> Duration {
    let past = u64::from(at.second() % MINUTE);
    let nanos = u64::from(at.timestamp_subsec_nanos().min(999_999_999));
    Duration::from_secs(u64::from(MINUTE) - past).saturating_sub(Duration::from_nanos(nanos))
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::FixedOffset;

    fn at(text: &str) -> DateTime<FixedOffset> {
        DateTime::parse_from_rfc3339(text).expect("timestamp")
    }

    #[test]
    fn a_format_is_written_out_with_the_fields_of_the_moment() {
        let clock = Clock::new("%Y-%m-%d %H:%M");
        assert!(clock.is_set());
        assert_eq!(
            clock.label_at(at("2026-09-03T14:32:07+02:00")).as_deref(),
            Some("2026-09-03 14:32"),
        );
    }

    #[test]
    fn a_blank_format_leaves_the_title_bar_without_a_clock() {
        for format in ["", "   ", "\n"] {
            let clock = Clock::new(format);
            assert!(!clock.is_set(), "{format:?}");
            assert_eq!(clock.label_at(at("2026-09-03T14:32:07+02:00")), None, "{format:?}");
        }
    }

    #[test]
    fn a_format_the_parser_rejects_draws_nothing_rather_than_failing() {
        let clock = Clock::new("%Q");
        assert!(!clock.is_set());
        assert_eq!(clock.label_at(at("2026-09-03T14:32:07+02:00")), None);
    }

    #[test]
    fn a_format_of_plain_text_is_a_format() {
        let clock = Clock::new("mail");
        assert_eq!(clock.label_at(at("2026-09-03T14:32:07+02:00")).as_deref(), Some("mail"));
    }

    #[test]
    fn the_wait_runs_to_the_end_of_the_minute() {
        let start = Local.timestamp_opt(1_772_547_120, 0).single().expect("local time");
        assert_eq!(until_next_minute(start), Duration::from_secs(60));
        assert_eq!(until_next_minute(start + Duration::from_secs(59)), Duration::from_secs(1));
        let part = start + Duration::from_millis(30_500);
        assert_eq!(until_next_minute(part), Duration::from_millis(29_500));
    }
}
