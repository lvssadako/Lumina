//! Discord's REST rate limits, as a pure bookkeeping type.
//!
//! Discord answers every request with headers that say how many more requests
//! the same *bucket* allows and when it refills. [`RateLimiter`] remembers that
//! and says how long to wait before the next request, so Lumina never sends a
//! request it knows will be refused (repeated refusals can get an application
//! banned). It does no I/O and reads no clock: the time comes from the caller.
//!
//! Everything in the headers is untrusted: unusable numbers are ignored, and no
//! wait is longer than [`MAX_WAIT`].

use std::collections::HashMap;
use std::time::{Duration, Instant};

use crate::snowflake::Snowflake;

/// The longest the limiter ever asks to wait, whatever Discord says.
pub const MAX_WAIT: Duration = Duration::from_hours(1);

/// The longest a bucket name is taken to be; anything longer is ignored.
const MAX_BUCKET_NAME: usize = 128;

/// A kind of request, for rate-limit purposes: the method, the path with its
/// ids left as placeholders, and the one id that limits are counted per (the
/// *major parameter*: the channel, server or webhook).
///
/// ```
/// use lumina_discord::{Route, Snowflake};
///
/// let channel: Snowflake = "12".parse().unwrap();
/// let send = Route::new("POST", "/channels/{id}/messages", Some(channel));
/// let read = Route::new("GET", "/channels/{id}/messages", Some(channel));
/// assert_ne!(send, read);
/// ```
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Route(String);

impl Route {
    /// A route from its method, its path template and its major parameter.
    #[must_use]
    pub fn new(method: &str, path: &str, major: Option<Snowflake>) -> Self {
        match major {
            Some(id) => Self(format!("{method} {path} {id}")),
            None => Self(format!("{method} {path}")),
        }
    }
}

/// What the rate-limit headers of one response say.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Limits {
    /// The name of the bucket the route belongs to. Several routes can share one.
    pub bucket: Option<String>,
    /// How many requests the bucket allows per window.
    pub limit: Option<u32>,
    /// How many are left in this window.
    pub remaining: Option<u32>,
    /// How long until the window ends.
    pub reset_after: Option<Duration>,
}

/// Reads a number of seconds, as Discord writes them (`1.5`, `0.2`, `3`).
///
/// Negative, not-a-number, infinite, or absurdly large values give `None`, and
/// anything over [`MAX_WAIT`] is cut to it.
///
/// ```
/// use std::time::Duration;
/// use lumina_discord::parse_seconds;
///
/// assert_eq!(parse_seconds("1.5"), Some(Duration::from_millis(1500)));
/// assert_eq!(parse_seconds("-1"), None);
/// assert_eq!(parse_seconds("nan"), None);
/// ```
#[must_use]
pub fn parse_seconds(text: &str) -> Option<Duration> {
    let seconds: f64 = text.trim().parse().ok()?;
    if !seconds.is_finite() || seconds < 0.0 {
        return None;
    }
    // Too big for a `Duration` is far past the cap anyway.
    let wait = Duration::try_from_secs_f64(seconds).unwrap_or(MAX_WAIT);
    Some(wait.min(MAX_WAIT))
}

impl Limits {
    /// Reads the headers of a response. `header` gives the value of the header
    /// with that lower-case name, if the response has it.
    #[must_use]
    pub fn from_headers<'a>(header: impl Fn(&str) -> Option<&'a str>) -> Self {
        let number = |name| header(name).and_then(|text| text.trim().parse::<u32>().ok());
        Self {
            bucket: header("x-ratelimit-bucket")
                .map(str::trim)
                .filter(|name| {
                    !name.is_empty()
                        && name.len() <= MAX_BUCKET_NAME
                        && name.bytes().all(|byte| byte.is_ascii_graphic())
                })
                .map(str::to_owned),
            limit: number("x-ratelimit-limit"),
            remaining: number("x-ratelimit-remaining"),
            reset_after: header("x-ratelimit-reset-after").and_then(parse_seconds),
        }
    }
}

