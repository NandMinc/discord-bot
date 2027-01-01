//! Google Gemini's `generateContent` over HTTP, on the free tier. Building the request, reading the reply and
//! sorting the errors are plain functions over JSON, so tests never call Google.
//! https://aistudio.google.com/api-reference/generate-content

use std::future::Future;
use std::time::Duration;

use base64::Engine;
use base64::prelude::BASE64_STANDARD;
use serde_json::{Value, json};

use super::{AiError, Model, Picture};
use crate::usage::{Record, Used};

const BASE_URL: &str = "https://generativelanguage.googleapis.com/v1beta";

/// Thinking tokens count against this too, so it leaves room for them on top of a ~1,500-character answer.
const MAX_OUTPUT_TOKENS: u32 = 2048;

/// The request body for one question. `system` is the model's instructions: its voice and its job.
///
/// Pictures go before the text, as Google recommends.
pub fn request_body(system: &str, prompt: &str, pictures: &[Picture]) -> Value {
    let pictures = pictures
        .iter()
        .map(|p| json!({ "inlineData": { "mimeType": p.mime, "data": BASE64_STANDARD.encode(&p.data) } }));
    let parts: Vec<Value> = pictures.chain([json!({ "text": prompt })]).collect();
    json!({
        "systemInstruction": { "parts": [{ "text": system }] },
        "contents": [{ "role": "user", "parts": parts }],
        // No thinking level: each model keeps its own default, which for the default Flash-Lite is the lowest
        // ("minimal"). Asking for a level some model lacks is an error (gemini-3.8-flash has no "minimal").
        "generationConfig": { "maxOutputTokens": MAX_OUTPUT_TOKENS },
    })
}

/// The answer's text from a successful response: the first candidate's text parts, skipping any thought parts.
pub fn parse_reply(body: &str) -> Result<String, AiError> {
    let body: Value = serde_json::from_str(body).map_err(|e| AiError::Failed(format!("unreadable reply: {e}")))?;
    let feedback = &body["promptFeedback"];
    if let Some(reason) = feedback["blockReason"].as_str() {
        return Err(AiError::Blocked(blocked("the question", reason, feedback)));
    }
    let candidate = &body["candidates"][0];
    let text: String = candidate["content"]["parts"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|part| part["thought"] != true)
        .filter_map(|part| part["text"].as_str())
        .collect();
    let text = text.trim();
    if !text.is_empty() {
        return Ok(text.to_owned());
    }
    match candidate["finishReason"].as_str() {
        Some(reason @ ("SAFETY" | "PROHIBITED_CONTENT" | "BLOCKLIST" | "SPII" | "RECITATION")) => {
            Err(AiError::Blocked(blocked("the answer", reason, candidate)))
        }
        _ => Err(AiError::Empty),
    }
}

/// The tokens a reply says it used.
fn used(body: &str) -> Used {
    let body = serde_json::from_str::<Value>(body).unwrap_or_default();
    let count = |name: &str| body["usageMetadata"][name].as_u64().unwrap_or(0);
    Used {
        input: count("promptTokenCount"),
        cached: count("cachedContentTokenCount"),
        output: count("candidatesTokenCount") + count("thoughtsTokenCount"),
        usd: 0.0,
    }
}

/// Why Google blocked `what`, for the log: its reason, and the topics it was worried about.
fn blocked(what: &str, reason: &str, from: &Value) -> String {
    let ratings = from["safetyRatings"].as_array().map_or(&[][..], Vec::as_slice);
    let worries = ratings.iter().filter_map(|rating| {
        let (topic, odds) = (rating["category"].as_str()?, rating["probability"].as_str()?);
        (odds != "NEGLIGIBLE").then(|| format!(", {topic} {odds}"))
    });
    format!("{what}: {reason}{}", worries.collect::<String>())
}

/// Sorts a failed response by what the user should be told. Google doesn't document the body of a 429 for this
/// method, so this looks for the quota's name anywhere in it: daily quotas say "PerDay" (or "daily"), per-minute
/// ones "PerMinute". A 429 that says neither is `RateLimited`.
pub fn classify_error(status: u16, body: &str) -> AiError {
    let text = body.to_ascii_lowercase();
    let says = |words: &[&str]| words.iter().any(|w| text.contains(w));
    match status {
        429 if says(&["perday", "per_day", "per day", "daily", "quota_exceeded"]) => AiError::OutOfUsageToday,
        429 if says(&["perminute", "per_minute", "per minute", "rate_limit_exceeded"]) => AiError::Busy,
        429 => AiError::RateLimited,
        401 | 403 => AiError::KeyRejected,
        408 | 500..=599 => AiError::Overloaded,
        _ => AiError::Failed(format!("HTTP {status}: {}", message(body))),
    }
}

