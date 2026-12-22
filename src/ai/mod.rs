//! The AI behind `/chat`: a model to ask (Gemini, or a fake in tests) and the day's quota.

pub mod gemini;
pub mod quota;

use std::future::Future;
use std::sync::Mutex;

use chrono::{DateTime, Utc};

use self::quota::{Quota, next_reset};

/// Why a model gave no answer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AiError {
    /// Today's free quota is used up.
    OutOfUsageToday,
    /// Too many requests this minute: try again in a minute.
    Busy,
    /// The service itself is overloaded: often over in seconds.
    Overloaded,
    /// Rate limited, but the reply didn't say which quota.
    RateLimited,
    /// The model refused (safety filters).
    /// With what Google says about why, for the log.
    Blocked(String),
    /// The model returned no text.
    Empty,
    /// The API key was refused.
    KeyRejected,
    /// The service couldn't be reached.
    Unreachable(String),
    /// Anything else, for the log.
    Failed(String),
}

/// A picture that goes with a question.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Picture {
    /// Its type, like `image/png`.
    pub mime: &'static str,
    pub data: Vec<u8>,
}

/// How long to wait before asking an overloaded service once more.
const RETRY_AFTER: std::time::Duration = std::time::Duration::from_secs(if cfg!(test) { 0 } else { 2 });

/// Something that answers a question, following `system`: the instructions for its voice and its job (`/chat`
/// and `/summarize` each pass their own). Gemini in the bot; a fake in tests.
pub trait Model: Sync {
    fn generate(
        &self,
        system: &str,
        prompt: &str,
        pictures: &[Picture],
    ) -> impl Future<Output = Result<String, AiError>> + Send;
}

/// A model and the day's quota.
pub struct Ai<M> {
    pub model: M,
    pub quota: Mutex<Quota>,
}

impl<M: Model> Ai<M> {
    pub fn new(model: M, daily_limit: Option<u32>) -> Self {
        Self {
            model,
            quota: Mutex::new(Quota::new(daily_limit)),
        }
    }

    /// Asks the model, minding the quota, and returns what to show the user: the answer or why there isn't one.
    /// Every caller shares one daily quota, since Gemini counts it per Google project.
    pub async fn ask(&self, system: &str, prompt: &str, now: DateTime<Utc>) -> String {
        self.try_ask(system, prompt, now).await.unwrap_or_else(|why| why)
    }

    /// Like [`Ai::ask`], but tells the answer (`Ok`) from the message saying why there isn't one (`Err`), for
    /// callers that wrap the answer in something of their own.
    pub async fn try_ask(&self, system: &str, prompt: &str, now: DateTime<Utc>) -> Result<String, String> {
        self.try_ask_about(system, prompt, &[], now).await
    }

    /// Like [`Ai::try_ask`], with pictures the question is about.
    pub async fn try_ask_about(
        &self,
        system: &str,
        prompt: &str,
        pictures: &[Picture],
        now: DateTime<Utc>,
    ) -> Result<String, String> {
        if let Err(out) = self.quota.lock().expect("quota lock").take(now) {
            return Err(out_of_usage(out.resets_at));
        }
        let mut answer = self.model.generate(system, prompt, pictures).await;
        // One quiet retry when Google is overloaded. Not at the per-minute limit: that lasts longer than anyone waits,
        // and asking again only adds to it. The retry counts too; without one left, the first answer stands.
        if answer == Err(AiError::Overloaded) {
            tokio::time::sleep(RETRY_AFTER).await;
            let one_more = self.quota.lock().expect("quota lock").take(now).is_ok();
            if one_more {
                answer = self.model.generate(system, prompt, pictures).await;
            }
        }
        match answer {
            Ok(answer) => Ok(answer),
            Err(AiError::OutOfUsageToday) => {
                self.quota.lock().expect("quota lock").mark_exhausted(now);
                Err(out_of_usage(next_reset(now)))
            }
            Err(e) => {
                if let AiError::Unreachable(detail) | AiError::Failed(detail) = &e {
                    eprintln!("AI: {detail}");
                }
                if let AiError::Blocked(why) = &e {
                    // Never the question itself.
                    eprintln!("AI: Gemini blocked it, {why}, with {} pictures", pictures.len());
                    if !pictures.is_empty() {
                        return Err(format!("{} Or leave the picture out of it?", explain(&e)));
                    }
                }
                Err(explain(&e))
            }
        }
    }
}

