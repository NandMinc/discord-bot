//! A model that's only here for a while (#104): it's asked first, and whenever it can't answer, Gemini does, so it can end
//! at any moment without anyone noticing more than a different way of talking. This file holds when it may be asked: until
//! its last day, within the day's budget, and not right after it failed. The time is always passed in.

use std::sync::Mutex;

use chrono::{DateTime, Duration, NaiveDate, Utc};

use super::{AiError, Model, Picture};

/// When and how much it may be used.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Limits {
    /// It's off from the start of this day (UTC, like Venice's own days).
    pub until: Option<NaiveDate>,
    /// It rests for the day (UTC) once this much is spent. In dollars, as the bot counts it.
    pub daily_usd: f64,
}

#[derive(Debug, Default)]
struct State {
    day: Option<NaiveDate>,
    spent: f64,
    paused_until: Option<DateTime<Utc>>,
}

pub struct Trial<V> {
    pub model: V,
    limits: Limits,
    state: Mutex<State>,
}

/// How long to leave it alone after an error. A key or an allowance that stopped working isn't back in a minute, but
/// may be tomorrow, so it's tried again every hour. `None`: only this one question went wrong.
fn pause_after(error: &AiError) -> Option<Duration> {
    match error {
        AiError::OutOfUsageToday | AiError::KeyRejected => Some(Duration::hours(1)),
        AiError::Blocked(_) | AiError::Empty => None,
        AiError::Busy | AiError::Overloaded | AiError::RateLimited | AiError::Unreachable(_) | AiError::Failed(_) => {
            Some(Duration::minutes(1))
        }
    }
}

impl<V: Model> Trial<V> {
    pub fn new(model: V, limits: Limits) -> Self {
        Self {
            model,
            limits,
            state: Mutex::default(),
        }
    }

    /// With what was already spent today, before a restart (`src/usage.rs`).
    pub fn with_spent(self, usd: f64, now: DateTime<Utc>) -> Self {
        {
            let mut state = self.state.lock().expect("trial lock");
            state.day = Some(now.date_naive());
            state.spent = usd;
        }
        self
    }

    /// What may be spent a day, in dollars.
    pub fn daily_usd(&self) -> f64 {
        self.limits.daily_usd
    }

    /// Whether it may be asked now.
    pub fn is_open(&self, now: DateTime<Utc>) -> bool {
        let today = now.date_naive();
        let state = self.state.lock().expect("trial lock");
        let spent = if state.day == Some(today) { state.spent } else { 0.0 };
        self.limits.until.is_none_or(|until| today < until)
            && spent < self.limits.daily_usd
            && state.paused_until.is_none_or(|until| now >= until)
    }

    /// Notes what the model's last requests cost, and how the last one went.
    pub fn settle(&self, error: Option<&AiError>, now: DateTime<Utc>) {
        let bill = self.model.take_bill();
        let mut state = self.state.lock().expect("trial lock");
        let today = now.date_naive();
        if state.day != Some(today) {
            state.day = Some(today);
            state.spent = 0.0;
        }
        let before = state.spent;
        state.spent += bill;
        if before < self.limits.daily_usd && state.spent >= self.limits.daily_usd {
            println!("AI: today's Venice budget is spent. Gemini answers until 00:00 UTC.");
        }
        if let Some(error) = error {
            if let Some(pause) = pause_after(error) {
                state.paused_until = Some(now + pause);
            }
            eprintln!("AI: no answer from Venice ({error:?}), so Gemini gets the question.");
        }
    }

    /// The same after a search or a drawing. Trouble with those says nothing about its answers, unless it's the key or
    /// the allowance.
    pub fn settle_extra(&self, error: Option<&AiError>, now: DateTime<Utc>) {
        if let Some(error) = error {
            eprintln!("AI: a search or drawing by Venice went wrong: {error:?}");
        }
        let all = |e: &&AiError| matches!(e, AiError::KeyRejected | AiError::OutOfUsageToday);
        self.settle(error.filter(all), now);
    }

    /// Its answer, or `None` when it's Gemini's turn.
    pub async fn ask(&self, system: &str, prompt: &str, pictures: &[Picture], now: DateTime<Utc>) -> Option<String> {
        if !self.is_open(now) {
            return None;
        }
        let answer = self.model.generate(system, prompt, pictures).await;
        self.settle(answer.as_ref().err(), now);
        answer.ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU32, Ordering};

    /// Always gives the same result, at 40 cents a question.
    struct Fake {
        result: Result<String, AiError>,
        calls: AtomicU32,
    }

