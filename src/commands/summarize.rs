//! `/summarize`: an AI summary of what was said in this channel recently, shown only to the person who asked
//! (others shouldn't see who used it). At most 48 hours and 250 messages, whichever comes first (Nathan, #11).
//!
//! The rules (reading "how far back", the caps, the transcript) are plain functions, tested with fixed times.

use chrono::{DateTime, Duration, FixedOffset, NaiveTime, Utc};
use poise::CreateReply;
use poise::serenity_prelude as serenity;

use crate::mentions::{self, Line};
use crate::{Context, Error};

/// The furthest back a summary reaches.
pub const MAX_HOURS: i64 = 48;
/// The most messages a summary covers (the newest ones).
pub const MAX_MESSAGES: usize = 250;
/// Discord returns at most 100 messages a call.
const PAGE: u8 = 100;
/// Each message is cut to this many characters, so one long paste can't crowd out the rest.
const LINE_CHARS: usize = 500;

/// Clock times are BC time, where everyone here lives: UTC-7 all year since 2026. Discord doesn't say where someone is.
const ZONE_HOURS: i32 = -7;

/// The model's instructions: a plain summarizer, not the bot's personality.
pub const SUMMARIZE_INSTRUCTIONS: &str = "You summarize Discord conversations for someone catching up on what \
they missed. You get the messages oldest first, as [name]: text. Write a short summary: a few bullet points \
grouped by topic, saying who said or decided what by name. Mention plans, decisions, questions left open and \
links worth seeing. Don't invent anything that isn't in the messages, and don't add commentary. If little \
happened, say so in a sentence. Keep it under 1,500 characters. Write names plainly, without @.";

/// How far back to go.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Since {
    pub span: Duration,
    /// Asked for as a time on the clock, so the answer says "since 5 pm" rather than "the last 3 h 12 min".
    pub clock: bool,
}

/// Reads `since`: an amount ([`parse_amount`]) or a time ([`parse_clock`]). The error is the message for the user.
pub fn parse_since(text: &str, now: DateTime<Utc>) -> Result<Since, String> {
    match parse_clock(text, now) {
        Some(span) => Ok(Since { span, clock: true }),
        None => parse_amount(text).map(|span| Since { span, clock: false }),
    }
}

/// Reads a time in BC: `5pm`, `5:30 p.m.`, `17:00`, `noon`, `midnight`, `today`, `yesterday 5pm`. It's the last time the
/// clock said that, so `11pm` in the morning is yesterday's. Without am or pm it's the 24-hour clock.
fn parse_clock(text: &str, now: DateTime<Utc>) -> Option<Duration> {
    let text: String = text
        .to_lowercase()
        .chars()
        .filter(|c| !c.is_whitespace() && *c != '.')
        .collect();
    let text = text.strip_prefix("since").unwrap_or(&text);
    let (text, yesterday) = match text.strip_prefix("yesterday") {
        Some(rest) => (rest, true),
        None => (text, false),
    };
    let text = text.strip_prefix("at").unwrap_or(text);
    let time = match text {
        "" if yesterday => NaiveTime::MIN,
        "today" | "midnight" | "12midnight" => NaiveTime::MIN,
        "noon" | "midday" | "12noon" => NaiveTime::from_hms_opt(12, 0, 0)?,
        _ => time_of_day(text)?,
    };
    let here = now.with_timezone(&FixedOffset::east_opt(ZONE_HOURS * 3600)?);
    let days = i64::from(yesterday || time > here.time());
    Some(here.naive_local() - (here.date_naive() - Duration::days(days)).and_time(time))
}

/// `5pm`, `5:30pm`, `17:00`. A bare `17` could be anything.
fn time_of_day(text: &str) -> Option<NaiveTime> {
    let half = |ends: [&str; 2]| ends.iter().find_map(|end| text.strip_suffix(end));
    let (digits, twelve) = match (half(["am", "a"]), half(["pm", "p"])) {
        (Some(rest), _) => (rest, Some(0)),
        (_, Some(rest)) => (rest, Some(12)),
        _ => (text, None),
    };
    let (hour, minute) = match digits.split_once(':') {
        Some((hour, minute)) if minute.len() == 2 => (hour, minute),
        None if twelve.is_some() => (digits, "0"),
        _ => return None,
    };
    let number = |s: &str| s.bytes().all(|b| b.is_ascii_digit()).then(|| s.parse::<u32>().ok())?;
    let (hour, minute) = (number(hour)?, number(minute)?);
    let hour = match twelve {
        Some(later) if (1..=12).contains(&hour) => hour % 12 + later,
        Some(_) => return None,
        None => hour,
    };
    NaiveTime::from_hms_opt(hour, minute, 0)
}

