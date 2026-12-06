//! How the time of a message is written beside it.
//!
//! The times are in UTC. Showing them in the user's own time zone needs the
//! system's time zone data, which Lumina does not read yet.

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

/// The time `at` as seen at `now`: "Today at 09:02", "Yesterday at 18:20", the
/// name of the day for the rest of the week, and the date for anything older (or
/// from the future, which clocks that disagree can produce).
pub(crate) fn when(at: Timestamp, now: Timestamp) -> String {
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

/// A moment given as Unix seconds, as a date in UTC: "2026-12-06".
pub(crate) fn date(unix_seconds: u64) -> String {
    let seconds = i64::try_from(unix_seconds).unwrap_or(i64::MAX);
    let (year, month, day) = Timestamp::from_unix_seconds(seconds).date();
    format!("{year:04}-{month:02}-{day:02}")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(text: &str) -> Timestamp {
        text.parse().unwrap()
    }

    // 2026-12-06 is a Sunday.
    const NOW: &str = "2026-12-06T10:30:00Z";

    #[test]
    fn the_same_day_says_today_with_a_clock() {
        assert_eq!(when(at("2026-12-06T09:02:59Z"), at(NOW)), "Today at 09:02");
        assert_eq!(when(at("2026-12-06T00:00:00Z"), at(NOW)), "Today at 00:00");
        assert_eq!(when(at("2026-12-06T23:59:59Z"), at(NOW)), "Today at 23:59");
    }

    #[test]
    fn the_day_before_says_yesterday_even_a_minute_after_midnight() {
        assert_eq!(
            when(at("2026-12-05T18:20:00Z"), at(NOW)),
            "Yesterday at 18:20"
        );
        assert_eq!(
            when(at("2026-12-05T23:59:00Z"), at("2026-12-06T00:01:00Z")),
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
            assert_eq!(when(at(text), at(NOW)), format!("{day} at 14:15"), "{text}");
        }
    }

    #[test]
    fn a_week_ago_or_more_gives_the_date() {
        assert_eq!(
            when(at("2026-11-29T11:00:00Z"), at(NOW)),
            "2026-11-29 11:00"
        );
        assert_eq!(
            when(at("2021-03-04T05:06:07Z"), at(NOW)),
            "2021-03-04 05:06"
        );
    }

    #[test]
    fn the_future_gives_the_date_not_nonsense() {
        assert_eq!(
            when(at("2026-12-07T08:00:00Z"), at(NOW)),
            "2026-12-07 08:00"
        );
    }

    #[test]
    fn a_date_is_written_year_month_day_in_utc() {
        assert_eq!(date(0), "1970-01-01");
        assert_eq!(date(1_796_553_000), "2026-12-06");
        // The last second of a day and the first of the next.
        assert_eq!(date(1_796_601_599), "2026-12-06");
        assert_eq!(date(1_796_601_600), "2026-12-07");
    }

    #[test]
    fn a_date_far_beyond_the_calendar_does_not_panic() {
        let _ = date(u64::MAX);
    }
}
