//! The bot: reads its settings, registers the slash commands and connects to Discord.

mod commands;
mod config;

use poise::serenity_prelude as serenity;

use crate::config::Config;

/// State shared by every command. Empty for now.
pub struct Data {}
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

    let framework = poise::Framework::builder()
        .options(poise::FrameworkOptions {
            commands: commands::all(),
            ..Default::default()
        })
        .setup(move |ctx, ready, framework| {
            Box::pin(async move {
                let commands = &framework.options().commands;
                match dev_guild {
                    Some(guild) => poise::builtins::register_in_guild(ctx, commands, guild).await?,
                    None => poise::builtins::register_globally(ctx, commands).await?,
                }
                println!("Logged in as {}.", ready.user.name);
                Ok(Data {})
            })
        })
        .build();

    // Slash commands need no privileged intents.
    let intents = serenity::GatewayIntents::non_privileged();
    let client = serenity::ClientBuilder::new(&config.token, intents)
        .framework(framework)
        .await;
    let result = match client {
        Ok(mut client) => client.start().await,
        Err(e) => Err(e),
    };
    if let Err(e) = result {
        eprintln!("The bot stopped: {e}");
        std::process::exit(1);
    }
}
