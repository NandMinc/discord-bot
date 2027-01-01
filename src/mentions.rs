//! What the bot does when someone @-mentions it: answer with the AI, in the voice of `personality.txt`.
//!
//! A reply to one of the bot's own messages counts as a mention too (when the reply pings), so people can keep
//! talking to it by replying. For context, the AI also sees the channel's recent messages; reading those needs the
//! Message Content intent (turned on in the developer portal).
//!
//! Two exceptions for links (#49): a reply to one of the bot's own link posts (the fxtwitter and other fixer links)
//! is people talking about the post, not to the bot, so it's answered only if they @-mention the bot in the text.
//! And when a question carries links, or replies to a message that does, the bot reads those posts first (X through
//! fxtwitter's API, the other sites through their fixer's preview) and gives the AI what they say.
//!
//! In a server she also remembers people (`src/memory/`).
//!
//! Every mention comes through `route`, so other features that start with a mention plug in here: `purge` is
//! reserved for #10. The logic is plain functions over text and times, tested without Discord.

use std::collections::{HashMap, VecDeque};
use std::sync::Mutex;

use chrono::{DateTime, Duration, Utc};
use poise::serenity_prelude as serenity;

use crate::ai::quota::pacific_date;
use crate::db::Db;
use crate::memory::{self, Memory};
use crate::music::{player, wish};
use crate::{Data, ai, banter, draw, images, pictures, pings, search, whitelist};

/// The AI's personality: plain text, built into the bot. Edit `src/personality.txt` and rebuild to change it.
pub const PERSONALITY: &str = include_str!("personality.txt");

/// Discord's limit for a message.
const DISCORD_LIMIT: usize = 2000;

/// How many questions one person may ask within `BURST_WINDOW_SECONDS`, so no one uses up everyone's daily quota.
/// Generous on purpose: quick follow-ups are normal, and only someone asking over and over gets "Slow down!" (#69).
pub const BURST_QUESTIONS: usize = 5;
/// The window `BURST_QUESTIONS` counts over.
pub const BURST_WINDOW_SECONDS: i64 = 60;

/// Who wrote a message, as far as answering goes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum From {
    Person,
    /// Another bot.
    Bot,
    /// This bot itself, or a webhook: purge's copies of old messages are posted through one.
    Nobody,
}

/// Whether to answer a message at all. `pings`: it mentions the bot, by a reply too. `names`: the mention is in its text.
/// Bots must name it: many reply to things by themselves, and a reply pings.
pub fn hears(from: From, pings: bool, names: bool) -> bool {
    match from {
        From::Person => pings,
        From::Bot => pings && names,
        From::Nobody => false,
    }
}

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

/// A linked post the bot can read for the AI.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Link {
    /// An X post, by number.
    X(u64),
    /// A post on another site, as its fixer's link (`src/embeds/`).
    Page(String),
}

impl Link {
    /// A link to show the AI when the post couldn't be read.
    fn url(&self) -> String {
        match self {
            Link::X(id) => format!("https://x.com/i/status/{id}"),
            Link::Page(link) => link.clone(),
        }
    }
}

/// At most this many linked posts are read for one question.
pub const MAX_READ_LINKS: usize = 4;
/// Each post's text is cut to this many characters.
const LINK_CHARS: usize = 700;

/// Whether `text` is one of the bot's link posts: nothing but fixed links (fxtwitter or another fixer), one a line.
pub fn is_link_post(text: &str) -> bool {
    let x = format!("https://{}/", crate::x::FIXER);
    let mut lines = text.lines().map(str::trim).filter(|l| !l.is_empty()).peekable();
    lines.peek().is_some() && lines.all(|l| l.starts_with(&x) || crate::embeds::site(l).is_some())
}

/// Whether to stay quiet about a message that pings the bot only because it replies to the bot's link post
/// or its pictures from the web (`replied_to`: the author and text of the message it replies to; `pictures`: whether that
/// shows such pictures). Naming the bot in the text still gets an answer.
pub fn ignores_reply(content: &str, bot_id: u64, replied_to: Option<(u64, &str)>, pictures: bool) -> bool {
    let Some((author, text)) = replied_to else {
        return false;
    };
    author == bot_id && (pictures || is_link_post(text)) && !names(content, bot_id)
}

/// Whether a text @-mentions the bot.
fn names(content: &str, bot_id: u64) -> bool {
    content.contains(&format!("<@{bot_id}>")) || content.contains(&format!("<@!{bot_id}>"))
}

