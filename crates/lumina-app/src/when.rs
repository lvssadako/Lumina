//! How the time of a message is written beside it, in the user's own time.
//!
//! Discord gives times in UTC. They are shifted by how far the computer's clock
//! is from UTC at that moment ([`Zone`]), so "Today" and the hour are the
//! user's, daylight saving included. The rules here take the zone as a
//! parameter, so that tests do not depend on where they run.

use std::sync::OnceLock;

use lumina_discord::Timestamp;

const WEEKDAYS: [&str; 7] = [
    "Monday",
    "Tuesday",
    "Wednesday",
    "Thursday",
    "Friday",
    "Saturday",
    "Sunday",
];

/// A time zone: how far its clock is from UTC at a moment.
pub(crate) trait Zone {
    /// Seconds to add to UTC at `at` to get the zone's clock (east is positive).
    fn offset(&self, at: Timestamp) -> i32;
}

/// The time zone of this computer, as the system says it. If the system cannot
/// say, it is UTC, which is what the times were before.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Local;

impl Zone for Local {
    fn offset(&self, at: Timestamp) -> i32 {
        // Read once: the zone is not expected to change while the window is open.
        static SYSTEM: OnceLock<jiff::tz::TimeZone> = OnceLock::new();
        let zone = SYSTEM.get_or_init(jiff::tz::TimeZone::system);
        jiff::Timestamp::from_second(at.unix_seconds())
            .map_or(0, |moment| zone.to_offset(moment).seconds())
    }
}

/// `at` on the clock of `zone`, as a [`Timestamp`] whose "UTC" fields are the
/// zone's.
fn shifted(at: Timestamp, zone: &impl Zone) -> Timestamp {
    Timestamp::from_unix_seconds(at.unix_seconds().saturating_add(i64::from(zone.offset(at))))
}

/// The time `at` as seen at `now` on the clock of `zone`: "Today at 09:02",
/// "Yesterday at 18:20", the name of the day for the rest of the week, and the
/// date for anything older (or from the future, which clocks that disagree can
/// produce).
pub(crate) fn when(at: Timestamp, now: Timestamp, zone: &impl Zone) -> String {
    let (at, now) = (shifted(at, zone), shifted(now, zone));
    let (hour, minute) = at.hour_and_minute();
    let clock = format!("{hour:02}:{minute:02}");
    match now.day() - at.day() {
        0 => format!("Today at {clock}"),
        1 => format!("Yesterday at {clock}"),
        2..=6 => format!("{} at {clock}", WEEKDAYS[usize::from(at.weekday())]),
        _ => {
            let (year, month, day) = at.date();
            format!("{year:04}-{month:02}-{day:02} {clock}")
        }
    }
}

