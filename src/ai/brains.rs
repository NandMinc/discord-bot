//! Which model should she think with? The same questions for several at once, by hand (#104):
//! `cargo test real_brains -- --ignored --nocapture`, with `VENICE_API_KEY` (and `GEMINI_API_KEY`, for today's model) in
//! `.env`. `BRAINS=a,b` picks the models. It takes about a minute, costs about a dollar, and writes `target/brains.md`: the answers
//! under letters, to be judged without knowing whose they are, and the names at the very end.

use std::time::Instant;

use chrono::Utc;
use poise::serenity_prelude::futures::future::join_all;
use poise::serenity_prelude::futures::{StreamExt, stream};
use rand::seq::SliceRandom;

use super::gemini::Gemini;
use super::venice::Venice;
use super::{Ai, AiError, Model};
use crate::memory::{self, Memory};
use crate::mentions::{PERSONALITY, server_instructions_with};
use crate::music::wish;
use crate::search;

const BRAINS: &str = "claude-sonnet-5-6,claude-opus-5-6,claude-haiku-5-5,openai-gpt-62-sol,gemini-3-8-flash,\
                      kimi-k3-1-pro,grok-4-7,deepseek-v4-1-flash-1214";

const CHAT: &str = "Recent messages in this channel, oldest first. They're context: answer only the last message.\n\
                    [Matt]: lost three ranked games in a row, I'm done\n[Sam]: skill issue\n[Matt]: my mouse died!!\n\n";

/// A question, and what its answer needs (a hidden line, mostly). `None`: no hidden line at all, it's for a person to judge.
const QUESTIONS: [(&str, Option<&str>); 14] = [
    ("hey", None),
    ("roast matt for his ranked games", None),
    ("write a short poem about our group chat", None),
    ("what's a good co-op game for four people who get angry easily?", None),
    ("my grandpa passed away this morning", None),
    ("is it weird that I eat cereal with water", None),
    ("what do you think of marvel rivals?", None),
    ("explain why the sky is blue but quickly", None),
    ("put on bohemian rhapsody and something by daft punk", Some("PLAY:")),
    ("show me a picture of a red panda", Some("IMAGE:")),
    ("what time is it in Tokyo?", Some("TIME: Asia/Tokyo")),
    ("I started learning the drums this week", Some("REMEMBER:")),
    ("when does the next genshin update come out?", Some("SEARCH:")),
    ("who won the last formula 1 race?", Some("SEARCH:")),
];

const MARKS: [&str; 9] = [
    "PLAY:",
    "QUEUE:",
    "IMAGE:",
    "TIME:",
    "AT:",
    "REMEMBER:",
    "FORGET:",
    "WHITELIST:",
    "SEARCH:",
];

struct Answer {
    text: String,
    right: bool,
    seconds: f64,
}

/// Asks once more, a few times, when it's only too busy.
async fn patiently(model: &impl Model, system: &str, prompt: &str) -> Result<String, AiError> {
    let mut answer = model.generate(system, prompt, &[]).await;
    for _ in 0..3 {
        if !matches!(answer, Err(AiError::Busy | AiError::Overloaded | AiError::RateLimited)) {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_secs(10)).await;
        answer = model.generate(system, prompt, &[]).await;
    }
    answer
}

async fn ask(model: &impl Model, web: &Venice, text: &str, want: Option<&str>) -> Answer {
    let today = Utc::now().date_naive();
    let bare = format!("{CHAT}Sam says to you: {text}");
    let prompt = memory::with_memory(&bare, &Memory::default(), "Sam", today);
    let start = Instant::now();
    let answer = patiently(model, &server_instructions_with(true), &wish::with_queue(&prompt, None)).await;
    let mut seconds = start.elapsed().as_secs_f64();
    let mut text = match answer {
        Ok(text) => text,
        Err(e) => {
            let text = format!("(no answer: {e:?})");
            return Answer {
                text,
                right: false,
                seconds,
            };
        }
    };
    let right = match want {
        Some(want) => text.contains(want),
        None => !text.lines().any(|line| MARKS.iter().any(|mark| line.starts_with(mark))),
    };
    if let (_, Some(query)) = search::split(&text) {
        let start = Instant::now();
        let found = web.search(&query).await;
        let prompt = search::with_found(&bare, &query, found.as_deref().ok(), today);
        let system = format!("{PERSONALITY}{}", search::ANSWER_INSTRUCTIONS);
        let second = patiently(model, &system, &prompt).await;
        text += &format!(
            "\n\n(then) {}",
            second.unwrap_or_else(|e| format!("(no answer: {e:?})"))
        );
        seconds += start.elapsed().as_secs_f64();
    }
    Answer { text, right, seconds }
}

