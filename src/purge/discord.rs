//! The Discord side of purge: the `@bot purge` mention, the buttons, and the real [`Api`]. Rules live in `super`.
//!
//! The bot needs Manage Messages, Manage Webhooks, Create Public Threads, Send Messages in Threads and Read Message
//! History in the channel.

use std::collections::HashMap;
use std::sync::{LazyLock, Mutex, MutexGuard};
use std::time::Duration;

use chrono::{DateTime, Utc};
use poise::serenity_prelude as serenity;
use serenity::{
    ButtonStyle, ChannelId, ChannelType, CreateActionRow, CreateAllowedMentions, CreateAttachment, CreateButton,
    CreateEmbed, CreateInteractionResponse, CreateInteractionResponseMessage, CreateMessage, CreateThread,
    CreateWebhook, EditInteractionResponse, ExecuteWebhook, GetMessages, MessageId,
};

use super::{Action, Api, EARLIER, File, MAX, Move, Msg, Outcome, Picker, Session, Sessions};
use crate::{Data, Error};

/// The purges waiting on their panels. A static: button presses arrive as plain events.
static SESSIONS: LazyLock<Mutex<Sessions>> = LazyLock::new(Default::default);
/// Bots may upload 10 MiB per file without server boosts; a message with a bigger one stays where it is.
const UPLOAD_MAX: u32 = 10 * 1024 * 1024;

/// Downloads attachments to upload them again.
static FILES: LazyLock<reqwest::Client> = LazyLock::new(|| {
    reqwest::Client::builder()
        .timeout(Duration::from_secs(30))
        .build()
        .expect("an HTTP client")
});

/// An attachment, ready to upload again. `Err` stops the purge: a file that couldn't be downloaded mustn't be deleted.
/// (serenity's own `CreateAttachment::url` takes an error page for the file.)
async fn download(file: &File) -> Result<CreateAttachment, String> {
    let failed = |e: reqwest::Error| format!("couldn't download an attachment: {}", e.without_url());
    let response = FILES.get(&file.url).send().await.and_then(|r| r.error_for_status());
    let data = response.map_err(failed)?.bytes().await.map_err(failed)?;
    Ok(CreateAttachment::bytes(data.to_vec(), file.name.clone()))
}

fn sessions() -> MutexGuard<'static, Sessions> {
    SESSIONS.lock().expect("purge sessions")
}

fn at(message: &serenity::Message) -> DateTime<Utc> {
    DateTime::from_timestamp(message.timestamp.unix_timestamp(), 0).unwrap_or_default()
}

/// What a copy keeps of a message. `names` holds the authors' server names and pictures, looked up once each.
fn to_msg(message: &serenity::Message, names: &HashMap<u64, (String, String)>) -> Msg {
    let (author, avatar) = names
        .get(&message.author.id.get())
        .cloned()
        .unwrap_or_else(|| (message.author.display_name().to_owned(), message.author.face()));
    Msg {
        id: message.id.get(),
        at: at(message),
        author,
        avatar,
        text: message.content.clone(),
        mentions: message
            .mentions
            .iter()
            .map(|user| (user.id.get(), user.display_name().to_owned()))
            .collect(),
        attachments: message
            .attachments
            .iter()
            .map(|a| File {
                name: a.filename.clone(),
                url: a.url.clone(),
                size: a.size,
            })
            .collect(),
        // People's embeds are link previews, which the copied link makes again; bots' embeds are their content.
        embeds: if message.author.bot {
            message.embeds.clone()
        } else {
            vec![]
        },
        stickers: message.sticker_items.iter().map(|s| s.name.clone()).collect(),
        stays: message.poll.is_some()
            || !message.message_snapshots.is_empty()
            || message.attachments.iter().any(|a| a.size > UPLOAD_MAX),
    }
}

