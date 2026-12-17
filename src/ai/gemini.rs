//! Google Gemini's `generateContent` over HTTP, on the free tier. Building the request, reading the reply and
//! sorting the errors are plain functions over JSON, so tests never call Google.
//! https://aistudio.google.com/api-reference/generate-content

use std::future::Future;
use std::time::Duration;

use serde_json::{Value, json};

use super::{AiError, Model};

const BASE_URL: &str = "https://generativelanguage.googleapis.com/v1beta";

/// What the model is told before every question.
const SYSTEM_PROMPT: &str = "You are a friendly, casual assistant in a Discord server for a group of friends. \
You're especially good at recommending video games: use what the person says they like, suggest a few specific \
games, and give a one-line reason for each. Keep every answer under 1,500 characters and use Discord markdown.";

/// Thinking tokens count against this too, so it leaves room for them on top of a ~1,500-character answer.
const MAX_OUTPUT_TOKENS: u32 = 2048;

/// The request body for one question.
pub fn request_body(prompt: &str) -> Value {
    json!({
        "systemInstruction": { "parts": [{ "text": SYSTEM_PROMPT }] },
        "contents": [{ "role": "user", "parts": [{ "text": prompt }] }],
        "generationConfig": {
            "maxOutputTokens": MAX_OUTPUT_TOKENS,
            // Low thinking: faster replies and fewer tokens. Every Gemini 3 model supports "LOW"; "MINIMAL" is
            // not on gemini-3.8-flash.
            "thinkingConfig": { "thinkingLevel": "LOW" },
        },
    })
}

/// The answer's text from a successful response: the first candidate's text parts, skipping any thought parts.
pub fn parse_reply(body: &str) -> Result<String, AiError> {
    let body: Value = serde_json::from_str(body).map_err(|e| AiError::Failed(format!("unreadable reply: {e}")))?;
    if body["promptFeedback"]["blockReason"].is_string() {
        return Err(AiError::Blocked);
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
        Some("SAFETY" | "PROHIBITED_CONTENT" | "BLOCKLIST" | "SPII" | "RECITATION") => Err(AiError::Blocked),
        _ => Err(AiError::Empty),
    }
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
        408 | 500..=599 => AiError::Busy,
        _ => {
            let message = serde_json::from_str::<Value>(body)
                .ok()
                .and_then(|v| v["error"]["message"].as_str().map(str::to_owned))
                .unwrap_or_default();
            AiError::Failed(format!("HTTP {status}: {message}"))
        }
    }
}

/// A Gemini client. The key goes in a header, never in the URL, so it can't leak into an error message.
pub struct Gemini {
    http: reqwest::Client,
    api_key: String,
    model: String,
}

impl Gemini {
    pub fn new(api_key: String, model: String) -> Self {
        let http = reqwest::Client::builder()
            .timeout(Duration::from_secs(60))
            .build()
            .expect("an HTTP client");
        Self { http, api_key, model }
    }
}

impl Model for Gemini {
    fn generate(&self, prompt: &str) -> impl Future<Output = Result<String, AiError>> + Send {
        let request = self
            .http
            .post(format!("{BASE_URL}/models/{}:generateContent", self.model))
            .header("x-goog-api-key", &self.api_key)
            .json(&request_body(prompt));
        async move {
            let unreachable = |e: reqwest::Error| AiError::Unreachable(e.without_url().to_string());
            let response = request.send().await.map_err(unreachable)?;
            let status = response.status().as_u16();
            let body = response.text().await.map_err(unreachable)?;
            if status == 200 {
                parse_reply(&body)
            } else {
                Err(classify_error(status, &body))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_request_carries_the_question_the_system_prompt_and_low_thinking() {
        let body = request_body("any good co-op games?");
        assert_eq!(body["contents"][0]["parts"][0]["text"], "any good co-op games?");
        assert_eq!(body["contents"][0]["role"], "user");
        assert!(
            body["systemInstruction"]["parts"][0]["text"]
                .as_str()
                .unwrap()
                .contains("video games")
        );
        assert_eq!(body["generationConfig"]["thinkingConfig"]["thinkingLevel"], "LOW");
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
            Err(AiError::Blocked)
        );
        assert_eq!(
            parse_reply(r#"{"candidates":[{"finishReason":"SAFETY"}]}"#),
            Err(AiError::Blocked)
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
        assert_eq!(classify_error(503, "{}"), AiError::Busy);
        assert_eq!(
            classify_error(400, r#"{"error":{"message":"bad model"}}"#),
            AiError::Failed("HTTP 400: bad model".to_owned())
        );
    }
}