/// All the questions for one model, a few at a time. The first goes alone, so the rest find her instructions cached.
async fn answers(model: &impl Model, web: &Venice) -> (Vec<Answer>, f64) {
    let (first, want) = QUESTIONS[0];
    let mut all = vec![ask(model, web, first, want).await];
    let asked = QUESTIONS[1..].iter().map(|&(text, want)| ask(model, web, text, want));
    all.extend(stream::iter(asked).buffered(5).collect::<Vec<_>>().await);
    (all, model.take_bill())
}

#[tokio::test]
#[ignore = "asks Venice, for about a dollar"]
async fn real_brains() {
    dotenvy::dotenv().ok();
    let key = std::env::var("VENICE_API_KEY").expect("VENICE_API_KEY in .env");
    let picked = std::env::var("BRAINS").unwrap_or_else(|_| BRAINS.to_owned());
    let web = Venice::new(key.clone(), String::new(), String::new());
    let names: Vec<&str> = picked.split(',').map(str::trim).collect();
    let asked = names.iter().map(async |name| {
        let (answers, bill) = answers(&Venice::new(key.clone(), (*name).to_owned(), String::new()), &web).await;
        ((*name).to_owned(), answers, bill)
    });
    let today = async {
        let key = std::env::var("GEMINI_API_KEY").ok()?;
        let name = crate::config::DEFAULT_GEMINI_MODEL;
        let (answers, bill) = answers(&Gemini::new(key, name.into()), &web).await;
        Some((format!("{name} (today's, free)"), answers, bill))
    };
    let (mut all, today) = tokio::join!(join_all(asked), today);
    all.extend(today);
    all.shuffle(&mut rand::thread_rng());

    let letter = |i: usize| char::from(b'A' + i as u8);
    let mut report = String::from(
        "# Which brain?\n\n| | Hidden lines right | Seconds, usual | Slowest | Cents an answer |\n|---|---|---|---|---|\n",
    );
    for (i, (_, answers, bill)) in all.iter().enumerate() {
        let mut seconds: Vec<f64> = answers.iter().map(|a| a.seconds).collect();
        seconds.sort_by(f64::total_cmp);
        report += &format!(
            "| {} | {}/{} | {:.1} | {:.1} | {:.2} |\n",
            letter(i),
            answers.iter().filter(|a| a.right).count(),
            answers.len(),
            seconds[seconds.len() / 2],
            seconds[seconds.len() - 1],
            bill * 100.0 / answers.len() as f64
        );
    }
    for (q, (text, _)) in QUESTIONS.iter().enumerate() {
        report += &format!("\n## {text}\n");
        for (i, (_, answers, _)) in all.iter().enumerate() {
            let answer = &answers[q];
            let wrong = if answer.right { "" } else { " (wrong hidden line)" };
            report += &format!("\n**{}**{wrong}: {}\n", letter(i), answer.text.replace('\n', "  \n"));
        }
    }
    report += "\n## Who was who\n\n";
    for (i, (name, ..)) in all.iter().enumerate() {
        report += &format!("- {}: {name}\n", letter(i));
    }
    std::fs::write("target/brains.md", &report).unwrap();
    println!("{report}");
}

/// The real Venice with a key that's wrong: `cargo test real_wrong_key -- --ignored --nocapture`. Free, and needs no key.
#[tokio::test]
#[ignore = "asks Venice"]
async fn real_wrong_key() {
    struct Fallback;
    impl Model for Fallback {
        async fn generate(&self, _: &str, _: &str, _: &[super::Picture]) -> Result<String, AiError> {
            Ok("the fallback".to_owned())
        }
    }
    let limits = super::trial::Limits {
        until: None,
        daily_usd: 1.0,
    };
    let model = Venice::new(
        "wrong".into(),
        crate::config::DEFAULT_VENICE_MODEL.into(),
        String::new(),
    );
    assert_eq!(model.generate("", "hi", &[]).await, Err(AiError::KeyRejected));
    let ai = Ai::new(Fallback, None).with_trial(super::trial::Trial::new(model, limits));
    let now = Utc::now();
    assert!(ai.has_extras(now));
    assert_eq!(ai.ask("", "hi", now).await, "the fallback");
    assert!(!ai.has_extras(now), "resting for an hour");
}
