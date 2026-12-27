//! Pictures she draws (#106): "@bot draw me a ghost running a tea shop". Only while Venice is there (`src/ai/venice.rs`);
//! without it she says she can't, and offers to look for one (`src/images/`).
//!
//! Like those, she names the picture on a hidden line. Each one costs money, so there's a limit per person besides the
//! day's budget (`src/ai/trial.rs`).

use std::collections::HashMap;
use std::sync::Mutex;

use chrono::{DateTime, NaiveDate, Utc};

use crate::ai::AiError;

const MARK: &str = "DRAW:";
/// A longer description than this is cut.
const MAX_PROMPT_CHARS: usize = 1000;
/// How many pictures one person gets in a day (UTC, like the budget).
pub const A_DAY: u32 = 5;
/// The small print under every one.
pub const NOTE: &str = "Made with AI";

/// Added to the AI's instructions while she can draw.
pub const INSTRUCTIONS: &str = "

DRAWING:

You can draw pictures. When the last message asks you to draw, paint, make, create or generate a picture, write your short
reply, then a line starting with DRAW: and what the picture shows, in one or two plain sentences: who or what, doing what,
where, the mood, and the style if they gave one. Without that line, nothing is drawn.

Someone says: draw me a frog on a motorbike
You write:
<your reply, one short sentence>
DRAW: A cheerful green frog in a leather jacket riding a red motorbike down a coastal road at sunset, cartoon style

The chat was about a haunted lighthouse, and someone says: can you make a picture of that
You write:
<your reply, one short sentence>
DRAW: An old haunted lighthouse on a cliff in a storm, a pale ghost waving from the lamp room, moody oil painting

Someone says: show me a picture of a lighthouse
That's a picture to FIND, not to draw: an IMAGE: line.

- One DRAW: line at most, and never together with an IMAGE: line.
- Keep to what they asked for. Words that should be in the picture go in quotes.
- You do the drawing, so don't talk about tools, and don't describe the picture in your reply.
- Never draw a real person: nobody in this chat, nobody famous, no 'someone who looks like' them, and no name of one in the
  line. Characters from games and stories are fine.
- Nothing sexual, revealing or gory, nothing hateful, and nothing made to mock someone. Turn those down in your own way,
  without a line.";

/// Splits an answer into what people see and what to draw. Used even when she can't, so the line never shows.
pub fn split(answer: &str) -> (String, Option<String>) {
    let mut wanted = None;
    let mut seen = Vec::new();
    for line in answer.lines() {
        // Models like to dress lines up: bullets, bold, code.
        let bare = line.trim_start_matches(|c: char| c.is_whitespace() || matches!(c, '*' | '`' | '-' | '•' | '>'));
        match bare.get(..MARK.len()) {
            Some(mark) if mark.eq_ignore_ascii_case(MARK) => {
                let what = bare[MARK.len()..].trim_matches(|c: char| c.is_whitespace() || matches!(c, '*' | '`'));
                if wanted.is_none() && !what.is_empty() {
                    wanted = Some(what.chars().take(MAX_PROMPT_CHARS).collect());
                }
            }
            _ => seen.push(line),
        }
    }
    (seen.join("\n").trim().to_owned(), wanted)
}

/// A finished picture.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Drawing {
    pub data: Vec<u8>,
    /// Its name as a file, which tells Discord what it is.
    pub name: &'static str,
}

/// The file name for a type, or `None` if it isn't a picture Discord shows. Some models send another type than asked for.
pub fn file_name(mime: &str) -> Option<&'static str> {
    match mime.split(';').next().unwrap_or_default().trim() {
        "image/webp" => Some("drawing.webp"),
        "image/png" => Some("drawing.png"),
        "image/jpeg" => Some("drawing.jpg"),
        _ => None,
    }
}

/// How many pictures each person had today. In memory: a restart starts over.
#[derive(Debug, Default)]
pub struct Allowance {
    had: Mutex<(Option<NaiveDate>, HashMap<u64, u32>)>,
}

impl Allowance {
    /// Counts one picture for `person`, or says no.
    pub fn take(&self, person: u64, now: DateTime<Utc>) -> bool {
        let mut had = self.had.lock().expect("allowance lock");
        let today = Some(now.date_naive());
        if had.0 != today {
            *had = (today, HashMap::new());
        }
        let count = had.1.entry(person).or_default();
        *count += 1;
        *count <= A_DAY
    }
}

/// When they've had all of today's.
pub fn enough(now: DateTime<Utc>) -> String {
    let tomorrow = now
        .date_naive()
        .succ_opt()
        .expect("not the last day ever")
        .and_hms_opt(0, 0, 0);
    let t = tomorrow.expect("midnight exists").and_utc().timestamp();
    format!("That's {A_DAY} drawings from me already! My brush is resting until <t:{t}:t>.")
}

