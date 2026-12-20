//! The Discord side of music: joining a call, playing the queue and leaving again. Decisions live in `super`.
//!
//! Nothing holds the `servers` lock across an `.await`: take it, change the queue, let go, then talk to Discord. A
//! song's `Ticket` says whether its turn is still on after the wait.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use poise::serenity_prelude as serenity;
use reqwest::header::{HeaderMap, HeaderName, HeaderValue};
use serenity::{ChannelId, GuildId, UserId};
use songbird::input::{HttpRequest, Input};
use songbird::tracks::{PlayMode, TrackHandle};
use songbird::{Event, EventContext, EventHandler, Songbird, TrackEvent};
use tokio::task::JoinHandle;

use super::lookup::{Audio, Lookup};
use super::{Queue, Song, Ticket, added_text};
use crate::{Data, Error};

/// How long the bot stays in a call with nothing to play.
const IDLE: Duration = Duration::from_secs(180);
/// How long it stays with nobody listening (someone may only be reconnecting).
const ALONE: Duration = Duration::from_secs(30);
/// This many songs failing in a row empties the queue: YouTube is probably blocking the bot.
const MAX_FAILURES: u32 = 3;

/// How long a song fetched early is good for: YouTube's addresses work for about 6 hours.
const FRESH: Duration = Duration::from_secs(4 * 3600);

/// A song being fetched before its turn, so there's no long silence between songs.
struct Early {
    song: Song,
    since: Instant,
    audio: JoinHandle<Result<Audio, String>>,
}

/// One server's music.
struct Server {
    queue: Queue,
    /// Where to say what's playing: the channel of the last `/play`.
    text: ChannelId,
    /// The song that's sounding. `None` while one is being fetched.
    track: Option<TrackHandle>,
    early: Option<Early>,
    failures: u32,
    /// Set while there's nothing to play; a new one each time, so an old timer can't end a later silence early.
    idle: Option<Ticket>,
}

/// Every server's music, shared by the commands and the event handlers.
pub struct Music {
    pub lookup: Lookup,
    /// Downloads the sound. No overall time limit: a song downloads as it plays.
    stream: reqwest::Client,
    servers: Mutex<HashMap<GuildId, Server>>,
}

impl Music {
    pub fn new(ytdlp: Vec<String>) -> Self {
        let stream = reqwest::Client::builder()
            .connect_timeout(Duration::from_secs(10))
            .build()
            .expect("HTTP client");
        Self {
            lookup: Lookup::new(ytdlp),
            stream,
            servers: Mutex::default(),
        }
    }

    fn servers(&self) -> MutexGuard<'_, HashMap<GuildId, Server>> {
        self.servers.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// What `/queue` answers.
    pub fn describe(&self, guild: GuildId) -> String {
        match self.servers().get(&guild) {
            Some(server) => server.queue.describe(),
            None => Queue::default().describe(),
        }
    }

    /// Pauses or resumes. `false` when nothing is sounding.
    pub fn set_paused(&self, guild: GuildId, paused: bool) -> bool {
        let servers = self.servers();
        let Some(track) = servers.get(&guild).and_then(|s| s.track.as_ref()) else {
            return false;
        };
        if paused { track.pause() } else { track.play() }.is_ok()
    }
}

/// The sound as songbird takes it: downloaded while it plays.
pub fn input(client: reqwest::Client, audio: Audio) -> Input {
    let headers: HeaderMap = audio
        .headers
        .iter()
        .filter_map(|(k, v)| {
            Some((
                HeaderName::from_bytes(k.as_bytes()).ok()?,
                HeaderValue::from_str(v).ok()?,
            ))
        })
        .collect();
    HttpRequest {
        client,
        request: audio.url,
        headers,
        content_length: audio.size,
    }
    .into()
}

async fn voice(ctx: &serenity::Context) -> Option<Arc<Songbird>> {
    songbird::get(ctx).await
}

