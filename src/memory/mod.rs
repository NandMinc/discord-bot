//! What Hu Tao remembers (#71): for each person in a server, how well she knows them and a few facts they told her,
//! and for the server, things everyone shares. All of it stays in the bot's own database (`store.rs`); the AI gets
//! only the notes about whoever is asking, plus the server's.
//!
//! Like music (`src/music/wish.rs`), the AI saves and forgets on hidden lines in its normal answer, so remembering
//! costs no extra request. What matters for people's trust is checked here, not left to the AI: a note must come from
//! what the person just said (`grounded`), contact details are refused, and nothing is forgotten unless they ask.

pub mod store;

use chrono::NaiveDate;

pub use store::MIGRATION;

/// How to use memories, and the hidden lines. Small models follow whole examples better than rules: check a change
/// with `real_answers_feel_right` below.
pub const INSTRUCTIONS: &str = include_str!("instructions.txt");

/// Put after the question, where a model pays the most attention.
const REMINDER: &str = "(Answer only the last message. Leave every fact from your memory, pets included, and the \
     recent messages out of it, unless the last message is about that very thing. If they just told you something about \
     themselves worth knowing next week, or something coming up for them like a test or a trip, end with a REMEMBER: \
     line. If it's about 'we', 'everyone' or the whole server, a SERVER: line instead. If they told you to forget \
     something in your memory, a FORGET: line with its number. Otherwise write none of these.)";

/// The most notes saved from one message.
const MAX_NEW: usize = 2;
/// The most notes about one server.
pub const SERVER_NOTES: usize = 20;
/// A longer note than this isn't a short fact.
const MAX_CHARS: usize = 140;
/// "How often they talk" looks back this many days.
pub const RECENT_DAYS: i64 = 30;

/// How many facts she keeps about someone, by the number of days they talked to her in the last [`RECENT_DAYS`].
/// Someone who only drops by gets very few (Nathan, Dec 21): knowing a lot about a near-stranger is creepy.
pub fn room_for(days: usize) -> usize {
    match days {
        0..=3 => 2,
        4..=9 => 6,
        _ => 15,
    }
}

/// How well she knows someone.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Known {
    pub first: NaiveDate,
    pub last: NaiveDate,
    /// Days they talked, of the last [`RECENT_DAYS`].
    pub days: usize,
}

/// A saved note.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Note {
    pub id: i64,
    pub text: String,
}

/// What she remembers when someone asks something.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Memory {
    /// They asked not to be remembered.
    pub off: bool,
    pub known: Option<Known>,
    pub person: Vec<Note>,
    pub server: Vec<Note>,
}

/// A note to save, and the last day it's worth keeping.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct New {
    pub text: String,
    pub until: Option<NaiveDate>,
}

/// What an answer changes in her memory.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Change {
    pub person: Vec<New>,
    pub server: Vec<New>,
    /// The IDs of the notes to delete.
    pub forget: Vec<i64>,
}

impl Change {
    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }
}

/// The question with what she remembers in front.
pub fn with_memory(prompt: &str, memory: &Memory, asker: &str, today: NaiveDate) -> String {
    let mut lines = vec![format!("Today is {}.", today.format("%A %Y-%m-%d"))];
    if memory.off {
        lines.push(format!("{asker} asked you not to remember them, so you don't."));
    } else {
        lines.push(match memory.known {
            // Also true for everyone she talked to before she had a memory.
            None => format!(
                "You have no memory of talking with {asker}, but you may well have. Just be friendly: don't say it's \
                 nice to meet them, and don't say you know them."
            ),
            Some(known) => format!("You know {asker}: {}.", familiarity(known, today)),
        });
        if !memory.person.is_empty() {
            lines.push(format!("What {asker} has told you about themselves:"));
            lines.extend(numbered("", &memory.person));
        }
    }
    if !memory.server.is_empty() {
        lines.push("What you remember about this server:".to_owned());
        lines.extend(numbered("S", &memory.server));
    }
    format!(
        "YOUR MEMORY (background, not something to announce):\n{}\n\n{prompt}\n\n{REMINDER}",
        lines.join("\n")
    )
}

fn numbered(prefix: &str, notes: &[Note]) -> Vec<String> {
    let notes = notes.iter().enumerate();
    notes
        .map(|(i, note)| format!("{prefix}{}. {}", i + 1, note.text))
        .collect()
}

fn familiarity(known: Known, today: NaiveDate) -> String {
    let how = match known.days {
        0..=3 => "you've chatted a little",
        4..=9 => "you chat now and then",
        _ => "you're regular chat buddies",
    };
    let last = match (today - known.last).num_days() {
        ..=0 => "earlier today".to_owned(),
        1 => "yesterday".to_owned(),
        n => format!("{n} days ago"),
    };
    format!("{how}, first on {}, last {last}", known.first)
}

