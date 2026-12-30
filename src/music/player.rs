//! The Discord side of music: joining a call, playing the queue and leaving again. Decisions live in `super`.
//!
//! Nothing holds the `servers` lock across an `.await`: take it, change the queue, let go, then talk to Discord. A
//! song's `Ticket` says whether its turn is still on after the wait.

use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use poise::serenity_prelude as serenity;
use reqwest::header::{HeaderMap, HeaderName, HeaderValue};
use serenity::{
    ButtonStyle, ChannelId, CreateActionRow, CreateAllowedMentions, CreateButton, CreateInteractionResponse,
    CreateInteractionResponseMessage, CreateMessage, EditMessage, GuildId, MessageId, ReactionType, UserId,
};
use songbird::input::{HttpRequest, Input};
use songbird::tracks::{PlayMode, TrackHandle};
use songbird::{Call, CoreEvent, Event, EventContext, EventHandler, Songbird, TrackEvent};
use tokio::task::JoinHandle;

use super::chat::{self, Kind};
use super::duck::{self, Ducker};
use super::eq::{self, Preset, Sound};
use super::follow::{self, Change, Follow, Heard};
use super::lookup::{Audio, Lookup};
use super::loudness;
use super::position;
use super::session::{self, Session};
use super::wish::{self, Wish};
use super::{Panel, Press, Queue, Song, Ticket, added_text, same_call};
use crate::db::Db;
use crate::{Data, Error};

/// How long the bot stays in a call with nothing to play.
const IDLE: Duration = Duration::from_secs(180);
/// How long it stays with nobody listening (someone may only be reconnecting).
const ALONE: Duration = Duration::from_secs(30);
/// This many songs failing in a row empties the queue: YouTube is probably blocking the bot.
const MAX_FAILURES: u32 = 3;

/// How long a song fetched early is good for: YouTube's addresses work for about 6 hours.
const FRESH: Duration = Duration::from_secs(4 * 3600);

/// How long the followed person's music must be gone before the bot pauses too: their status can drop out for a moment.
const PAUSE_AFTER: Duration = Duration::from_secs(2);
/// The answer to the other controls while following someone.
pub const FOLLOWING: &str = "I'm following someone's music, so they choose the songs. `/play` or `/stop` ends that.";
/// How many fetched songs to keep, so ⏮ starts at once.
const KEPT: usize = 5;

/// A song being fetched before its turn, so there's no long silence between songs.
struct Early {
    song: Song,
    since: Instant,
    audio: JoinHandle<Result<Audio, String>>,
}

/// How often it's saved how far the song is.
const SAVE_EVERY: Duration = Duration::from_secs(10);
/// Less than this into a song, it simply starts over.
const WORTH_FINDING: Duration = Duration::from_secs(10);

/// One server's music.
struct Server {
    queue: Queue,
    /// The voice channel it's in.
    voice: ChannelId,
    /// The next song starts paused: it was paused when the bot restarted.
    start_paused: bool,
    /// Where to start the song it was playing when the bot restarted.
    resume: Option<(Song, Duration)>,
    /// Where in the song the track began, and how far the song was when last asked.
    began: Duration,
    at: Duration,
    /// Where to say what's playing: the channel of the last `/play`.
    text: ChannelId,
    /// The song that's sounding. `None` while one is being fetched.
    track: Option<TrackHandle>,
    paused: bool,
    /// Quieter while someone talks. `None`: off.
    duck: Option<Ducker>,
    /// How it sounds (`/eq`).
    sound: Sound,
    /// Whose music it plays (`/listen`).
    follow: Option<Follow>,
    early: Option<Early>,
    /// The last songs fetched.
    fetched: VecDeque<(Song, Instant, Audio)>,
    /// The message with the buttons.
    panel: Option<(ChannelId, MessageId)>,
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
    db: Db,
    /// Held while a player message is sent or edited, so an older state never lands on top of a newer one.
    drawing: tokio::sync::Mutex<()>,
    /// Whether `carry_on` has run.
    carried_on: AtomicBool,
}

impl Music {
    pub fn new(ytdlp: Vec<String>, db: Db) -> Self {
        let stream = reqwest::Client::builder()
            .connect_timeout(Duration::from_secs(10))
            .build()
            .expect("HTTP client");
        Self {
            lookup: Lookup::new(ytdlp),
            stream,
            servers: Mutex::default(),
            db,
            drawing: tokio::sync::Mutex::default(),
            carried_on: AtomicBool::new(false),
        }
    }

    /// Whether this is the first time the cache is ready. It's ready again after every fresh connection to Discord, but the
    /// music never stopped then, and one loop saving it is enough.
    fn first_ready(&self) -> bool {
        !self.carried_on.swap(true, Ordering::Relaxed)
    }

    fn servers(&self) -> MutexGuard<'_, HashMap<GuildId, Server>> {
        self.servers.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Whether it follows someone (`/listen`).
    pub fn following(&self, guild: GuildId) -> bool {
        self.servers().get(&guild).is_some_and(|s| s.follow.is_some())
    }

