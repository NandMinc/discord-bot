//! `:3` gets `:3` back (#27). Only a message that is exactly `:3`, never from a bot (so two bots can't loop), and at
//! most once every few seconds per channel, so a chain of `:3`s gets one answer instead of one each.

use std::collections::HashMap;
use std::sync::{LazyLock, Mutex};

use chrono::{DateTime, Duration, Utc};
use poise::serenity_prelude as serenity;

use crate::Data;

/// What the bot answers to, and with.
pub const FACE: &str = ":3";
/// The quiet time per channel after the bot answers.
const COOLDOWN_SECS: i64 = 10;

/// When the bot last answered in each channel.
static LAST: LazyLock<Mutex<HashMap<u64, DateTime<Utc>>>> = LazyLock::new(Default::default);

/// Whether a message is a `:3` (spaces around it are fine, anything else in it isn't).
pub fn is_face(text: &str) -> bool {
    text.trim() == FACE
}

/// Whether the bot may answer in `channel` now; if so, starts that channel's cooldown.
pub fn take_turn(last: &mut HashMap<u64, DateTime<Utc>>, channel: u64, now: DateTime<Utc>) -> bool {
    if last
        .get(&channel)
        .is_some_and(|&at| now - at < Duration::seconds(COOLDOWN_SECS))
    {
        return false;
    }
    last.insert(channel, now);
    true
}

/// Handles a new message: answers a `:3` with a `:3`.
pub async fn on_message(ctx: &serenity::Context, message: &serenity::Message, data: &Data) -> serenity::Result<()> {
    if message.author.bot || !is_face(&message.content) {
        return Ok(());
    }
    // The roles channel deletes every message, so stay out of it, as mentions do.
    if !crate::mentions::answers_in(&data.db, message.channel_id.get()).await {
        return Ok(());
    }
    let channel = message.channel_id.get();
    if !take_turn(&mut LAST.lock().expect("meow lock"), channel, Utc::now()) {
        return Ok(());
    }
    message.channel_id.say(&ctx.http, FACE).await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(seconds: i64) -> DateTime<Utc> {
        "2026-12-16T20:00:00Z".parse::<DateTime<Utc>>().unwrap() + Duration::seconds(seconds)
    }

    #[test]
    fn only_a_plain_face_counts() {
        assert!(is_face(":3"));
        assert!(is_face("  :3\n"));
        for not in [":33", "hi :3", ":3 hi", ": 3", ";3", "", "3"] {
            assert!(!is_face(not), "{not:?}");
        }
    }

    #[test]
    fn one_answer_per_channel_every_ten_seconds() {
        let mut last = HashMap::new();
        assert!(take_turn(&mut last, 1, at(0)));
        assert!(!take_turn(&mut last, 1, at(9)), "still cooling down");
        assert!(take_turn(&mut last, 2, at(9)), "another channel has its own");
        assert!(take_turn(&mut last, 1, at(10)));
    }

    #[test]
    fn a_refused_turn_does_not_restart_the_cooldown() {
        let mut last = HashMap::new();
        assert!(take_turn(&mut last, 1, at(0)));
        assert!(!take_turn(&mut last, 1, at(5)));
        assert!(take_turn(&mut last, 1, at(10)));
    }
}