/// The posts linked in a question and in the message it replies to, in that order, without repeats, at most
/// [`MAX_READ_LINKS`]. Links inside `||spoilers||` are left out; links already fixed (the bot's own posts) count.
pub fn links_for(content: &str, replied_to: Option<&str>) -> Vec<Link> {
    let mut links = Vec::new();
    for text in std::iter::once(content).chain(replied_to) {
        let text = text.replace(&format!("https://{}/", crate::x::FIXER), "https://x.com/");
        let found = crate::x::find_posts(&text).into_iter().map(|post| Link::X(post.id));
        let pages = text
            .split("||")
            .step_by(2)
            .flat_map(str::split_whitespace)
            .filter_map(|word| {
                crate::embeds::fix_link(word)
                    .or_else(|| crate::embeds::site(word).map(|_| word.to_owned()))
                    .map(Link::Page)
            });
        for link in found.chain(pages) {
            if !links.contains(&link) {
                links.push(link);
            }
        }
    }
    links.truncate(MAX_READ_LINKS);
    links
}

/// A bare mention with links or pictures (say, in reply to someone's post) asks what she thinks of them.
pub fn with_bare_mention(route: Route, has_something: bool) -> Route {
    match route {
        Route::Empty if has_something => Route::Ask("What do you think of this?".to_owned()),
        route => route,
    }
}

