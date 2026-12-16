# Design

What the bot does and how it's built. Update this in the same PR when a decision changes (CLAUDE.md).

## What it does

Not decided yet. Today it has one command, `/ping`, which answers with the gateway latency, to prove that the
setup works.

## Stack

- **Rust**, stable, edition 2024 (`rust-version` 1.88 in `Cargo.toml`).
- **[poise](https://docs.rs/poise) 0.7** on **serenity 0.12**: the command framework. A command is an async
  function with `#[poise::command(slash_command)]`; its doc comment becomes its description in Discord.
- **tokio**: the async runtime. **dotenvy**: reads a local `.env` in development.

Chosen by Matt (Dec 16), to be confirmed by Nathan on PR #3. Why Rust over discord.js: the compiler catches most
mistakes before the bot runs, and it ships as one small binary that's cheap to host. What it costs: slow first
builds, and tests have to avoid serenity's HTTP client, which is hard to fake (see Testing).

## How it's built

- **Slash commands only**, no prefix commands, so the bot needs no privileged intents (no Message Content).
- **Settings** come from the environment (`src/config.rs`): `DISCORD_TOKEN` (required) and `DEV_GUILD_ID`
  (optional). With `DEV_GUILD_ID` set, commands register in that server and appear at once. Without it, they
  register globally, which can take a while to show up. The token never appears in logs or errors.
- **Registration** happens on every start, from `commands::all()`.
- **Shared state** lives in `Data` (`src/main.rs`), empty for now. A database, if needed, will be decided in its
  own PR.

## Testing

Tests never talk to the real Discord, and CI holds no token (CLAUDE.md). So:

- a command's logic lives in a plain function (`ping::reply`) that is tested directly. The `#[poise::command]`
  function around it only passes data between Discord and that function, and stays thin.
- `commands::tests` checks every command against Discord's rules for names and descriptions, so a bad command
  fails in CI instead of breaking registration at startup.

## Open questions

- What the bot is for: its first real features.
- Hosting: where it runs, and who puts the token there (Matt or Nathan, never a Claude).
- Storage, if any feature needs it.