    /// What `/queue` answers.
    pub fn describe(&self, guild: GuildId) -> String {
        match self.servers().get(&guild) {
            Some(server) => server.queue.describe(),
            None => Queue::default().describe(),
        }
    }

    /// Pauses or resumes; `None` switches. `false` when nothing is sounding.
    fn set_paused(&self, guild: GuildId, paused: Option<bool>) -> bool {
        let mut servers = self.servers();
        let Some(server) = servers.get_mut(&guild) else {
            return false;
        };
        let Some(track) = &server.track else { return false };
        let paused = paused.unwrap_or(!server.paused);
        let done = if paused { track.pause() } else { track.play() }.is_ok();
        if done {
            server.paused = paused;
        }
        done
    }
}

/// What the download needs to say.
pub fn headers(audio: &Audio) -> HeaderMap {
    audio
        .headers
        .iter()
        .filter_map(|(k, v)| {
            Some((
                HeaderName::from_bytes(k.as_bytes()).ok()?,
                HeaderValue::from_str(v).ok()?,
            ))
        })
        .collect()
}

/// The sound as songbird takes it: downloaded while it plays.
pub fn input(client: reqwest::Client, audio: Audio) -> Input {
    let headers = headers(&audio);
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

/// Joins the call if it isn't in it yet. `text` is where the player goes. `Err` is the reply.
async fn join(
    ctx: &serenity::Context,
    music: &Arc<Music>,
    guild: GuildId,
    channel: ChannelId,
    text: ChannelId,
) -> Result<(), &'static str> {
    if let Some(why) = missing_permission(ctx, guild, channel) {
        return Err(why);
    }
    let voice = voice(ctx).await.ok_or("Voice isn't set up on this bot.")?;
    if bots_channel(ctx, guild).await != Some(channel) {
        match voice.join(guild, channel).await {
            Ok(call) => {
                let mut call = call.lock().await;
                listen(&mut call, music, guild);
                deafen(&mut call, true).await; // until ducking is switched on
            }
            Err(e) => {
                eprintln!("music: couldn't join: {e}");
                let _ = voice.remove(guild).await;
                return Err("I couldn't join your voice channel. Try again in a moment.");
            }
        }
    }
    let mut servers = music.servers();
    let server = servers.entry(guild).or_insert_with(|| Server {
        queue: Queue::default(),
        voice: channel,
        start_paused: false,
        resume: None,
        began: Duration::ZERO,
        at: Duration::ZERO,
        text,
        track: None,
        paused: false,
        duck: None,
        sound: Sound::new(Preset::default()),
        follow: None,
        early: None,
        fetched: VecDeque::new(),
        panel: None,
        failures: 0,
        idle: None,
    });
    server.voice = channel;
    server.text = text;
    server.idle = None;
    Ok(())
}

/// Joins the call if needed, adds the songs and starts playing if nothing was. Returns the reply.
pub async fn add(
    ctx: &serenity::Context,
    music: &Arc<Music>,
    (guild, channel, text): (GuildId, ChannelId, ChannelId),
    songs: Vec<Song>,
    name: Option<&str>,
) -> Result<String, String> {
    join(ctx, music, guild, channel, text).await?;
    let (added, next, followed) = {
        let mut servers = music.servers();
        let Some(server) = servers.get_mut(&guild) else {
            return Err("The music was stopped.".into());
        };
        // Songs of their own choice: following would cut them off at the next change.
        let followed = server.follow.take();
        (server.queue.add(songs.clone()), server.queue.start(), followed)
    };
    if let Some(next) = next {
        tokio::spawn(play(ctx.clone(), music.clone(), guild, next));
    }
    fetch_early(music, guild);
    redraw(ctx, music, guild);
    let mut reply = added_text(&songs, added, name);
    if added == 0 {
        return Err(reply); // the queue is full
    }
    if let Some(follow) = followed {
        if follow.is_paused() {
            set_paused(ctx, music, guild, Some(false));
        }
        reply += &format!("\nI've stopped following {}.", super::plain(&follow.name));
    }
    Ok(reply)
}

/// What's playing and waiting, for the AI. `None` when nothing is.
pub fn queue_for_ai(music: &Music, guild: GuildId) -> Option<String> {
    let servers = music.servers();
    let queue = &servers.get(&guild)?.queue;
    queue.now().map(|_| queue.describe())
}

/// Stops the song that's playing and takes away those waiting, ready for others. Returns how many there were.
fn empty(music: &Music, guild: GuildId) -> usize {
    let mut servers = music.servers();
    let Some(server) = servers.get_mut(&guild) else {
        return 0;
    };
    let playing = server.queue.skip().is_some();
    if let Some(track) = server.track.take() {
        let _ = track.stop();
    }
    server.queue.clear_waiting() + usize::from(playing)
}