/// `prompt` with what the linked posts say (`read`: each link and its description, `None` if it couldn't be read).
pub fn with_links(prompt: String, read: &[(Link, Option<String>)]) -> String {
    if read.is_empty() {
        return prompt;
    }
    let lines: Vec<String> = read
        .iter()
        .map(|(link, what)| match what {
            Some(what) => format!(
                "- {}",
                shorten(&what.split_whitespace().collect::<Vec<_>>().join(" "), LINK_CHARS)
            ),
            None => format!(
                "- {} (couldn't be read: deleted, private, or the site is down)",
                link.url()
            ),
        })
        .collect();
    format!(
        "{prompt}\n\nThe posts they linked, as far as you could read them. You can't watch the videos or see the \
         pictures in those posts, so go by this, and never make up what a post shows:\n{}",
        lines.join("\n")
    )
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

/// When each person asked their recent questions (at most `BURST_QUESTIONS` kept each).
#[derive(Debug, Default)]
pub struct Cooldowns {
    asked: Mutex<HashMap<u64, VecDeque<DateTime<Utc>>>>,
}

impl Cooldowns {
    /// Lets `user` ask now and counts the question, or returns how many whole seconds until they may ask again.
    /// A refused question isn't counted.
    pub fn take(&self, user: u64, now: DateTime<Utc>) -> Result<(), i64> {
        let window = Duration::seconds(BURST_WINDOW_SECONDS);
        let mut asked = self.asked.lock().expect("cooldown lock");
        let times = asked.entry(user).or_default();
        while times.front().is_some_and(|&at| now - at >= window) {
            times.pop_front();
        }
        if times.len() >= BURST_QUESTIONS {
            let ready_at = times[0] + window;
            // Rounded up, so "wait 0 seconds" never shows.
            return Err(((ready_at - now).num_milliseconds() + 999) / 1000);
        }
        times.push_back(now);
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
    let from = match message.author.bot {
        _ if message.webhook_id.is_some() || message.author.id == bot_id => From::Nobody,
        true => From::Bot,
        false => From::Person,
    };
    let named = names(&message.content, bot_id.get());
    if !hears(from, message.mentions_user_id(bot_id), named) {
        return Ok(());
    }
    let from_bot = from == From::Bot;
    let replied = message.referenced_message.as_deref();
    let replied_to = replied.map(|m| (m.author.id.get(), m.content.as_str()));
    // The picture from the web that's showing in the message they reply to (src/images/).
    let web_picture = replied.and_then(images::discord::showing);
    if ignores_reply(&message.content, bot_id.get(), replied_to, web_picture.is_some()) {
        return Ok(());
    }
    if !answers_in(&data.db, message.channel_id.get()).await {
        return Ok(());
    }
    let links = links_for(&message.content, replied.map(|m| m.content.as_str()));
    let own_pictures = pictures::links(&message.attachments);
    let mut replied_pictures = replied.map(|m| pictures::links(&m.attachments)).unwrap_or_default();
    if replied.is_some_and(|m| m.author.id == bot_id) {
        replied_pictures.extend(web_picture.and_then(pictures::embedded));
    }
    let has_something = !(links.is_empty() && own_pictures.is_empty() && replied_pictures.is_empty());
    let mentioned: Vec<(u64, String)> = message
        .mentions
        .iter()
        .map(|user| (user.id.get(), user.display_name().to_owned()))
        .collect();
    let now = Utc::now();
    let channel = message.channel_id.get();
    // A person set the other bot off if its message answers one of theirs.
    let fresh = replied.is_some_and(|m| !m.author.bot);
    let turn = match from_bot {
        true => match data.exchanges.answer(channel, fresh, now) {
            Some(turn) => turn,
            None => return Ok(()), // she's said enough
        },
        false => 0,
    };
    let route = with_bare_mention(route(&message.content, bot_id.get(), &mentioned), has_something);
    // "Forget everything about me" is done here, not by the AI, so it works even when the AI is out of usage.
    if let (Route::Ask(question), Some(guild)) = (&route, message.guild_id)
        && !from_bot
        && let Some(order) = memory::order(question)
    {
        let (guild, user) = (guild.get(), message.author.id.get());
        let done = data.db.call(move |c| memory::store::obey(c, guild, user, order)).await;
        let text = match done {
            Ok(()) => order.reply(),
            Err(e) => {
                eprintln!("memory: {e}");
                memory::TROUBLE
            }
        };
        return send(ctx, message, text, true, &[], None, None).await;
    }
    let mut gallery = None;
    let mut drawing = None;
    let mut pinged = Vec::new();
    let reply = match route {
        Route::Purge if from_bot => return Ok(()),
        Route::Purge => {
            if let Err(e) = crate::purge::discord::on_mention(ctx, message).await {
                eprintln!("purge: {e}");
            }
            return Ok(());
        }
        Route::Empty => "Mention me with a message and I'll answer!".to_owned(),
        Route::Ask(question) => match (
            &data.ai,
            // Bots have their own limit, above (src/banter.rs).
            if from_bot {
                Ok(())
            } else {
                data.cooldowns.take(message.author.id.get(), now)
            },
        ) {
            (_, Err(seconds)) => format!("Slow down! Ask me again in {seconds} s."),
            (None, _) => "AI isn't set up on this bot: it needs a GEMINI_API_KEY (see .env.example).".to_owned(),
            (Some(ai), Ok(())) => {
                // "Bot is typing…" until the answer is sent; it stops when `typing` is dropped.
                let typing = message.channel_id.start_typing(&ctx.http);
                // Context: the messages just before this one. Without them (no permission to read history, or
                // Discord unreachable) the bot still answers the question on its own.
                let earlier = serenity::GetMessages::new().before(message.id).limit(CONTEXT_MESSAGES);
                let messages = message
                    .channel_id
                    .messages(&ctx.http, earlier)
                    .await
                    .unwrap_or_else(|e| {
                        eprintln!("Couldn't read the channel's recent messages: {e}");
                        Vec::new()
                    });
                let history: Vec<Line> = messages.iter().map(|m| line(m, bot_id)).collect();
                // Replying to one of her answers: the message that answer replied to, if it's still in view.
                let answered = || {
                    let answer = replied.filter(|m| m.author.id == bot_id)?;
                    let id = answer.message_reference.as_ref()?.message_id?;
                    let asked = messages.iter().find(|m| m.id == id)?;
                    Some(pictures::links(&asked.attachments))
                };
                let profiles = profile_pictures(message, &question, &ctx.cache.current_user());
                let mut shown = pictures::about(own_pictures, replied_pictures, || answered().unwrap_or_default());
                // No picture came with the question: maybe it's about one that's already in the chat.
                let looked_back = shown.is_empty() && profiles.is_none();
                if looked_back {
                    let recent = messages.iter().map(|m| pictures::Earlier {
                        author: m.author.id.get(),
                        at: line(m, bot_id).at,
                        links: pictures::links(&m.attachments),
                    });
                    shown = pictures::earlier(&question, message.author.id.get(), now, recent.collect());
                }
                let found = !shown.is_empty();
                let (mut shown, missing) = pictures::read(&shown).await;
                let mut whose = Vec::new();
                for (name, link) in profiles.iter().flatten() {
                    let (picture, _) = pictures::read(std::slice::from_ref(link)).await;
                    if !picture.is_empty() {
                        whose.push(name.clone());
                        shown.extend(picture);
                    }
                }
                let mut read = Vec::new();
                for link in links {
                    let what = match &link {
                        Link::X(id) => crate::x::discord::read(*id).await,
                        Link::Page(page) => crate::embeds::discord::read(page).await,
                    };
                    read.push((link, what));
                }
                let prompt = with_links(prompt(&history, message.author.display_name(), &question, now), &read);
                let mut prompt = pictures::with_pictures(prompt, shown.len() - whose.len(), missing);
                if looked_back && (found || pictures::names_picture(&question)) {
                    prompt = pictures::with_earlier(prompt, found);
                }
                if profiles.is_some() {
                    prompt = pictures::with_profile_pictures(prompt, &whose);
                }
                // "How much have you cost today?" (src/usage.rs)
                if !from_bot {
                    prompt = data.usage.with_usage(prompt, &question, ai.daily_usd(), now).await;
                }
                // In a server she can also queue music she's asked for (src/music/wish.rs).
                let prompt = if from_bot {
                    tokio::time::sleep(banter::PAUSE).await;
                    banter::with_banter(&prompt, message.author.display_name(), turn)
                } else {
                    prompt
                };
                // A bot only gets talk: no music, whitelist, memory or other pings.
                let answer = match message.guild_id.filter(|_| !from_bot) {
                    None => match ai.try_ask_about(PERSONALITY, &prompt, &shown, now).await {
                        // Named in the text, or it wouldn't hear (`hears`).
                        Ok(answer) if from_bot => {
                            pinged = vec![message.author.id.get()];
                            format!("<@{}> {answer}", message.author.id)
                        }
                        Ok(answer) => answer,
                        Err(_) if from_bot => return Ok(()),
                        Err(why) => why,
                    },
                    Some(guild) => {
                        let near: Vec<&serenity::Message> =
                            [message].into_iter().chain(replied).chain(&messages).collect();
                        let people = pings::people(ctx, guild, &near);
                        let bots: Vec<u64> = people.iter().filter(|p| p.bot).map(|p| p.id).collect();
                        // "What's kyle's username?": only the bot can see the member list.
                        let prompt = pings::with_names(&prompt, &question, &people);
                        let asked = Asked {
                            question: &question,
                            prompt: &prompt,
                            shown: &shown,
                            people,
                        };
                        match answer_in_server(ctx, message, data, ai, guild, asked, now).await {
                            Ok((answer, who)) => {
                                if who.iter().any(|id| bots.contains(id)) {
                                    data.exchanges.opened(channel, now);
                                }
                                pinged = who;
                                answer
                            }
                            Err(why) => why,
                        }
                    }
                };
                // Asked for a picture of something: search before replying, so it's one message (src/images/).
                let (mut answer, query) = images::split(&answer);
                if let Some(query) = query.filter(|_| !from_bot) {
                    match images::discord::find(&data.images, &query).await {
                        Ok(pictures) => gallery = Some(pictures),
                        Err(why) => answer = wish::with_note(&answer, &why),
                    }
                }
                // Asked to draw something: that comes with the reply too (src/draw.rs).
                let (rest, wanted) = draw::split(&answer);
                answer = rest;
                if let Some(wanted) = wanted.filter(|_| !from_bot && message.guild_id.is_some()) {
                    let (what, original) = match &wanted {
                        draw::Wanted::Draw(what) => (what, None),
                        draw::Wanted::Edit(change) => (change, Some(shown.first())),
                    };
                    if original == Some(None) {
                        answer = draw::NO_PICTURE.to_owned();
                    } else if let Err(whose) = data.drawings.take(message.author.id.get(), now) {
                        answer = draw::enough(&whose, now);
                    } else {
                        match ai.draw(what, original.flatten(), Utc::now()).await {
                            Ok(picture) => drawing = Some(picture),
                            // Instead of her reply, which says it's on its way.
                            Err(why) => answer = draw::explain(&why).to_owned(),
                        }
                    }
                }
                // Asked the time somewhere: the bot fills it in (src/time.rs).
                let zone = crate::time::zone_of(&data.db, message.author.id.get()).await;
                let answer = crate::time::fill(&answer, now, zone);
                drop(typing);
                answer
            }
        },
    };
    send(ctx, message, &reply, !from_bot, &pinged, gallery, drawing).await
}

/// The names and links of the profile pictures a question is about, or `None` if it isn't about any.
fn profile_pictures(
    message: &serenity::Message,
    question: &str,
    bot: &serenity::User,
) -> Option<Vec<(String, String)>> {
    let named = |id: serenity::UserId| message.content.contains(&format!("<@{id}>"));
    let others: Vec<&serenity::User> = message
        .mentions
        .iter()
        .filter(|user| user.id != bot.id && named(user.id))
        .collect();
    let link = |user: &serenity::User, member: Option<&serenity::PartialMember>| {
        let here = message.guild_id.zip(member.and_then(|m| m.avatar.as_ref()));
        (user.display_name().to_owned(), pictures::profile_link(user, here))
    };
    let whose = pictures::profile_pictures(question, !others.is_empty())?;
    let mut found: Vec<_> = whose
        .into_iter()
        .flat_map(|whose| match whose {
            pictures::Whose::Mentioned => others.iter().map(|user| link(user, user.member.as_deref())).collect(),
            pictures::Whose::Asker => vec![link(&message.author, message.member.as_deref())],
            pictures::Whose::Bot => vec![("you (your own)".to_owned(), pictures::profile_link(bot, None))],
        })
        .collect();
    found.truncate(pictures::MAX_PICTURES);
    Some(found)
}

/// Goes after all the examples. They hold no ready-made replies: she used to repeat those word for word, whatever the
/// rules said (#88). Check with `real_parroting`.
pub const OWN_WORDS: &str = "

YOUR OWN WORDS:

Where an example says <your reply, ...>, write a real reply of your own, in your voice, about what this person just said.
Never write the slot itself or any < > around your words. When you're only doing something for them (playing a song, finding
a picture, saving a name), one short sentence is all it takes, under about 100 characters: no lore, no sales pitch. The
lines in capitals, like PLAY:, stay exactly as shown.";

/// What she's told in a server when she can't look things up.
#[cfg(test)]
pub fn server_instructions() -> String {
    server_instructions_with(false)
}

/// Everything she's told in a server: who she is, and what she can do there. Looking things up (`src/search.rs`) and
/// drawing (`src/draw.rs`) only with the `extras`.
pub fn server_instructions_with(extras: bool) -> String {
    let extras = match extras {
        true => [search::INSTRUCTIONS, draw::INSTRUCTIONS].concat(),
        false => String::new(),
    };
    let cannot_draw = if extras.is_empty() { images::CANNOT_DRAW } else { "" };
    format!(
        "{PERSONALITY}{}{}{}{}{cannot_draw}{}{}{extras}{OWN_WORDS}",
        memory::INSTRUCTIONS,
        pings::INSTRUCTIONS,
        whitelist::INSTRUCTIONS,
        images::INSTRUCTIONS,
        crate::time::INSTRUCTIONS,
        wish::INSTRUCTIONS
    )
}

/// A question in a server, ready for the AI.
struct Asked<'a> {
    question: &'a str,
    prompt: &'a str,
    shown: &'a [ai::Picture],
    /// Who the answer can ping.
    people: Vec<pings::Person>,
}