/// Answers `@bot purge`: offers the panel to the person who asked.
pub async fn on_mention(ctx: &serenity::Context, message: &serenity::Message) -> Result<(), Error> {
    let say = |text: &str| {
        CreateMessage::new()
            .content(text)
            .reference_message(message)
            .allowed_mentions(CreateAllowedMentions::new().replied_user(false))
    };
    let Some(guild) = message.guild_id else {
        return Ok(());
    };
    let Some(target) = &message.referenced_message else {
        let hint = say(
            "Reply to the first message you want to move with `@me purge`, and I'll move it and everything \
                        after it into a thread.",
        );
        message.channel_id.send_message(&ctx.http, hint).await?;
        return Ok(());
    };

    // The candidates: a few messages before the replied-to one (so the start can move back), it, and what follows
    // up to the `@bot purge`, oldest first.
    let channel = message.channel_id;
    let history = async {
        let before = channel
            .messages(&ctx.http, GetMessages::new().before(target.id).limit(EARLIER))
            .await?;
        let after = channel
            .messages(&ctx.http, GetMessages::new().after(target.id).limit(MAX as u8))
            .await?;
        Ok::<_, serenity::Error>((before, after))
    };
    let (mut before, mut after) = match history.await {
        Ok(found) => found,
        Err(e) => {
            eprintln!("purge: couldn't read history: {e}");
            channel
                .send_message(
                    &ctx.http,
                    say("I can't read this channel's history (I need Read Message History)."),
                )
                .await?;
            return Ok(());
        }
    };
    before.sort_by_key(|m| m.id);
    after.retain(|m| m.id < message.id);
    after.sort_by_key(|m| m.id);
    let start = before.len();
    let raw: Vec<serenity::Message> = before.into_iter().chain([(**target).clone()]).chain(after).collect();

    // Server nicknames and pictures, once per author (history doesn't include them).
    let mut names = HashMap::new();
    for m in &raw {
        let id = m.author.id;
        if m.webhook_id.is_some() || names.contains_key(&id.get()) {
            continue;
        }
        if let Ok(member) = guild.member(ctx, id).await {
            names.insert(id.get(), (member.display_name().to_owned(), member.face()));
        }
    }
    let candidates: Vec<Msg> = raw.iter().map(|m| to_msg(m, &names)).collect();

    let open = CreateButton::new(Action::Open.id(message.id.get()))
        .label("Open")
        .style(ButtonStyle::Primary);
    let prompt = say(&format!(
        "**Purge from here?** Only {} can open the panel and pick the messages.",
        message.author.display_name()
    ))
    .components(vec![CreateActionRow::Buttons(vec![open])]);
    let prompt = channel.send_message(&ctx.http, prompt).await?;

    let session = Session {
        caller: message.author.id.get(),
        channel: channel.get(),
        command: message.id.get(),
        prompt: prompt.id.get(),
        picker: Picker::new(candidates.len(), start),
        candidates,
        created: Utc::now(),
    };
    sessions().insert(message.id.get(), session);
    Ok(())
}

/// The panel's buttons: the four arrows (greyed out when they can't move), then Move and Cancel.
fn panel_rows(id: u64, picker: &Picker) -> Vec<CreateActionRow> {
    let arrow = |step: Move, label: &str| {
        CreateButton::new(Action::Step(step).id(id))
            .label(label)
            .style(ButtonStyle::Secondary)
            .disabled(!picker.can(step))
    };
    vec![
        CreateActionRow::Buttons(vec![
            arrow(Move::StartEarlier, "◀ From"),
            arrow(Move::StartLater, "From ▶"),
            arrow(Move::EndEarlier, "◀ To"),
            arrow(Move::EndLater, "To ▶"),
        ]),
        CreateActionRow::Buttons(vec![
            CreateButton::new(Action::Confirm.id(id))
                .label(format!("Move {}", super::messages(picker.count())))
                .style(ButtonStyle::Danger),
            CreateButton::new(Action::Cancel.id(id))
                .label("Cancel")
                .style(ButtonStyle::Secondary),
        ]),
    ]
}

fn panel(id: u64, session: &Session) -> CreateInteractionResponseMessage {
    CreateInteractionResponseMessage::new()
        .content(super::panel_text(session))
        .components(panel_rows(id, &session.picker))
        .allowed_mentions(CreateAllowedMentions::new())
}

/// Replaces the panel with a line of text and no buttons.
fn closed(text: &str) -> CreateInteractionResponse {
    CreateInteractionResponse::UpdateMessage(CreateInteractionResponseMessage::new().content(text).components(vec![]))
}

fn private(text: &str) -> CreateInteractionResponse {
    CreateInteractionResponse::Message(CreateInteractionResponseMessage::new().content(text).ephemeral(true))
}

const EXPIRED: &str = "This purge has expired. Reply to the message again with `@me purge`.";

/// Handles purge's buttons. Errors are logged, never fatal.
pub async fn on_event(framework: poise::FrameworkContext<'_, Data, Error>, event: &serenity::FullEvent) {
    let serenity::FullEvent::InteractionCreate {
        interaction: serenity::Interaction::Component(press),
    } = event
    else {
        return;
    };
    let Some((action, id)) = Action::parse(&press.data.custom_id) else {
        return; // someone else's button
    };
    if let Err(e) = on_button(framework.serenity_context, framework.user_data, press, action, id).await {
        eprintln!("purge: {e}");
    }
}