/// The voice channel the bot is in.
pub async fn bots_channel(ctx: &serenity::Context, guild: GuildId) -> Option<ChannelId> {
    let call = voice(ctx).await?.get(guild)?;
    let channel = call.lock().await.current_channel()?;
    Some(ChannelId::new(channel.0.get()))
}

/// The voice channel someone is in.
pub fn channel_of(ctx: &serenity::Context, guild: GuildId, user: UserId) -> Option<ChannelId> {
    ctx.cache.guild(guild)?.voice_states.get(&user)?.channel_id
}

/// Why the bot can't play in this channel, if a permission is missing. Without Speak it would join and stay silent.
fn missing_permission(ctx: &serenity::Context, guild: GuildId, channel: ChannelId) -> Option<&'static str> {
    let me = ctx.cache.current_user().id;
    let guild = ctx.cache.guild(guild)?;
    let may = guild.user_permissions_in(guild.channels.get(&channel)?, guild.members.get(&me)?);
    let needed = serenity::Permissions::VIEW_CHANNEL | serenity::Permissions::CONNECT | serenity::Permissions::SPEAK;
    (!may.contains(needed)).then_some("I need the View Channel, Connect and Speak permissions in your voice channel.")
}

/// Joins the call if needed, adds the songs and starts playing if nothing was. Returns the reply.
pub async fn add(
    ctx: &serenity::Context,
    music: &Arc<Music>,
    guild: GuildId,
    channel: ChannelId,
    text: ChannelId,
    songs: Vec<Song>,
    name: Option<&str>,
) -> String {
    if let Some(why) = missing_permission(ctx, guild, channel) {
        return why.into();
    }
    let Some(voice) = voice(ctx).await else {
        return "Voice isn't set up on this bot.".into();
    };
    if bots_channel(ctx, guild).await != Some(channel) {
        match voice.join(guild, channel).await {
            // It never listens: deafened, so everyone can see that.
            Ok(call) => {
                if let Err(e) = call.lock().await.deafen(true).await {
                    eprintln!("music: couldn't deafen: {e}");
                }
            }
            Err(e) => {
                eprintln!("music: couldn't join: {e}");
                let _ = voice.remove(guild).await;
                return "I couldn't join your voice channel. Try again in a moment.".into();
            }
        }
    }

    let (added, next) = {
        let mut servers = music.servers();
        let server = servers.entry(guild).or_insert_with(|| Server {
            queue: Queue::default(),
            text,
            track: None,
            early: None,
            failures: 0,
            idle: None,
        });
        server.text = text;
        server.idle = None;
        (server.queue.add(songs.clone()), server.queue.start())
    };
    if let Some(next) = next {
        tokio::spawn(play(ctx.clone(), music.clone(), guild, next));
    }
    fetch_early(music, guild);
    added_text(&songs, added, name)
}

/// Skips the current song. Returns its label, or `None` when nothing was playing.
pub fn skip(ctx: &serenity::Context, music: &Arc<Music>, guild: GuildId) -> Option<String> {
    let skipped = {
        let mut servers = music.servers();
        let server = servers.get_mut(&guild)?;
        let song = server.queue.skip()?;
        if let Some(track) = server.track.take() {
            let _ = track.stop();
        }
        song.label()
    };
    next(ctx, music, guild);
    Some(skipped)
}

/// Empties the queue and leaves the call. `false` when there was nothing to stop.
pub async fn leave(ctx: &serenity::Context, music: &Music, guild: GuildId) -> bool {
    let server = music.servers().remove(&guild);
    if let Some(track) = server.as_ref().and_then(|s| s.track.as_ref()) {
        let _ = track.stop();
    }
    let Some(voice) = voice(ctx).await else { return false };
    let in_call = voice.get(guild).is_some();
    if in_call && let Err(e) = voice.remove(guild).await {
        eprintln!("music: couldn't leave: {e}");
    }
    server.is_some() || in_call
}