#[derive(Clone, Copy, Debug)]
struct Bucket {
    limit: u32,
    remaining: u32,
    /// When the window ends, once a response said so.
    resets_at: Option<Instant>,
    /// How long a window lasts, as far as the responses showed: used to guess
    /// when the next one ends after a refill that no response has confirmed.
    window: Duration,
}

/// Keeps count of what each bucket still allows.
///
/// ```
/// use std::time::{Duration, Instant};
/// use lumina_discord::{Limits, RateLimiter, Route};
///
/// let mut limiter = RateLimiter::default();
/// let route = Route::new("GET", "/users/@me", None);
/// let now = Instant::now();
/// assert_eq!(limiter.acquire(&route, now), Ok(())); // nothing known yet: go
///
/// // The response said the bucket is used up for the next two seconds.
/// limiter.record(&route, &Limits {
///     bucket: Some("abc".into()),
///     limit: Some(5),
///     remaining: Some(0),
///     reset_after: Some(Duration::from_secs(2)),
/// }, now);
/// assert_eq!(limiter.acquire(&route, now), Err(Duration::from_secs(2)));
/// assert_eq!(limiter.acquire(&route, now + Duration::from_secs(2)), Ok(()));
/// ```
#[derive(Debug, Default)]
pub struct RateLimiter {
    routes: HashMap<Route, String>,
    buckets: HashMap<String, Bucket>,
    global_until: Option<Instant>,
}

impl RateLimiter {
    /// Asks to send a request on `route` at `now`.
    ///
    /// # Errors
    ///
    /// `Err(wait)` if the request must wait that long first. Nothing is
    /// reserved then. On `Ok` one request is counted against the bucket, so
    /// several requests in flight at once do not overdraw it.
    pub fn acquire(&mut self, route: &Route, now: Instant) -> Result<(), Duration> {
        if let Some(until) = self.global_until
            && until > now
        {
            return Err(until - now);
        }
        let Some(bucket) = self
            .routes
            .get(route)
            .and_then(|name| self.buckets.get_mut(name))
        else {
            return Ok(());
        };
        if bucket.remaining == 0 {
            match bucket.resets_at {
                Some(at) if at > now => return Err(at - now),
                // The window is over, or never said when it ends: start afresh,
                // and guess that the new one lasts as long as the last.
                _ => {
                    bucket.remaining = bucket.limit;
                    bucket.resets_at = (!bucket.window.is_zero()).then(|| now + bucket.window);
                }
            }
        }
        bucket.remaining = bucket.remaining.saturating_sub(1);
        Ok(())
    }

    /// Learns from the headers of a response to a request on `route`.
    pub fn record(&mut self, route: &Route, limits: &Limits, now: Instant) {
        let Some(name) = &limits.bucket else {
            return;
        };
        self.routes.insert(route.clone(), name.clone());
        let resets_at = limits.reset_after.map(|after| now + after);
        let (Some(limit), Some(remaining)) = (limits.limit, limits.remaining) else {
            return;
        };
        match self.buckets.get_mut(name) {
            Some(bucket) => {
                // Requests still in flight were already counted here, so within
                // one window the smaller number is the true one.
                let same_window = match (bucket.resets_at, resets_at) {
                    (Some(old), Some(new)) => new <= old + Duration::from_millis(250),
                    _ => false,
                };
                bucket.remaining = if same_window {
                    bucket.remaining.min(remaining)
                } else {
                    remaining
                };
                bucket.limit = limit;
                bucket.resets_at = resets_at.or(bucket.resets_at);
                bucket.window = limits.reset_after.unwrap_or(bucket.window);
            }
            None => {
                self.buckets.insert(
                    name.clone(),
                    Bucket {
                        limit,
                        remaining,
                        resets_at,
                        window: limits.reset_after.unwrap_or_default(),
                    },
                );
            }
        }
    }

