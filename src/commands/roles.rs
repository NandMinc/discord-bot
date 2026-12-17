//! `/roles-setup`, `/addrole` and `/removerole`: thin wrappers around `crate::roles`. Every reply is ephemeral
//! (only the person who ran it sees it); the roles channel itself shows the result.

use poise::CreateReply;
use poise::serenity_prelude as serenity;

use crate::roles::{self, discord::AddRole};
use crate::{Context, Error};

async fn reply(ctx: Context<'_>, text: String) -> Result<(), Error> {
    let reply = CreateReply::default()
        .content(text)
        .ephemeral(true)
        .allowed_mentions(serenity::CreateAllowedMentions::new());
    ctx.send(reply).await?;
    Ok(())
}

/// Make a #roles channel here, where people react to get roles (admins)
#[poise::command(
    slash_command,
    rename = "roles-setup",
    guild_only,
    default_member_permissions = "ADMINISTRATOR"
)]
pub async fn roles_setup(ctx: Context<'_>) -> Result<(), Error> {
    let Some(guild_id) = ctx.guild_id() else { return Ok(()) };
    ctx.defer_ephemeral().await?;
    let text = roles::discord::setup(ctx.serenity_context(), ctx.data(), guild_id, ctx.channel_id()).await;
    reply(ctx, text).await
}

async fn colour_names(_ctx: Context<'_>, typed: &str) -> serenity::CreateAutocompleteResponse {
    let choices = roles::colour_suggestions(typed)
        .into_iter()
        .map(|name| serenity::AutocompleteChoice::new(name, name))
        .collect();
    serenity::CreateAutocompleteResponse::new().set_choices(choices)
}

/// Create a role anyone can get by reacting in #roles
#[poise::command(slash_command, guild_only)]
pub async fn addrole(
    ctx: Context<'_>,
    #[description = "The role's name"]
    #[max_length = 100]
    name: Option<String>,
    #[description = "The emoji people react with, like 🎮"] emoji: Option<String>,
    #[description = "A colour from the list, or a hex code like #ff8800"]
    #[autocomplete = "colour_names"]
    colour: Option<String>,
) -> Result<(), Error> {
    let Some(guild_id) = ctx.guild_id() else { return Ok(()) };
    // Every argument is optional to Discord, so a missing one gets this explanation instead of Discord's error.
    let (Some(name), Some(emoji)) = (name, emoji) else {
        return reply(ctx, roles::ADDROLE_USAGE.into()).await;
    };
    ctx.defer_ephemeral().await?;
    let args = AddRole { name, emoji, colour };
    let text = roles::discord::add(ctx.serenity_context(), ctx.data(), guild_id, ctx.author().id, args).await;
    reply(ctx, text).await
}

/// Delete a role made with /addrole (admins)
#[poise::command(slash_command, guild_only, default_member_permissions = "MANAGE_ROLES")]
pub async fn removerole(
    ctx: Context<'_>,
    #[description = "The role to delete"] role: serenity::Role,
) -> Result<(), Error> {
    let Some(guild_id) = ctx.guild_id() else { return Ok(()) };
    ctx.defer_ephemeral().await?;
    let text = roles::discord::remove(ctx.serenity_context(), ctx.data(), guild_id, role.id).await;
    reply(ctx, text).await
}
