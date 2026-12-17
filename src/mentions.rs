//! What the bot does when someone @-mentions it: answer with the AI, in the voice of `personality.txt`.
//!
//! A reply to one of the bot's own messages counts as a mention too (when the reply pings), so people can keep
//! talking to it by replying. For context, the AI also sees the channel's recent messages; reading those needs the
//! Message Content intent (turned on in the developer portal).
//!
//! Every mention comes through `route`, so other features that start with a mention plug in here: `purge` is
//! reserved for #10. The logic is plain functions over text and times, tested without Discord.

use std::collections::HashMap;
use std::sync::Mutex;

use chrono::{DateTime, Duration, Utc};
use poise::serenity_prelude as serenity;

use crate::Data;
use crate::db::Db;

/// The AI's personality: plain text, built into the bot. Edit `src/personality.txt` and rebuild to change it.
pub const PERSONALITY: &str = include_str!("personality.txt");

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

/// How many earlier messages the AI sees with a question.
pub const CONTEXT_MESSAGES: u8 = 15;
/// Older messages than this are left out: an hour-old conversation is likely a different one.
pub const CONTEXT_MAX_AGE_MINUTES: i64 = 60;
/// Each earlier message is cut to this many characters, so one long paste can't crowd out the rest.
const CONTEXT_LINE_CHARS: usize = 300;

/// An earlier message in the channel.
#[derive(Debug, Clone)]
pub struct Line {
    pub author: String,
    /// Written by this bot: shown to the AI as "you".
    pub from_me: bool,
    /// Its text, mentions already turned into names.
    pub text: String,
    pub at: DateTime<Utc>,
}

/// Turns `<@id>` and `<@!id>` into `@name` for each mentioned user.
pub fn names_for_mentions(content: &str, mentioned: &[(u64, String)]) -> String {
    let mut text = content.to_owned();
    for (id, name) in mentioned {
        let name = format!("@{name}");
        text = text
            .replace(&format!("<@!{id}>"), &name)
            .replace(&format!("<@{id}>"), &name);
    }
    text
}

/// What the AI is sent: the channel's recent messages (`history`, newest first, as Discord lists them), then who
/// is asking and what. Messages older than [`CONTEXT_MAX_AGE_MINUTES`] or empty are left out.
pub fn prompt(history: &[Line], asker: &str, question: &str, now: DateTime<Utc>) -> String {
    let oldest = now - Duration::minutes(CONTEXT_MAX_AGE_MINUTES);
    let lines: Vec<String> = history
        .iter()
        .take_while(|line| line.at >= oldest)
        .filter(|line| !line.text.trim().is_empty())
        .map(|line| {
            let who = if line.from_me { "you" } else { line.author.as_str() };
            let text = line.text.split_whitespace().collect::<Vec<_>>().join(" ");
            format!("[{who}]: {}", shorten(&text, CONTEXT_LINE_CHARS))
        })
        .collect();
    let question = format!("{asker} says to you: {question}");
    if lines.is_empty() {
        return question;
    }
    let earlier: Vec<&str> = lines.iter().rev().map(String::as_str).collect();
    format!(
        "Recent messages in this channel, oldest first. They're context: answer only the last message.\n{}\n\n{question}",
        earlier.join("\n")
    )
}

/// `text` cut to at most `max` characters, ending in "…" when cut.
pub fn shorten(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        return text.to_owned();
    }
    let mut cut: String = text.chars().take(max - 1).collect();
    cut.push('…');
    cut
}

/// A Discord message as a line of text for the AI (also used by `/summarize`).
pub fn line(message: &serenity::Message, bot_id: serenity::UserId) -> Line {
    let mentioned: Vec<(u64, String)> = message
        .mentions
        .iter()
        .map(|user| (user.id.get(), user.display_name().to_owned()))
        .collect();
    let mut text = names_for_mentions(&message.content, &mentioned);
    if text.trim().is_empty() && !message.attachments.is_empty() {
        text = "[an attachment]".to_owned();
    }
    Line {
        author: message.author.display_name().to_owned(),
        from_me: message.author.id == bot_id,
        text,
        at: DateTime::from_timestamp(message.timestamp.unix_timestamp(), 0).unwrap_or_default(),
    }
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
    shorten(text, DISCORD_LIMIT)
}

/// Whether the bot answers mentions in this channel: everywhere but a roles channel, where the roles feature
/// deletes every message (#8), so a reply would point at a message that's gone. If the lookup fails, it answers.
pub async fn answers_in(db: &Db, channel: u64) -> bool {
    match db.call(move |c| crate::roles::is_roles_channel(c, channel)).await {
        Ok(is_roles) => !is_roles,
        Err(e) => {
            eprintln!("Couldn't check for a roles channel: {e}");
            true
        }
    }
}

