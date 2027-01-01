//! The bot: reads its settings, registers the slash commands and connects to Discord.

mod ai;
mod banter;
mod commands;
mod config;
mod db;
mod draw;
mod embeds;
mod health;
mod images;
mod memory;
mod mentions;
mod meow;
mod music;
mod pictures;
mod pings;
mod purge;
mod register;
mod roles;
mod search;
mod time;
mod usage;
mod whitelist;
mod x;

use std::sync::Arc;

use poise::serenity_prelude as serenity;
use songbird::SerenityInit;

use crate::ai::Ai;
use crate::ai::gemini::Gemini;
use crate::ai::trial::Trial;
use crate::ai::venice::Venice;
use crate::config::Config;
use crate::health::Ready;

/// Whether the bot is connected to Discord, for the health check (`src/health.rs`). A static, because poise's
/// event handler is a plain function that can't capture it.
static READY: std::sync::LazyLock<Ready> = std::sync::LazyLock::new(Ready::default);

/// State shared by every command.
pub struct Data {
    /// Gemini and its quota, for answering mentions. `None` without a `GEMINI_API_KEY`.
    pub ai: Option<Ai<Gemini>>,
    /// Per-server storage (`src/db/`).
    pub db: db::Db,
    /// Each person's wait between questions to the AI.
    pub cooldowns: mentions::Cooldowns,
    /// Her exchanges with other bots.
    pub exchanges: banter::Exchanges,
    /// Music in voice channels (`src/music/`).
    pub music: Arc<music::player::Music>,
    /// What the AI used.
    pub usage: usage::Record,
    /// Pictures from the web (`src/images/`).
    pub images: images::Images,
    /// How many pictures each person had drawn today.
    pub drawings: draw::Allowance,
}
pub type Error = Box<dyn std::error::Error + Send + Sync>;
pub type Context<'a> = poise::Context<'a, Data, Error>;