    impl Model for Fake {
        async fn generate(&self, _: &str, _: &str, _: &[Picture]) -> Result<String, AiError> {
            self.calls.fetch_add(1, Ordering::SeqCst);
            self.result.clone()
        }

        fn take_bill(&self) -> f64 {
            0.4
        }
    }

    fn trial(result: Result<&str, AiError>, until: Option<&str>) -> Trial<Fake> {
        let fake = Fake {
            result: result.map(str::to_owned),
            calls: AtomicU32::new(0),
        };
        let until = until.map(|day| day.parse().unwrap());
        Trial::new(fake, Limits { until, daily_usd: 1.0 })
    }

    async fn ask(trial: &Trial<Fake>, at: &str) -> Option<String> {
        trial.ask("", "?", &[], at.parse().unwrap()).await
    }

    #[tokio::test]
    async fn it_answers_until_its_last_day() {
        let trial = trial(Ok("Hi!"), Some("2027-03-25"));
        assert_eq!(ask(&trial, "2027-03-24T23:59:59Z").await.as_deref(), Some("Hi!"));
        assert_eq!(ask(&trial, "2027-03-25T00:00:00Z").await, None);
        assert_eq!(ask(&trial, "2028-01-01T00:00:00Z").await, None);
        assert_eq!(trial.model.calls.load(Ordering::SeqCst), 1, "not even asked after it");
    }

    #[tokio::test]
    async fn a_spent_budget_rests_it_until_the_next_utc_day() {
        let trial = trial(Ok("Hi!"), None);
        for _ in 0..3 {
            assert!(ask(&trial, "2027-01-05T20:00:00Z").await.is_some());
        }
        // 3 x 40 cents is over the dollar.
        assert_eq!(ask(&trial, "2027-01-05T23:59:59Z").await, None);
        assert!(ask(&trial, "2027-01-06T00:00:00Z").await.is_some());
    }

    #[tokio::test]
    async fn what_was_spent_before_a_restart_counts() {
        let now = "2027-01-05T20:00:00Z".parse().unwrap();
        let trial = trial(Ok("Hi!"), None).with_spent(0.7, now);
        assert!(ask(&trial, "2027-01-05T20:00:00Z").await.is_some());
        assert_eq!(
            ask(&trial, "2027-01-05T20:00:01Z").await,
            None,
            "70 and 40 cents is over the dollar"
        );
        assert!(ask(&trial, "2027-01-06T00:00:00Z").await.is_some(), "only for that day");
    }

    #[tokio::test]
    async fn a_refused_key_or_an_empty_allowance_is_tried_again_after_an_hour() {
        for error in [AiError::KeyRejected, AiError::OutOfUsageToday] {
            let trial = trial(Err(error), None);
            assert_eq!(ask(&trial, "2027-01-05T20:00:00Z").await, None);
            assert!(!trial.is_open("2027-01-05T20:59:59Z".parse().unwrap()));
            assert!(trial.is_open("2027-01-05T21:00:00Z".parse().unwrap()));
        }
    }

    #[test]
    fn a_failed_drawing_costs_but_does_not_stop_her_talking() {
        let now = "2027-01-05T20:00:00Z".parse().unwrap();
        let trial = trial(Ok("Hi!"), None);
        trial.settle_extra(Some(&AiError::Overloaded), now);
        assert!(trial.is_open(now));
        trial.settle_extra(None, now);
        trial.settle_extra(None, now);
        assert!(!trial.is_open(now), "3 x 40 cents is over the dollar");
        let trial = self::trial(Ok("Hi!"), None);
        trial.settle_extra(Some(&AiError::KeyRejected), now);
        assert!(!trial.is_open(now));
    }

    #[tokio::test]
    async fn a_hiccup_is_a_minutes_rest_and_a_blocked_question_none() {
        let after = |s: &str| s.parse::<DateTime<Utc>>().unwrap();
        for error in [AiError::Overloaded, AiError::Unreachable("timed out".into())] {
            let trial = trial(Err(error), None);
            ask(&trial, "2027-01-05T20:00:00Z").await;
            assert!(!trial.is_open(after("2027-01-05T20:00:59Z")));
            assert!(trial.is_open(after("2027-01-05T20:01:00Z")));
        }
        let trial = trial(Err(AiError::Blocked("no".into())), None);
        ask(&trial, "2027-01-05T20:00:00Z").await;
        assert!(trial.is_open(after("2027-01-05T20:00:00Z")));
    }
}
