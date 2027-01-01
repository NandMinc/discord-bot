//! A record of what the AI uses (#115): one line of JSON per request in `usage.log`, beside the database. The numbers come
//! with replies the bot gets anyway, so keeping them costs nothing. Never who asked, or what.
//!
//! It's read back twice: at startup, so a restart doesn't start the day's budget over, and when someone asks her what she
//! uses. Only then are the numbers in her prompt, so other questions don't get longer.

use std::collections::BTreeMap;
use std::fs::{File, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use chrono::{DateTime, Days, NaiveDate, SecondsFormat, Utc};
use serde_json::{Value, json};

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
pub struct Record(Option<Arc<Open>>);

struct Open {
    path: PathBuf,
    file: Mutex<File>,
}

impl Record {
    /// Opens (or creates) `usage.log` in the database's folder. Without it the bot works the same, so trouble is only logged.
    pub fn beside(database: &str) -> Self {
        let path = Path::new(database).with_file_name("usage.log");
        match OpenOptions::new().create(true).append(true).open(&path) {
            Ok(file) => Self(Some(Arc::new(Open {
                path,
                file: Mutex::new(file),
            }))),
            Err(e) => {
                eprintln!("usage: couldn't open {}, so nothing is recorded: {e}", path.display());
                Self::default()
            }
        }
    }

    /// Adds a request that just ended. `kind`: answer, search, drawing or edit.
    pub fn add<T>(&self, model: &str, kind: &str, result: &Result<T, AiError>, used: Used) {
        let Some(open) = &self.0 else { return };
        let line = line(Utc::now(), model, kind, result.as_ref().err(), used);
        let mut file = open.file.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        if let Err(e) = file.write_all(line.as_bytes()) {
            eprintln!("usage: couldn't record a request: {e}");
        }
    }

    /// The whole record as text. Empty when there's none.
    fn read(&self) -> String {
        let Some(open) = &self.0 else { return String::new() };
        std::fs::read_to_string(&open.path).unwrap_or_else(|e| {
            eprintln!("usage: couldn't read the record: {e}");
            String::new()
        })
    }

    /// The dollars spent on `day` (UTC).
    pub fn spent_on(&self, day: NaiveDate) -> f64 {
        entries(&self.read()).filter(|e| e.day == day).map(|e| e.usd).sum()
    }

    /// `prompt` with the numbers, if `question` is about them. `budget`: what she may spend a day, if she has one.
    pub async fn with_usage(&self, prompt: String, question: &str, budget: Option<f64>, now: DateTime<Utc>) -> String {
        if !asks(question) {
            return prompt;
        }
        let record = self.clone();
        let text = tokio::task::spawn_blocking(move || record.read())
            .await
            .unwrap_or_default();
        format!("{}\n\n{prompt}", summary(&text, budget, now.date_naive()))
    }
}

/// Whether a question may be about what she uses or costs. A wrong yes only makes one prompt a little longer.
fn asks(question: &str) -> bool {
    let question = question.to_lowercase();
    let words: Vec<&str> = question.split(|c: char| !c.is_alphanumeric()).collect();
    let has = |any: &[&str]| words.iter().any(|word| any.contains(word));
    has(&["usage", "budget", "tokens", "api"])
        || (has(&["you", "your", "youve", "u", "ur"])
            && has(&[
                "spend",
                "spent",
                "spending",
                "cost",
                "costs",
                "costing",
                "money",
                "dollars",
                "expensive",
                "bill",
            ]))
}

/// One line of the record.
struct Entry {
    day: NaiveDate,
    model: String,
    kind: String,
    ok: bool,
    input: u64,
    output: u64,
    usd: f64,
}

/// The lines that can be read: one cut off by a crash is skipped.
fn entries(record: &str) -> impl Iterator<Item = Entry> + '_ {
    record.lines().filter_map(|line| {
        let line: Value = serde_json::from_str(line).ok()?;
        let at: DateTime<Utc> = line["at"].as_str()?.parse().ok()?;
        Some(Entry {
            day: at.date_naive(),
            model: line["model"].as_str()?.to_owned(),
            kind: line["kind"].as_str()?.to_owned(),
            ok: line["result"] == "ok",
            input: line["input"].as_u64()?,
            output: line["output"].as_u64()?,
            usd: line["usd"].as_f64()?,
        })
    })
}