async fn on_button(
    ctx: &serenity::Context,
    data: &Data,
    press: &serenity::ComponentInteraction,
    action: Action,
    id: u64,
) -> Result<(), Error> {
    let now = Utc::now();
    let allowed = super::may_purge(press.member.as_ref().and_then(|m| m.permissions));
    match action {
        Action::Open => {
            let found = sessions().get_mut(id, now).map(|s| (s.caller, s.clone()));
            let Some((caller, session)) = found else {
                press.create_response(&ctx.http, private(EXPIRED)).await?;
                press.message.delete(ctx).await.ok();
                return Ok(());
            };
            if press.user.id.get() != caller {
                press
                    .create_response(&ctx.http, private("Only the person who asked can open this."))
                    .await?;
            } else if !allowed {
                sessions().take(id, now);
                press
                    .create_response(&ctx.http, private("Purging needs the Manage Messages permission."))
                    .await?;
                press.message.delete(ctx).await.ok();
            } else {
                let response = CreateInteractionResponse::Message(panel(id, &session).ephemeral(true));
                press.create_response(&ctx.http, response).await?;
            }
        }
        Action::Step(step) => {
            let updated = sessions().get_mut(id, now).map(|s| {
                s.picker.apply(step);
                panel(id, s)
            });
            let response = match updated {
                Some(panel) => CreateInteractionResponse::UpdateMessage(panel),
                None => closed(EXPIRED),
            };
            press.create_response(&ctx.http, response).await?;
        }
        Action::Cancel => {
            let session = sessions().take(id, now);
            press
                .create_response(&ctx.http, closed("Cancelled: nothing moved."))
                .await?;
            if let Some(s) = session {
                ChannelId::new(s.channel)
                    .delete_message(&ctx.http, MessageId::new(s.prompt))
                    .await
                    .ok();
            }
        }
        Action::Confirm => {
            let Some(session) = sessions().take(id, now) else {
                press.create_response(&ctx.http, closed(EXPIRED)).await?;
                return Ok(());
            };
            if !allowed {
                press
                    .create_response(&ctx.http, closed("Purging needs the Manage Messages permission."))
                    .await?;
                return Ok(());
            }
            let count = session.picker.count();
            let note = format!("Moving {}… (about a minute for 100)", super::messages(count));
            press.create_response(&ctx.http, closed(&note)).await?;
            let text = purge(ctx, data, &session, press.user.display_name()).await;
            press
                .edit_response(&ctx.http, EditInteractionResponse::new().content(text))
                .await?;
        }
    }
    Ok(())
}

/// Runs the purge and says how it went.
async fn purge(ctx: &serenity::Context, data: &Data, session: &Session, caller: &str) -> String {
    let channel = ChannelId::new(session.channel);
    channel
        .delete_message(&ctx.http, MessageId::new(session.prompt))
        .await
        .ok();
    let webhook = match channel.create_webhook(ctx, CreateWebhook::new("Purge")).await {
        Ok(webhook) => webhook,
        Err(e) => {
            eprintln!("purge: couldn't make a webhook: {e}");
            return "I couldn't set up copying (I need Manage Webhooks here), so nothing moved.".into();
        }
    };
    let api = Discord {
        ctx,
        channel,
        webhook: &webhook,
        caller,
    };
    // The `@bot purge` goes too. Its time is when the panel was made, near enough.
    let extra = [(session.command, session.created)];
    let title = ai_title(data, session.picked()).await;
    let outcome = super::run(&api, title, session.picked(), &extra, Utc::now()).await;
    webhook.delete(&ctx.http).await.ok();
    // Nothing in the channel when it worked: Discord's own "started a thread" line already says it (#75).
    if !matches!(outcome, Outcome::Moved { .. }) {
        eprintln!("purge: {outcome:?}");
    }
    super::outcome_text(&outcome)
}

/// A title for the thread from the AI. `None` (then the first message names it) without an AI, when it's out of usage,
/// or when it takes too long: a purge never fails over its title.
async fn ai_title(data: &Data, messages: &[Msg]) -> Option<String> {
    let ai = data.ai.as_ref()?;
    let prompt = super::title_prompt(messages)?;
    let asked = ai.try_ask(super::TITLE_INSTRUCTIONS, &prompt, Utc::now());
    let answer = tokio::time::timeout(std::time::Duration::from_secs(10), asked).await;
    super::title(&answer.ok()?.ok()?)
}

/// The real Discord, for [`super::run`].
struct Discord<'a> {
    ctx: &'a serenity::Context,
    channel: ChannelId,
    webhook: &'a serenity::Webhook,
    caller: &'a str,
}