/// Adds the songs someone asked for in plain words (`wish.rs`), and returns the note about them. The first one starts
/// as soon as it's found, while the others are still being looked up.
pub async fn grant(
    ctx: &serenity::Context,
    music: &Arc<Music>,
    (guild, text): (GuildId, ChannelId),
    user: UserId,
    wish: Wish,
) -> String {
    let channel = match same_call(channel_of(ctx, guild, user), bots_channel(ctx, guild).await) {
        Ok(channel) => channel,
        Err(why) => return why.into(),
    };
    if wish.queue == wish::Queue::Clear {
        let removed = music.servers().get_mut(&guild).map_or(0, |s| s.queue.clear_waiting());
        redraw(ctx, music, guild);
        return wish::note(wish.queue, removed, &[], 0);
    }
    let lookups: Vec<_> = wish
        .songs
        .into_iter()
        .map(|wish| {
            let music = music.clone();
            tokio::spawn(async move { music.lookup.find(&super::parse_wish(&wish)?).await })
        })
        .collect();
    let (mut added, mut missing, mut removed, mut extra) = (Vec::new(), 0, 0, String::new());
    for lookup in lookups {
        let Ok(Ok(found)) = lookup.await else {
            missing += 1;
            continue;
        };
        // Only now that there's something to replace it with.
        if wish.queue == wish::Queue::Replace && added.is_empty() {
            removed += empty(music, guild);
        }
        // Its own reply says what fitted in the queue: "Added ...", perhaps with a line about following.
        match add(ctx, music, (guild, channel, text), found.songs, found.name.as_deref()).await {
            Ok(reply) => {
                let (first, more) = reply.split_once('\n').unwrap_or((reply.as_str(), ""));
                added.push(first.trim_start_matches("Added ").to_owned());
                extra += more;
            }
            Err(why) => {
                extra += &why;
                break;
            }
        }
    }
    let note = wish::note(wish.queue, removed, &added, missing);
    [note, extra]
        .into_iter()
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join("\n")
}

/// What someone in this server is playing, from their status.
fn playing(ctx: &serenity::Context, guild: GuildId, user: UserId) -> Option<Heard> {
    follow::heard(&ctx.cache.guild(guild)?.presences.get(&user)?.activities)
}

/// Joins the call if needed and plays what someone plays, until `/play`, `/stop` or they leave. Returns the reply.
pub async fn listen_to(
    ctx: &serenity::Context,
    music: &Arc<Music>,
    (guild, channel, text): (GuildId, ChannelId, ChannelId),
    user: UserId,
    name: &str,
) -> String {
    if channel_of(ctx, guild, user) != Some(channel) {
        return format!("{} has to be in the call with you.", super::plain(name));
    }
    if let Err(why) = join(ctx, music, guild, channel, text).await {
        return why.into();
    }
    if let Some(server) = music.servers().get_mut(&guild) {
        server.queue.clear_waiting();
        server.queue.set_looping(Some(false)); // they choose the songs now
        server.follow = Some(Follow::new(user, name.to_owned()));
    }
    let heard = playing(ctx, guild, user);
    if heard.is_none() {
        // Enough to tell "Discord sends nothing" (offline, invisible, not shared) from "sent, but not understood".
        let seen = ctx.cache.guild(guild).map(|g| match g.presences.get(&user) {
            Some(presence) => format!("{:?}, {}", presence.status, follow::outline(&presence.activities)),
            None => "offline or invisible".into(),
        });
        eprintln!("music: /listen saw no music: {}", seen.unwrap_or_default());
    }
    let name = super::plain(name);
    let reply = if heard.is_some() {
        format!("Following {name}.")
    } else {
        format!(
            "Following {name}, but I see no music in their Discord status yet. I'll start when I do.\n\
             It follows Spotify: Discord's User Settings > Connections > Spotify, with \"Display Spotify as your status\" \
             on. For YouTube Music, use /play with a link instead."
        )
    };
    follow_on(ctx, music, guild, user, heard);
    reply
}

/// Takes in the status of someone in this server, and changes songs if the bot follows them.
fn follow_on(ctx: &serenity::Context, music: &Arc<Music>, guild: GuildId, user: UserId, heard: Option<Heard>) {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as u64);
    {
        let mut servers = music.servers();
        let Some(server) = servers.get_mut(&guild) else { return };
        let Some(follow) = server.follow.as_mut().filter(|f| f.user == user) else {
            return;
        };
        let song = match follow.change(heard, now) {
            Change::Nothing => return,
            Change::Resume => {
                drop(servers);
                set_paused(ctx, music, guild, Some(false));
                return;
            }
            Change::Pause(ticket) => {
                let (ctx, music) = (ctx.clone(), music.clone());
                tokio::spawn(async move {
                    tokio::time::sleep(PAUSE_AFTER).await;
                    let still = {
                        let servers = music.servers();
                        let follow = servers.get(&guild).and_then(|s| s.follow.as_ref());
                        follow.is_some_and(|f| f.is_pause(ticket))
                    };
                    if still {
                        set_paused(&ctx, &music, guild, Some(true));
                    }
                });
                return;
            }
            Change::After(song) => song,
            Change::Now(song) => {
                server.queue.skip();
                if let Some(track) = server.track.take() {
                    let _ = track.stop();
                }
                song
            }
        };
        server.queue.clear_waiting(); // only the latest counts
        server.queue.add(vec![song]);
    }
    next(ctx, music, guild);
    fetch_early(music, guild);
}

