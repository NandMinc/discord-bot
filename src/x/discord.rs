//! The Discord side of X links: the message handler and the Translate button. Decisions live in `super`.
//!
//! Needs the Message Content intent (on since #19) to see links in messages that don't mention the bot, and Manage
//! Messages to hide the original preview. Without Manage Messages the fixed link is still posted.

use std::sync::LazyLock;
use std::time::Duration;

use poise::serenity_prelude as serenity;
use serenity::{
    ButtonStyle, CreateActionRow, CreateAllowedMentions, CreateButton, CreateInteractionResponse,
    CreateInteractionResponseFollowup, CreateInteractionResponseMessage, CreateMessage, EditMessage,
};

use super::Info;
use crate::{Data, Error};

/// One HTTP client for fxtwitter, with a short timeout: a slow answer only costs the Translate button.
static CLIENT: LazyLock<reqwest::Client> = LazyLock::new(|| {
    reqwest::Client::builder()
        .timeout(Duration::from_secs(8))
        .user_agent("discord-bot (github.com/NandMinc/discord-bot)")
        .build()
        .expect("HTTP client")
});

/// Asks fxtwitter about a post. `None` on any failure: the caller carries on without.
async fn fetch(id: u64, lang: Option<&str>) -> Option<Info> {
    let response = CLIENT.get(super::api_url(id, lang)).send().await.ok()?;
    let json: serde_json::Value = response.json().await.ok()?;
    super::parse_info(&json)
}

/// What a post says, for the AI (#49). `None` on any failure.
pub async fn read(id: u64) -> Option<String> {
    let response = CLIENT.get(super::api_url(id, None)).send().await.ok()?;
    let json: serde_json::Value = response.json().await.ok()?;
    super::describe(&json)
}

/// Handles the events X links care about. Errors are logged, never fatal.
pub async fn on_event(framework: poise::FrameworkContext<'_, Data, Error>, event: &serenity::FullEvent) {
    let ctx = framework.serenity_context;
    let result = match event {
        serenity::FullEvent::Message { new_message } => on_message(ctx, new_message).await,
        serenity::FullEvent::InteractionCreate {
            interaction: serenity::Interaction::Component(press),
        } => on_button(ctx, press).await,
        _ => Ok(()),
    };
    if let Err(e) = result {
        eprintln!("x links: {e}");
    }
}

async fn on_message(ctx: &serenity::Context, message: &serenity::Message) -> Result<(), Error> {
    if message.author.bot {
        return Ok(());
    }
    let posts = super::find_posts(&message.content);
    if posts.is_empty() {
        return Ok(());
    }

    // Hide Discord's own preview of the original (it can't play video). Their message itself stays.
    let hide = EditMessage::new().suppress_embeds(true);
    if let Err(e) = message.channel_id.edit_message(&ctx.http, message.id, hide).await {
        eprintln!("x links: couldn't hide the original preview (needs Manage Messages): {e}");
    }

    // Which posts aren't in English, for their Translate buttons.
    let mut foreign = Vec::new();
    for post in &posts {
        let lang = fetch(post.id, None).await.and_then(|info| info.lang);
        if super::needs_translation(lang.as_deref()) {
            foreign.push(post.id);
        }
    }
    let buttons: Vec<CreateButton> = foreign
        .iter()
        .enumerate()
        .map(|(i, id)| {
            CreateButton::new(format!("{}{id}", super::TRANSLATE_PREFIX))
                .label(super::button_label(i, foreign.len()))
                .style(ButtonStyle::Secondary)
        })
        .collect();

    let mut reply = CreateMessage::new()
        .content(super::reply_text(&posts))
        .reference_message(message)
        // No pings at all, not even the reply notification.
        .allowed_mentions(CreateAllowedMentions::new().replied_user(false));
    if !buttons.is_empty() {
        reply = reply.components(vec![CreateActionRow::Buttons(buttons)]);
    }
    message.channel_id.send_message(&ctx.http, reply).await?;
    Ok(())
}

async fn on_button(ctx: &serenity::Context, press: &serenity::ComponentInteraction) -> Result<(), Error> {
    let Some(id) = super::translate_button_post(&press.data.custom_id) else {
        return Ok(()); // someone else's button
    };
    // The answer can take longer than the 3 seconds Discord waits, so say "thinking" privately first.
    let defer = CreateInteractionResponse::Defer(CreateInteractionResponseMessage::new().ephemeral(true));
    press.create_response(&ctx.http, defer).await?;
    let info = fetch(id, Some("en")).await;
    let followup = CreateInteractionResponseFollowup::new()
        .content(super::translation_text(info.as_ref()))
        .ephemeral(true)
        .allowed_mentions(CreateAllowedMentions::new());
    press.create_followup(&ctx.http, followup).await?;
    Ok(())
}