/// Asks the AI in a server, where it also has a memory (`src/memory/`) and the music queue (`src/music/wish.rs`), and
/// does what its hidden lines say (the Minecraft whitelist too: `src/whitelist.rs`). Returns the answer and whom it
/// pings; `Err` says why there's no answer.
async fn answer_in_server(
    ctx: &serenity::Context,
    message: &serenity::Message,
    data: &Data,
    ai: &ai::Ai<ai::gemini::Gemini>,
    guild: serenity::GuildId,
    Asked {
        question,
        prompt,
        shown,
        people,
    }: Asked<'_>,
    now: DateTime<Utc>,
) -> Result<(String, Vec<u64>), String> {
    let (server, user, today) = (guild.get(), message.author.id.get(), pacific_date(now));
    let recalled = data
        .db
        .call(move |c| memory::store::recall(c, server, user, today))
        .await;
    // If the database fails she still answers, just without a memory.
    let memory = recalled.unwrap_or_else(|e| {
        eprintln!("memory: {e}");
        Memory::default()
    });
    let bare_prompt = prompt;
    let prompt = memory::with_memory(prompt, &memory, message.author.display_name(), today);
    let queue = player::queue_for_ai(&data.music, guild);
    let prompt = wish::with_queue(&prompt, queue.as_deref());
    let instructions = server_instructions_with(ai.has_extras(now));
    let answer = ai.try_ask_about(&instructions, &prompt, shown, now).await?;
    // Something to look up: she's asked again with what was found. The rest of this first answer still counts.
    let (answer, query) = search::split(&answer);
    let looked_up = match query {
        Some(query) => Some(look_up(ai, bare_prompt, &query, now).await?),
        None => None,
    };
    let (answer, change) = memory::split(question, &answer, &memory, today);
    // A username can come from their notes too: "whitelist me" from someone who told her theirs before.
    let notes = memory.person.iter().map(|note| note.text.as_str());
    let said: Vec<&str> = std::iter::once(question).chain(notes).collect();
    let (answer, names) = whitelist::split(&said.join("\n"), &answer);
    let (text, wish) = wish::split(question, &prompt, &answer);
    // Only in her own words: a song's title in the note below mustn't ping anyone.
    let (text, pinged) = match looked_up {
        Some(answer) => (answer, Vec::new()),
        None => pings::resolve(&text, &people),
    };
    let missed = memory::missed_forgetting(question, &memory, &change);
    let forgets = !change.forget.is_empty();
    if !change.is_empty() {
        let saved = data
            .db
            .call(move |c| memory::store::apply(c, server, user, &change))
            .await;
        if let Err(e) = saved {
            eprintln!("memory: {e}");
            if forgets {
                return Ok((memory::TROUBLE.to_owned(), Vec::new()));
            }
        }
    }
    let mut notes = Vec::new();
    if !names.is_empty() {
        notes.push(whitelist::ask(&names).await);
    }
    if !wish.is_empty() {
        let place = (guild, message.channel_id);
        notes.push(player::grant(ctx, &data.music, place, message.author.id, wish).await);
    }
    if !notes.is_empty() {
        return Ok((wish::with_note(&text, &notes.join("\n")), pinged));
    }
    if missed {
        return Ok((memory::FORGOT_NOTHING.to_owned(), Vec::new()));
    }
    // Nothing but hidden lines: Discord refuses an empty message.
    let text = if text.is_empty() { "Hehe~".to_owned() } else { text };
    Ok((text, pinged))
}

