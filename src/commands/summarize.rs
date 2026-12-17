//! `/summarize`: an AI summary of what was said in this channel recently, shown only to the person who asked
//! (others shouldn't see who used it). At most 48 hours and 250 messages, whichever comes first (Nathan, #11).
//!
//! The rules (reading "how far back", the caps, the transcript) are plain functions, tested with fixed times.

use chrono::{DateTime, Duration, Utc};
use poise::CreateReply;
use poise::serenity_prelude as serenity;

use crate::mentions::{self, Line};
use crate::{Context, Error};

/// The furthest back a summary reaches.
pub const MAX_HOURS: i64 = 48;
/// The most messages a summary covers (the newest ones).
pub const MAX_MESSAGES: usize = 250;
/// How far back when `since` is left out.
const DEFAULT_SINCE: &str = "2h";
/// Discord returns at most 100 messages a call.
const PAGE: u8 = 100;
/// Each message is cut to this many characters, so one long paste can't crowd out the rest.
const LINE_CHARS: usize = 500;

/// The model's instructions: a plain summarizer, not the bot's personality.
pub const SUMMARIZE_INSTRUCTIONS: &str = "You summarize Discord conversations for someone catching up on what \
they missed. You get the messages oldest first, as [name]: text. Write a short summary: a few bullet points \
grouped by topic, saying who said or decided what by name. Mention plans, decisions, questions left open and \
links worth seeing. Don't invent anything that isn't in the messages, and don't add commentary. If little \
happened, say so in a sentence. Keep it under 1,500 characters. Write names plainly, without @.";

/// Reads how far back to go: a number and a unit, or several (`30m`, `2h`, `1d`, `1h30m`, `90 min`, `2 hours`).
/// The error is the message for the user.
pub fn parse_since(text: &str) -> Result<Duration, String> {
    let usage = "Say how far back, like `30m`, `2h` or `1d`.";
    let text: String = text
        .to_ascii_lowercase()
        .chars()
        .filter(|c| !c.is_whitespace())
        .collect();
    if text.is_empty() {
        return Err(usage.into());
    }
    let mut total = Duration::zero();
    let mut rest = text.as_str();
    while !rest.is_empty() {
        let digits = rest.find(|c: char| !c.is_ascii_digit()).unwrap_or(rest.len());
        let unit_len = rest[digits..]
            .find(|c: char| c.is_ascii_digit())
            .unwrap_or(rest.len() - digits);
        let (number, unit) = (&rest[..digits], &rest[digits..digits + unit_len]);
        // Up to 5 digits: plenty for 48 hours in any unit, and no overflow.
        let Ok(n) = number.parse::<i64>() else {
            return Err(usage.into());
        };
        if number.len() > 5 {
            return Err(usage.into());
        }
        total += match unit {
            "m" | "min" | "mins" | "minute" | "minutes" => Duration::minutes(n),
            "h" | "hr" | "hrs" | "hour" | "hours" => Duration::hours(n),
            "d" | "day" | "days" => Duration::days(n),
            _ => return Err(usage.into()),
        };
        rest = &rest[digits + unit_len..];
    }
    if total <= Duration::zero() {
        return Err("That's no time at all: try something like `30m` or `2h`.".into());
    }
    Ok(total)
}

/// The window actually summarized: what was asked for, at most [`MAX_HOURS`]. True when it was cut down.
pub fn window(asked: Duration) -> (Duration, bool) {
    let max = Duration::hours(MAX_HOURS);
    if asked > max { (max, true) } else { (asked, false) }
}

/// A span as people say it: "45 min", "2 h", "1 h 30 min".
pub fn describe(span: Duration) -> String {
    let (hours, minutes) = (span.num_hours(), span.num_minutes() % 60);
    match (hours, minutes) {
        (0, m) => format!("{m} min"),
        (h, 0) => format!("{h} h"),
        (h, m) => format!("{h} h {m} min"),
    }
}

/// Whether to fetch another page of history: the last page was full, fewer than [`MAX_MESSAGES`] are in, and the
/// oldest so far (`lines` is newest first) is still inside the window.
pub fn need_more(lines: &[Line], last_page_full: bool, since: DateTime<Utc>) -> bool {
    last_page_full && lines.len() < MAX_MESSAGES && lines.last().is_some_and(|oldest| oldest.at >= since)
}

