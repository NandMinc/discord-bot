//! Venice (venice.ai) over HTTP: many makers' models behind one address, in OpenAI's format, and a web search. Here for as
//! long as there's a key (#104), under `trial.rs`; Gemini is what stays. Like `gemini.rs`, the requests and replies are
//! plain functions over JSON. https://docs.venice.ai

use std::sync::Mutex;
use std::time::Duration;

use base64::Engine;
use base64::prelude::BASE64_STANDARD;
use serde_json::{Value, json};
use tokio::sync::OnceCell;

use super::{AiError, Model, Picture};

const BASE_URL: &str = "https://api.venice.ai/api/v1";
/// Thinking counts against this too.
const MAX_OUTPUT_TOKENS: u32 = 3000;
/// Someone is waiting, and Gemini still has to answer if this doesn't.
const PATIENCE: Duration = Duration::from_secs(25);
/// What one web search costs, in dollars.
const SEARCH_USD: f64 = 0.01;
/// The longest search Venice takes, in characters.
const MAX_QUERY_CHARS: usize = 400;
/// How many pages a search asks for.
const MAX_FOUND: u32 = 5;

/// Dollars per million tokens.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Prices {
    input: f64,
    output: f64,
    cache_read: f64,
    cache_write: f64,
}

/// What Venice's public list says about a model.
#[derive(Debug, Clone, PartialEq)]
pub struct About {
    prices: Prices,
    /// The least thinking it can do: a chat reply should be quick. `None` when it can't be chosen.
    effort: Option<String>,
}

impl About {
    /// For a model whose prices couldn't be read: dear, so the budget is kept rather than overspent.
    const UNKNOWN: Self = Self {
        prices: Prices {
            input: 10.0,
            output: 50.0,
            cache_read: 10.0,
            cache_write: 12.5,
        },
        effort: None,
    };
}

/// Finds a model in the list (`GET /models`).
fn about(list: &Value, model: &str) -> Option<About> {
    let found = list["data"].as_array()?.iter().find(|m| m["id"] == model)?;
    let spec = &found["model_spec"];
    let price = |name: &str| spec["pricing"][name]["usd"].as_f64();
    let input = price("input")?;
    let efforts = &spec["capabilities"]["reasoningEffortOptions"];
    let can = |effort: &&str| efforts.as_array().is_some_and(|all| all.iter().any(|e| e == effort));
    Some(About {
        prices: Prices {
            input,
            output: price("output")?,
            cache_read: price("cache_input").unwrap_or(input),
            cache_write: price("cache_write").unwrap_or(input),
        },
        effort: ["none", "minimal", "low"]
            .iter()
            .find(|e| can(e))
            .map(|e| (*e).to_owned()),
    })
}

/// What a reply cost, in dollars, from the tokens it says it used.
fn cost(reply: &Value, prices: Prices) -> f64 {
    let usage = &reply["usage"];
    let count = |value: &Value| value.as_f64().unwrap_or(0.0);
    let details = &usage["prompt_tokens_details"];
    let (read, written) = (
        count(&details["cached_tokens"]),
        count(&details["cache_creation_input_tokens"]),
    );
    let fresh = (count(&usage["prompt_tokens"]) - read - written).max(0.0);
    (fresh * prices.input
        + read * prices.cache_read
        + written * prices.cache_write
        + count(&usage["completion_tokens"]) * prices.output)
        / 1_000_000.0
}

fn request_body(model: &str, effort: Option<&str>, system: &str, prompt: &str, pictures: &[Picture]) -> Value {
    let pictures = pictures.iter().map(|p| {
        let link = format!("data:{};base64,{}", p.mime, BASE64_STANDARD.encode(&p.data));
        json!({ "type": "image_url", "image_url": { "url": link } })
    });
    let parts: Vec<Value> = pictures.chain([json!({ "type": "text", "text": prompt })]).collect();
    let mut body = json!({
        "model": model,
        "messages": [{ "role": "system", "content": system }, { "role": "user", "content": parts }],
        "max_completion_tokens": MAX_OUTPUT_TOKENS,
        // Her instructions are the same every time, so most of each request is read from a cache, for less.
        "prompt_cache_key": "hu-tao",
        // Only her own instructions, not Venice's too.
        "venice_parameters": { "include_venice_system_prompt": false, "strip_thinking_response": true },
    });
    if let Some(effort) = effort {
        body["reasoning_effort"] = effort.into();
    }
    body
}

fn parse_reply(reply: &Value) -> Result<String, AiError> {
    let choice = &reply["choices"][0];
    let text = choice["message"]["content"].as_str().unwrap_or_default().trim();
    if choice["finish_reason"] == "content_filter" {
        return Err(AiError::Blocked("the answer: content_filter".into()));
    }
    if text.is_empty() {
        return Err(AiError::Empty);
    }
    Ok(text.to_owned())
}