/// What follows `mark` on a line, if it starts with it.
fn after<'a>(line: &'a str, mark: &str) -> Option<&'a str> {
    line.get(..mark.len()).filter(|m| m.eq_ignore_ascii_case(mark))?;
    Some(line[mark.len()..].trim_matches(|c: char| c.is_whitespace() || matches!(c, '*' | '`' | '"')))
}

/// Splits the AI's answer to `question` into what people see and what it changes in her memory.
pub fn split(question: &str, answer: &str, memory: &Memory, today: NaiveDate) -> (String, Change) {
    let mut change = Change::default();
    let mut seen = Vec::new();
    for line in answer.lines() {
        // Models like to dress lines up: bullets, bold, code.
        let bare = line.trim_matches(|c: char| c.is_whitespace() || matches!(c, '*' | '`' | '-' | '•' | '>'));
        if let Some(note) = after(bare, "REMEMBER:") {
            change.person.extend(new_note(note, question, &memory.person, today));
        } else if let Some(note) = after(bare, "SERVER:") {
            change.server.extend(new_note(note, question, &memory.server, today));
        } else if let Some(which) = after(bare, "FORGET:") {
            change.forget.extend(numbers(which, memory));
        } else {
            seen.push(line);
        }
    }
    change.person.truncate(MAX_NEW);
    change.server.truncate(MAX_NEW);
    if memory.off {
        change = Change::default();
    } else if wants_forgetting(question) {
        // "Forget that I play bass" mustn't save that they play bass.
        change.person.clear();
        change.server.clear();
    } else {
        // Without being asked, a note goes only to make way for its newer version ("I switched to drums").
        change.forget.truncate(change.person.len() + change.server.len());
    }
    // Left over when the lines were in a code block.
    seen.retain(|line| line.trim() != "```");
    (seen.join("\n").trim().to_owned(), change)
}

/// The notes in "2, S1".
fn numbers(which: &str, memory: &Memory) -> Vec<i64> {
    let words = which.split(|c: char| !c.is_ascii_alphanumeric());
    words
        .filter_map(|word| {
            let (notes, number) = match word.strip_prefix(['S', 's']) {
                Some(number) => (&memory.server, number),
                None => (&memory.person, word),
            };
            let index = number.parse::<usize>().ok()?.checked_sub(1)?;
            notes.get(index).map(|note| note.id)
        })
        .collect()
}

/// Reads "has an exam | until 2026-12-25", or `None` if it isn't something to keep.
fn new_note(line: &str, question: &str, existing: &[Note], today: NaiveDate) -> Option<New> {
    let (text, until) = match line.split_once('|') {
        Some((text, until)) => (
            text.trim(),
            until.split_whitespace().find_map(|w| w.parse::<NaiveDate>().ok()),
        ),
        None => (line, None),
    };
    let known = existing.iter().any(|note| note.text.eq_ignore_ascii_case(text));
    let keep = !text.is_empty()
        && text.chars().count() <= MAX_CHARS
        && !known
        && !is_contact(text)
        && !is_sensitive(text)
        && !is_sensitive(question)
        && until.is_none_or(|until| until >= today)
        && grounded(text, question);
    keep.then(|| New {
        text: text.to_owned(),
        until,
    })
}

/// Whether a note holds a link, an address or handle, or a long number (a phone, a card).
fn is_contact(text: &str) -> bool {
    let lower = text.to_lowercase();
    text.contains('@')
        || lower.contains("http")
        || lower.contains("www.")
        || text.chars().filter(char::is_ascii_digit).count() >= 7
}

/// Whether a text touches something too personal to keep. The AI is told so too, but it once saved a diagnosis. Too
/// strict is fine: all it costs is a note.
fn is_sensitive(text: &str) -> bool {
    const STARTS: [&str; 22] = [
        "diagnos",
        "adhd",
        "autis",
        "depress",
        "anxi",
        "bipolar",
        "therap",
        "medicat",
        "hospital",
        "cancer",
        "illness",
        "disorder",
        "pregnan",
        "miscarr",
        "suicid",
        "divorc",
        "girlfriend",
        "boyfriend",
        "arrest",
        "rehab",
        "password",
        "sexual",
    ];
    const WORDS: [&str; 14] = [
        "meds", "dating", "dumped", "breakup", "ex", "gay", "lesbian", "bi", "trans", "salary", "debt", "address",
        "funeral", "died",
    ];
    let text = text.to_lowercase();
    text.split(|c: char| !c.is_alphanumeric())
        .any(|word| WORDS.contains(&word) || STARTS.iter().any(|start| word.starts_with(start)))
}