/// A moment given as Unix seconds, as a date on the clock of `zone`:
/// "2026-12-06".
pub(crate) fn date(unix_seconds: u64, zone: &impl Zone) -> String {
    let seconds = i64::try_from(unix_seconds).unwrap_or(i64::MAX);
    let (year, month, day) = shifted(Timestamp::from_unix_seconds(seconds), zone).date();
    format!("{year:04}-{month:02}-{day:02}")
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A zone with one offset all the time.
    struct Fixed(i32);

    impl Zone for Fixed {
        fn offset(&self, _: Timestamp) -> i32 {
            self.0
        }
    }

    const UTC: Fixed = Fixed(0);

    fn at(text: &str) -> Timestamp {
        text.parse().unwrap()
    }

    // 2026-12-06 is a Sunday.
    const NOW: &str = "2026-12-06T10:30:00Z";

    #[test]
    fn the_same_day_says_today_with_a_clock() {
        assert_eq!(
            when(at("2026-12-06T09:02:59Z"), at(NOW), &UTC),
            "Today at 09:02"
        );
        assert_eq!(
            when(at("2026-12-06T00:00:00Z"), at(NOW), &UTC),
            "Today at 00:00"
        );
        assert_eq!(
            when(at("2026-12-06T23:59:59Z"), at(NOW), &UTC),
            "Today at 23:59"
        );
    }

    #[test]
    fn the_day_before_says_yesterday_even_a_minute_after_midnight() {
        assert_eq!(
            when(at("2026-12-05T18:20:00Z"), at(NOW), &UTC),
            "Yesterday at 18:20"
        );
        assert_eq!(
            when(at("2026-12-05T23:59:00Z"), at("2026-12-06T00:01:00Z"), &UTC),
            "Yesterday at 23:59"
        );
    }

    #[test]
    fn up_to_six_days_back_it_names_the_weekday() {
        for (text, day) in [
            ("2026-12-04T14:15:00Z", "Friday"),
            ("2026-12-03T14:15:00Z", "Thursday"),
            ("2026-12-02T14:15:00Z", "Wednesday"),
            ("2026-12-01T14:15:00Z", "Tuesday"),
            ("2026-11-30T14:15:00Z", "Monday"),
        ] {
            assert_eq!(
                when(at(text), at(NOW), &UTC),
                format!("{day} at 14:15"),
                "{text}"
            );
        }
    }

    #[test]
    fn a_week_ago_or_more_gives_the_date() {
        assert_eq!(
            when(at("2026-11-29T11:00:00Z"), at(NOW), &UTC),
            "2026-11-29 11:00"
        );
        assert_eq!(
            when(at("2021-03-04T05:06:07Z"), at(NOW), &UTC),
            "2021-03-04 05:06"
        );
    }

    #[test]
    fn the_future_gives_the_date_not_nonsense() {
        assert_eq!(
            when(at("2026-12-07T08:00:00Z"), at(NOW), &UTC),
            "2026-12-07 08:00"
        );
    }

    #[test]
    fn a_date_is_written_year_month_day() {
        assert_eq!(date(0, &UTC), "1970-01-01");
        assert_eq!(date(1_796_553_000, &UTC), "2026-12-06");
        // The last second of a day and the first of the next.
        assert_eq!(date(1_796_601_599, &UTC), "2026-12-06");
        assert_eq!(date(1_796_601_600, &UTC), "2026-12-07");
    }

    #[test]
    fn a_date_far_beyond_the_calendar_does_not_panic() {
        let _ = date(u64::MAX, &UTC);
        let _ = date(u64::MAX, &Fixed(i32::MAX));
    }

    #[test]
    fn the_day_and_the_hour_are_the_ones_of_the_zone() {
        // 10:30 UTC on a Sunday is 04:30 on the same Sunday in Mexico City
        // (UTC-6), and 05:30 on Monday in Auckland (UTC+13).
        let mexico = Fixed(-6 * 3600);
        let auckland = Fixed(13 * 3600);
        // 05:00 UTC is still Saturday night in Mexico City.
        assert_eq!(
            when(at("2026-12-06T05:00:00Z"), at(NOW), &mexico),
            "Yesterday at 23:00"
        );
        assert_eq!(
            when(at("2026-12-06T05:00:00Z"), at(NOW), &UTC),
            "Today at 05:00"
        );
        assert_eq!(
            when(at("2026-12-06T09:02:00Z"), at(NOW), &mexico),
            "Today at 03:02"
        );
        // 12:00 UTC on Saturday is 01:00 on Sunday in Auckland, and "now"
        // (Sunday 10:30 UTC) is Sunday 23:30 there: the same day.
        assert_eq!(
            when(at("2026-12-05T12:00:00Z"), at(NOW), &auckland),
            "Today at 01:00"
        );
        // The weekday and the date are the zone's too.
        assert_eq!(
            when(at("2026-12-04T03:15:00Z"), at(NOW), &mexico),
            "Thursday at 21:15"
        );
        assert_eq!(
            when(at("2026-11-29T03:00:00Z"), at(NOW), &mexico),
            "2026-11-28 21:00"
        );
        // 10:30 UTC on the 6th is still the evening of the 5th at UTC-12.
        assert_eq!(date(1_796_553_000, &Fixed(-12 * 3600)), "2026-12-05");
        assert_eq!(date(1_796_601_600, &Fixed(-1)), "2026-12-06");
    }

    #[test]
    fn the_zone_of_this_computer_gives_a_real_offset_or_none() {
        // Whatever the system says, it is a possible offset (at most a day from
        // UTC) and the same one every time it is asked for the same moment.
        let moment = at("2026-12-06T10:30:00Z");
        let offset = Local.offset(moment);
        assert!(offset.abs() <= 24 * 3600, "{offset}");
        assert_eq!(Local.offset(moment), offset);
        assert!(when(moment, moment, &Local).starts_with("Today at "));
    }
}