/// Reads an amount: a number and a unit, or several (`30m`, `2h`, `1d`, `1h30m`, `90 min`, `2 hours`).
/// The error is the message for the user.
fn parse_amount(text: &str) -> Result<Duration, String> {
    let usage = "Say how far back, like `30m`, `2h` or `1d`, or since when, like `5pm` or `yesterday 5pm`.";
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

/// The window actually summarized: what was asked for, at most [`MAX_HOURS`]. True when it was cut down. Without `asked`
/// it's all of it: far enough to find the asker's last message ([`catch_up`]), and if that's further back, they've been
/// away and want everything there is.
pub fn window(asked: Option<Duration>) -> (Duration, bool) {
    let max = Duration::hours(MAX_HOURS);
    let asked = asked.unwrap_or(max);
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

/// What was said after the asker's own last message, from `lines` (newest first; `mine`: where that message is). `None` if
/// that message is out of a summary's reach.
pub fn catch_up(lines: &[Line], mine: Option<usize>, now: DateTime<Utc>) -> Option<Vec<Line>> {
    let mine = mine.filter(|&i| i <= MAX_MESSAGES && lines[i].at >= now - Duration::hours(MAX_HOURS))?;
    Some(lines[..mine].to_vec())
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

/// The heading above the summary: what it covers (`covered`, or the most messages there can be).
pub fn heading(covered: &str, capped_time: bool, count: usize) -> String {
    let what = if count >= MAX_MESSAGES {
        format!("the last {MAX_MESSAGES} messages")
    } else {
        format!("{covered} ({count} message{})", if count == 1 { "" } else { "s" })
    };
    let note = if capped_time {
        " (summaries reach back 48 h at most)"
    } else {
        ""
    };
    format!("**Summary of {what}**{note}")
}

/// "the last 2 h", or "everything since 5:00 PM" if they asked by the clock (`clock`: when it starts). Discord shows that
/// in each reader's own time zone.
fn covered(span: Duration, clock: Option<DateTime<Utc>>) -> String {
    match clock {
        Some(start) => format!("everything since <t:{}:t>", start.timestamp()),
        None => format!("the last {}", describe(span)),
    }
}

/// Summarize this channel's recent messages (only you see it)
#[poise::command(slash_command, user_cooldown = 30)]
pub async fn summarize(
    ctx: Context<'_>,
    #[description = "How far back (30m, 2h, 1d) or since when (5pm, yesterday 5pm). Default: your last message"]
    #[max_length = 30]
    since: Option<String>,
) -> Result<(), Error> {
    let now = Utc::now();
    let asked = since.as_deref().map(|since| parse_since(since, now)).transpose();
    let text = match asked {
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

/// Reads the channel's history back to the window's start (without `asked`, back to the asker's own last message) and returns the summary, or why there isn't one.
async fn summarize_channel(ctx: Context<'_>, asked: Option<Since>, now: DateTime<Utc>) -> String {
    let Some(ai) = &ctx.data().ai else {
        return "AI isn't set up on this bot: it needs a GEMINI_API_KEY (see .env.example).".into();
    };
    let (span, capped_time) = window(asked.map(|asked| asked.span));
    let since = now - span;
    let clock = (asked.is_some_and(|asked| asked.clock) && !capped_time).then_some(since);
    let mut mine = None;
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
        if asked.is_none() && mine.is_none() {
            let author = ctx.author().id;
            mine = batch
                .iter()
                .position(|m| m.author.id == author)
                .map(|i| lines.len() + i);
        }
        lines.extend(batch.iter().map(|m| mentions::line(m, bot_id)));
        if mine.is_some() || !need_more(&lines, full, since) {
            break;
        }
    }

    let (selected, covered) = match catch_up(&lines, mine, now) {
        Some(missed) if missed.is_empty() => {
            return "Nothing was said here since your last message. To go further back, say how far, like `2h` or `5pm`."
                .into();
        }
        Some(missed) => {
            let last = lines[missed.len()].at.timestamp();
            (missed, format!("everything since your last message, <t:{last}:R>"))
        }
        None => (select(&lines, since), covered(span, clock)),
    };
    if selected.is_empty() {
        return match clock {
            Some(start) => format!("Nothing was said here since <t:{}:t>.", start.timestamp()),
            None => format!("Nothing was said here in the last {}.", describe(span)),
        };
    }
    match ai.try_ask(SUMMARIZE_INSTRUCTIONS, &transcript(&selected), now).await {
        Ok(summary) => format!("{}\n{summary}", heading(&covered, capped_time, selected.len())),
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

    fn amount(text: &str) -> Result<Duration, String> {
        parse_since(text, utc(NOW)).map(|since| since.span)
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
        assert_eq!(amount("30m"), Ok(Duration::minutes(30)));
        assert_eq!(amount("2h"), Ok(Duration::hours(2)));
        assert_eq!(amount("1d"), Ok(Duration::days(1)));
        assert_eq!(amount("1h30m"), Ok(Duration::minutes(90)));
        assert_eq!(amount(" 90 MIN "), Ok(Duration::minutes(90)));
        assert_eq!(amount("2 hours"), Ok(Duration::hours(2)));
        assert_eq!(amount("1 day 2 hrs"), Ok(Duration::hours(26)));
    }

    #[test]
    fn reads_a_time_on_the_clock_in_bc() {
        // 20:00 UTC is 13:00 in BC.
        let ago = |text: &str| {
            let since = parse_since(text, utc(NOW)).unwrap_or_else(|e| panic!("{text}: {e}"));
            assert!(since.clock, "{text}");
            since.span.num_minutes()
        };
        for text in ["11am", "11 AM", "11:00", "11:00 a.m.", "since 11am", "11a"] {
            assert_eq!(ago(text), 120, "{text}");
        }
        assert_eq!(ago("11:30am"), 90);
        assert_eq!(ago("noon"), 60);
        assert_eq!(ago("12pm"), 60);
        assert_eq!(ago("1pm"), 0);
        assert_eq!(ago("12am"), 13 * 60);
        assert_eq!((ago("midnight"), ago("today")), (13 * 60, 13 * 60));
        // Not yet today: yesterday's.
        assert_eq!((ago("5pm"), ago("17:00")), (20 * 60, 20 * 60));
        assert_eq!(ago("yesterday 11am"), 26 * 60);
        assert_eq!(ago("yesterday at 5pm"), 20 * 60);
        assert_eq!(ago("yesterday"), 37 * 60);
        // After midnight in UTC it's still the same evening in BC.
        let evening = parse_since("5pm", utc("2026-12-17T03:00:00Z")).unwrap();
        assert_eq!(evening.span, Duration::hours(3));
    }

    #[test]
    fn rejects_what_it_cant_read() {
        for bad in [
            "", "abc", "30", "h", "2w", "1.5h", "-2h", "2h-", "999999h", "13pm", "0am", "25:00", "5:3pm", "5:60", "pm",
            "17",
        ] {
            assert!(amount(bad).is_err(), "{bad:?}");
        }
        assert!(amount("0m").unwrap_err().contains("no time"));
    }

    #[test]
    fn the_window_is_at_most_48_hours() {
        assert_eq!(window(Some(Duration::hours(2))), (Duration::hours(2), false));
        assert_eq!(window(Some(Duration::hours(48))), (Duration::hours(48), false));
        assert_eq!(window(Some(Duration::days(3))), (Duration::hours(48), true));
        assert_eq!(
            window(None),
            (Duration::hours(48), false),
            "away for long: all there is"
        );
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
    fn a_summary_can_start_at_the_askers_last_message() {
        let now = utc(NOW);
        let lines = [
            said("A", "new", 5),
            said("B", "newer", 130),
            said("Me", "bye", 200),
            said("C", "old", 201),
        ];
        let missed = |mine| catch_up(&lines, mine, now).map(|l| l.into_iter().map(|l| l.text).collect::<Vec<_>>());
        assert_eq!(
            missed(Some(2)).unwrap(),
            ["new", "newer"],
            "not their own, nor what came before"
        );
        assert_eq!(missed(Some(0)).unwrap(), [""; 0]);
        assert_eq!(missed(None), None);
        let at = |minutes| [said("A", "new", 5), said("Me", "bye", minutes)];
        assert!(catch_up(&at(48 * 60), Some(1), now).is_some());
        assert!(catch_up(&at(48 * 60 + 1), Some(1), now).is_none(), "over 48 hours ago");
        let many: Vec<Line> = (0..300).map(|_| said("A", "x", 1)).collect();
        assert_eq!(catch_up(&many, Some(250), now).unwrap().len(), MAX_MESSAGES);
        assert!(catch_up(&many, Some(251), now).is_none(), "over 250 messages ago");
    }

    #[test]
    fn the_heading_says_what_it_covers() {
        let start = utc(NOW);
        assert_eq!(
            heading(&covered(Duration::hours(2), Some(start)), false, 87),
            format!(
                "**Summary of everything since <t:{}:t> (87 messages)**",
                start.timestamp()
            )
        );
        assert_eq!(
            heading(&covered(Duration::hours(2), None), false, 87),
            "**Summary of the last 2 h (87 messages)**"
        );
        assert_eq!(
            heading(&covered(Duration::minutes(30), None), false, 1),
            "**Summary of the last 30 min (1 message)**"
        );
        assert_eq!(
            heading(&covered(Duration::hours(48), None), false, 250),
            "**Summary of the last 250 messages**"
        );
        assert_eq!(
            heading(&covered(Duration::hours(48), None), true, 12),
            "**Summary of the last 48 h (12 messages)** (summaries reach back 48 h at most)"
        );
    }

    #[test]
    fn the_summarizer_keeps_its_length_rule() {
        assert!(SUMMARIZE_INSTRUCTIONS.contains("under 1,500 characters"));
    }
}