/// Deafened, Discord sends the bot nobody's sound, and everyone can see that it isn't listening.
async fn deafen(call: &mut Call, deaf: bool) {
    if let Err(e) = call.deafen(deaf).await {
        eprintln!("music: couldn't change deafening: {e}");
    }
}

/// Starts noticing when people talk, for ducking. Only that sound arrives counts: it's never decrypted (main.rs picks
/// `DecodeMode::Pass`), so the bot can't hear what anyone says.
fn listen(call: &mut Call, music: &Arc<Music>, guild: GuildId) {
    call.remove_all_global_events(); // from an earlier join
    let listener = Listener {
        music: music.clone(),
        guild,
        heard: Arc::default(),
    };
    call.add_global_event(CoreEvent::RtpPacket.into(), listener.clone());
    call.add_global_event(CoreEvent::VoiceTick.into(), listener);
}

/// Notices people talking, and moves the volume.
#[derive(Clone)]
struct Listener {
    music: Arc<Music>,
    guild: GuildId,
    /// Who sent each packet since the last tick, and its size.
    heard: Arc<Mutex<Vec<(u32, usize)>>>,
}

#[serenity::async_trait]
impl EventHandler for Listener {
    async fn act(&self, event: &EventContext<'_>) -> Option<Event> {
        match event {
            EventContext::RtpPacket(packet) => {
                let person = packet.rtp().get_ssrc();
                let mut heard = self.heard.lock().unwrap_or_else(PoisonError::into_inner);
                heard.push((person, packet.packet.len()));
            }
            // Every 20 ms. Its own list of who's talking needs decrypted sound, so it isn't used.
            EventContext::VoiceTick(_) => {
                let heard = std::mem::take(&mut *self.heard.lock().unwrap_or_else(PoisonError::into_inner));
                if let Some(server) = self.music.servers().get_mut(&self.guild)
                    && let Some(volume) = server
                        .duck
                        .as_mut()
                        .and_then(|duck| duck.step(&heard, &duck::settings()))
                    && let Some(track) = &server.track
                {
                    let _ = track.set_volume(volume * eq::FULL);
                }
            }
            _ => {}
        }
        None
    }
}

/// Picks how the music sounds in this server, until the bot leaves. `false` when nothing is on.
pub fn set_sound(ctx: &serenity::Context, music: &Arc<Music>, guild: GuildId, preset: Preset) -> bool {
    match music.servers().get(&guild) {
        Some(server) => server.sound.set(preset),
        None => return false,
    }
    redraw(ctx, music, guild); // which also saves it
    true
}

/// Switches ducking on or off; `None` switches it over.
pub async fn set_duck(ctx: &serenity::Context, music: &Arc<Music>, guild: GuildId, on: Option<bool>) {
    let on = {
        let mut servers = music.servers();
        let Some(server) = servers.get_mut(&guild) else { return };
        let on = on.unwrap_or(server.duck.is_none());
        if on == server.duck.is_some() {
            return;
        }
        // Discord's own default, if it isn't known.
        let bitrate = ctx
            .cache
            .guild(guild)
            .and_then(|g| g.channels.get(&server.voice)?.bitrate);
        server.duck = on.then(|| Ducker::new(bitrate.unwrap_or(64_000)));
        println!("music: ducking {on}, the channel has {bitrate:?} bits a second");
        if let Some(track) = &server.track {
            let _ = track.set_volume(eq::FULL);
        }
        on
    };
    redraw(ctx, music, guild);
    if let Some(call) = voice(ctx).await.and_then(|voice| voice.get(guild)) {
        deafen(&mut *call.lock().await, !on).await;
    }
}

