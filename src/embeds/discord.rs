//! The Discord side of fixed embeds: the message handler. Decisions live in `super`.
//!
//! Needs the Message Content intent (on since #19) to see links in messages that don't mention the bot, and Manage
//! Messages to hide the original preview. Without Manage Messages the fixed link is still posted.

use poise::serenity_prelude as serenity;
use serenity::{CreateAllowedMentions, CreateMessage, EditMessage};

use crate::{Data, Error};

/// Handles the events fixed embeds care about. Errors are logged, never fatal.
pub async fn on_event(framework: poise::FrameworkContext<'_, Data, Error>, event: &serenity::FullEvent) {
    if let serenity::FullEvent::Message { new_message } = event
        && let Err(e) = on_message(framework.serenity_context, new_message).await
    {
        eprintln!("embeds: {e}");
    }
}

async fn on_message(ctx: &serenity::Context, message: &serenity::Message) -> Result<(), Error> {
    if message.author.bot {
        return Ok(());
    }
    let links = super::find_links(&message.content);
    if links.is_empty() {
        return Ok(());
    }

    // Hide Discord's own preview of the original (it can't play the video). Their message itself stays.
    let hide = EditMessage::new().suppress_embeds(true);
    if let Err(e) = message.channel_id.edit_message(&ctx.http, message.id, hide).await {
        eprintln!("embeds: couldn't hide the original preview (needs Manage Messages): {e}");
    }

    let reply = CreateMessage::new()
        .content(super::reply_text(&links))
        .reference_message(message)
        // No pings at all, not even the reply notification.
        .allowed_mentions(CreateAllowedMentions::new().replied_user(false));
    message.channel_id.send_message(&ctx.http, reply).await?;
    Ok(())
}