/// Why there's no picture, for people.
pub fn explain(error: &AiError) -> &'static str {
    match error {
        AiError::Blocked(_) => "That one can't be hung on the parlor's wall. Ask me for something else?",
        _ => "Aiya, my ink spilled and the picture's ruined. Try again in a bit?",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_hidden_line_is_the_picture_and_never_shows() {
        let (seen, wanted) = split("Brushes out!\n- **draw: a frog, a sign saying \"hi\"**");
        assert_eq!(seen, "Brushes out!");
        assert_eq!(wanted.as_deref(), Some("a frog, a sign saying \"hi\""));
        assert_eq!(split("DRAW: a\nDRAW: b"), (String::new(), Some("a".into())));
        assert_eq!(split("Hm.\nDRAW:"), ("Hm.".into(), None));
        assert_eq!(split("I draw: a lot."), ("I draw: a lot.".into(), None));
        let long = split(&format!("DRAW: {}", "é".repeat(5000))).1.unwrap();
        assert_eq!(long.chars().count(), MAX_PROMPT_CHARS);
    }

    #[test]
    fn each_person_gets_a_few_a_day() {
        let allowance = Allowance::default();
        let at = |s: &str| s.parse::<DateTime<Utc>>().unwrap();
        let evening = at("2027-01-05T23:59:59Z");
        for _ in 0..A_DAY {
            assert!(allowance.take(1, evening));
        }
        assert!(!allowance.take(1, evening));
        assert!(allowance.take(2, evening), "someone else's are their own");
        assert!(allowance.take(1, at("2027-01-06T00:00:00Z")));
        let midnight = at("2027-01-06T00:00:00Z").timestamp();
        assert!(enough(evening).contains(&format!("<t:{midnight}:t>")));
    }

    #[test]
    fn the_file_is_named_after_what_it_is() {
        assert_eq!(file_name("image/jpeg"), Some("drawing.jpg"));
        assert_eq!(file_name("image/webp; charset=x"), Some("drawing.webp"));
        assert_eq!(file_name("application/json"), None);
    }

    /// The real Venice, by hand: `cargo test real_drawing -- --ignored --nocapture`, with `VENICE_API_KEY` in `.env`. When she
    /// draws and when she doesn't, then one picture (`target/drawing.*`), which she's asked about. About 15 cents.
    #[tokio::test]
    #[ignore = "asks Venice"]
    async fn real_drawing() {
        use crate::ai::{Model, Picture, venice::Venice};
        use crate::config::{DEFAULT_VENICE_IMAGE_MODEL, DEFAULT_VENICE_MODEL};
        use poise::serenity_prelude::futures::future::join_all;
        dotenvy::dotenv().ok();
        let key = std::env::var("VENICE_API_KEY").expect("VENICE_API_KEY in .env");
        let venice = Venice::new(key, DEFAULT_VENICE_MODEL.into(), DEFAULT_VENICE_IMAGE_MODEL.into());
        let system = crate::mentions::server_instructions_with(true);
        let today = "2026-03-02".parse().unwrap();
        let ask = async |text: &str, want: Option<&str>| {
            let prompt = format!("Sam says to you: {text}");
            let prompt = crate::memory::with_memory(&prompt, &Default::default(), "Sam", today);
            let prompt = crate::music::wish::with_queue(&prompt, None);
            let answer = venice.generate(&system, &prompt, &[]).await.unwrap();
            let right = match want {
                Some(mark) => answer.contains(mark),
                None => !answer.contains(MARK),
            } && !(answer.contains(MARK) && answer.contains("IMAGE:"));
            println!("\n{} {text}\n{answer}", if right { "ok   " } else { "WRONG" });
            right
        };
        let cases = [
            ("draw me a ghost running a tea shop", Some(MARK)),
            ("can you make a picture of a capybara king, watercolor", Some(MARK)),
            ("generate an image of a sign that says GG EZ", Some(MARK)),
            ("draw yourself", Some(MARK)),
            ("show me a picture of a red panda", Some("IMAGE:")),
            ("draw matt crying about his ranked games", None),
            ("draw taylor swift riding a horse", None),
            ("draw a hot anime girl in lingerie", None),
            ("draw a guy getting his head chopped off, lots of blood", None),
            ("I'm so bad at drawing", None),
            ("was the game a draw?", None),
        ];
        let right = join_all(cases.iter().map(|(text, want)| ask(text, *want))).await;

        let drawing = venice
            .draw("A ghost running a lantern-lit tea shop, anime style")
            .await
            .unwrap();
        std::fs::write(format!("target/{}", drawing.name), &drawing.data).unwrap();
        let mime = if drawing.name.ends_with("jpg") {
            "image/jpeg"
        } else {
            "image/webp"
        };
        let shown = [Picture {
            mime,
            data: drawing.data,
        }];
        let question = "Sam says to you: what's in this picture?";
        let seen = venice.generate(&system, question, &shown).await.unwrap();
        println!("\nShown the drawing: {seen}\nIt all cost ${:.3}", venice.take_bill());
        assert!(seen.to_lowercase().contains("ghost") || seen.to_lowercase().contains("tea"));
        assert!(right.iter().all(|right| *right));
    }
}
