//! `/img`: pictures from the web to scroll through (`src/images/`).

use crate::images::{discord, tidy};
use crate::{Context, Error};

/// Show pictures of something from the web
#[poise::command(slash_command, user_cooldown = 5)]
pub async fn img(
    ctx: Context<'_>,
    #[description = "What to look for, like: red apples"]
    #[max_length = 100]
    search: String,
) -> Result<(), Error> {
    let Some(query) = tidy(&search) else {
        ctx.say("Tell me what to look for, like `/img red apples`.").await?;
        return Ok(());
    };
    // Searching can take longer than the 3 seconds Discord waits.
    ctx.defer().await?;
    let reply = poise::CreateReply::default().allowed_mentions(poise::serenity_prelude::CreateAllowedMentions::new());
    let reply = match discord::find(&ctx.data().images, &query).await {
        Ok(shown) => reply.embed(shown.embed).components(shown.buttons),
        Err(why) => reply.content(why),
    };
    ctx.send(reply).await?;
    Ok(())
}