/// Whether a note comes from what the person just said: it shares a word that means something with `question`. The AI
/// also sees the channel's recent chat, and learning from that would be eavesdropping.
fn grounded(note: &str, question: &str) -> bool {
    const EMPTY: [&str; 38] = [
        "the", "and", "you", "your", "that", "this", "they", "them", "their", "have", "has", "had", "with", "for",
        "are", "was", "were", "not", "but", "about", "from", "what", "who", "when", "his", "her", "she", "him", "can",
        "will", "would", "just", "really", "very", "some", "remember", "know", "server",
    ];
    let words = |text: &str| -> Vec<String> {
        text.to_lowercase()
            .split(|c: char| !c.is_alphanumeric())
            .filter(|w| w.chars().count() >= 2 && !EMPTY.contains(w))
            .map(str::to_owned)
            .collect()
    };
    let said = words(question);
    words(note).iter().any(|word| {
        // "plays" and "playing" are the same word here.
        let start: String = word.chars().take(4).collect();
        said.iter()
            .any(|s| s == word || (start.chars().count() == 4 && s.starts_with(&start)))
    })
}

/// A request about her memory of the asker as a whole. Handled without the AI, so it always works and is always true.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Order {
    /// "Forget everything about me."
    ForgetAll,
    /// "Don't remember me": forget everything, and stop.
    Stop,
    /// "You can remember me again."
    Start,
}

impl Order {
    pub fn reply(self) -> &'static str {
        match self {
            Self::ForgetAll => "Poof! Everything I remembered about you is laid to rest. A tidy little farewell, that.",
            Self::Stop => {
                "As you wish! I've laid what I knew about you to rest, and I won't keep anything new. Say \"you can \
                 remember me\" if you ever change your mind."
            }
            Self::Start => "Wonderful! I'll remember you from here on, dear patron.",
        }
    }
}

/// Lowercase words only: "Don't remember me, please!" is "dont remember me".
fn plain(question: &str) -> String {
    const POLITE: [&str; 9] = ["please", "pls", "hey", "ok", "okay", "hutao", "tao", "hu", "can"];
    let text = question.to_lowercase().replace(['\'', '’'], "");
    let words = text.split(|c: char| !c.is_alphanumeric());
    let words: Vec<&str> = words.filter(|w| !w.is_empty()).collect();
    let is_polite = |w: &&&str| POLITE.contains(*w);
    let start = words.iter().take_while(is_polite).count();
    let end = words.len() - words[start..].iter().rev().take_while(is_polite).count();
    let text = words[start..end].join(" ");
    text.strip_prefix("you ").map(str::to_owned).unwrap_or(text)
}

/// Reads an [`Order`]. Whole messages only: "forget everything I said about the raid" isn't one.
pub fn order(question: &str) -> Option<Order> {
    match plain(question).as_str() {
        "forget me"
        | "forget about me"
        | "forget everything"
        | "forget everything about me"
        | "forget all about me"
        | "forget everything you know about me"
        | "forget everything you remember about me" => Some(Order::ForgetAll),
        "dont remember me"
        | "do not remember me"
        | "stop remembering me"
        | "dont remember anything about me"
        | "stop remembering things about me"
        | "dont remember things about me" => Some(Order::Stop),
        // Not "remember me": that's how people ask "remember me?".
        "can remember me"
        | "can remember me again"
        | "can start remembering me"
        | "can start remembering me again"
        | "start remembering me"
        | "start remembering me again" => Some(Order::Start),
        _ => None,
    }
}

/// Whether they're telling her to forget something. "I forgot my keys" and "forget it" aren't that.
fn wants_forgetting(question: &str) -> bool {
    let text = plain(question);
    let told = ["forget ", "erase ", "dont remember ", "stop remembering "];
    let idiom = ["forget it", "forget about it"];
    told.iter().any(|t| text.starts_with(t)) && !idiom.iter().any(|i| text.starts_with(i))
}

/// Said when the database failed while forgetting.
pub const TROUBLE: &str = "Aiya, something went wrong and I couldn't do that. Try again in a moment?";

/// Said instead of the AI's answer when it was told to forget something but didn't pick a note: it would claim it did.
pub const FORGOT_NOTHING: &str = "Hmm, I'm not sure which bit you want buried. Ask me what I know about you, then tell \
     me which one to forget!";

/// Whether the answer would claim something was forgotten when nothing was.
pub fn missed_forgetting(question: &str, memory: &Memory, change: &Change) -> bool {
    let has_notes = !(memory.person.is_empty() && memory.server.is_empty());
    wants_forgetting(question) && has_notes && change.forget.is_empty()
}

#[cfg(test)]
mod tests;