/// For the by-hand checks with the real Gemini: a busy moment is waited out, a few times.
#[cfg(test)]
pub async fn patiently(model: &impl Model, system: &str, prompt: &str) -> String {
    for _ in 0..6 {
        match model.generate(system, prompt, &[]).await {
            Ok(answer) => return answer,
            Err(AiError::Busy | AiError::Overloaded | AiError::RateLimited) => {
                tokio::time::sleep(std::time::Duration::from_secs(12)).await;
            }
            Err(e) => panic!("{e:?}"),
        }
    }
    panic!("Gemini stayed busy")
}

/// The message for an empty allowance: Hu Tao saying good night for the day, and when she's back. Discord shows
/// `<t:…>` timestamps in each reader's own time zone.
pub fn out_of_usage(resets_at: DateTime<Utc>) -> String {
    let t = resets_at.timestamp();
    format!(
        "*Yawn~* That's all the chatter I've got in me today, so the director is closing up the parlor for the \
         night. Good night, future patrons! I'll be back at <t:{t}:t> (<t:{t}:R>)."
    )
}

/// What to tell the user for errors other than an empty allowance.
fn explain(error: &AiError) -> String {
    match error {
        AiError::OutOfUsageToday => unreachable!("handled by the caller"),
        AiError::Busy | AiError::Overloaded => {
            "Aiya, too many patrons at my counter all at once! Give me a minute, then ask me again."
        }
        AiError::RateLimited => {
            "Phew, that's a lot of chatter for one sitting! Give me a few minutes, then ask me again."
        }
        AiError::Blocked(_) => {
            "Aiya, my lips are sealed on that one! Even the director has rules she can't sneak past. Try asking it another way?"
        }
        AiError::Empty => "The AI didn't come up with an answer. Try asking another way.",
        AiError::KeyRejected => "The AI isn't working: Gemini refused the API key. Check GEMINI_API_KEY.",
        AiError::Unreachable(_) | AiError::Failed(_) => "Something went wrong talking to the AI. Try again later.",
    }
    .to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU32, Ordering};

    /// A model that always gives the same result and counts its calls.
    struct Fake {
        result: Result<String, AiError>,
        calls: AtomicU32,
    }

    impl Fake {
        fn new(result: Result<&str, AiError>) -> Self {
            Self {
                result: result.map(str::to_owned),
                calls: AtomicU32::new(0),
            }
        }
    }

    impl Model for Fake {
        fn generate(&self, _: &str, _: &str, _: &[Picture]) -> impl Future<Output = Result<String, AiError>> + Send {
            self.calls.fetch_add(1, Ordering::SeqCst);
            std::future::ready(self.result.clone())
        }
    }

    fn utc(s: &str) -> DateTime<Utc> {
        s.parse().unwrap()
    }

    const NOW: &str = "2026-12-16T20:00:00Z";
    /// Midnight Pacific after NOW, as a Unix timestamp.
    const RESET: i64 = 1_797_494_400;

    #[tokio::test]
    async fn passes_the_answer_through() {
        let ai = Ai::new(Fake::new(Ok("Play Hades.")), None);
        assert_eq!(ai.ask("", "?", utc(NOW)).await, "Play Hades.");
    }

    /// A model that answers with what it was given.
    struct Echo;

    impl Model for Echo {
        fn generate(
            &self,
            system: &str,
            prompt: &str,
            pictures: &[Picture],
        ) -> impl Future<Output = Result<String, AiError>> + Send {
            let seen = " + picture".repeat(pictures.len());
            std::future::ready(Ok(format!("{system} | {prompt}{seen}")))
        }
    }

    #[tokio::test]
    async fn passes_the_instructions_and_question_to_the_model() {
        let ai = Ai::new(Echo, None);
        assert_eq!(ai.ask("Be a pirate.", "hi", utc(NOW)).await, "Be a pirate. | hi");
        let picture = Picture {
            mime: "image/png",
            data: vec![1],
        };
        let answer = ai.try_ask_about("a", "b", &[picture], utc(NOW)).await;
        assert_eq!(answer.unwrap(), "a | b + picture");
    }

    #[tokio::test]
    async fn the_out_of_usage_message_gives_the_reset_time() {
        assert_eq!(utc("2026-12-17T08:00:00Z").timestamp(), RESET);
        let message = out_of_usage(utc("2026-12-17T08:00:00Z"));
        assert!(
            message.contains("Good night"),
            "says good night in character: {message}"
        );
        assert!(message.contains(&format!("<t:{RESET}:t>")), "{message}");
        assert!(message.contains(&format!("<t:{RESET}:R>")), "{message}");
    }

    #[tokio::test]
    async fn when_gemini_runs_out_the_bot_says_so_and_stops_asking_until_midnight_pacific() {
        let ai = Ai::new(Fake::new(Err(AiError::OutOfUsageToday)), None);
        assert_eq!(
            ai.ask("", "?", utc(NOW)).await,
            out_of_usage(utc("2026-12-17T08:00:00Z"))
        );
        assert_eq!(
            ai.ask("", "?", utc("2026-12-16T23:00:00Z")).await,
            out_of_usage(utc("2026-12-17T08:00:00Z"))
        );
        assert_eq!(
            ai.model.calls.load(Ordering::SeqCst),
            1,
            "no second call to Gemini before the reset"
        );
        ai.ask("", "?", utc("2026-12-17T08:00:01Z")).await;
        assert_eq!(ai.model.calls.load(Ordering::SeqCst), 2, "asks again after the reset");
    }

    #[tokio::test]
    async fn the_own_daily_limit_stops_before_gemini_is_called() {
        let ai = Ai::new(Fake::new(Ok("ok")), Some(1));
        assert_eq!(ai.ask("", "?", utc(NOW)).await, "ok");
        assert_eq!(
            ai.ask("", "?", utc(NOW)).await,
            out_of_usage(utc("2026-12-17T08:00:00Z"))
        );
        assert_eq!(ai.model.calls.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn try_ask_tells_an_answer_from_a_reason_there_is_none() {
        let ai = Ai::new(Fake::new(Ok("A summary.")), Some(1));
        assert_eq!(ai.try_ask("", "?", utc(NOW)).await, Ok("A summary.".to_owned()));
        assert_eq!(
            ai.try_ask("", "?", utc(NOW)).await,
            Err(out_of_usage(utc("2026-12-17T08:00:00Z")))
        );
        let ai = Ai::new(Fake::new(Err(AiError::Busy)), None);
        assert_eq!(ai.try_ask("", "?", utc(NOW)).await, Err(explain(&AiError::Busy)));
    }

    /// A model that is overloaded a number of times, then answers.
    struct Hiccup(AtomicU32);

    impl Model for Hiccup {
        fn generate(&self, _: &str, _: &str, _: &[Picture]) -> impl Future<Output = Result<String, AiError>> + Send {
            let left = self.0.load(Ordering::SeqCst);
            self.0.store(left.saturating_sub(1), Ordering::SeqCst);
            std::future::ready(if left > 0 {
                Err(AiError::Overloaded)
            } else {
                Ok("Hi!".to_owned())
            })
        }
    }

    #[tokio::test]
    async fn an_overloaded_service_is_asked_once_more() {
        let ask = async |times: u32, limit: Option<u32>| {
            let ai = Ai::new(Hiccup(AtomicU32::new(times)), limit);
            ai.ask("", "?", utc(NOW)).await
        };
        let busy = explain(&AiError::Overloaded);
        assert_eq!(ask(1, None).await, "Hi!");
        assert_eq!(ask(2, None).await, busy, "only once");
        assert_eq!(ask(1, Some(1)).await, busy, "the retry counts against the day's limit");
        assert_eq!(ask(1, Some(2)).await, "Hi!");
    }

    #[test]
    fn being_busy_is_said_in_character() {
        for error in [AiError::Busy, AiError::Overloaded, AiError::RateLimited] {
            let text = explain(&error);
            assert!(!text.contains("AI") && text.contains("ask me again"), "{text}");
        }
    }

    #[tokio::test]
    async fn being_busy_does_not_block_the_rest_of_the_day() {
        let ai = Ai::new(Fake::new(Err(AiError::Busy)), None);
        assert_eq!(ai.ask("", "?", utc(NOW)).await, explain(&AiError::Busy));
        ai.ask("", "?", utc(NOW)).await;
        assert_eq!(ai.model.calls.load(Ordering::SeqCst), 2);
    }

    #[tokio::test]
    async fn a_blocked_question_mentions_the_picture_only_when_there_is_one() {
        let ai = Ai::new(Fake::new(Err(AiError::Blocked("the question: SAFETY".into()))), None);
        let picture = Picture {
            mime: "image/webp",
            data: vec![1],
        };
        let plain = ai.try_ask("", "?", utc(NOW)).await.unwrap_err();
        let shown = ai.try_ask_about("", "?", &[picture], utc(NOW)).await.unwrap_err();
        assert!(
            plain.contains("my lips are sealed") && !plain.contains("picture"),
            "{plain}"
        );
        assert!(
            shown.contains("my lips are sealed") && shown.contains("picture"),
            "{shown}"
        );
        assert!(!shown.contains("SAFETY"), "the reason is for the log");
    }

    #[tokio::test]
    async fn errors_never_show_their_details_to_the_user() {
        let ai = Ai::new(
            Fake::new(Err(AiError::Failed("HTTP 400: internal detail".into()))),
            None,
        );
        assert!(!ai.ask("", "?", utc(NOW)).await.contains("internal detail"));
    }
}
