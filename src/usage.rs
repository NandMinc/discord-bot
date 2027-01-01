//! A record of what the AI uses (#115): one line of JSON per request in `usage.log`, beside the database, for whoever runs
//! the bot to read on the host. The bot only ever adds to it: nothing here reads it back, and she isn't told about it.
//! The numbers come with replies the bot gets anyway, so keeping them costs nothing. Never who asked, or what.

use std::fs::{File, OpenOptions};
use std::io::Write;
use std::path::Path;
use std::sync::{Arc, Mutex};

use chrono::{DateTime, SecondsFormat, Utc};
use serde_json::json;

use crate::ai::AiError;

/// What one request used. All zero when the service didn't say, or refused.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Used {
    /// Every token sent, the cached ones included.
    pub input: u64,
    /// Of those, the ones read from a cache, for less.
    pub cached: u64,
    /// Thinking included.
    pub output: u64,
    /// As the bot counts it, from public prices. Zero for Gemini: it's on the free tier.
    pub usd: f64,
}

/// The open file, cheap to clone. The default keeps no record, for tests.
#[derive(Clone, Default)]
pub struct Record(Option<Arc<Mutex<File>>>);

impl Record {
    /// Opens (or creates) `usage.log` in the database's folder. Without it the bot works the same, so trouble is only logged.
    pub fn beside(database: &str) -> Self {
        let path = Path::new(database).with_file_name("usage.log");
        match OpenOptions::new().create(true).append(true).open(&path) {
            Ok(file) => Self(Some(Arc::new(Mutex::new(file)))),
            Err(e) => {
                eprintln!("usage: couldn't open {}, so nothing is recorded: {e}", path.display());
                Self::default()
            }
        }
    }

    /// Adds a request that just ended. `kind`: answer, search, drawing or edit.
    pub fn add<T>(&self, model: &str, kind: &str, result: &Result<T, AiError>, used: Used) {
        let Some(file) = &self.0 else { return };
        let line = line(Utc::now(), model, kind, result.as_ref().err(), used);
        let mut file = file.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        if let Err(e) = file.write_all(line.as_bytes()) {
            eprintln!("usage: couldn't record a request: {e}");
        }
    }
}

fn line(at: DateTime<Utc>, model: &str, kind: &str, error: Option<&AiError>, used: Used) -> String {
    let entry = json!({
        "at": at.to_rfc3339_opts(SecondsFormat::Secs, true),
        "model": model,
        "kind": kind,
        "result": error.map_or("ok", name),
        "input": used.input,
        "cached": used.cached,
        "output": used.output,
        "usd": used.usd,
    });
    format!("{entry}\n")
}

/// Only the sort of error: the details could hold something of the question.
fn name(error: &AiError) -> &'static str {
    match error {
        AiError::OutOfUsageToday => "out of usage",
        AiError::Busy => "busy",
        AiError::Overloaded => "overloaded",
        AiError::RateLimited => "rate limited",
        AiError::Blocked(_) => "blocked",
        AiError::Empty => "empty",
        AiError::KeyRejected => "key rejected",
        AiError::Unreachable(_) => "unreachable",
        AiError::Failed(_) => "failed",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::Value;

    const USED: Used = Used {
        input: 9000,
        cached: 6000,
        output: 200,
        usd: 0.0125,
    };

    #[test]
    fn a_line_says_when_what_and_how_much() {
        let at = "2026-12-31T20:00:00Z".parse().unwrap();
        let line = line(at, "some-model", "answer", None, USED);
        assert!(line.ends_with('\n') && line.matches('\n').count() == 1);
        let want = json!({ "at": "2026-12-31T20:00:00Z", "model": "some-model", "kind": "answer", "result": "ok",
            "input": 9000, "cached": 6000, "output": 200, "usd": 0.0125 });
        assert_eq!(serde_json::from_str::<Value>(&line).unwrap(), want);
    }

    #[test]
    fn an_errors_details_stay_out() {
        let at = "2026-12-31T20:00:00Z".parse().unwrap();
        let error = AiError::Failed("HTTP 400: a secret question".into());
        let line = line(at, "m", "answer", Some(&error), Used::default());
        assert!(
            line.contains(r#""result":"failed""#) && !line.contains("secret"),
            "{line}"
        );
    }

    #[test]
    fn a_restart_adds_to_the_file() {
        let dir = std::env::temp_dir().join(format!("discord-bot-usage-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("usage.log");
        let _ = std::fs::remove_file(&file);
        for _ in 0..2 {
            let record = Record::beside(dir.join("bot.db").to_str().unwrap());
            record.add("m", "answer", &Ok(()), USED);
        }
        let lines = std::fs::read_to_string(&file).unwrap();
        assert_eq!(lines.lines().count(), 2, "{lines}");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_file_that_cannot_be_opened_stops_nothing() {
        let record = Record::beside("/no/such/folder/bot.db");
        record.add("m", "answer", &Ok(()), USED);
    }

    /// The real services, by hand: `cargo test real_usage -- --ignored --nocapture`, with both keys in `.env`. One request of
    /// each kind, then the record they left. About 6 cents.
    #[tokio::test]
    #[ignore = "asks Venice and Gemini"]
    async fn real_usage() {
        use crate::ai::{Model, Picture, gemini::Gemini, venice::Venice};
        use crate::config::{DEFAULT_GEMINI_MODEL, DEFAULT_VENICE_IMAGE_MODEL, DEFAULT_VENICE_MODEL};
        dotenvy::dotenv().ok();
        let key = |name: &str| std::env::var(name).unwrap_or_else(|_| panic!("{name} in .env"));
        let dir = std::env::temp_dir().join(format!("discord-bot-real-usage-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let record = Record::beside(dir.join("bot.db").to_str().unwrap());
        let gemini = Gemini::new(key("GEMINI_API_KEY"), DEFAULT_GEMINI_MODEL.into()).recording(record.clone());
        let venice = Venice::new(
            key("VENICE_API_KEY"),
            DEFAULT_VENICE_MODEL.into(),
            DEFAULT_VENICE_IMAGE_MODEL.into(),
        )
        .recording(record);
        let draw_then_edit = async {
            let drawing = venice.draw("a teapot", None).await.unwrap();
            let original = Picture {
                mime: "image/webp",
                data: drawing.data,
            };
            venice.draw("make it blue", Some(&original)).await.unwrap();
        };
        let (a, b, c, ()) = tokio::join!(
            gemini.generate("Be brief.", "Say hi.", &[]),
            venice.generate("Be brief.", "Say hi.", &[]),
            venice.search("weather in Vancouver"),
            draw_then_edit,
        );
        let lines = std::fs::read_to_string(dir.join("usage.log")).unwrap();
        std::fs::remove_dir_all(&dir).unwrap();
        println!("{a:?}\n{b:?}\n{} pages\n{lines}", c.unwrap().len());
        let usd: f64 = lines
            .lines()
            .map(|l| serde_json::from_str::<Value>(l).unwrap()["usd"].as_f64().unwrap())
            .sum();
        assert_eq!(lines.lines().count(), 5);
        assert!(
            (usd - venice.take_bill()).abs() < 1e-9,
            "the record and the budget agree"
        );
    }
}
