//! What the bot does when someone @-mentions it: answer with the AI, in the voice of `personality.md`.
//!
//! Discord always sends the content of messages that mention the bot, so this needs no Message Content intent.
//! A reply to one of the bot's own messages counts as a mention too (when the reply pings), so people can keep
//! talking to it by replying.
//!
//! Every mention comes through `route`, so other features that start with a mention plug in here: `purge` is
//! reserved for #10. The logic is plain functions over text and times, tested without Discord.

use std::collections::HashMap;
use std::sync::Mutex;

use chrono::{DateTime, Duration, Utc};
use poise::serenity_prelude as serenity;

use crate::Data;

/// The AI's personality: plain text, built into the bot. Edit `src/personality.md` and rebuild to change it.
pub const PERSONALITY: &str = include_str!("personality.md");

/// Discord's limit for a message.
const DISCORD_LIMIT: usize = 2000;

/// How long one person waits between questions, so no one uses up everyone's daily quota.
pub const COOLDOWN_SECONDS: i64 = 10;

/// What a mention asks for.
#[derive(Debug, PartialEq, Eq)]
pub enum Route {
    /// A question for the AI, with mentions turned into names.
    Ask(String),
    /// `@bot purge`: moving messages into a thread (#10).
    Purge,
    /// A mention with nothing else.
    Empty,
}

/// Reads a message that mentions the bot. `mentioned` lists the users the message mentions, as (ID, name):
/// the bot's own mention is removed, and anyone else's becomes `@name`, so the AI sees names, not `<@123>`.
pub fn route(content: &str, bot_id: u64, mentioned: &[(u64, String)]) -> Route {
    let mut text = content.to_owned();
    for (id, name) in mentioned {
        let replacement = if *id == bot_id {
            String::new()
        } else {
            format!("@{name}")
        };
        // `<@!id>` is the older form for someone's server nickname.
        text = text
            .replace(&format!("<@!{id}>"), &replacement)
            .replace(&format!("<@{id}>"), &replacement);
    }
    // The bot's mention may be in the text even when Discord didn't list it (it always is, today).
    text = text
        .replace(&format!("<@!{bot_id}>"), "")
        .replace(&format!("<@{bot_id}>"), "");
    let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
    match text.split(' ').next() {
        _ if text.is_empty() => Route::Empty,
        Some(word) if word.eq_ignore_ascii_case("purge") => Route::Purge,
        _ => Route::Ask(text),
    }
}

/// The question as the AI sees it: who asked, so it can answer them by name.
pub fn prompt(asker: &str, question: &str) -> String {
    format!("{asker} says: {question}")
}

/// When each person last asked.
#[derive(Debug, Default)]
pub struct Cooldowns {
    last: Mutex<HashMap<u64, DateTime<Utc>>>,
}

impl Cooldowns {
    /// Lets `user` ask now and starts their cooldown, or returns how many whole seconds they still have to wait.
    pub fn take(&self, user: u64, now: DateTime<Utc>) -> Result<(), i64> {
        let mut last = self.last.lock().expect("cooldown lock");
        if let Some(previous) = last.get(&user) {
            let ready_at = *previous + Duration::seconds(COOLDOWN_SECONDS);
            if now < ready_at {
                // Rounded up, so "wait 0 seconds" never shows.
                return Err(((ready_at - now).num_milliseconds() + 999) / 1000);
            }
        }
        last.insert(user, now);
        Ok(())
    }
}

/// `text` cut to fit one Discord message, ending in "…" when cut.
pub fn fit_discord(text: &str) -> String {
    if text.chars().count() <= DISCORD_LIMIT {
        return text.to_owned();
    }
    let mut cut: String = text.chars().take(DISCORD_LIMIT - 1).collect();
    cut.push('…');
    cut
}

