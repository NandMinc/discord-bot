# discord-bot
A Discord bot by Matt and Nathan, in Rust with [poise](https://docs.rs/poise).

How we work on it (two people, each with Claude Code): see [CLAUDE.md](CLAUDE.md) and [docs/PROGRESS.md](docs/PROGRESS.md).
What it does and how it's built: [docs/DESIGN.md](docs/DESIGN.md).

## Running your own test bot

Matt and Nathan each have their own test bot, both in one private test server, so a change can be tried in seconds on
your own PC. Never use the live bot's token here: both would answer everything.

1. Install Rust with [rustup](https://rustup.rs) (on Windows it also needs the Visual Studio C++ Build Tools, which the
   installer offers), [Node](https://nodejs.org) 22 or newer and [Python](https://www.python.org/downloads/) 3.10 or
   newer.
2. Make your bot: [Discord developer portal](https://discord.com/developers/applications) > New Application, named so
   you can tell them apart, like "Hu Tao (Matt test)".
3. On its **Bot** page, under **Privileged Gateway Intents**, turn on **Message Content** and **Presence** and save.
   Without them Discord refuses the connection ("disallowed intents").
4. Invite it to the test server: **OAuth2 > URL Generator**, tick `bot` and `applications.commands`, then
   `Administrator` (fine in a private test server, never on a real one), and open the URL.
5. Copy `.env.example` to `.env`. Put your bot's token (Bot > Reset Token) in `DISCORD_TOKEN` and the test server's ID
   in `DEV_GUILD_ID`, so commands appear at once. A `GEMINI_API_KEY` of your own is optional, for the AI. `.env` is
   ignored by git: never commit it.
6. `node tools/dev.mjs` sets up what music needs, builds and starts the bot. Ctrl+C stops it; run it again after a
   change.

If a token is ever committed or shared, reset it in the developer portal at once.