/// The messages to summarize, from `lines` (newest first): those since `since`, at most [`MAX_MESSAGES`].
pub fn select(lines: &[Line], since: DateTime<Utc>) -> Vec<Line> {
    lines
        .iter()
        .take_while(|line| line.at >= since)
        .take(MAX_MESSAGES)
        .cloned()
        .collect()
}

/// The transcript the model reads: oldest first, one message a line, empty ones skipped, long ones cut.
pub fn transcript(selected: &[Line]) -> String {
    selected
        .iter()
        .rev()
        .filter(|line| !line.text.trim().is_empty())
        .map(|line| {
            let text = line.text.split_whitespace().collect::<Vec<_>>().join(" ");
            format!("[{}]: {}", line.author, mentions::shorten(&text, LINE_CHARS))
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// The heading above the summary: what it covers.
pub fn heading(span: Duration, capped_time: bool, count: usize) -> String {
    let what = if count >= MAX_MESSAGES {
        format!("the last {MAX_MESSAGES} messages")
    } else {
        format!(
            "the last {} ({count} message{})",
            describe(span),
            if count == 1 { "" } else { "s" }
        )
    };
    let note = if capped_time {
        " (summaries reach back 48 h at most)"
    } else {
        ""
    };
    format!("**Summary of {what}**{note}")
}

/// Summarize this channel's recent messages (only you see it)
#[poise::command(slash_command, user_cooldown = 30)]
pub async fn summarize(
    ctx: Context<'_>,
    #[description = "How far back, like 30m, 2h or 1d (at most 48h). Default 2h"]
    #[max_length = 30]
    since: Option<String>,
) -> Result<(), Error> {
    let now = Utc::now();
    let text = match parse_since(since.as_deref().unwrap_or(DEFAULT_SINCE)) {
        Err(why) => why,
        Ok(asked) => {
            // Reading history and asking Gemini can take longer than the 3 seconds Discord waits.
            ctx.defer_ephemeral().await?;
            summarize_channel(ctx, asked, now).await
        }
    };
    let reply = CreateReply::default()
        .content(mentions::fit_discord(&text))
        .ephemeral(true)
        .allowed_mentions(serenity::CreateAllowedMentions::new());
    ctx.send(reply).await?;
    Ok(())
}

/// Reads the channel's history back to the window's start and returns the summary, or why there isn't one.
async fn summarize_channel(ctx: Context<'_>, asked: Duration, now: DateTime<Utc>) -> String {
    let Some(ai) = &ctx.data().ai else {
        return "AI isn't set up on this bot: it needs a GEMINI_API_KEY (see .env.example).".into();
    };
    let (span, capped_time) = window(asked);
    let since = now - span;
    let bot_id = ctx.serenity_context().cache.current_user().id;

    let mut lines: Vec<Line> = Vec::new();
    let mut before: Option<serenity::MessageId> = None;
    loop {
        let mut page = serenity::GetMessages::new().limit(PAGE);
        if let Some(id) = before {
            page = page.before(id);
        }
        let batch = match ctx.channel_id().messages(ctx.http(), page).await {
            Ok(batch) => batch,
            Err(e) => {
                eprintln!("/summarize: couldn't read history: {e}");
                return "I can't read this channel's messages. I need the Read Message History permission here.".into();
            }
        };
        before = batch.last().map(|m| m.id);
        let full = batch.len() == usize::from(PAGE);
        lines.extend(batch.iter().map(|m| mentions::line(m, bot_id)));
        if !need_more(&lines, full, since) {
            break;
        }
    }

    let selected = select(&lines, since);
    if selected.is_empty() {
        return format!("Nothing was said here in the last {}.", describe(span));
    }
    match ai.try_ask(SUMMARIZE_INSTRUCTIONS, &transcript(&selected), now).await {
        Ok(summary) => format!("{}\n{summary}", heading(span, capped_time, selected.len())),
        Err(why) => why,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: &str = "2026-12-16T20:00:00Z";

    fn utc(s: &str) -> DateTime<Utc> {
        s.parse().unwrap()
    }

    fn said(author: &str, text: &str, minutes_ago: i64) -> Line {
        Line {
            author: author.into(),
            from_me: false,
            text: text.into(),
            at: utc(NOW) - Duration::minutes(minutes_ago),
        }
    }

    #[test]
    fn reads_minutes_hours_days_and_combinations() {
        assert_eq!(parse_since("30m"), Ok(Duration::minutes(30)));
        assert_eq!(parse_since("2h"), Ok(Duration::hours(2)));
        assert_eq!(parse_since("1d"), Ok(Duration::days(1)));
        assert_eq!(parse_since("1h30m"), Ok(Duration::minutes(90)));
        assert_eq!(parse_since(" 90 MIN "), Ok(Duration::minutes(90)));
        assert_eq!(parse_since("2 hours"), Ok(Duration::hours(2)));
        assert_eq!(parse_since("1 day 2 hrs"), Ok(Duration::hours(26)));
    }

    #[test]
    fn rejects_what_it_cant_read() {
        for bad in ["", "abc", "30", "h", "2w", "1.5h", "-2h", "2h-", "999999h"] {
            assert!(parse_since(bad).is_err(), "{bad:?}");
        }
        assert!(parse_since("0m").unwrap_err().contains("no time"));
    }

    #[test]
    fn the_window_is_at_most_48_hours() {
        assert_eq!(window(Duration::hours(2)), (Duration::hours(2), false));
        assert_eq!(window(Duration::hours(48)), (Duration::hours(48), false));
        assert_eq!(window(Duration::days(3)), (Duration::hours(48), true));
    }

    #[test]
    fn spans_read_naturally() {
        assert_eq!(describe(Duration::minutes(45)), "45 min");
        assert_eq!(describe(Duration::hours(2)), "2 h");
        assert_eq!(describe(Duration::minutes(90)), "1 h 30 min");
        assert_eq!(describe(Duration::hours(48)), "48 h");
    }

    #[test]
    fn only_messages_inside_the_window_are_selected() {
        // Newest first, as Discord lists them.
        let lines = [said("A", "new", 5), said("B", "edge", 120), said("C", "old", 121)];
        let since = utc(NOW) - Duration::hours(2);
        let picked: Vec<String> = select(&lines, since).into_iter().map(|l| l.text).collect();
        assert_eq!(picked, ["new", "edge"]);
    }

    #[test]
    fn at_most_250_messages_the_newest() {
        let lines: Vec<Line> = (0..300).map(|i| said("A", &format!("m{i}"), i / 10)).collect();
        let picked = select(&lines, utc(NOW) - Duration::hours(48));
        assert_eq!(picked.len(), MAX_MESSAGES);
        assert_eq!(picked.first().unwrap().text, "m0");
    }

    #[test]
    fn fetches_more_only_while_needed() {
        let since = utc(NOW) - Duration::hours(2);
        let inside: Vec<Line> = (0..100).map(|i| said("A", "x", i / 10)).collect();
        assert!(need_more(&inside, true, since), "a full page, all inside the window");
        assert!(!need_more(&inside, false, since), "the channel has no more");
        let mut reached_start = inside.clone();
        reached_start.push(said("A", "x", 121));
        assert!(!need_more(&reached_start, true, since), "past the window's start");
        let enough: Vec<Line> = (0..250).map(|_| said("A", "x", 1)).collect();
        assert!(!need_more(&enough, true, since), "250 already");
        assert!(!need_more(&[], true, since));
    }

    #[test]
    fn the_transcript_is_oldest_first_one_line_each_and_cut() {
        let long = "y".repeat(800);
        let lines = [
            said("Nathan", "see\nyou", 1),
            said("Matt", "  ", 2),
            said("Matt", &long, 3),
        ];
        let transcript = transcript(&lines);
        let rows: Vec<&str> = transcript.lines().collect();
        assert_eq!(rows.len(), 2, "{transcript}");
        assert!(rows[0].starts_with("[Matt]: yyy") && rows[0].ends_with('…'));
        assert_eq!(rows[0].chars().count(), "[Matt]: ".len() + LINE_CHARS);
        assert_eq!(rows[1], "[Nathan]: see you");
    }

    #[test]
    fn the_heading_says_what_it_covers() {
        assert_eq!(
            heading(Duration::hours(2), false, 87),
            "**Summary of the last 2 h (87 messages)**"
        );
        assert_eq!(
            heading(Duration::minutes(30), false, 1),
            "**Summary of the last 30 min (1 message)**"
        );
        assert_eq!(
            heading(Duration::hours(48), false, 250),
            "**Summary of the last 250 messages**"
        );
        assert_eq!(
            heading(Duration::hours(48), true, 12),
            "**Summary of the last 48 h (12 messages)** (summaries reach back 48 h at most)"
        );
    }

    #[test]
    fn the_summarizer_keeps_its_length_rule() {
        assert!(SUMMARIZE_INSTRUCTIONS.contains("under 1,500 characters"));
    }
}
