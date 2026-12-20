//! `/play`, `/listen`, `/skip`, `/pause`, `/resume`, `/stop` and `/queue` (#51). The work is in `src/music/`.

use poise::CreateReply;
use poise::serenity_prelude as serenity;

use crate::music::chat::Kind;
use crate::music::eq::Preset;
use crate::music::{self, player};
use crate::{Context, Error};

/// The server and the channel to play in, if this person is in the same call as the bot (or it's in none).
async fn in_call(ctx: Context<'_>) -> Result<(serenity::GuildId, serenity::ChannelId), &'static str> {
    let guild = ctx.guild_id().ok_or("This only works in a server.")?;
    let discord = ctx.serenity_context();
    let theirs = player::channel_of(discord, guild, ctx.author().id);
    let channel = music::same_call(theirs, player::bots_channel(discord, guild).await)?;
    Ok((guild, channel))
}

async fn reply(ctx: Context<'_>, text: &str, private: bool) -> Result<(), Error> {
    let reply = CreateReply::default()
        .content(crate::mentions::fit_discord(text))
        .ephemeral(private)
        .allowed_mentions(serenity::CreateAllowedMentions::new());
    let sent = ctx.send(reply).await?;
    if !private && let Some(guild) = ctx.guild_id() {
        // Its ID, so the next one can replace it.
        let message = sent.message().await?;
        let (discord, music) = (ctx.serenity_context(), &ctx.data().music);
        player::posted(discord, music, guild, Kind::Reply, message.channel_id, message.id).await;
    }
    Ok(())
}

/// Play a song in your voice channel: a name, or a YouTube Music or Spotify link
#[poise::command(slash_command, guild_only, user_cooldown = 3)]
pub async fn play(
    ctx: Context<'_>,
    #[description = "A song's name, or a link to a song, album or playlist"]
    #[max_length = 300]
    song: String,
    #[description = "Turn the music down while someone talks (stays on until changed or the bot leaves)"] duck: Option<
        bool,
    >,
) -> Result<(), Error> {
    let (guild, channel) = match in_call(ctx).await {
        Ok(place) => place,
        Err(why) => return reply(ctx, why, true).await,
    };
    let request = match music::parse(&song) {
        Ok(request) => request,
        Err(why) => return reply(ctx, &why, true).await,
    };
    // Looking it up can take longer than the 3 seconds Discord waits.
    ctx.defer().await?;
    let music = &ctx.data().music;
    let text = match music.lookup.find(&request).await {
        Err(why) => why,
        Ok(found) => {
            let name = found.name.as_deref();
            let text = player::add(
                ctx.serenity_context(),
                music,
                (guild, channel, ctx.channel_id()),
                found.songs,
                name,
            )
            .await
            .unwrap_or_else(|why| why);
            if duck.is_some() {
                player::set_duck(ctx.serenity_context(), music, guild, duck).await;
            }
            text
        }
    };
    reply(ctx, &text, false).await
}

/// Play along with what someone in the call is playing on Spotify or YouTube Music
#[poise::command(slash_command, guild_only, user_cooldown = 3)]
pub async fn listen(
    ctx: Context<'_>,
    #[description = "Whose music to follow (leave empty for yours)"] user: Option<serenity::User>,
) -> Result<(), Error> {
    let (guild, channel) = match in_call(ctx).await {
        Ok(place) => place,
        Err(why) => return reply(ctx, why, true).await,
    };
    let user = user.as_ref().unwrap_or(ctx.author());
    // Joining can take longer than the 3 seconds Discord waits.
    ctx.defer().await?;
    let place = (guild, channel, ctx.channel_id());
    let music = &ctx.data().music;
    let text = player::listen_to(ctx.serenity_context(), music, place, user.id, user.display_name()).await;
    reply(ctx, &text, false).await
}

/// Skip the song that's playing
#[poise::command(slash_command, guild_only)]
pub async fn skip(ctx: Context<'_>) -> Result<(), Error> {
    match in_call(ctx).await {
        Err(why) => reply(ctx, why, true).await,
        Ok((guild, _)) if ctx.data().music.following(guild) => reply(ctx, player::FOLLOWING, true).await,
        Ok((guild, _)) => match player::skip(ctx.serenity_context(), &ctx.data().music, guild) {
            Some(song) => reply(ctx, &format!("Skipped {song}"), false).await,
            None => reply(ctx, "Nothing is playing.", true).await,
        },
    }
}

async fn set_paused(ctx: Context<'_>, paused: bool) -> Result<(), Error> {
    match in_call(ctx).await {
        Err(why) => reply(ctx, why, true).await,
        Ok((guild, _)) if ctx.data().music.following(guild) => reply(ctx, player::FOLLOWING, true).await,
        Ok((guild, _)) if player::set_paused(ctx.serenity_context(), &ctx.data().music, guild, Some(paused)) => {
            let text = if paused {
                "Paused. `/resume` goes on."
            } else {
                "Playing again."
            };
            reply(ctx, text, false).await
        }
        Ok(_) => reply(ctx, "Nothing is playing.", true).await,
    }
}

async fn suggest_sounds(_: Context<'_>, typed: &str) -> serenity::CreateAutocompleteResponse {
    let typed = typed.trim().to_lowercase();
    let names = Preset::suggested().into_iter().filter(|name| name.starts_with(&typed));
    serenity::CreateAutocompleteResponse::new().set_choices(names.map(serenity::AutocompleteChoice::from).collect())
}

/// Choose how the music sounds here, until I leave the call
#[poise::command(slash_command, guild_only)]
pub async fn eq(
    ctx: Context<'_>,
    #[description = "tuned is the normal sound, none is the original"]
    #[rename = "type"]
    #[autocomplete = "suggest_sounds"]
    #[max_length = 20]
    kind: String,
) -> Result<(), Error> {
    let text = match (in_call(ctx).await, Preset::from_name(&kind)) {
        (Err(why), _) => why.to_owned(),
        (_, None) => format!("I know these: {}.", Preset::suggested().join(", ")),
        (Ok((guild, _)), Some(preset)) => {
            if player::set_sound(ctx.serenity_context(), &ctx.data().music, guild, preset) {
                format!("EQ: {}", preset.name())
            } else {
                "Nothing is playing.".to_owned()
            }
        }
    };
    // Only they see it: some sounds are better as a surprise.
    reply(ctx, &text, true).await
}

/// Pause the music
#[poise::command(slash_command, guild_only)]
pub async fn pause(ctx: Context<'_>) -> Result<(), Error> {
    set_paused(ctx, true).await
}

/// Go on after a pause
#[poise::command(slash_command, guild_only)]
pub async fn resume(ctx: Context<'_>) -> Result<(), Error> {
    set_paused(ctx, false).await
}

/// Stop the music, empty the queue and leave the call
#[poise::command(slash_command, guild_only)]
pub async fn stop(ctx: Context<'_>) -> Result<(), Error> {
    match in_call(ctx).await {
        Err(why) => reply(ctx, why, true).await,
        Ok((guild, _)) => {
            if player::leave(ctx.serenity_context(), &ctx.data().music, guild).await {
                reply(ctx, "Stopped.", false).await
            } else {
                reply(ctx, "Nothing is playing.", true).await
            }
        }
    }
}

/// See what's playing and what comes next (only you see it)
#[poise::command(slash_command, guild_only)]
pub async fn queue(ctx: Context<'_>) -> Result<(), Error> {
    let Some(guild) = ctx.guild_id() else { return Ok(()) };
    let text = ctx.data().music.describe(guild);
    reply(ctx, &text, true).await
}