/// What Google says went wrong.
fn message(body: &str) -> String {
    let body = serde_json::from_str::<Value>(body).unwrap_or_default();
    body["error"]["message"].as_str().unwrap_or_default().to_owned()
}

/// A line for the log about a failed response, so a per-minute limit and an overloaded Google can be told apart.
fn log_line(status: u16, error: &AiError, body: &str) -> String {
    let message = message(body).split_whitespace().collect::<Vec<_>>().join(" ");
    let message = crate::mentions::shorten(&message, 300);
    format!("AI: Gemini refused with HTTP {status}, {error:?}: {message}")
}

/// A Gemini client. The key goes in a header, never in the URL, so it can't leak into an error message.
pub struct Gemini {
    http: reqwest::Client,
    api_key: String,
    model: String,
    usage: Record,
}

impl Gemini {
    pub fn new(api_key: String, model: String) -> Self {
        let http = reqwest::Client::builder()
            .timeout(Duration::from_secs(60))
            .build()
            .expect("an HTTP client");
        Self {
            http,
            api_key,
            model,
            usage: Record::default(),
        }
    }

    /// Keeps a record of what it uses.
    pub fn recording(self, usage: Record) -> Self {
        Self { usage, ..self }
    }
}

impl Model for Gemini {
    fn generate(
        &self,
        system: &str,
        prompt: &str,
        pictures: &[Picture],
    ) -> impl Future<Output = Result<String, AiError>> + Send {
        let request = self
            .http
            .post(format!("{BASE_URL}/models/{}:generateContent", self.model))
            .header("x-goog-api-key", &self.api_key)
            .json(&request_body(system, prompt, pictures));
        let ask = async move {
            let unreachable = |e: reqwest::Error| AiError::Unreachable(e.without_url().to_string());
            let response = request.send().await.map_err(unreachable)?;
            let status = response.status().as_u16();
            let body = response.text().await.map_err(unreachable)?;
            if status == 200 {
                Ok(body)
            } else {
                let error = classify_error(status, &body);
                // `Failed` is logged by its caller.
                if !matches!(error, AiError::Failed(_)) {
                    eprintln!("{}", log_line(status, &error, &body));
                }
                Err(error)
            }
        };
        async move {
            let body = ask.await;
            let used = body.as_deref().map(used).unwrap_or_default();
            let answer = body.and_then(|body| parse_reply(&body));
            self.usage.add(&self.model, "answer", &answer, used);
            answer
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_reply_says_what_it_used_thinking_included() {
        let body = r#"{"usageMetadata":{"promptTokenCount":900,"cachedContentTokenCount":300,"candidatesTokenCount":50,
            "thoughtsTokenCount":20,"totalTokenCount":970}}"#;
        let want = Used {
            input: 900,
            cached: 300,
            output: 70,
            usd: 0.0,
        };
        assert_eq!(used(body), want);
        assert_eq!(used("{}"), Used::default());
    }

    #[test]
    fn pictures_go_before_the_question() {
        let picture = Picture {
            mime: "image/webp",
            data: b"hi".to_vec(),
        };
        let parts = &request_body("s", "what's this?", &[picture])["contents"][0]["parts"];
        assert_eq!(
            *parts,
            json!([{ "inlineData": { "mimeType": "image/webp", "data": "aGk=" } }, { "text": "what's this?" }])
        );
    }

    #[test]
    fn the_request_carries_the_question_and_the_instructions_and_leaves_thinking_to_the_model() {
        let body = request_body("Talk like a pirate.", "any good co-op games?", &[]);
        assert_eq!(body["contents"][0]["parts"][0]["text"], "any good co-op games?");
        assert_eq!(body["contents"][0]["role"], "user");
        assert_eq!(body["systemInstruction"]["parts"][0]["text"], "Talk like a pirate.");
        assert!(body["generationConfig"].get("thinkingConfig").is_none());
    }