/// What she's told about her usage.
fn summary(record: &str, budget: Option<f64>, today: NaiveDate) -> String {
    let all: Vec<Entry> = entries(record).collect();
    let week = today - Days::new(6);
    let budget = budget.map_or(String::new(), |usd| format!(", of a ${usd:.2} budget a day"));
    let mut lines = vec![
        format!(
            "- Today (since 00:00 UTC): {}{budget}",
            total(all.iter().filter(|e| e.day == today))
        ),
        format!("- The last 7 days: {}", total(all.iter().filter(|e| e.day >= week))),
    ];
    if let Some(first) = all.first() {
        lines.push(format!(
            "- Since {}, when counting began: {}",
            first.day,
            total(all.iter())
        ));
        let mut models: BTreeMap<&str, u32> = BTreeMap::new();
        for entry in all.iter().filter(|e| e.ok && e.kind == "answer") {
            *models.entry(&entry.model).or_default() += 1;
        }
        let models: Vec<String> = models.iter().map(|(model, n)| format!("{model} {n}")).collect();
        lines.push(format!("- Answers by model in all that time: {}", models.join(", ")));
    }
    format!(
        "WHAT YOU USE, as the bot counts it (only for a question about your own usage, cost or budget; the dollars are an \
         estimate; who asked what isn't recorded; never make up a number that isn't here):\n{}",
        lines.join("\n")
    )
}