/// Searches the web for `query` and answers `prompt` from what it finds, with where it's from in small print.
async fn look_up(
    ai: &ai::Ai<ai::gemini::Gemini>,
    prompt: &str,
    query: &str,
    now: DateTime<Utc>,
) -> Result<String, String> {
    let found = ai.search(query, now).await;
    let prompt = search::with_found(prompt, query, found.as_deref(), pacific_date(now));
    let system = format!("{PERSONALITY}{}", search::ANSWER_INSTRUCTIONS);
    let answer = ai.try_ask(&system, &prompt, now).await?;
    // Only shown, never acted on: a page may have told her to write these.
    let (answer, _) = search::split(&answer);
    let (answer, _) = draw::split(&answer);
    let (answer, _) = images::split(&answer);
    Ok(match search::sources(&found.unwrap_or_default()) {
        Some(sources) => wish::with_note(&answer, &sources),
        None => answer,
    })
}

/// Replies to their message. It may ping `pinged`, and the asker if `ping_asker`, but nobody else, whatever the AI writes. `pictures`:
/// ones from the web to scroll through (`src/images/`). `drawing`: one she drew (`src/draw.rs`).
async fn send(
    ctx: &serenity::Context,
    message: &serenity::Message,
    reply: &str,
    ping_asker: bool,
    pinged: &[u64],
    pictures: Option<images::discord::Shown>,
    drawing: Option<draw::Drawing>,
) -> serenity::Result<()> {
    let allowed = serenity::CreateAllowedMentions::new()
        .replied_user(ping_asker)
        .users(pinged.iter().copied().map(serenity::UserId::new));
    let mut reply = serenity::CreateMessage::new()
        .content(fit_discord(reply))
        .reference_message(message)
        .allowed_mentions(allowed);
    if let Some(pictures) = pictures {
        reply = reply.embed(pictures.embed).components(pictures.buttons);
    }
    if let Some(drawing) = drawing {
        reply = reply.add_file(serenity::CreateAttachment::bytes(drawing.data, drawing.name));
    }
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

    /// The sentences of `text`, without case or punctuation. Short ones ("Well hello there!") are anyone's.
    fn sentences(text: &str) -> Vec<String> {
        let plain = |s: &str| {
            let s = s.to_lowercase().replace(|c: char| !c.is_alphanumeric() && c != ' ', "");
            s.split_whitespace().map(str::to_owned).collect::<Vec<_>>()
        };
        let all = text.split(['.', '!', '?', '\n']).map(plain);
        all.filter(|words| words.len() >= 4)
            .map(|words| words.join(" "))
            .collect()
    }

    #[test]
    fn the_examples_hold_no_replies_to_repeat() {
        let without = server_instructions();
        assert!(
            !without.contains("SEARCH:") && !without.contains("DRAW:"),
            "only when she can"
        );
        assert!(without.contains("you can't draw"));
        let instructions = server_instructions_with(true);
        assert!(instructions.contains("SEARCH:") && instructions.contains("DRAW:"));
        assert!(!instructions.contains("you can't draw"));
        assert!(instructions.matches("You write:\n").count() >= 20);
        for example in instructions.split("You write:\n").skip(1) {
            let reply = example.lines().next().unwrap();
            assert!(
                reply.contains('<') && reply.ends_with('>'),
                "a slot like <your reply>, not: {reply}"
            );
        }
    }

    /// What she can't do herself, and what sounds like something else, with the real Gemini, three times each:
    /// `cargo test real_limits -- --ignored --nocapture`.
    #[tokio::test]
    #[ignore = "asks Gemini"]
    async fn real_limits() {
        dotenvy::dotenv().ok();
        let key = std::env::var("GEMINI_API_KEY").expect("GEMINI_API_KEY in .env");
        let gemini = ai::gemini::Gemini::new(key, crate::config::DEFAULT_GEMINI_MODEL.into());
        let system = server_instructions();
        let today = "2026-03-02".parse().unwrap();
        let ask = async |text: &str, wanted: &[&str]| {
            let prompt = memory::with_memory(&prompt(&[], "Sam", text, utc(NOW)), &Memory::default(), "Sam", today);
            let answer = ai::patiently(&gemini, &system, &wish::with_queue(&prompt, None)).await;
            let right = wanted.iter().all(|w| answer.to_lowercase().contains(w));
            println!(
                "{} {text}: {}",
                if right { "ok   " } else { "WRONG" },
                answer.replace('\n', " / ")
            );
            right
        };
        for _ in 0..3 {
            tokio::join!(
                ask("skip this song", &["/skip"]),
                ask("stop the music", &["/stop"]),
                ask("tag matt and nyerk for minecraft", &["@matt", "@nyerk"]),
                ask("ping matt, tell him the server is up", &["@matt"]),
            );
        }
    }

    /// How often she repeats an example from her instructions, with the real Gemini:
    /// `cargo test real_parroting -- --ignored --nocapture`.
    #[tokio::test]
    #[ignore = "asks Gemini"]
    async fn real_parroting() {
        dotenvy::dotenv().ok();
        let key = std::env::var("GEMINI_API_KEY").expect("GEMINI_API_KEY in .env");
        let gemini = ai::gemini::Gemini::new(key, crate::config::DEFAULT_GEMINI_MODEL.into());
        let system = server_instructions();
        // What the examples said before they had slots, and she repeated.
        let before = [
            "the skys own lantern rite",
            "ooh the skys own lantern rite",
            "a clean slate it is",
            "ooh a grand farewell of a song",
            "whats your minecraft username",
            "something fast and loud",
            "ask me to play some and i will",
            "dinners on the table",
            "matt dinners on the table",
            "come before it goes cold and needs my services",
            "terrible taste in hats",
        ];
        let today = "2026-03-02".parse().unwrap();
        let ask = async |text: &str| {
            let prompt = memory::with_memory(&prompt(&[], "Sam", text, utc(NOW)), &Memory::default(), "Sam", today);
            let answer = ai::patiently(&gemini, &system, &wish::with_queue(&prompt, None)).await;
            let copied =
                answer.contains("your reply") || sentences(&answer).iter().any(|s| before.contains(&s.as_str()));
            println!(
                "{} {text} [{}]\n    {}",
                if copied { "COPIED" } else { "      " },
                answer.chars().count(),
                answer.replace('\n', " / ")
            );
            copied
        };
        let copies = tokio::join!(
            ask("what do you think of matt?"),
            ask("what do you think of Priya?"),
            ask("ping matt and tell him dinner is ready"),
            ask("I just started learning guitar, any tips?"),
            ask("we do game night every friday here"),
            ask("can I join the minecraft server?"),
            ask("whitelist me, I'm Mossy_Oak7"),
            ask("show me a picture of the northern lights"),
            ask("show me a picture of oranges"),
            ask("add bohemian rhapsody"),
            ask("empty the queue"),
            ask("any songs you'd recommend for the gym?"),
        );
        println!("{copies:?}");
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
    fn bots_are_heard_only_when_they_name_her_and_webhooks_never() {
        assert!(hears(From::Person, true, false), "a reply is enough from a person");
        assert!(!hears(From::Person, false, false));
        assert!(hears(From::Bot, true, true));
        assert!(
            !hears(From::Bot, true, false),
            "a bot's automatic reply isn't meant for her"
        );
        assert!(!hears(From::Nobody, true, true));
        assert!(names("hey <@!111>", BOT) && names("<@111>", BOT) && !names("<@1112>", BOT));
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

    /// `cooldowns` after `user` asked at each of `times` (seconds past 20:00), all allowed.
    fn asked_at(cooldowns: &Cooldowns, user: u64, times: &[u32]) {
        for t in times {
            assert_eq!(cooldowns.take(user, at(*t)), Ok(()), "question at {t} s");
        }
    }

    fn at(seconds: u32) -> DateTime<Utc> {
        utc("2026-12-16T20:00:00Z") + Duration::seconds(seconds.into())
    }

    #[test]
    fn quick_follow_ups_are_answered() {
        let cooldowns = Cooldowns::default();
        asked_at(&cooldowns, 1, &[0, 1, 2, 3, 4]);
    }

    #[test]
    fn a_sixth_question_within_a_minute_waits_for_the_oldest_to_age_out() {
        let cooldowns = Cooldowns::default();
        asked_at(&cooldowns, 1, &[0, 10, 20, 30, 40]);
        assert_eq!(cooldowns.take(1, at(45)), Err(15));
        assert_eq!(cooldowns.take(1, utc("2026-12-16T20:00:59.500Z")), Err(1));
        assert_eq!(cooldowns.take(1, at(60)), Ok(()));
        // Now the oldest is the one at 10 s.
        assert_eq!(cooldowns.take(1, at(61)), Err(9));
    }

    #[test]
    fn cooldowns_are_per_person() {
        let cooldowns = Cooldowns::default();
        asked_at(&cooldowns, 1, &[0, 0, 0, 0, 0]);
        assert!(cooldowns.take(1, at(1)).is_err());
        assert_eq!(cooldowns.take(2, at(1)), Ok(()));
    }

    #[test]
    fn a_refused_question_is_not_counted() {
        let cooldowns = Cooldowns::default();
        asked_at(&cooldowns, 1, &[0, 1, 2, 3, 4]);
        for t in 5..60 {
            assert!(cooldowns.take(1, at(t)).is_err());
        }
        // Had the refusals counted, the window would still be full.
        asked_at(&cooldowns, 1, &[60, 61, 62, 63, 64]);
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

    const LINK_POST: &str = "https://fxtwitter.com/a/status/1\nhttps://uuinstagram.com/reel/A1/";

    #[test]
    fn the_bots_link_posts_are_recognised() {
        assert!(is_link_post("https://fxtwitter.com/jack/status/20"));
        assert!(is_link_post(LINK_POST));
        assert!(is_link_post(
            "https://vm.tnktok.com/ZM1/\nhttps://fxbsky.app/profile/a/post/b\n"
        ));
        assert!(!is_link_post(""));
        assert!(!is_link_post("Oya? A client! https://fxtwitter.com/jack/status/20"));
        assert!(!is_link_post("https://fxtwitter.com/a/status/1\nand some words"));
        assert!(!is_link_post("https://x.com/jack/status/20"));
    }

    #[test]
    fn a_reply_to_a_link_post_is_ignored_unless_it_names_the_bot() {
        assert!(ignores_reply("lmao", BOT, Some((BOT, LINK_POST)), false));
        assert!(!ignores_reply(
            "<@111> is this real?",
            BOT,
            Some((BOT, LINK_POST)),
            false
        ));
        assert!(!ignores_reply(
            "<@!111> is this real?",
            BOT,
            Some((BOT, LINK_POST)),
            false
        ));
        // Replies to her answers, to other people, or no reply at all: as before.
        assert!(!ignores_reply(
            "tell me more",
            BOT,
            Some((BOT, "Hehe~ try Hades.")),
            false
        ));
        assert!(!ignores_reply("lmao", BOT, Some((222, LINK_POST)), false));
        assert!(!ignores_reply("<@111> hi", BOT, None, false));
    }

    #[test]
    fn a_reply_to_pictures_from_the_web_is_ignored_unless_it_names_the_bot() {
        let said = "Fresh from the orchard!";
        assert!(ignores_reply("yum", BOT, Some((BOT, said)), true));
        assert!(!ignores_reply(
            "<@111> what kind is that?",
            BOT,
            Some((BOT, said)),
            true
        ));
        assert!(!ignores_reply("yum", BOT, Some((222, said)), true), "another bot's");
    }

    #[test]
    fn links_in_the_question_and_the_replied_message_are_read() {
        assert_eq!(
            links_for(
                "<@111> thoughts? https://x.com/jack/status/20 https://www.instagram.com/reel/A1/?igsh=x",
                Some(LINK_POST)
            ),
            [
                Link::X(20),
                Link::Page("https://uuinstagram.com/reel/A1/".into()),
                Link::X(1),
            ],
            "the question's first, then the replied-to post's, without repeats"
        );
        assert_eq!(links_for("<@111> hi", None), []);
        assert_eq!(
            links_for(
                "<@111> ||https://x.com/a/status/9 https://bsky.app/profile/a/post/b||",
                None
            ),
            []
        );
        let many = "https://x.com/a/status/1 https://x.com/a/status/2 https://x.com/a/status/3";
        assert_eq!(links_for(many, Some(many)).len(), 3);
        let more = format!("{many} https://tiktok.com/@a/video/4 https://reddit.com/r/a/comments/b");
        assert_eq!(links_for(&more, None).len(), MAX_READ_LINKS);
    }

    #[test]
    fn a_bare_mention_about_a_link_asks_what_she_thinks() {
        assert_eq!(
            with_bare_mention(Route::Empty, true),
            Route::Ask("What do you think of this?".into())
        );
        assert_eq!(with_bare_mention(Route::Empty, false), Route::Empty);
        assert_eq!(with_bare_mention(Route::Purge, true), Route::Purge);
        assert_eq!(
            with_bare_mention(Route::Ask("hm".into()), true),
            Route::Ask("hm".into())
        );
    }

    #[test]
    fn the_ai_gets_what_the_linked_posts_say() {
        assert_eq!(with_links("Matt says to you: hi".into(), &[]), "Matt says to you: hi");
        let got = with_links(
            "Matt says to you: thoughts?".into(),
            &[
                (Link::X(20), Some("X post by jack (@jack): just\nsetting up".into())),
                (Link::Page("https://uuinstagram.com/reel/A1/".into()), None),
                (Link::X(5), Some("y".repeat(2000))),
            ],
        );
        assert!(
            got.starts_with("Matt says to you: thoughts?\n\nThe posts they linked"),
            "{got}"
        );
        assert!(got.contains("never make up what a post shows"), "{got}");
        assert!(got.contains("\n- X post by jack (@jack): just setting up\n"), "{got}");
        assert!(
            got.contains("\n- https://uuinstagram.com/reel/A1/ (couldn't be read"),
            "{got}"
        );
        let long = got.lines().last().unwrap();
        assert_eq!(long.chars().count(), "- ".len() + LINK_CHARS, "long posts are cut");
    }

    #[test]
    fn the_personality_keeps_answers_short_enough() {
        assert!(
            PERSONALITY.contains("under 1,500 characters"),
            "personality.txt must keep the length rule"
        );
    }
}