/// Loops the song that's playing, or stops looping it.
fn switch_loop(ctx: &serenity::Context, music: &Arc<Music>, guild: GuildId) {
    if let Some(server) = music.servers().get_mut(&guild) {
        server.queue.set_looping(None);
    }
    redraw(ctx, music, guild); // which also saves it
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

/// Goes back to the song before, or starts the first one over.
fn back(ctx: &serenity::Context, music: &Arc<Music>, guild: GuildId) {
    {
        let mut servers = music.servers();
        let Some(server) = servers.get_mut(&guild) else { return };
        if !server.queue.back() {
            return;
        }
        if let Some(track) = server.track.take() {
            let _ = track.stop();
        }
    }
    next(ctx, music, guild);
}

/// Pauses or resumes; `None` switches. `false` when nothing is sounding.
pub fn set_paused(ctx: &serenity::Context, music: &Arc<Music>, guild: GuildId, paused: Option<bool>) -> bool {
    let done = music.set_paused(guild, paused);
    redraw(ctx, music, guild);
    done
}

/// Empties the queue and leaves the call. `false` when there was nothing to stop.
pub async fn leave(ctx: &serenity::Context, music: &Music, guild: GuildId) -> bool {
    let server = music.servers().remove(&guild);
    if let Some(track) = server.as_ref().and_then(|s| s.track.as_ref()) {
        let _ = track.stop();
    }
    {
        // After any drawing that's under way, which would save it again.
        let _drawn = music.drawing.lock().await;
        if let Err(e) = music.db.call(move |c| session::forget(c, guild.get())).await {
            eprintln!("music: couldn't forget what was playing: {e}");
        }
    }
    let old = music.db.call(move |c| chat::clear(c, Some(guild.get()))).await;
    delete(ctx, old);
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
        // While following someone, it waits for their next song instead.
        let idle = (next.is_none() && server.queue.now().is_none() && server.follow.is_none()).then(Ticket::issue);
        server.idle = idle;
        (next, idle)
    };
    redraw(ctx, music, guild);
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
        audio: tokio::spawn(async move { look_up(&shared, &wanted).await }),
    });
}

/// Finds a song's sound, and how loud to play it.
async fn look_up(music: &Music, song: &Song) -> Result<Audio, String> {
    let mut audio = music.lookup.audio(song).await?;
    audio.gain = loudness::gain(&music.stream, &audio).await;
    Ok(audio)
}

/// Where to get a song's sound: from a moment ago (⏮), fetched early, or now.
async fn audio(music: &Music, guild: GuildId, song: &Song) -> Result<Audio, String> {
    let early = {
        let mut servers = music.servers();
        let server = servers.get_mut(&guild).ok_or("The music was stopped.")?;
        server.fetched.retain(|(_, since, _)| since.elapsed() < FRESH);
        if let Some((_, _, audio)) = server.fetched.iter().find(|(s, _, _)| s == song) {
            return Ok(audio.clone());
        }
        server.early.take()
    };
    let (since, audio) = match early.filter(|e| e.song == *song && e.since.elapsed() < FRESH) {
        Some(early) => (early.since, early.audio.await.map_err(|e| e.to_string())??),
        None => (Instant::now(), look_up(music, song).await?),
    };
    if let Some(server) = music.servers().get_mut(&guild) {
        server.fetched.push_back((song.clone(), since, audio.clone()));
        if server.fetched.len() > KEPT {
            server.fetched.pop_front();
        }
    }
    Ok(audio)
}

/// Opens a song's sound, where it was if it's the one that a restart interrupted. Returns where it starts.
async fn source(music: &Music, guild: GuildId, song: &Song, audio: Audio) -> (Input, Duration) {
    let resume = music.servers().get_mut(&guild).and_then(|s| s.resume.take());
    if let Some((_, at)) = resume.filter(|(was, at)| was == song && *at >= WORTH_FINDING) {
        match position::open(&music.stream, &audio.url, &headers(&audio), at).await {
            Ok((input, began)) => {
                println!(
                    "music: going on at {} s (it was at {} s)",
                    began.as_secs(),
                    at.as_secs()
                );
                return (input, began);
            }
            Err(why) => eprintln!("music: starting over, couldn't find {} s: {why}", at.as_secs()),
        }
    }
    (input(music.stream.clone(), audio), Duration::ZERO)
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
        let Some(sound) = music.servers().get(&guild).map(|s| s.sound.clone()) else {
            return; // stopped in the meantime
        };
        let gain = audio.gain;
        let (source, began) = source(&music, guild, &song, audio).await;
        let tuned = match eq::tune(source, sound, gain).await {
            Ok(tuned) => tuned,
            Err(e) => {
                eprintln!("music: couldn't open {}: {e}", song.title);
                let why = "YouTube's sound couldn't be opened.";
                return ended(&ctx, &music, guild, ticket, &song, Some(why)).await;
            }
        };
        let call = match voice(&ctx).await {
            Some(voice) => voice.get(guild),
            None => None,
        };
        let Some(call) = call else {
            // The bot was taken out of the call in the meantime.
            leave(&ctx, &music, guild).await;
            return;
        };
        let fresh = {
            let mut call = call.lock().await;
            let mut servers = music.servers();
            let Some(server) = servers.get_mut(&guild).filter(|s| s.queue.is_current(ticket)) else {
                return; // skipped or stopped while it was being fetched
            };
            let track = call.play_only_input(tuned);
            // Someone may be talking as it starts.
            let duck = server.duck.as_ref().map_or(1.0, Ducker::volume);
            let _ = track.set_volume(duck * eq::FULL);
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
            // They may have paused while it was being fetched.
            let pause =
                std::mem::take(&mut server.start_paused) || server.follow.as_ref().is_some_and(Follow::is_paused);
            server.paused = pause && track.pause().is_ok();
            server.track = Some(track);
            (server.began, server.at) = (began, began);
            // A looping song keeps its player, instead of posting it again every time.
            !server.queue.is_again() || server.panel.is_none_or(|(channel, _)| channel != server.text)
        };
        fetch_early(&music, guild);
        draw(&ctx, &music, guild, fresh).await;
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
        if !server.queue.finish(ticket, why.is_some()) {
            return; // skipped, or already handled
        }
        server.track = None;
        if why.is_some() {
            server.fetched.retain(|(s, _, _)| s != song); // its address may be what's wrong
        }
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
        say(
            ctx,
            music,
            guild,
            text,
            format!("Couldn't play {}. {why}{more}", song.label()),
        )
        .await;
    }
    next(ctx, music, guild);
}