impl Api for Discord<'_> {
    async fn create_thread(&self, name: &str) -> Result<u64, String> {
        let thread = CreateThread::new(name).kind(ChannelType::PublicThread);
        let thread = self
            .channel
            .create_thread(self.ctx, thread)
            .await
            .map_err(|e| e.to_string())?;
        let header = format!("Moved here from <#{}> by {}.", self.channel, self.caller);
        thread
            .id
            .send_message(
                &self.ctx.http,
                CreateMessage::new()
                    .content(header)
                    .allowed_mentions(CreateAllowedMentions::new()),
            )
            .await
            .ok();
        Ok(thread.id.get())
    }

    async fn copy(&self, thread: u64, message: &Msg) -> Result<(), String> {
        let mut text = message.text.clone();
        for sticker in &message.stickers {
            text.push_str(&format!("\n[sticker: {sticker}]"));
        }
        let mut files = Vec::new();
        for file in &message.attachments {
            files.push(download(file).await?);
        }
        let embeds: Vec<CreateEmbed> = message.embeds.iter().take(10).cloned().map(CreateEmbed::from).collect();
        if text.trim().is_empty() && files.is_empty() && embeds.is_empty() {
            return Ok(()); // nothing a webhook can post (a join notice, say)
        }
        let pieces = super::pieces(text.trim());
        let last = pieces.len() - 1;
        for (i, piece) in pieces.into_iter().enumerate() {
            let mut post = ExecuteWebhook::new()
                .in_thread(ChannelId::new(thread))
                .username(super::webhook_name(&message.author))
                .avatar_url(&message.avatar)
                .content(piece)
                // Copies never ping anyone again.
                .allowed_mentions(CreateAllowedMentions::new());
            if i == last {
                post = post.add_files(files.clone()).embeds(embeds.clone());
            }
            self.webhook
                .execute(self.ctx, true, post)
                .await
                .map_err(|e| e.to_string())?;
        }
        Ok(())
    }

    async fn bulk_delete(&self, ids: &[u64]) -> Result<(), String> {
        let ids = ids.iter().map(|&id| MessageId::new(id));
        self.channel
            .delete_messages(&self.ctx.http, ids)
            .await
            .map_err(|e| e.to_string())
    }

    async fn delete(&self, id: u64) -> Result<(), String> {
        self.channel
            .delete_message(&self.ctx.http, MessageId::new(id))
            .await
            .map_err(|e| e.to_string())
    }
}

#[cfg(test)]
mod tests {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    use super::*;

    /// A web server that gives one answer, and a file on it.
    async fn file(answer: &'static str) -> File {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/cat.png", listener.local_addr().unwrap());
        tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            let _ = stream.read(&mut [0; 1024]).await;
            let _ = stream.write_all(answer.as_bytes()).await;
        });
        File {
            name: "cat.png".into(),
            url,
            size: 3,
        }
    }

    #[tokio::test]
    async fn a_file_that_cant_be_downloaded_stops_the_purge() {
        let good = file("HTTP/1.1 200 OK\r\nContent-Length: 3\r\nConnection: close\r\n\r\ncat").await;
        let copy = download(&good).await.unwrap();
        assert_eq!((copy.filename.as_str(), copy.data.as_slice()), ("cat.png", &b"cat"[..]));

        let gone = file("HTTP/1.1 404 Not Found\r\nContent-Length: 4\r\nConnection: close\r\n\r\ngone").await;
        assert!(download(&gone).await.is_err(), "an error page isn't the file");
        let cut = file("HTTP/1.1 200 OK\r\nContent-Length: 300\r\nConnection: close\r\n\r\nca").await;
        assert!(download(&cut).await.is_err(), "nor is half of it");
    }

    #[test]
    fn what_a_webhook_cant_post_stays() {
        let message = |extra: serde_json::Value| {
            let mut json = serde_json::json!({
                "id": "1", "channel_id": "2", "content": "", "timestamp": "2026-12-16T20:00:00Z",
                "edited_timestamp": null, "tts": false, "mention_everyone": false, "mentions": [], "mention_roles": [],
                "attachments": [], "embeds": [], "pinned": false, "type": 0,
                "author": {"id": "3", "username": "matt", "discriminator": "0", "avatar": null},
            });
            json.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
            to_msg(&serde_json::from_value(json).unwrap(), &HashMap::new())
        };
        assert!(!message(serde_json::json!({})).stays);
        let poll = serde_json::json!({"poll": {
            "question": {"text": "Pizza?"}, "answers": [], "expiry": null, "allow_multiselect": false, "layout_type": 1,
        }});
        assert!(message(poll).stays);
        let forward = serde_json::json!({"message_snapshots": [{"message": {
            "type": 0, "content": "hi", "embeds": [], "attachments": [], "timestamp": "2026-12-16T20:00:00Z",
            "edited_timestamp": null, "flags": 0, "mentions": [], "mention_roles": [],
        }}]});
        assert!(message(forward).stays);
        let attachment = |size: u32| {
            message(serde_json::json!({"attachments": [{
                "id": "4", "filename": "clip.mp4", "size": size, "url": "https://x.example/a", "proxy_url": "https://x.example/a",
            }]}))
        };
        assert!(!attachment(UPLOAD_MAX).stays);
        assert!(attachment(UPLOAD_MAX + 1).stays, "it can't be uploaded again");
    }
}