/// Handles a new message: answers it if it mentions the bot.
pub async fn on_message(ctx: &serenity::Context, message: &serenity::Message, data: &Data) -> serenity::Result<()> {
    let bot_id = ctx.cache.current_user().id;
    if message.author.bot || !message.mentions_user_id(bot_id) {
        return Ok(());
    }
    if !answers_in(&data.db, message.channel_id.get()).await {
        return Ok(());
    }
    let mentioned: Vec<(u64, String)> = message
        .mentions
        .iter()
        .map(|user| (user.id.get(), user.display_name().to_owned()))
        .collect();
    let now = Utc::now();
    let reply = match route(&message.content, bot_id.get(), &mentioned) {
        Route::Purge => {
            if let Err(e) = crate::purge::discord::on_mention(ctx, message).await {
                eprintln!("purge: {e}");
            }
            return Ok(());
        }
        Route::Empty => "Mention me with a message and I'll answer!".to_owned(),
        Route::Ask(question) => match (&data.ai, data.cooldowns.take(message.author.id.get(), now)) {
            (_, Err(seconds)) => format!("Slow down! Ask me again in {seconds} s."),
            (None, _) => "AI isn't set up on this bot: it needs a GEMINI_API_KEY (see .env.example).".to_owned(),
            (Some(ai), Ok(())) => {
                // "Bot is typing…" until the answer is sent; it stops when `typing` is dropped.
                let typing = message.channel_id.start_typing(&ctx.http);
                // Context: the messages just before this one. Without them (no permission to read history, or
                // Discord unreachable) the bot still answers the question on its own.
                let earlier = serenity::GetMessages::new().before(message.id).limit(CONTEXT_MESSAGES);
                let history: Vec<Line> = match message.channel_id.messages(&ctx.http, earlier).await {
                    Ok(messages) => messages.iter().map(|m| line(m, bot_id)).collect(),
                    Err(e) => {
                        eprintln!("Couldn't read the channel's recent messages: {e}");
                        Vec::new()
                    }
                };
                let prompt = prompt(&history, message.author.display_name(), &question, now);
                let answer = ai.ask(PERSONALITY, &prompt, now).await;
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
        assert_eq!(prompt(&[], "Matt", "hi", utc(NOW)), "Matt says to you: hi");
    }

    const NOW: &str = "2026-12-16T20:00:00Z";

    fn said(author: &str, text: &str, at: &str) -> Line {
        Line {
            author: author.into(),
            from_me: author == "Hu Tao",
            text: text.into(),
            at: utc(at),
        }
    }

    #[test]
    fn earlier_messages_come_first_oldest_first_with_the_bot_as_you() {
        // Discord lists the newest first.
        let history = [
            said("Hu Tao", "Oya? A client!", "2026-12-16T19:59:00Z"),
            said("Nathan", "I liked Portal 2", "2026-12-16T19:58:00Z"),
        ];
        assert_eq!(
            prompt(&history, "Matt", "what should we play?", utc(NOW)),
            "Recent messages in this channel, oldest first. They're context: answer only the last message.\n\
             [Nathan]: I liked Portal 2\n[you]: Oya? A client!\n\nMatt says to you: what should we play?"
        );
    }

    #[test]
    fn messages_older_than_an_hour_are_left_out() {
        let history = [
            said("Nathan", "recent", "2026-12-16T19:00:00Z"),
            said("Nathan", "old", "2026-12-16T18:59:59Z"),
            said("Nathan", "older but after a gap", "2026-12-16T10:00:00Z"),
        ];
        let got = prompt(&history, "Matt", "q", utc(NOW));
        assert!(got.contains("[Nathan]: recent"), "{got}");
        assert!(!got.contains("[Nathan]: old"), "{got}");
        assert!(!got.contains("after a gap"), "{got}");
    }

    #[test]
    fn empty_messages_are_skipped_and_long_ones_cut() {
        let long = "x".repeat(1000);
        let history = [
            said("Nathan", "  ", "2026-12-16T19:59:00Z"),
            said("Nathan", &long, "2026-12-16T19:58:00Z"),
        ];
        let got = prompt(&history, "Matt", "q", utc(NOW));
        assert!(!got.contains("[Nathan]: \n"), "{got}");
        let cut = got.lines().find(|l| l.starts_with("[Nathan]")).unwrap();
        assert_eq!(cut.chars().count(), "[Nathan]: ".len() + CONTEXT_LINE_CHARS);
        assert!(cut.ends_with('…'));
    }

    #[test]
    fn a_multi_line_message_stays_on_its_line() {
        let history = [said("Nathan", "one\ntwo", "2026-12-16T19:59:00Z")];
        assert!(prompt(&history, "Matt", "q", utc(NOW)).contains("[Nathan]: one two\n"));
    }

    #[test]
    fn mentions_in_earlier_messages_become_names() {
        let mentioned = vec![(222, "Nathan".to_owned()), (111, "Hu Tao".to_owned())];
        assert_eq!(
            names_for_mentions("<@222> ask <@!111>", &mentioned),
            "@Nathan ask @Hu Tao"
        );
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

    #[tokio::test]
    async fn no_answers_in_the_roles_channel() {
        let db = Db::in_memory();
        db.call(|c| crate::roles::set_channel(c, 1, 500)).await.unwrap();
        assert!(!answers_in(&db, 500).await, "the roles channel");
        assert!(answers_in(&db, 501).await, "any other channel");
    }

    #[tokio::test]
    async fn answers_everywhere_when_there_is_no_roles_channel() {
        assert!(answers_in(&Db::in_memory(), 500).await);
    }

    #[test]
    fn the_personality_keeps_answers_short_enough() {
        assert!(
            PERSONALITY.contains("under 1,500 characters"),
            "personality.txt must keep the length rule"
        );
    }
}