#[tokio::main]
async fn main() {
    // No .env is fine (the host may set the variables itself); a broken one is worth saying.
    if let Err(e) = dotenvy::dotenv()
        && !e.not_found()
    {
        eprintln!("Couldn't read .env: {e}");
    }

    let config = match Config::from_env() {
        Ok(config) => config,
        Err(e) => {
            eprintln!("{e}");
            std::process::exit(1);
        }
    };
    let dev_guild = config.dev_guild.map(serenity::GuildId::new);
    let usage = usage::Record::beside(&config.database_path);
    let mut ai = match config.gemini {
        Some(gemini) => {
            println!("Mentions are answered by {}.", gemini.model);
            let model = Gemini::new(gemini.api_key, gemini.model).recording(usage.clone());
            Some(Ai::new(model, gemini.daily_limit))
        }
        None => {
            println!("No GEMINI_API_KEY: mentions will get \"AI isn't set up\".");
            None
        }
    };

    // Only on top of Gemini, which takes over whenever Venice can't answer, and for good when it ends.
    if let Some(venice) = config.venice {
        match ai.take() {
            Some(gemini) => {
                println!(
                    "Venice is asked first: {}, {:?}. {} draws.",
                    venice.model, venice.limits, venice.artist
                );
                let model = Venice::new(venice.api_key, venice.model, venice.artist).recording(usage.clone());
                let now = chrono::Utc::now();
                let spent = usage.spent_on(now.date_naive());
                println!("Venice: ${spent:.2} of today's budget was spent before this start.");
                ai = Some(gemini.with_trial(Trial::new(model, venice.limits).with_spent(spent, now)));
            }
            None => println!("VENICE_API_KEY needs a GEMINI_API_KEY too, to fall back on: not used."),
        }
    }

    let db = match db::Db::open(&config.database_path) {
        Ok(db) => db,
        Err(e) => {
            eprintln!("Couldn't open the database {}: {e}", config.database_path);
            std::process::exit(1);
        }
    };

    if let Some(folder) = config.tuning_dir {
        let folder = std::path::PathBuf::from(folder);
        tokio::spawn(music::eq::follow(folder.join("eq.txt"), music::eq::apply));
        tokio::spawn(music::eq::follow(folder.join("duck.txt"), music::duck::apply));
    }
    let music = Arc::new(music::player::Music::new(config.ytdlp, db.clone()));

    // The health check answers 503 from the start and 200 once connected. Inside a container it listens on every
    // address; the host publishes the port on 127.0.0.1 only.
    match tokio::net::TcpListener::bind(("0.0.0.0", config.health_port)).await {
        Ok(listener) => {
            tokio::spawn(health::serve(listener, READY.clone()));
        }
        Err(e) => {
            eprintln!("Couldn't open the health check on port {}: {e}", config.health_port);
            std::process::exit(1);
        }
    }

    let stopping = music.clone(); // to save it when the bot is asked to stop
    let framework = poise::Framework::builder()
        .options(poise::FrameworkOptions {
            commands: commands::all(),
            event_handler: |framework, event| {
                Box::pin(async move {
                    track_connection(event);
                    roles::discord::on_event(framework, event).await;
                    x::discord::on_event(framework, event).await;
                    embeds::discord::on_event(framework, event).await;
                    purge::discord::on_event(framework, event).await;
                    music::player::on_event(framework, event).await;
                    images::discord::on_event(framework, event).await;
                    if let serenity::FullEvent::Message { new_message } = event {
                        meow::on_message(framework.serenity_context, new_message, framework.user_data).await?;
                        mentions::on_message(framework.serenity_context, new_message, framework.user_data).await?;
                    }
                    Ok(())
                })
            },
            ..Default::default()
        })
        .setup(move |ctx, ready, framework| {
            Box::pin(async move {
                let commands = &framework.options().commands;
                match dev_guild {
                    Some(guild) => poise::builtins::register_in_guild(ctx, commands, guild).await?,
                    None => register::register_globally(&ctx.http, commands).await?,
                }
                println!("Logged in as {}.", ready.user.name);
                READY.set(true);
                music::player::tidy_after_restart(ctx, &music);
                Ok(Data {
                    ai,
                    db,
                    cooldowns: Default::default(),
                    exchanges: Default::default(),
                    music,
                    usage,
                    images: images::Images::new(config.serpapi_key),
                    drawings: Default::default(),
                })
            })
        })
        .build();

    // Message Content (privileged: switched on in the developer portal, Bot > Privileged Gateway Intents) lets the
    // bot read the channel's recent messages as context for the AI (`src/mentions.rs`).
    // Presences (privileged too): what people are playing, for /listen (`src/music/follow.rs`).
    let intents = serenity::GatewayIntents::non_privileged()
        | serenity::GatewayIntents::MESSAGE_CONTENT
        | serenity::GatewayIntents::GUILD_PRESENCES;
    let client = serenity::ClientBuilder::new(&config.token, intents)
        .framework(framework)
        // Pass: voices are never decrypted. The bot only notices that someone is talking (ducking, src/music/).
        .register_songbird_from_config(songbird::Config::default().decode_mode(songbird::driver::DecodeMode::Pass))
        .await;
    let result = match client {
        Ok(mut client) => {
            // Asked to stop (an update, or Ctrl+C): sign off properly, so Discord takes the bot out of its calls at
            // once and the next start can join them again. Music carries on there (`src/music/session.rs`).
            let shards = client.shard_manager.clone();
            tokio::spawn(async move {
                asked_to_stop().await;
                println!("Stopping.");
                let save = music::player::save_all(&stopping);
                let _ = tokio::time::timeout(std::time::Duration::from_secs(3), save).await;
                let _ = tokio::time::timeout(std::time::Duration::from_secs(3), shards.shutdown_all()).await;
                std::process::exit(0);
            });
            client.start().await
        }
        Err(e) => Err(e),
    };
    if let Err(e) = result {
        eprintln!("The bot stopped: {e}");
        std::process::exit(1);
    }
}

/// Waits for the host (SIGTERM) or Ctrl+C to ask the bot to stop. Without this, the first process in a container
/// ignores SIGTERM, and every update waited 10 seconds before killing it.
async fn asked_to_stop() {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{SignalKind, signal};
        if let Ok(mut terminate) = signal(SignalKind::terminate()) {
            tokio::select! {
                _ = terminate.recv() => return,
                _ = tokio::signal::ctrl_c() => return,
            }
        }
    }
    let _ = tokio::signal::ctrl_c().await;
}

/// Keeps `READY` in step with the gateway connection.
fn track_connection(event: &serenity::FullEvent) {
    match event {
        serenity::FullEvent::Ready { .. } | serenity::FullEvent::Resume { .. } => READY.set(true),
        serenity::FullEvent::ShardStageUpdate { event } => {
            READY.set(event.new == serenity::ConnectionStage::Connected);
        }
        _ => {}
    }
}
