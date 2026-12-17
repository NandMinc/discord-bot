//! Keeping `/chat` inside Gemini's free tier. Its daily request quota resets at midnight Pacific time, so the
//! bot counts its requests per Pacific day and stops for the rest of the day once Gemini says the quota is used
//! up, or once the bot's own `GEMINI_DAILY_LIMIT` is reached. Every function takes the time as an argument:
//! tests pass it in, and nothing depends on the machine's clock or time zone.

use chrono::{DateTime, Datelike, Duration, NaiveDate, TimeZone, Utc, Weekday};

/// When US daylight saving time is on for a whole Pacific date: from the day after it starts (second Sunday in
/// March) through the day it ends (first Sunday in November). The changes happen at 2 a.m., so at midnight on the
/// starting Sunday it's still standard time, and at midnight on the ending Sunday it's still daylight time.
fn dst_at_midnight(date: NaiveDate) -> bool {
    let year = date.year();
    let starts = NaiveDate::from_weekday_of_month_opt(year, 3, Weekday::Sun, 2).expect("March has 2 Sundays");
    let ends = NaiveDate::from_weekday_of_month_opt(year, 11, Weekday::Sun, 1).expect("November has a Sunday");
    starts < date && date <= ends
}

/// Midnight at the start of a Pacific date, as a UTC time.
fn pacific_midnight(date: NaiveDate) -> DateTime<Utc> {
    let offset_hours = if dst_at_midnight(date) { 7 } else { 8 };
    Utc.from_utc_datetime(&date.and_hms_opt(0, 0, 0).expect("midnight exists")) + Duration::hours(offset_hours)
}

/// The Pacific date at `now`: the one whose midnight is the latest at or before `now`.
pub fn pacific_date(now: DateTime<Utc>) -> NaiveDate {
    // The Pacific date is the UTC date or the day before it.
    let utc_date = now.date_naive();
    if pacific_midnight(utc_date) <= now {
        utc_date
    } else {
        utc_date.pred_opt().expect("not the first day ever")
    }
}

/// The next time the daily quota resets: the coming midnight Pacific.
pub fn next_reset(now: DateTime<Utc>) -> DateTime<Utc> {
    pacific_midnight(pacific_date(now).succ_opt().expect("not the last day ever"))
}

/// Why `/chat` can't ask Gemini right now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OutOfUsage {
    /// When it can ask again.
    pub resets_at: DateTime<Utc>,
}

/// The day's usage. Lives behind a mutex in the bot's shared data.
#[derive(Debug)]
pub struct Quota {
    daily_limit: Option<u32>,
    day: Option<NaiveDate>,
    used: u32,
    exhausted: bool,
}

impl Quota {
    pub fn new(daily_limit: Option<u32>) -> Self {
        Self {
            daily_limit,
            day: None,
            used: 0,
            exhausted: false,
        }
    }

    /// Starts a fresh count when the Pacific day has changed since the last call.
    fn roll_over(&mut self, now: DateTime<Utc>) {
        let today = pacific_date(now);
        if self.day != Some(today) {
            *self = Self {
                day: Some(today),
                ..Self::new(self.daily_limit)
            };
        }
    }

    /// Takes one request from today's allowance, or says when there will be one again. Counted before the request
    /// is sent, since Gemini counts failed requests against the quota too.
    pub fn take(&mut self, now: DateTime<Utc>) -> Result<(), OutOfUsage> {
        self.roll_over(now);
        let at_limit = self.daily_limit.is_some_and(|limit| self.used >= limit);
        if self.exhausted || at_limit {
            return Err(OutOfUsage {
                resets_at: next_reset(now),
            });
        }
        self.used += 1;
        Ok(())
    }

