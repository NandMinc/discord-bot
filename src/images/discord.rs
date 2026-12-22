//! Showing the pictures: a message with one of them and ◀ ▶ buttons, which anyone can press.

use std::sync::Arc;

use poise::serenity_prelude as serenity;
use serenity::{
    ButtonStyle, CreateActionRow, CreateButton, CreateEmbed, CreateEmbedFooter, CreateInteractionResponse,
    CreateInteractionResponseMessage, EditInteractionResponse,
};

use super::{BUTTON, Gallery, Images, button_id, is_footer, neighbours, read_button, search};
use crate::{Data, Error};

/// The parts of a message that show a picture.
pub struct Shown {
    pub embed: CreateEmbed,
    pub buttons: Vec<CreateActionRow>,
}

/// Searches, and gets the first picture ready. `Err` is what to tell people instead.
pub async fn find(images: &Images, query: &str) -> Result<Shown, String> {
    match search::search(images, query).await {
        Ok(gallery) if gallery.images.is_empty() => Err(format!("Couldn't find any pictures of \"{query}\".")),
        Ok(gallery) => {
            let gallery = Arc::new(gallery);
            let id = images.keep(gallery.clone());
            Ok(show(&gallery, id, 0).await)
        }
        Err(why) => {
            eprintln!("images: {why}");
            Err("Couldn't search for pictures right now. Try again later.".to_owned())
        }
    }
}

async fn show(gallery: &Gallery, id: u64, index: usize) -> Shown {
    let image = &gallery.images[index];
    let link = if search::loads(&image.full).await {
        &image.full
    } else {
        &image.small
    };
    let title = if image.title.is_empty() {
        &gallery.query
    } else {
        &image.title
    };
    let embed = CreateEmbed::new()
        .title(crate::mentions::shorten(title, 200))
        .url(&image.page)
        .image(link)
        .footer(CreateEmbedFooter::new(gallery.footer(index)));
    let count = gallery.images.len();
    let (before, after) = neighbours(index, count);
    let button = |to, way, label| {
        CreateButton::new(button_id(id, to, way))
            .label(label)
            .style(ButtonStyle::Secondary)
    };
    let buttons = if count > 1 {
        vec![CreateActionRow::Buttons(vec![
            button(before, 'p', "◀"),
            button(after, 'n', "▶"),
        ])]
    } else {
        Vec::new()
    };
    Shown { embed, buttons }
}

/// The picture a message is showing, if it's one of these.
pub fn showing(message: &serenity::Message) -> Option<&serenity::EmbedImage> {
    let ours = |e: &&serenity::Embed| e.footer.as_ref().is_some_and(|f| is_footer(&f.text));
    message.embeds.iter().find(ours)?.image.as_ref()
}

/// Handles the buttons. Problems go to the log.
pub async fn on_event(framework: poise::FrameworkContext<'_, Data, Error>, event: &serenity::FullEvent) {
    if let serenity::FullEvent::InteractionCreate {
        interaction: serenity::Interaction::Component(press),
    } = event
        && press.data.custom_id.starts_with(BUTTON)
        && let Err(e) = on_button(framework.serenity_context, press, &framework.user_data.images).await
    {
        eprintln!("images: {e}");
    }
}

async fn on_button(
    ctx: &serenity::Context,
    press: &serenity::ComponentInteraction,
    images: &Images,
) -> serenity::Result<()> {
    let asked = read_button(&press.data.custom_id);
    let found = asked.and_then(|(id, index)| Some((id, index, images.get(id)?)));
    let Some((id, index, gallery)) = found.filter(|(_, index, gallery)| *index < gallery.images.len()) else {
        let text = "These pictures are too old to scroll through. Search again for new ones.";
        let reply = CreateInteractionResponseMessage::new().content(text).ephemeral(true);
        return press
            .create_response(&ctx.http, CreateInteractionResponse::Message(reply))
            .await;
    };
    // Looking at the picture can take longer than the 3 seconds Discord waits.
    press
        .create_response(&ctx.http, CreateInteractionResponse::Acknowledge)
        .await?;
    let shown = show(&gallery, id, index).await;
    let edit = EditInteractionResponse::new()
        .embed(shown.embed)
        .components(shown.buttons);
    press.edit_response(&ctx.http, edit).await?;
    Ok(())
}