    /// Learns that Discord refused a request on `route` for being too fast (a
    /// 429 response) and said to wait `retry_after`. A `global` refusal holds
    /// back every route, not only this one.
    pub fn throttled(&mut self, route: &Route, retry_after: Duration, global: bool, now: Instant) {
        let until = now + retry_after.min(MAX_WAIT);
        if global {
            self.global_until = Some(self.global_until.map_or(until, |old| old.max(until)));
            return;
        }
        let name = self
            .routes
            .entry(route.clone())
            .or_insert_with(|| format!("route:{}", route.0))
            .clone();
        let bucket = self.buckets.entry(name).or_insert(Bucket {
            limit: 1,
            remaining: 0,
            resets_at: None,
            window: Duration::ZERO,
        });
        bucket.remaining = 0;
        bucket.resets_at = Some(bucket.resets_at.map_or(until, |old| old.max(until)));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn route(path: &str) -> Route {
        Route::new("GET", path, None)
    }

    fn limits(bucket: &str, limit: u32, remaining: u32, after_ms: u64) -> Limits {
        Limits {
            bucket: Some(bucket.to_owned()),
            limit: Some(limit),
            remaining: Some(remaining),
            reset_after: Some(Duration::from_millis(after_ms)),
        }
    }

    #[test]
    fn seconds_are_read_like_discord_writes_them() {
        assert_eq!(parse_seconds("0"), Some(Duration::ZERO));
        assert_eq!(parse_seconds("3"), Some(Duration::from_secs(3)));
        assert_eq!(parse_seconds(" 0.25 "), Some(Duration::from_millis(250)));
        assert_eq!(parse_seconds("1e1"), Some(Duration::from_secs(10)));
    }

    #[test]
    fn unusable_seconds_are_ignored_and_huge_ones_are_capped() {
        for text in ["", "-1", "-0.5", "nan", "inf", "-inf", "abc", "1,5", "1 2"] {
            assert_eq!(parse_seconds(text), None, "{text:?}");
        }
        assert_eq!(parse_seconds("99999999"), Some(MAX_WAIT));
        assert_eq!(parse_seconds("1e300"), Some(MAX_WAIT));
        assert_eq!(parse_seconds("3600"), Some(MAX_WAIT));
        assert_eq!(
            parse_seconds("3599.5"),
            Some(Duration::from_millis(3_599_500))
        );
    }

    #[test]
    fn headers_are_read_by_name() {
        let headers = [
            ("x-ratelimit-bucket", "abcd1234"),
            ("x-ratelimit-limit", "5"),
            ("x-ratelimit-remaining", "4"),
            ("x-ratelimit-reset-after", "1.5"),
            ("content-type", "application/json"),
        ];
        let read = Limits::from_headers(|name| {
            headers
                .iter()
                .find(|(key, _)| *key == name)
                .map(|(_, value)| *value)
        });
        assert_eq!(read, limits("abcd1234", 5, 4, 1500));
    }

    #[test]
    fn headers_that_make_no_sense_are_dropped_one_by_one() {
        let long = "x".repeat(MAX_BUCKET_NAME + 1);
        let headers = [
            ("x-ratelimit-bucket", long.as_str()),
            ("x-ratelimit-limit", "-5"),
            ("x-ratelimit-remaining", "lots"),
            ("x-ratelimit-reset-after", "soon"),
        ];
        let read = Limits::from_headers(|name| {
            headers
                .iter()
                .find(|(key, _)| *key == name)
                .map(|(_, value)| *value)
        });
        assert_eq!(read, Limits::default());
        for bad in [
            "",
            "   ",
            "with space",
            "tab\there",
            "new\nline",
            "caf\u{e9}",
        ] {
            let read = Limits::from_headers(|name| (name == "x-ratelimit-bucket").then_some(bad));
            assert_eq!(read.bucket, None, "{bad:?}");
        }
    }

    #[test]
    fn an_unknown_route_may_go() {
        let mut limiter = RateLimiter::default();
        assert_eq!(limiter.acquire(&route("/a"), Instant::now()), Ok(()));
    }

    #[test]
    fn a_used_up_bucket_makes_the_next_request_wait_until_it_refills() {
        let now = Instant::now();
        let mut limiter = RateLimiter::default();
        let a = route("/a");
        limiter.record(&a, &limits("b1", 5, 0, 2000), now);
        assert_eq!(
            limiter.acquire(&a, now + Duration::from_millis(500)),
            Err(Duration::from_millis(1500))
        );
        assert_eq!(limiter.acquire(&a, now + Duration::from_secs(2)), Ok(()));
    }

    #[test]
    fn after_the_refill_the_whole_limit_is_available() {
        let now = Instant::now();
        let mut limiter = RateLimiter::default();
        let a = route("/a");
        limiter.record(&a, &limits("b1", 3, 0, 1000), now);
        let later = now + Duration::from_secs(1);
        for _ in 0..3 {
            assert_eq!(limiter.acquire(&a, later), Ok(()));
        }
        assert!(limiter.acquire(&a, later).is_err());
    }

    #[test]
    fn requests_in_flight_are_counted_before_their_answers_arrive() {
        let now = Instant::now();
        let mut limiter = RateLimiter::default();
        let a = route("/a");
        limiter.record(&a, &limits("b1", 2, 2, 5000), now);
        assert_eq!(limiter.acquire(&a, now), Ok(()));
        assert_eq!(limiter.acquire(&a, now), Ok(()));
        assert_eq!(limiter.acquire(&a, now), Err(Duration::from_secs(5)));
    }

    #[test]
    fn a_late_answer_does_not_give_back_what_was_spent_meanwhile() {
        let now = Instant::now();
        let mut limiter = RateLimiter::default();
        let a = route("/a");
        limiter.record(&a, &limits("b1", 3, 3, 5000), now);
        limiter.acquire(&a, now).unwrap();
        limiter.acquire(&a, now).unwrap();
        // The answer to the first request arrives: Discord had seen one.
        limiter.record(&a, &limits("b1", 3, 2, 5000), now);
        limiter.acquire(&a, now).unwrap();
        assert_eq!(limiter.acquire(&a, now), Err(Duration::from_secs(5)));
    }

    #[test]
    fn a_new_window_takes_discords_count() {
        let now = Instant::now();
        let mut limiter = RateLimiter::default();
        let a = route("/a");
        limiter.record(&a, &limits("b1", 3, 0, 1000), now);
        let later = now + Duration::from_secs(2);
        limiter.record(&a, &limits("b1", 3, 2, 1000), later);
        assert_eq!(limiter.acquire(&a, later), Ok(()));
        assert_eq!(limiter.acquire(&a, later), Ok(()));
        assert!(limiter.acquire(&a, later).is_err());
    }

    #[test]
    fn routes_in_one_bucket_share_it_and_others_do_not() {
        let now = Instant::now();
        let mut limiter = RateLimiter::default();
        let (a, b, c) = (route("/a"), route("/b"), route("/c"));
        limiter.record(&a, &limits("shared", 1, 0, 1000), now);
        limiter.record(&b, &limits("shared", 1, 0, 1000), now);
        limiter.record(&c, &limits("other", 5, 4, 1000), now);
        assert!(limiter.acquire(&a, now).is_err());
        assert!(limiter.acquire(&b, now).is_err());
        assert_eq!(limiter.acquire(&c, now), Ok(()));
    }

    #[test]
    fn the_major_parameter_separates_the_limits() {
        let now = Instant::now();
        let mut limiter = RateLimiter::default();
        let id = |text: &str| text.parse::<Snowflake>().unwrap();
        let one = Route::new("POST", "/channels/{id}/messages", Some(id("1")));
        let two = Route::new("POST", "/channels/{id}/messages", Some(id("2")));
        limiter.record(&one, &limits("m1", 1, 0, 1000), now);
        assert!(limiter.acquire(&one, now).is_err());
        // Channel 2 is another route with no bucket known yet.
        assert_eq!(limiter.acquire(&two, now), Ok(()));
    }

    #[test]
    fn a_response_without_a_bucket_teaches_nothing() {
        let now = Instant::now();
        let mut limiter = RateLimiter::default();
        let a = route("/a");
        limiter.record(
            &a,
            &Limits {
                bucket: None,
                limit: Some(1),
                remaining: Some(0),
                reset_after: Some(Duration::from_secs(9)),
            },
            now,
        );
        assert_eq!(limiter.acquire(&a, now), Ok(()));
    }

    #[test]
    fn a_response_without_a_count_still_names_the_bucket() {
        let now = Instant::now();
        let mut limiter = RateLimiter::default();
        let (a, b) = (route("/a"), route("/b"));
        limiter.record(&b, &limits("shared", 1, 0, 1000), now);
        limiter.record(
            &a,
            &Limits {
                bucket: Some("shared".to_owned()),
                ..Limits::default()
            },
            now,
        );
        assert!(limiter.acquire(&a, now).is_err());
    }

    #[test]
    fn an_unknown_reset_is_not_waited_for_forever() {
        let now = Instant::now();
        let mut limiter = RateLimiter::default();
        let a = route("/a");
        limiter.record(
            &a,
            &Limits {
                bucket: Some("b".to_owned()),
                limit: Some(2),
                remaining: Some(0),
                reset_after: None,
            },
            now,
        );
        assert_eq!(limiter.acquire(&a, now), Ok(()));
    }

    #[test]
    fn a_refusal_holds_the_route_back_for_the_time_discord_said() {
        let now = Instant::now();
        let mut limiter = RateLimiter::default();
        let a = route("/a");
        limiter.throttled(&a, Duration::from_secs(4), false, now);
        assert_eq!(limiter.acquire(&a, now), Err(Duration::from_secs(4)));
        assert_eq!(limiter.acquire(&route("/other"), now), Ok(()));
        assert_eq!(limiter.acquire(&a, now + Duration::from_secs(4)), Ok(()));
    }

    #[test]
    fn a_global_refusal_holds_everything_back() {
        let now = Instant::now();
        let mut limiter = RateLimiter::default();
        limiter.throttled(&route("/a"), Duration::from_secs(3), true, now);
        for path in ["/a", "/b", "/never-seen"] {
            assert_eq!(
                limiter.acquire(&route(path), now + Duration::from_secs(1)),
                Err(Duration::from_secs(2)),
                "{path}"
            );
        }
        assert_eq!(
            limiter.acquire(&route("/b"), now + Duration::from_secs(3)),
            Ok(())
        );
    }

    #[test]
    fn a_longer_refusal_is_never_shortened_by_a_shorter_one() {
        let now = Instant::now();
        let mut limiter = RateLimiter::default();
        let a = route("/a");
        limiter.throttled(&a, Duration::from_secs(10), false, now);
        limiter.throttled(&a, Duration::from_secs(1), false, now);
        assert_eq!(limiter.acquire(&a, now), Err(Duration::from_secs(10)));
        limiter.throttled(&a, Duration::from_secs(60), true, now);
        limiter.throttled(&a, Duration::from_secs(1), true, now);
        assert_eq!(
            limiter.acquire(&route("/z"), now),
            Err(Duration::from_secs(60))
        );
    }

    #[test]
    fn no_refusal_makes_the_limiter_wait_longer_than_the_cap() {
        let now = Instant::now();
        let mut limiter = RateLimiter::default();
        let a = route("/a");
        limiter.throttled(&a, Duration::from_secs(10_000_000), false, now);
        assert_eq!(limiter.acquire(&a, now), Err(MAX_WAIT));
        limiter.throttled(&a, Duration::MAX, true, now);
        assert_eq!(limiter.acquire(&route("/b"), now), Err(MAX_WAIT));
    }

    #[test]
    fn a_refusal_overrides_what_the_bucket_thought_it_had_left() {
        let now = Instant::now();
        let mut limiter = RateLimiter::default();
        let a = route("/a");
        limiter.record(&a, &limits("b", 5, 5, 1000), now);
        limiter.throttled(&a, Duration::from_secs(2), false, now);
        assert_eq!(limiter.acquire(&a, now), Err(Duration::from_secs(2)));
    }
}
