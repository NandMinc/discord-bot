//! `/nickname`: the bot's name in this server (#6). Discord keeps nicknames itself, so nothing is stored. Needs the
//! bot's Change Nickname permission; it's for Manage Server by default.

use poise::CreateReply;
use poise::serenity_prelude as serenity;

use crate::{Context, Error};

/// Discord's limit for a nickname.
pub const MAX_CHARS: usize = 32;

/// What to set: `Some(name)` for a new nickname, `None` to go back to the bot's own name. Spaces are tidied; a blank
/// name clears it.
pub fn check(input: Option<&str>) -> Result<Option<String>, String> {
    let name = input
        .map(|n| n.split_whitespace().collect::<Vec<_>>().join(" "))
        .filter(|n| !n.is_empty());
    match name {
        Some(name) if name.chars().count() > MAX_CHARS => Err(format!("nicknames are at most {MAX_CHARS} characters")),
        Some(name) if name.contains("@everyone") || name.contains("@here") => Err("that name isn't allowed".into()),
        name => Ok(name),
    }
}

/// The reply after it's done.
pub fn done(name: Option<&str>) -> String {
    match name {
        Some(name) => format!("Done: I'm **{name}** in this server now."),
        None => "Done: I'm back to my own name in this server.".to_owned(),
    }
}

/// Set the bot's name in this server (leave it empty to reset)
#[poise::command(slash_command, guild_only, default_member_permissions = "MANAGE_GUILD")]
pub async fn nickname(
    ctx: Context<'_>,
    #[description = "The new name (leave empty to go back to the bot's own)"]
    #[max_length = 32]
    name: Option<String>,
) -> Result<(), Error> {
    let Some(guild_id) = ctx.guild_id() else { return Ok(()) };
    let text = match check(name.as_deref()) {
        Err(why) => format!("That name won't work: {why}."),
        Ok(name) => match guild_id.edit_nickname(ctx.http(), name.as_deref()).await {
            Ok(()) => done(name.as_deref()),
            Err(e) => {
                eprintln!("nickname: {e}");
                format!("Couldn't change it: Discord said \"{e}\". The bot needs the Change Nickname permission.")
            }
        },
    };
    let reply = CreateReply::default()
        .content(text)
        .ephemeral(true)
        .allowed_mentions(serenity::CreateAllowedMentions::new());
    ctx.send(reply).await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_name_is_tidied_and_blank_means_reset() {
        assert_eq!(check(Some("  Hu   Tao ")), Ok(Some("Hu Tao".into())));
        assert_eq!(check(Some("   ")), Ok(None));
        assert_eq!(check(None), Ok(None));
    }

    #[test]
    fn too_long_or_pinging_names_are_refused() {
        assert!(check(Some(&"x".repeat(33))).is_err());
        assert_eq!(check(Some(&"x".repeat(32))), Ok(Some("x".repeat(32))));
        assert!(check(Some("hi @everyone")).is_err());
        assert!(check(Some("@here")).is_err());
    }

    #[test]
    fn the_reply_says_what_happened() {
        assert_eq!(done(Some("Bob")), "Done: I'm **Bob** in this server now.");
        assert!(done(None).contains("back to my own name"));
    }
}