    #[test]
    fn reads_the_answer_text() {
        let body = r#"{"candidates":[{"content":{"parts":[{"text":"Try "},{"text":"Hades."}],"role":"model"},
            "finishReason":"STOP"}]}"#;
        assert_eq!(parse_reply(body), Ok("Try Hades.".to_owned()));
    }

    #[test]
    fn skips_thought_parts() {
        let body = r#"{"candidates":[{"content":{"parts":[{"text":"thinking...","thought":true},
            {"text":"Stardew Valley.","thoughtSignature":"abc"}]}}]}"#;
        assert_eq!(parse_reply(body), Ok("Stardew Valley.".to_owned()));
    }

    #[test]
    fn a_blocked_prompt_or_answer_is_blocked() {
        assert_eq!(
            parse_reply(r#"{"promptFeedback":{"blockReason":"SAFETY"}}"#),
            Err(AiError::Blocked("the question: SAFETY".into()))
        );
        let rated = r#"{"promptFeedback":{"blockReason":"SAFETY","safetyRatings":[
            {"category":"HARM_CATEGORY_HARASSMENT","probability":"NEGLIGIBLE"},
            {"category":"HARM_CATEGORY_SEXUALLY_EXPLICIT","probability":"HIGH"}]}}"#;
        let why = "the question: SAFETY, HARM_CATEGORY_SEXUALLY_EXPLICIT HIGH";
        assert_eq!(parse_reply(rated), Err(AiError::Blocked(why.into())));
        assert_eq!(
            parse_reply(r#"{"candidates":[{"finishReason":"SAFETY"}]}"#),
            Err(AiError::Blocked("the answer: SAFETY".into()))
        );
    }

    #[test]
    fn no_text_is_empty() {
        // Thinking used up the output budget.
        assert_eq!(
            parse_reply(r#"{"candidates":[{"content":{"parts":[]},"finishReason":"MAX_TOKENS"}]}"#),
            Err(AiError::Empty)
        );
        assert_eq!(parse_reply(r#"{"candidates":[]}"#), Err(AiError::Empty));
    }

    #[test]
    fn garbage_is_a_failure() {
        assert!(matches!(parse_reply("<html>"), Err(AiError::Failed(_))));
    }

    #[test]
    fn a_daily_quota_429_means_out_of_usage_today() {
        let body = r#"{"error":{"code":429,"status":"RESOURCE_EXHAUSTED","details":[{"@type":
            "type.googleapis.com/google.rpc.QuotaFailure","violations":[{"quotaId":
            "GenerateRequestsPerDayPerProjectPerModel-FreeTier"}]}]}}"#;
        assert_eq!(classify_error(429, body), AiError::OutOfUsageToday);
        assert_eq!(
            classify_error(429, r#"{"error":{"code":"quota_exceeded"}}"#),
            AiError::OutOfUsageToday
        );
    }

    #[test]
    fn a_per_minute_429_means_busy() {
        let body = r#"{"error":{"code":429,"details":[{"violations":[{"quotaId":
            "GenerateRequestsPerMinutePerProjectPerModel-FreeTier"}]}]}}"#;
        assert_eq!(classify_error(429, body), AiError::Busy);
        assert_eq!(
            classify_error(429, r#"{"error":{"code":"rate_limit_exceeded"}}"#),
            AiError::Busy
        );
    }

    #[test]
    fn a_429_that_does_not_say_which_quota_is_rate_limited() {
        assert_eq!(
            classify_error(429, r#"{"error":{"code":429,"status":"RESOURCE_EXHAUSTED"}}"#),
            AiError::RateLimited
        );
        assert_eq!(classify_error(429, ""), AiError::RateLimited);
    }

    #[test]
    fn other_statuses() {
        assert_eq!(classify_error(403, "{}"), AiError::KeyRejected);
        assert_eq!(classify_error(401, "{}"), AiError::KeyRejected);
        assert_eq!(classify_error(503, "{}"), AiError::Overloaded);
        let body = r#"{"error":{"message":"The model is\n overloaded."}}"#;
        assert_eq!(
            log_line(503, &AiError::Overloaded, body),
            "AI: Gemini refused with HTTP 503, Overloaded: The model is overloaded."
        );
        assert_eq!(
            classify_error(400, r#"{"error":{"message":"bad model"}}"#),
            AiError::Failed("HTTP 400: bad model".to_owned())
        );
    }
}