/// Sorts a failed response. A 402 is an empty allowance, whether the account's or the key's.
fn classify_error(status: u16, body: &str) -> AiError {
    match status {
        402 => AiError::OutOfUsageToday,
        401 | 403 => AiError::KeyRejected,
        429 => AiError::Busy,
        408 | 500..=599 => AiError::Overloaded,
        _ => AiError::Failed(format!("HTTP {status}: {}", reason(body))),
    }
}

/// What Venice says went wrong.
fn reason(body: &str) -> String {
    let body: Value = serde_json::from_str(body).unwrap_or_default();
    let error = &body["error"];
    let why = error.as_str().or(error["message"].as_str()).unwrap_or_default();
    crate::mentions::shorten(why, 200)
}

/// A page a search found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Found {
    pub title: String,
    pub url: String,
    pub text: String,
    /// As the search gives it, often empty.
    pub date: String,
}

fn parse_found(reply: &Value) -> Vec<Found> {
    let text = |value: &Value| value.as_str().unwrap_or_default().trim().to_owned();
    let all = reply["results"].as_array().into_iter().flatten();
    all.map(|page| Found {
        title: text(&page["title"]),
        url: text(&page["url"]),
        text: text(&page["content"]),
        date: text(&page["date"]),
    })
    .filter(|page| !page.text.is_empty())
    .collect()
}

pub struct Venice {
    http: reqwest::Client,
    /// In a header, never in a link, so it can't leak into an error message.
    api_key: String,
    model: String,
    about: OnceCell<About>,
    /// What was spent since it was last asked, in dollars.
    bill: Mutex<f64>,
}

impl Venice {
    pub fn new(api_key: String, model: String) -> Self {
        let http = reqwest::Client::builder()
            .timeout(PATIENCE)
            .build()
            .expect("an HTTP client");
        Self {
            http,
            api_key,
            model,
            about: OnceCell::new(),
            bill: Mutex::default(),
        }
    }

    /// Prices and thinking, read from the list once. If that fails it's tried again with the next question.
    async fn about(&self) -> About {
        let read = async || -> Result<About, String> {
            let asked = self
                .http
                .get(format!("{BASE_URL}/models"))
                .timeout(Duration::from_secs(5));
            let failed = |e: reqwest::Error| e.without_url().to_string();
            let list: Value = asked.send().await.map_err(failed)?.json().await.map_err(failed)?;
            about(&list, &self.model).ok_or_else(|| format!("{} isn't on the list", self.model))
        };
        match self.about.get_or_try_init(read).await {
            Ok(about) => about.clone(),
            Err(why) => {
                eprintln!("AI: couldn't read Venice's prices: {why}");
                About::UNKNOWN
            }
        }
    }

    fn charge(&self, usd: f64) {
        *self.bill.lock().expect("bill lock") += usd;
    }

    async fn post(&self, path: &str, body: &Value) -> Result<Value, AiError> {
        let unreachable = |e: reqwest::Error| AiError::Unreachable(e.without_url().to_string());
        let request = self.http.post(format!("{BASE_URL}{path}")).bearer_auth(&self.api_key);
        let response = request.json(body).send().await.map_err(unreachable)?;
        let status = response.status().as_u16();
        let body = response.text().await.map_err(unreachable)?;
        if status != 200 {
            let error = classify_error(status, &body);
            // `Failed` says it itself. A wrong key and an inactive account are both a 401: only this tells them apart.
            if !matches!(error, AiError::Failed(_)) {
                eprintln!("AI: Venice refused with HTTP {status}: {}", reason(&body));
            }
            return Err(error);
        }
        serde_json::from_str(&body).map_err(|e| AiError::Failed(format!("unreadable reply: {e}")))
    }

    /// Searches the web. Finding nothing is `Ok` too.
    pub async fn search(&self, query: &str) -> Result<Vec<Found>, AiError> {
        let query: String = query.chars().take(MAX_QUERY_CHARS).collect();
        let body = json!({ "query": query, "limit": MAX_FOUND, "search_provider": "brave" });
        let reply = self.post("/augment/search", &body).await?;
        self.charge(SEARCH_USD);
        Ok(parse_found(&reply))
    }
}

impl Model for Venice {
    async fn generate(&self, system: &str, prompt: &str, pictures: &[Picture]) -> Result<String, AiError> {
        let about = self.about().await;
        let body = request_body(&self.model, about.effort.as_deref(), system, prompt, pictures);
        let reply = self.post("/chat/completions", &body).await?;
        self.charge(cost(&reply, about.prices));
        parse_reply(&reply)
    }

