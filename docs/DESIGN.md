# Design

What the bot does and how it's built. Update this in the same PR when a decision changes (CLAUDE.md).

## What it does

- `/ping`: answers with the gateway latency, to prove that the setup works.
- `/chat <message>`: asks Google Gemini, in a casual voice that is good at game recommendations (see AI below).

## Stack

- **Rust**, stable, edition 2024 (`rust-version` 1.88 in `Cargo.toml`).
- **[poise](https://docs.rs/poise) 0.7** on **serenity 0.12**: the command framework. A command is an async
  function with `#[poise::command(slash_command)]`; its doc comment becomes its description in Discord.
- **tokio**: the async runtime. **dotenvy**: reads a local `.env` in development.

Chosen by Matt and Nathan (Dec 16). Why Rust over discord.js: the compiler catches most
mistakes before the bot runs, and it ships as one small binary that's cheap to host. What it costs: slow first
builds, and tests have to avoid serenity's HTTP client, which is hard to fake (see Testing).

## How it's built

- **Slash commands only**, no prefix commands, so the bot needs no privileged intents (no Message Content).
- **Settings** come from the environment (`src/config.rs`): `DISCORD_TOKEN` (required) and `DEV_GUILD_ID`
  (optional). With `DEV_GUILD_ID` set, commands register in that server and appear at once. Without it, they
  register globally, which can take a while to show up. The token never appears in logs or errors.
- **Registration** happens on every start, from `commands::all()`.
- **Shared state** lives in `Data` (`src/main.rs`).
- **Storage** (#7): one SQLite file, `DATABASE_PATH` (default `bot.db` locally, `/data/bot.db` in the image), through
  `rusqlite` with SQLite built in (no system library). `Data.db` (`src/db/`) runs every query on tokio's blocking
  pool (`db.call(|conn| ...)`). The schema is a list of migrations in `src/db/mod.rs`, applied at startup in order and
  counted in `PRAGMA user_version`: add a new entry for a new table, never edit one that has shipped. A database
  from a newer bot is refused rather than guessed at. WAL mode, so a crash can't corrupt it. Tests use
  `Db::in_memory()`.

## AI (`/chat`)

- **Gemini's free tier, never billed.** The key (`GEMINI_API_KEY`) comes from a Google project with no billing
  account, so there is nothing to charge. Past the quota Gemini returns errors, not bills. Free-tier prompts may be
  used by Google to improve its products, so server members should know their `/chat` messages go to Google.
- **Model:** `GEMINI_MODEL`, default `gemini-3.6-flash`, asked for `LOW` thinking: faster, and less of the quota.
- **Out of usage:** Gemini's daily quota resets at midnight Pacific. When a 429 names the daily quota, the bot says
  "Out of AI usage for today" with the reset time (a Discord timestamp, shown in each reader's own zone) and makes
  no more calls until then. A per-minute 429 or a 5xx says "busy, try again in a minute". A 429 that names neither
  says "out of usage for now" without blocking the day. `GEMINI_DAILY_LIMIT`, when set, stops the bot by itself
  first. Pacific midnight is computed with the US daylight-saving rules (`src/ai/quota.rs`), no time-zone database.
- **Abuse:** a 10-second cooldown per user; replies allow no mentions, so a model reply can't ping anyone; the
  question is capped at 1,000 characters and the reply at Discord's 2,000.
- **Shape:** `ai::Model` is the one thing that calls out; `Ai::ask` holds the quota logic. Tests use a fake `Model`.

## Hosting

Runs on Nathan's TrueNAS home server as a container, deployed like Honed and Dailies (#13):

- **The image** (`Dockerfile`): compiled in a Rust stage, run from `gcr.io/distroless/cc-debian12:nonroot` (no shell,
  uid 65532). CI (`.github/workflows/test.yml`, job `image`) builds it on every PR and checks it runs read-only as
  nonroot and never prints the token. On `main` it's pushed as `ghcr.io/nandminc/discord-bot:<commit>`, and
  `publish` moves `:main` once the tests pass.
- **Deploys:** the server's deploy script pulls `:main`, restarts the bot and checks **`GET /health`**
  (`src/health.rs`): 200 while connected to Discord, 503 before that or after the connection drops, 404 for any
  other path. It listens on `HEALTH_PORT` (default 8080). The server publishes it on 127.0.0.1 only. A version
  that doesn't reach 200 within 2 minutes is rolled back.
- **Data:** the server mounts a folder at `/data` (the root is read-only), so `bot.db` survives updates. It is
  backed up with the rest of `pool2/apps` (nightly to pool1).
- **Secrets:** the server's `.env` holds `DISCORD_TOKEN` (and later `GEMINI_API_KEY`), put there by Nathan.
- **Restarts end nothing important** (no state in memory yet), but a restart drops the gateway connection for a few
  seconds.

## Testing

Tests never talk to the real Discord, and CI holds no token (CLAUDE.md). So:

- a command's logic lives in a plain function (`ping::reply`) that is tested directly. The `#[poise::command]`
  function around it only passes data between Discord and that function, and stays thin.
- `commands::tests` checks every command against Discord's rules for names and descriptions, so a bad command
  fails in CI instead of breaking registration at startup.

## Open questions

- Custom personalities (characters) for `/chat`: how they're chosen and stored.