    /// Gemini said today's quota is used up: stop asking until the reset.
    pub fn mark_exhausted(&mut self, now: DateTime<Utc>) {
        self.roll_over(now);
        self.exhausted = true;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn utc(s: &str) -> DateTime<Utc> {
        s.parse().unwrap()
    }

    fn date(s: &str) -> NaiveDate {
        s.parse().unwrap()
    }

    #[test]
    fn midnight_pacific_is_8_hours_behind_utc_in_winter_and_7_in_summer() {
        assert_eq!(next_reset(utc("2026-12-16T23:00:00Z")), utc("2026-12-17T08:00:00Z"));
        assert_eq!(next_reset(utc("2026-07-04T12:00:00Z")), utc("2026-07-05T07:00:00Z"));
    }

    #[test]
    fn the_pacific_date_lags_utc_until_its_midnight() {
        // 07:59 UTC on Dec 17 is 11:59 p.m. on Dec 16 in California; 08:00 is midnight.
        assert_eq!(pacific_date(utc("2026-12-17T07:59:59Z")), date("2026-12-16"));
        assert_eq!(pacific_date(utc("2026-12-17T08:00:00Z")), date("2026-12-17"));
        // In summer, 06:59 UTC is still the day before.
        assert_eq!(pacific_date(utc("2026-07-05T06:59:59Z")), date("2026-07-04"));
        assert_eq!(pacific_date(utc("2026-07-05T07:00:00Z")), date("2026-07-05"));
    }

    #[test]
    fn daylight_saving_starts_on_the_second_sunday_of_march() {
        // 2027: March 14. Its midnight is still standard time (08:00 UTC); the next one is daylight (07:00 UTC).
        assert_eq!(next_reset(utc("2027-03-13T20:00:00Z")), utc("2027-03-14T08:00:00Z"));
        assert_eq!(next_reset(utc("2027-03-14T20:00:00Z")), utc("2027-03-15T07:00:00Z"));
    }

    #[test]
    fn daylight_saving_ends_on_the_first_sunday_of_november() {
        // 2027: November 7. Its midnight is still daylight time (07:00 UTC); the next one is standard (08:00 UTC).
        assert_eq!(next_reset(utc("2027-11-06T20:00:00Z")), utc("2027-11-07T07:00:00Z"));
        assert_eq!(next_reset(utc("2027-11-07T20:00:00Z")), utc("2027-11-08T08:00:00Z"));
    }

    #[test]
    fn the_new_year_resets_like_any_other_night() {
        assert_eq!(next_reset(utc("2026-12-31T20:00:00Z")), utc("2027-01-01T08:00:00Z"));
        assert_eq!(pacific_date(utc("2027-01-01T03:00:00Z")), date("2026-12-31"));
    }

    #[test]
    fn without_a_limit_requests_go_through() {
        let mut quota = Quota::new(None);
        for _ in 0..1000 {
            assert_eq!(quota.take(utc("2026-12-16T20:00:00Z")), Ok(()));
        }
    }

    #[test]
    fn the_daily_limit_stops_requests_until_midnight_pacific() {
        let mut quota = Quota::new(Some(2));
        let now = utc("2026-12-16T20:00:00Z");
        assert_eq!(quota.take(now), Ok(()));
        assert_eq!(quota.take(now), Ok(()));
        assert_eq!(
            quota.take(now),
            Err(OutOfUsage {
                resets_at: utc("2026-12-17T08:00:00Z")
            })
        );
        // Still out a second before midnight Pacific; a fresh allowance at midnight.
        assert!(quota.take(utc("2026-12-17T07:59:59Z")).is_err());
        assert_eq!(quota.take(utc("2026-12-17T08:00:00Z")), Ok(()));
    }

    #[test]
    fn once_gemini_says_the_quota_is_used_up_the_bot_stops_asking_until_the_reset() {
        let mut quota = Quota::new(None);
        quota.mark_exhausted(utc("2026-12-16T20:00:00Z"));
        assert_eq!(
            quota.take(utc("2026-12-16T21:00:00Z")),
            Err(OutOfUsage {
                resets_at: utc("2026-12-17T08:00:00Z")
            })
        );
        assert_eq!(quota.take(utc("2026-12-17T08:00:00Z")), Ok(()));
    }
}