/// Starts the next song, or the wait before leaving.
fn next(ctx: &serenity::Context, music: &Arc<Music>, guild: GuildId) {
    let (next, idle) = {
        let mut servers = music.servers();
        let Some(server) = servers.get_mut(&guild) else { return };
        let next = server.queue.start();
        let idle = (next.is_none() && server.queue.now().is_none()).then(Ticket::issue);
        server.idle = idle;
        (next, idle)
    };
    let (ctx, music) = (ctx.clone(), music.clone());
    if let Some(next) = next {
        tokio::spawn(play(ctx, music, guild, next));
    } else if let Some(idle) = idle {
        tokio::spawn(async move {
            tokio::time::sleep(IDLE).await;
            let still = music.servers().get(&guild).is_some_and(|s| s.idle == Some(idle));
            if still {
                leave(&ctx, &music, guild).await;
            }
        });
    }
}

/// Starts fetching the next song while one is sounding. Does nothing if that's already under way.
fn fetch_early(music: &Arc<Music>, guild: GuildId) {
    let mut servers = music.servers();
    let Some(server) = servers.get_mut(&guild).filter(|s| s.track.is_some()) else {
        return;
    };
    let Some(song) = server.queue.upcoming().cloned() else {
        return;
    };
    if server.early.as_ref().is_some_and(|early| early.song == song) {
        return;
    }
    let (shared, wanted) = (music.clone(), song.clone());
    server.early = Some(Early {
        song,
        since: Instant::now(),
        audio: tokio::spawn(async move { shared.lookup.audio(&wanted).await }),
    });
}

/// Where to get a song's sound: fetched early, or now.
async fn audio(music: &Music, guild: GuildId, song: &Song) -> Result<Audio, String> {
    let early = music.servers().get_mut(&guild).and_then(|s| s.early.take());
    if let Some(early) = early.filter(|e| e.song == *song && e.since.elapsed() < FRESH)
        && let Ok(result) = early.audio.await
    {
        return result;
    }
    music.lookup.audio(song).await
}

/// Fetches one song and starts it. Boxed, because a song's end starts the next one, which makes the type recursive.
fn play(
    ctx: serenity::Context,
    music: Arc<Music>,
    guild: GuildId,
    (ticket, song): (Ticket, Song),
) -> std::pin::Pin<Box<dyn Future<Output = ()> + Send>> {
    Box::pin(async move {
        let audio = match audio(&music, guild, &song).await {
            Ok(audio) => audio,
            Err(why) => return ended(&ctx, &music, guild, ticket, &song, Some(&why)).await,
        };
        let call = match voice(&ctx).await {
            Some(voice) => voice.get(guild),
            None => None,
        };
        let Some(call) = call else {
            // The bot was taken out of the call in the meantime.
            music.servers().remove(&guild);
            return;
        };
        let text = {
            let mut call = call.lock().await;
            let mut servers = music.servers();
            let Some(server) = servers.get_mut(&guild).filter(|s| s.queue.is_current(ticket)) else {
                return; // skipped or stopped while it was being fetched
            };
            let track = call.play_only_input(input(music.stream.clone(), audio));
            for event in [TrackEvent::End, TrackEvent::Error] {
                let handler = Ended {
                    ctx: ctx.clone(),
                    music: music.clone(),
                    guild,
                    ticket,
                    song: song.clone(),
                };
                let _ = track.add_event(Event::Track(event), handler);
            }
            server.track = Some(track);
            server.text
        };
        fetch_early(&music, guild);
        say(&ctx, text, format!("▶ {}", song.label())).await;
    })
}

/// A song's turn is over: it finished, or failed (`why`). Says so if it failed, and goes on to the next.
async fn ended(
    ctx: &serenity::Context,
    music: &Arc<Music>,
    guild: GuildId,
    ticket: Ticket,
    song: &Song,
    why: Option<&str>,
) {
    let (text, gave_up) = {
        let mut servers = music.servers();
        let Some(server) = servers.get_mut(&guild) else { return };
        if !server.queue.finish(ticket) {
            return; // skipped, or already handled
        }
        server.track = None;
        server.failures = if why.is_some() { server.failures + 1 } else { 0 };
        let gave_up = server.failures >= MAX_FAILURES;
        if gave_up {
            server.failures = 0;
            server.queue.clear_waiting();
        }
        (server.text, gave_up)
    };
    if let Some(why) = why {
        let more = if gave_up {
            "\nThat's several in a row, so I've emptied the queue."
        } else {
            ""
        };
        say(ctx, text, format!("Couldn't play {}. {why}{more}", song.label())).await;
    }
    next(ctx, music, guild);
}