    fn take_bill(&self) -> f64 {
        std::mem::take(&mut self.bill.lock().expect("bill lock"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn list() -> Value {
        json!({ "data": [
            { "id": "plain", "model_spec": { "pricing": { "input": { "usd": 1.0 }, "output": { "usd": 4.0 } } } },
            { "id": "thinker", "model_spec": {
                "pricing": { "input": { "usd": 2.0 }, "output": { "usd": 10.0 },
                             "cache_input": { "usd": 0.1 }, "cache_write": { "usd": 2.5 } },
                "capabilities": { "reasoningEffortOptions": ["low", "medium", "high"] } } },
            { "id": "calm", "model_spec": { "pricing": { "input": { "usd": 1.0 }, "output": { "usd": 4.0 } },
                "capabilities": { "reasoningEffortOptions": ["low", "none"] } } },
        ] })
    }

    #[test]
    fn a_model_thinks_as_little_as_it_can() {
        let effort = |model| about(&list(), model).unwrap().effort;
        assert_eq!(effort("plain"), None);
        assert_eq!(effort("thinker").as_deref(), Some("low"));
        assert_eq!(effort("calm").as_deref(), Some("none"));
        assert_eq!(about(&list(), "gone"), None);
    }

    #[test]
    fn a_reply_is_priced_by_its_tokens_with_the_cached_ones_apart() {
        let reply = json!({ "usage": { "prompt_tokens": 10_000, "completion_tokens": 200,
            "prompt_tokens_details": { "cached_tokens": 6_000, "cache_creation_input_tokens": 3_000 } } });
        let prices = about(&list(), "thinker").unwrap().prices;
        // 1,000 at $2, 6,000 at $0.10, 3,000 at $2.50 and 200 at $10, per million.
        let want = 0.002 + 0.0006 + 0.0075 + 0.002;
        assert!((cost(&reply, prices) - want).abs() < 1e-9, "{}", cost(&reply, prices));
        let plain =
            json!({ "usage": { "prompt_tokens": 1000, "completion_tokens": 0, "prompt_tokens_details": null } });
        assert!((cost(&plain, prices) - 0.002).abs() < 1e-9);
    }

    #[test]
    fn the_request_has_only_her_instructions_and_the_pictures_before_the_question() {
        let picture = Picture {
            mime: "image/webp",
            data: b"hi".to_vec(),
        };
        let body = request_body("m", Some("low"), "Be a pirate.", "what's this?", &[picture]);
        assert_eq!(
            body["messages"][0],
            json!({ "role": "system", "content": "Be a pirate." })
        );
        let parts = &body["messages"][1]["content"];
        assert_eq!(parts[0]["image_url"]["url"], "data:image/webp;base64,aGk=");
        assert_eq!(parts[1]["text"], "what's this?");
        assert_eq!(body["reasoning_effort"], "low");
        assert_eq!(body["venice_parameters"]["include_venice_system_prompt"], false);
        assert!(request_body("m", None, "", "", &[]).get("reasoning_effort").is_none());
    }

    #[test]
    fn reads_the_answer() {
        let reply = |content: Value, why: &str| {
            parse_reply(&json!({ "choices": [{ "message": { "content": content }, "finish_reason": why }] }))
        };
        assert_eq!(reply("\nHi! ".into(), "stop"), Ok("Hi!".to_owned()));
        assert_eq!(reply(Value::Null, "length"), Err(AiError::Empty));
        assert!(matches!(reply("Hm".into(), "content_filter"), Err(AiError::Blocked(_))));
        assert_eq!(parse_reply(&json!({})), Err(AiError::Empty));
    }

    #[test]
    fn errors_are_sorted_by_status() {
        assert_eq!(classify_error(402, "{}"), AiError::OutOfUsageToday);
        assert_eq!(classify_error(401, "{}"), AiError::KeyRejected);
        assert_eq!(classify_error(429, "{}"), AiError::Busy);
        assert_eq!(classify_error(503, "<html>"), AiError::Overloaded);
        let failed = |why: &str| AiError::Failed(why.to_owned());
        assert_eq!(
            classify_error(404, r#"{"error":"no such model"}"#),
            failed("HTTP 404: no such model")
        );
        assert_eq!(
            classify_error(400, r#"{"error":{"message":"too long"}}"#),
            failed("HTTP 400: too long")
        );
    }

    #[test]
    fn reads_what_a_search_found() {
        let reply = json!({ "query": "q", "results": [
            { "title": " Patch 7 ", "url": "https://a.example/7", "content": "Out now.", "date": "2026-12-20" },
            { "title": "Nothing in it", "url": "https://b.example", "content": "", "date": "" },
        ] });
        let found = parse_found(&reply);
        assert_eq!(found.len(), 1);
        assert_eq!(
            (found[0].title.as_str(), found[0].url.as_str()),
            ("Patch 7", "https://a.example/7")
        );
        assert_eq!(parse_found(&json!({})), []);
    }
}