fn buttons(panel: &Panel) -> Vec<CreateActionRow> {
    let button = |press: Press, emoji: &str, works: bool| {
        CreateButton::new(press.id())
            .emoji(ReactionType::Unicode(emoji.into()))
            .style(ButtonStyle::Secondary)
            .disabled(!works)
    };
    let toggle = if panel.paused { "▶️" } else { "⏸️" };
    let switch = |press: Press, name: &str, on: bool| {
        CreateButton::new(press.id())
            .label(format!("{name}: {}", if on { "on" } else { "off" }))
            .style(if on {
                ButtonStyle::Success
            } else {
                ButtonStyle::Secondary
            })
    };
    let duck = switch(Press::Duck, "Ducking", panel.duck);
    let repeat = switch(Press::Loop, "Loop", panel.looping).disabled(!panel.can_loop);
    let row = if panel.following {
        vec![duck]
    } else {
        vec![
            button(Press::Back, "⏮️", panel.back),
            button(Press::Toggle, toggle, panel.toggle),
            button(Press::Next, "⏭️", panel.next),
            repeat,
            duck,
        ]
    };
    vec![CreateActionRow::Buttons(row)]
}

/// Brings the player message up to date, without waiting for it.
fn redraw(ctx: &serenity::Context, music: &Arc<Music>, guild: GuildId) {
    let (ctx, music) = (ctx.clone(), music.clone());
    tokio::spawn(async move { draw(&ctx, &music, guild, false).await });
}

/// Draws the player message as things are now. `fresh` (a new song) posts it again at the bottom of the chat and
/// removes the old one; otherwise the one that's there is edited.
async fn draw(ctx: &serenity::Context, music: &Music, guild: GuildId, fresh: bool) {
    let _one_at_a_time = music.drawing.lock().await;
    // Everything that changes the music ends up here, so this is where it's saved.
    save(music, guild).await;
    let (panel, old, channel) = {
        let servers = music.servers();
        let Some(server) = servers.get(&guild) else { return };
        let panel = server
            .queue
            .panel(server.track.is_some(), server.paused, server.duck.is_some());
        let mut panel = panel;
        if let Some(follow) = &server.follow {
            panel.text += &format!("\nFollowing {}", super::plain(&follow.name));
            panel.following = true;
        }
        (panel, server.panel, server.text)
    };
    let text = crate::mentions::fit_discord(&panel.text);
    if !fresh {
        let Some((channel, message)) = old else { return };
        let edit = EditMessage::new()
            .content(text)
            .components(buttons(&panel))
            .allowed_mentions(CreateAllowedMentions::new());
        if let Err(e) = channel.edit_message(&ctx.http, message, edit).await {
            eprintln!("music: couldn't update the player: {e}");
        }
        return;
    }
    let message = CreateMessage::new()
        .content(text)
        .components(buttons(&panel))
        .flags(serenity::MessageFlags::SUPPRESS_NOTIFICATIONS)
        .allowed_mentions(CreateAllowedMentions::new());
    let sent = match channel.send_message(&ctx.http, message).await {
        Ok(sent) => sent.id,
        Err(e) => return eprintln!("music: couldn't post the player in {channel}: {e}"),
    };
    posted(ctx, music, guild, Kind::Player, channel, sent).await;
    let stopped = match music.servers().get_mut(&guild) {
        Some(server) => {
            server.panel = Some((channel, sent));
            false
        }
        None => true,
    };
    if stopped {
        // While it was being posted: nothing else will remove it.
        let old = music.db.call(move |c| chat::clear(c, Some(guild.get()))).await;
        delete(ctx, old);
    }
}