async fn say(ctx: &serenity::Context, channel: ChannelId, text: String) {
    let message = serenity::CreateMessage::new()
        .content(crate::mentions::fit_discord(&text))
        .flags(serenity::MessageFlags::SUPPRESS_NOTIFICATIONS)
        .allowed_mentions(serenity::CreateAllowedMentions::new());
    if let Err(e) = channel.send_message(&ctx.http, message).await {
        eprintln!("music: couldn't post in {channel}: {e}");
    }
}

/// Songbird's "this track ended" or "this track failed".
struct Ended {
    ctx: serenity::Context,
    music: Arc<Music>,
    guild: GuildId,
    ticket: Ticket,
    song: Song,
}

#[serenity::async_trait]
impl EventHandler for Ended {
    async fn act(&self, event: &EventContext<'_>) -> Option<Event> {
        let failed = match event {
            EventContext::Track([(state, _), ..]) => match &state.playing {
                PlayMode::Errored(e) => {
                    eprintln!("music: {} stopped: {e}", self.song.title);
                    true
                }
                _ => false,
            },
            _ => false,
        };
        let why = failed.then_some("The sound broke off.");
        ended(&self.ctx, &self.music, self.guild, self.ticket, &self.song, why).await;
        None
    }
}

/// Whether anyone who can listen is in `channel`. Each item is a person's channel and whether they're a bot (`None`:
/// not known, so counted as a person).
fn anyone_there<C: PartialEq>(states: impl IntoIterator<Item = (Option<C>, Option<bool>)>, channel: C) -> bool {
    states
        .into_iter()
        .any(|(theirs, bot)| theirs.as_ref() == Some(&channel) && bot != Some(true))
}

/// Whether the bot sits in a call with nobody to hear it.
async fn alone(ctx: &serenity::Context, guild: GuildId) -> bool {
    let Some(channel) = bots_channel(ctx, guild).await else {
        return false;
    };
    let me = ctx.cache.current_user().id;
    let Some(guild) = ctx.cache.guild(guild) else {
        return false;
    };
    let states = guild.voice_states.values().map(|state| {
        let member = state.member.as_ref().or_else(|| guild.members.get(&state.user_id));
        let bot = state.user_id == me || member.is_some_and(|m| m.user.bot);
        (state.channel_id, Some(bot))
    });
    !anyone_there(states, channel)
}

/// Leaves when everyone else has, and tidies up when someone disconnects the bot.
pub async fn on_event(framework: poise::FrameworkContext<'_, Data, Error>, event: &serenity::FullEvent) {
    let serenity::FullEvent::VoiceStateUpdate { new, .. } = event else {
        return;
    };
    let Some(guild) = new.guild_id else { return };
    let (ctx, music) = (framework.serenity_context, &framework.user_data.music);
    if !music.servers().contains_key(&guild) {
        return;
    }
    if new.user_id == ctx.cache.current_user().id && new.channel_id.is_none() {
        leave(ctx, music, guild).await;
    } else if alone(ctx, guild).await {
        let (ctx, music) = (ctx.clone(), music.clone());
        tokio::spawn(async move {
            tokio::time::sleep(ALONE).await;
            if alone(&ctx, guild).await {
                leave(&ctx, &music, guild).await;
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bots_and_other_channels_dont_count_as_listeners() {
        assert!(anyone_there([(Some(1), Some(false))], 1));
        assert!(anyone_there([(Some(1), None)], 1), "unknown counts as a person");
        assert!(!anyone_there(
            [(Some(1), Some(true)), (Some(2), Some(false)), (None, None)],
            1
        ));
    }
}