/// Handles a new message: answers it if it mentions the bot.
pub async fn on_message(ctx: &serenity::Context, message: &serenity::Message, data: &Data) -> serenity::Result<()> {
    let bot_id = ctx.cache.current_user().id;
    if message.author.bot || !message.mentions_user_id(bot_id) {
        return Ok(());
    }
    let mentioned: Vec<(u64, String)> = message
        .mentions
        .iter()
        .map(|user| (user.id.get(), user.display_name().to_owned()))
        .collect();
    let now = Utc::now();
    let reply = match route(&message.content, bot_id.get(), &mentioned) {
        // #10 handles purge; until it lands, the mention is ignored.
        Route::Purge => return Ok(()),
        Route::Empty => "Mention me with a message and I'll answer!".to_owned(),
        Route::Ask(question) => match (&data.ai, data.cooldowns.take(message.author.id.get(), now)) {
            (_, Err(seconds)) => format!("Slow down! Ask me again in {seconds} s."),
            (None, _) => "AI isn't set up on this bot: it needs a GEMINI_API_KEY (see .env.example).".to_owned(),
            (Some(ai), Ok(())) => {
                // "Bot is typing…" until the answer is sent; it stops when `typing` is dropped.
                let typing = message.channel_id.start_typing(&ctx.http);
                let answer = ai
                    .ask(PERSONALITY, &prompt(message.author.display_name(), &question), now)
                    .await;
                drop(typing);
                answer
            }
        },
    };
    // A reply to their message. It may ping the asker, but nobody else, whatever the AI writes.
    let reply = serenity::CreateMessage::new()
        .content(fit_discord(&reply))
        .reference_message(message)
        .allowed_mentions(serenity::CreateAllowedMentions::new().replied_user(true));
    message.channel_id.send_message(&ctx.http, reply).await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const BOT: u64 = 111;

    fn utc(s: &str) -> DateTime<Utc> {
        s.parse().unwrap()
    }

    fn bot() -> Vec<(u64, String)> {
        vec![(BOT, "Hu Tao".to_owned())]
    }

    #[test]
    fn the_bots_mention_is_removed_from_the_question() {
        assert_eq!(
            route("<@111> any good co-op games?", BOT, &bot()),
            Route::Ask("any good co-op games?".into())
        );
        assert_eq!(
            route("hey <@!111>, what's up", BOT, &bot()),
            Route::Ask("hey , what's up".into())
        );
    }

    #[test]
    fn other_peoples_mentions_become_names() {
        let mentioned = vec![(BOT, "Hu Tao".to_owned()), (222, "Nathan".to_owned())];
        assert_eq!(
            route("<@111> roast <@222>", BOT, &mentioned),
            Route::Ask("roast @Nathan".into())
        );
    }

    #[test]
    fn a_reply_to_the_bot_without_its_mention_in_the_text_is_a_question() {
        assert_eq!(route("tell me more", BOT, &bot()), Route::Ask("tell me more".into()));
    }

    #[test]
    fn purge_is_left_for_the_purge_feature() {
        assert_eq!(route("<@111> purge", BOT, &bot()), Route::Purge);
        assert_eq!(route("<@111>   PURGE please", BOT, &bot()), Route::Purge);
        // Only as the first word.
        assert_eq!(
            route("<@111> should I purge my backlog?", BOT, &bot()),
            Route::Ask("should I purge my backlog?".into())
        );
    }

    #[test]
    fn a_bare_mention_is_empty() {
        assert_eq!(route("<@111>", BOT, &bot()), Route::Empty);
        assert_eq!(route("  <@111> \n ", BOT, &bot()), Route::Empty);
    }

    #[test]
    fn the_ai_is_told_who_is_asking() {
        assert_eq!(prompt("Matt", "hi"), "Matt says: hi");
    }

    #[test]
    fn each_person_waits_10_seconds_between_questions() {
        let cooldowns = Cooldowns::default();
        assert_eq!(cooldowns.take(1, utc("2026-12-16T20:00:00Z")), Ok(()));
        assert_eq!(cooldowns.take(1, utc("2026-12-16T20:00:03Z")), Err(7));
        assert_eq!(cooldowns.take(1, utc("2026-12-16T20:00:09.500Z")), Err(1));
        assert_eq!(cooldowns.take(1, utc("2026-12-16T20:00:10Z")), Ok(()));
    }

    #[test]
    fn cooldowns_are_per_person() {
        let cooldowns = Cooldowns::default();
        assert_eq!(cooldowns.take(1, utc("2026-12-16T20:00:00Z")), Ok(()));
        assert_eq!(cooldowns.take(2, utc("2026-12-16T20:00:01Z")), Ok(()));
    }

    #[test]
    fn a_refused_question_does_not_restart_the_wait() {
        let cooldowns = Cooldowns::default();
        cooldowns.take(1, utc("2026-12-16T20:00:00Z")).unwrap();
        assert!(cooldowns.take(1, utc("2026-12-16T20:00:05Z")).is_err());
        assert_eq!(cooldowns.take(1, utc("2026-12-16T20:00:10Z")), Ok(()));
    }

    #[test]
    fn long_answers_fit_one_message() {
        let reply = fit_discord(&"é".repeat(5000));
        assert_eq!(reply.chars().count(), DISCORD_LIMIT);
        assert!(reply.ends_with('…'));
        assert_eq!(fit_discord("short"), "short");
    }

    #[test]
    fn the_personality_keeps_answers_short_enough() {
        assert!(
            PERSONALITY.contains("under 1,500 characters"),
            "personality.md must keep the length rule"
        );
    }
}