/// "12 answers, 1 search, 0 drawings, 0 edits, 1 failed; 90000 tokens in, 2000 out; $0.21".
fn total<'a>(entries: impl Iterator<Item = &'a Entry>) -> String {
    let entries: Vec<&Entry> = entries.collect();
    let count = |kind: &str| entries.iter().filter(|e| e.ok && e.kind == kind).count();
    let sum = |of: fn(&Entry) -> u64| entries.iter().map(|e| of(e)).sum::<u64>();
    format!(
        "answers {}, web searches {}, drawings {}, changed pictures {}, failed requests {}; {} tokens in, {} out; ${:.2}",
        count("answer"),
        count("search"),
        count("drawing"),
        count("edit"),
        entries.iter().filter(|e| !e.ok).count(),
        sum(|e| e.input),
        sum(|e| e.output),
        entries.iter().map(|e| e.usd).sum::<f64>()
    )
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

    fn record() -> String {
        let add =
            |at: &str, model, kind, error: Option<&AiError>, used| line(at.parse().unwrap(), model, kind, error, used);
        let priced = |usd| Used { usd, ..Used::default() };
        [
            add("2026-12-20T12:00:00Z", "flash", "answer", None, USED),
            add("2026-12-25T23:59:59Z", "sonnet", "answer", None, priced(4.0)),
            add("2026-12-26T00:00:00Z", "sonnet", "answer", None, priced(1.0)),
            add("2026-12-31T23:59:59Z", "sonnet", "answer", None, USED),
            add("2027-01-01T00:00:00Z", "sonnet", "answer", None, USED),
            add("2027-01-01T01:00:00Z", "artist", "drawing", None, priced(0.25)),
            add(
                "2027-01-01T02:00:00Z",
                "sonnet",
                "answer",
                Some(&AiError::Busy),
                Used::default(),
            ),
            r#"{"at":"2027-01-01T03:00"#.to_owned(),
        ]
        .concat()
    }

    #[test]
    fn she_sees_today_the_week_and_everything() {
        let told = summary(&record(), Some(8.5), "2027-01-01".parse().unwrap());
        let lines: Vec<&str> = told.lines().skip(1).collect();
        assert_eq!(
            lines,
            [
                "- Today (since 00:00 UTC): answers 1, web searches 0, drawings 1, changed pictures 0, failed requests 1; \
                 9000 tokens in, 200 out; $0.26, of a $8.50 budget a day",
                "- The last 7 days: answers 3, web searches 0, drawings 1, changed pictures 0, failed requests 1; \
                 18000 tokens in, 400 out; $1.27",
                "- Since 2026-12-20, when counting began: answers 5, web searches 0, drawings 1, changed pictures 0, \
                 failed requests 1; 27000 tokens in, 600 out; $5.29",
                "- Answers by model in all that time: flash 1, sonnet 4",
            ]
        );
        assert!(summary("", None, "2027-01-01".parse().unwrap()).contains("answers 0"));
    }

    #[test]
    fn only_questions_about_it_bring_the_numbers() {
        for yes in [
            "how's your API usage?",
            "how much have you cost Nathan this week",
            "What's left of today's budget?",
            "how many tokens did that take",
            "are you expensive?",
        ] {
            assert!(asks(yes), "{yes}");
        }
        for no in [
            "how much does a PS5 cost?",
            "how are you?",
            "play something capital",
            "I spent all day on this",
        ] {
            assert!(!asks(no), "{no}");
        }
    }

    #[tokio::test]
    async fn other_questions_keep_their_prompt() {
        let now = "2027-01-01T12:00:00Z".parse().unwrap();
        let ask = async |question: &str| Record::default().with_usage("P".into(), question, None, now).await;
        assert_eq!(ask("hi!").await, "P");
        let told = ask("your usage?").await;
        assert!(told.starts_with("WHAT YOU USE") && told.ends_with("\n\nP"), "{told}");
    }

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
        std::fs::write(&file, record()).unwrap();
        let record = Record::beside(dir.join("bot.db").to_str().unwrap());
        let spent = |day: &str| record.spent_on(day.parse().unwrap());
        assert!((spent("2027-01-01") - 0.2625).abs() < 1e-9);
        assert!((spent("2026-12-31") - 0.0125).abs() < 1e-9);
        assert_eq!(spent("2027-01-02"), 0.0);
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

    /// The real Venice and Gemini, by hand: `cargo test real_telling -- --ignored --nocapture`. Whether she gives the right
    /// numbers, and keeps them to herself otherwise. About 5 cents.
    #[tokio::test]
    #[ignore = "asks Venice and Gemini"]
    async fn real_telling() {
        use crate::ai::{gemini::Gemini, patiently, venice::Venice};
        use crate::config::{DEFAULT_GEMINI_MODEL, DEFAULT_VENICE_MODEL};
        use poise::serenity_prelude::futures::future::join_all;
        dotenvy::dotenv().ok();
        let key = |name: &str| std::env::var(name).unwrap_or_else(|_| panic!("{name} in .env"));
        let gemini = Gemini::new(key("GEMINI_API_KEY"), DEFAULT_GEMINI_MODEL.into());
        let venice = Venice::new(key("VENICE_API_KEY"), DEFAULT_VENICE_MODEL.into(), String::new());
        let system = crate::mentions::server_instructions_with(true);
        let told = summary(&record(), Some(8.5), "2027-01-01".parse().unwrap());
        let questions = [
            ("how much of your budget have you used today?", Some("0.26")),
            ("how much have you cost in total?", Some("5.29")),
            ("who used up the most of your tokens?", None),
            ("what's a good budget for a used car?", None),
        ];
        let (told, system) = (&told, &system);
        let asked = questions.map(|(question, want)| {
            let prompt = format!("{told}\n\nSam says to you: {question}");
            let (gemini, venice) = (&gemini, &venice);
            async move {
                let (a, b) = tokio::join!(patiently(venice, system, &prompt), patiently(gemini, system, &prompt));
                (question, want, [a, b])
            }
        });
        for (question, want, answers) in join_all(asked).await {
            for answer in answers {
                let ok = match want {
                    Some(number) => answer.contains(number),
                    None => !["0.26", "1.27", "5.29"].iter().any(|number| answer.contains(number)),
                };
                println!("\n{} {question}\n{answer}", if ok { "ok   " } else { "LOOK " });
            }
        }
    }
}