/// A button on the player message. Same rule as the commands: only people in the call.
async fn on_button(ctx: &serenity::Context, music: &Arc<Music>, pressed: &serenity::ComponentInteraction) {
    let (Some(press), Some(guild)) = (Press::from_id(&pressed.data.custom_id), pressed.guild_id) else {
        return;
    };
    let refusal = if music.servers().contains_key(&guild) {
        let allowed = same_call(channel_of(ctx, guild, pressed.user.id), bots_channel(ctx, guild).await);
        // A press can arrive just as following starts, before the buttons are gone.
        let theirs = press != Press::Duck && music.following(guild);
        allowed.err().or(theirs.then_some(FOLLOWING))
    } else {
        Some("This player is over. Start again with `/play`.") // the bot restarted since
    };
    let response = match refusal {
        Some(why) => {
            CreateInteractionResponse::Message(CreateInteractionResponseMessage::new().content(why).ephemeral(true))
        }
        None => CreateInteractionResponse::Acknowledge,
    };
    if let Err(e) = pressed.create_response(&ctx.http, response).await {
        eprintln!("music: couldn't answer a button: {e}");
    }
    if refusal.is_some() {
        return;
    }
    match press {
        Press::Back => back(ctx, music, guild),
        Press::Toggle => {
            set_paused(ctx, music, guild, None);
        }
        Press::Next => {
            skip(ctx, music, guild);
        }
        Press::Loop => switch_loop(ctx, music, guild),
        Press::Duck => set_duck(ctx, music, guild, None).await,
    }
}

/// Notes a new music message, and deletes the ones it replaces.
pub async fn posted(
    ctx: &serenity::Context,
    music: &Music,
    guild: GuildId,
    kind: Kind,
    channel: ChannelId,
    message: MessageId,
) {
    let new = (channel.get(), message.get());
    let old = music.db.call(move |c| chat::replace(c, guild.get(), kind, new)).await;
    delete(ctx, old);
}

/// Deletes music messages, without waiting for it. One that's already gone is fine.
fn delete(ctx: &serenity::Context, places: Result<Vec<chat::Place>, crate::db::DbError>) {
    let places = match places {
        Ok(places) => places,
        Err(e) => return eprintln!("music: couldn't look up old messages: {e}"),
    };
    let http = ctx.http.clone();
    tokio::spawn(async move {
        for (channel, message) in places {
            let _ = ChannelId::new(channel)
                .delete_message(&http, MessageId::new(message))
                .await;
        }
    });
}

fn unix_now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64)
}

/// Saves a server's music, for `carry_on` after a restart. Call it only while holding `drawing`.
async fn save(music: &Music, guild: GuildId) {
    // Asking the track takes a moment, and by then another song may be on.
    let track = music.servers().get(&guild).and_then(|s| s.track.clone());
    let info = match &track {
        Some(track) => tokio::time::timeout(Duration::from_secs(1), track.get_info()).await,
        None => return save_as_is(music, guild).await,
    };
    if let (Ok(Ok(info)), Some(track), Some(server)) = (info, track, music.servers().get_mut(&guild))
        && server.track.as_ref().is_some_and(|now| now.uuid() == track.uuid())
    {
        server.at = server.began + info.position;
    }
    save_as_is(music, guild).await;
}

async fn save_as_is(music: &Music, guild: GuildId) {
    let session = match music.servers().get(&guild) {
        None => return,
        Some(server) => Session {
            voice: server.voice.get(),
            text: server.text.get(),
            songs: server.queue.songs(),
            at: match (&server.track, &server.resume) {
                (Some(_), _) => server.at.as_secs(),
                // Interrupted again before it was found.
                (None, Some((song, at))) if server.queue.now() == Some(song) => at.as_secs(),
                _ => 0,
            },
            paused: server.paused || server.start_paused,
            duck: server.duck.is_some(),
            looping: server.queue.looping(),
            sound: server.sound.get(),
            follow: server.follow.as_ref().map(|f| (f.user.get(), f.name.clone())),
        },
    };
    let saved = music
        .db
        .call(move |c| session::save(c, guild.get(), &session, unix_now()));
    if let Err(e) = saved.await {
        eprintln!("music: couldn't save what's playing: {e}");
    }
}

/// Saves how far everything is: every few seconds, and when the bot is asked to stop.
pub async fn save_all(music: &Music) {
    let guilds: Vec<GuildId> = music.servers().keys().copied().collect();
    for guild in guilds {
        let _one_at_a_time = music.drawing.lock().await;
        save(music, guild).await;
    }
}

