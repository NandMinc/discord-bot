//! Call and response: a message that is exactly one of [`REPLIES`]' calls gets its answer (`:3` → `:3`, #27; `hu` or
//! `boo` → `tao!` and `who?` → `xiangling`, #37). Only the whole message counts (any case, spaces around it fine), never
//! from a bot (so two bots can't loop), and each answer at most once every few seconds per channel, so a chain of
//! `:3`s gets one answer instead of one each.

use std::collections::HashMap;
use std::sync::{LazyLock, Mutex};

use chrono::{DateTime, Duration, Utc};
use poise::serenity_prelude as serenity;

use crate::Data;

/// What the bot answers to, and with.
pub const REPLIES: &[(&str, &str)] = &[(":3", ":3"), ("hu", "tao!"), ("boo", "tao!"), ("who?", "xiangling")];
/// The quiet time per channel and answer after the bot answers.
const COOLDOWN_SECS: i64 = 10;

/// When the bot last gave each answer in each channel.
type Last = HashMap<(u64, &'static str), DateTime<Utc>>;
static LAST: LazyLock<Mutex<Last>> = LazyLock::new(Default::default);

/// The answer to a message, if the whole message is a call (spaces around it and case don't matter).
pub fn reply_for(text: &str) -> Option<&'static str> {
    let text = text.trim();
    REPLIES
        .iter()
        .find(|(call, _)| text.eq_ignore_ascii_case(call))
        .map(|&(_, answer)| answer)
}

/// Whether the bot may give `answer` in `channel` now; if so, starts that answer's cooldown there.
pub fn take_turn(last: &mut Last, channel: u64, answer: &'static str, now: DateTime<Utc>) -> bool {
    if last
        .get(&(channel, answer))
        .is_some_and(|&at| now - at < Duration::seconds(COOLDOWN_SECS))
    {
        return false;
    }
    last.insert((channel, answer), now);
    true
}

/// Handles a new message: answers a call.
pub async fn on_message(ctx: &serenity::Context, message: &serenity::Message, data: &Data) -> serenity::Result<()> {
    if message.author.bot {
        return Ok(());
    }
    let Some(answer) = reply_for(&message.content) else {
        return Ok(());
    };
    // The roles channel deletes every message, so stay out of it, as mentions do.
    if !crate::mentions::answers_in(&data.db, message.channel_id.get()).await {
        return Ok(());
    }
    let channel = message.channel_id.get();
    if !take_turn(&mut LAST.lock().expect("meow lock"), channel, answer, Utc::now()) {
        return Ok(());
    }
    message.channel_id.say(&ctx.http, answer).await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(seconds: i64) -> DateTime<Utc> {
        "2026-12-16T20:00:00Z".parse::<DateTime<Utc>>().unwrap() + Duration::seconds(seconds)
    }

    #[test]
    fn each_call_gets_its_answer() {
        assert_eq!(reply_for(":3"), Some(":3"));
        assert_eq!(reply_for("hu"), Some("tao!"));
        assert_eq!(reply_for("boo"), Some("tao!"));
        assert_eq!(reply_for("who?"), Some("xiangling"));
    }

    #[test]
    fn case_and_spaces_around_dont_matter() {
        assert_eq!(reply_for("  HU\n"), Some("tao!"));
        assert_eq!(reply_for("Boo"), Some("tao!"));
        assert_eq!(reply_for(" Who? "), Some("xiangling"));
    }

    #[test]
    fn only_the_whole_message_counts() {
        for not in [
            ":33",
            "hi :3",
            ":3 hi",
            ": 3",
            ";3",
            "",
            "3",
            "hu tao",
            "huh",
            "shu",
            "boo!",
            "booo",
            "boo hoo",
            "who",
            "who?!",
            "who? me",
            "who is it?",
            "hu?",
        ] {
            assert_eq!(reply_for(not), None, "{not:?}");
        }
    }

    #[test]
    fn one_answer_per_channel_every_ten_seconds() {
        let mut last = Last::new();
        assert!(take_turn(&mut last, 1, "tao!", at(0)));
        assert!(!take_turn(&mut last, 1, "tao!", at(9)), "still cooling down");
        assert!(take_turn(&mut last, 2, "tao!", at(9)), "another channel has its own");
        assert!(
            take_turn(&mut last, 1, "xiangling", at(9)),
            "another answer has its own"
        );
        assert!(take_turn(&mut last, 1, "tao!", at(10)));
    }

    #[test]
    fn a_refused_turn_does_not_restart_the_cooldown() {
        let mut last = Last::new();
        assert!(take_turn(&mut last, 1, ":3", at(0)));
        assert!(!take_turn(&mut last, 1, ":3", at(5)));
        assert!(take_turn(&mut last, 1, ":3", at(10)));
    }
}