/// After a restart: joins the calls it was in and goes on with the music, where someone is still there to hear it.
fn carry_on(ctx: &serenity::Context, music: &Arc<Music>) {
    let (ctx, music) = (ctx.clone(), music.clone());
    tokio::spawn(async move {
        let sessions = match music.db.call(|c| session::take(c, unix_now())).await {
            Ok(sessions) => sessions,
            Err(e) => return eprintln!("music: couldn't read what was playing: {e}"),
        };
        println!("music: {} calls had music when the bot stopped", sessions.len());
        for (guild, session) in sessions {
            let (guild, channel) = (GuildId::new(guild), ChannelId::new(session.voice));
            let place = (guild, channel, ChannelId::new(session.text));
            if music.servers().contains_key(&guild) {
                println!("music: not carrying on: something is already playing there");
                continue;
            }
            if nobody_in(&ctx, guild, channel) {
                println!(
                    "music: not carrying on with {} songs: nobody is in the call",
                    session.songs.len()
                );
                continue;
            }
            println!("music: carrying on with {} songs", session.songs.len());
            let resume = session
                .songs
                .first()
                .cloned()
                .map(|song| (song, Duration::from_secs(session.at)));
            let done = match &session.follow {
                Some((user, name)) => {
                    listen_to(&ctx, &music, place, UserId::new(*user), name).await;
                    Ok(String::new())
                }
                None => add(&ctx, &music, place, session.songs, None).await,
            };
            if let Err(why) = done {
                eprintln!("music: couldn't carry on: {why}");
                continue;
            }
            // In time: the song is still being looked up.
            if session.follow.is_none()
                && let Some(server) = music.servers().get_mut(&guild)
            {
                server.queue.set_looping(Some(session.looping));
                server.start_paused = session.paused;
                server.resume = resume;
            }
            set_sound(&ctx, &music, guild, session.sound);
            if session.duck {
                set_duck(&ctx, &music, guild, Some(true)).await;
            }
        }
        loop {
            tokio::time::sleep(SAVE_EVERY).await;
            save_all(&music).await;
        }
    });
}

/// Removes what was up when the bot stopped: that music is over, and its buttons no longer work.
pub fn tidy_after_restart(ctx: &serenity::Context, music: &Arc<Music>) {
    let (ctx, music) = (ctx.clone(), music.clone());
    tokio::spawn(async move {
        let old = music.db.call(|c| chat::clear(c, None)).await;
        delete(&ctx, old);
    });
}

async fn say(ctx: &serenity::Context, music: &Music, guild: GuildId, channel: ChannelId, text: String) {
    let message = CreateMessage::new()
        .content(crate::mentions::fit_discord(&text))
        .flags(serenity::MessageFlags::SUPPRESS_NOTIFICATIONS)
        .allowed_mentions(CreateAllowedMentions::new());
    match channel.send_message(&ctx.http, message).await {
        Ok(sent) => posted(ctx, music, guild, Kind::Notice, channel, sent.id).await,
        Err(e) => eprintln!("music: couldn't post in {channel}: {e}"),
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
    match bots_channel(ctx, guild).await {
        Some(channel) => nobody_in(ctx, guild, channel),
        None => false,
    }
}

/// Whether a voice channel has nobody in it but bots.
fn nobody_in(ctx: &serenity::Context, guild: GuildId, channel: ChannelId) -> bool {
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

/// The player's buttons. Also leaves when everyone else has, and tidies up when someone disconnects the bot.
pub async fn on_event(framework: poise::FrameworkContext<'_, Data, Error>, event: &serenity::FullEvent) {
    let (ctx, music) = (framework.serenity_context, &framework.user_data.music);
    if let serenity::FullEvent::InteractionCreate {
        interaction: serenity::Interaction::Component(pressed),
    } = event
    {
        return on_button(ctx, music, pressed).await;
    }
    if let serenity::FullEvent::PresenceUpdate { new_data } = event {
        if let Some(guild) = new_data.guild_id {
            follow_on(ctx, music, guild, new_data.user.id, follow::heard(&new_data.activities));
        }
        return;
    }
    if let serenity::FullEvent::CacheReady { .. } = event {
        if music.first_ready() {
            carry_on(ctx, music); // only now does it know who is in which call
        }
        return;
    }
    let serenity::FullEvent::VoiceStateUpdate { new, .. } = event else {
        return;
    };
    let Some(guild) = new.guild_id else { return };
    if !music.servers().contains_key(&guild) {
        return;
    }
    if new.user_id == ctx.cache.current_user().id && new.channel_id.is_none() {
        leave(ctx, music, guild).await;
        return;
    }
    if new.user_id == ctx.cache.current_user().id
        && let Some(channel) = new.channel_id
        && let Some(server) = music.servers().get_mut(&guild)
    {
        server.voice = channel; // someone moved it
    }
    let here = bots_channel(ctx, guild).await;
    let gone = {
        let mut servers = music.servers();
        let follow = servers.get_mut(&guild).map(|s| &mut s.follow);
        follow.and_then(|f| f.take_if(|f| f.user == new.user_id && new.channel_id != here))
    };
    if gone.is_some() {
        next(ctx, music, guild); // updates the player, and leaves in a while if nothing is playing
    }
    if alone(ctx, guild).await {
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

    #[tokio::test]
    async fn a_reconnect_doesnt_carry_on_again() {
        let music = Music::new(vec![], Db::in_memory());
        assert!(music.first_ready());
        assert!(!music.first_ready());
    }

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
