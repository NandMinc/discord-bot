# discord-bot
A Discord bot by Matt and Nathan, in Rust with [poise](https://docs.rs/poise).

How we work on it (two people, each with Claude Code): see [CLAUDE.md](CLAUDE.md) and [docs/PROGRESS.md](docs/PROGRESS.md).
What it does and how it's built: [docs/DESIGN.md](docs/DESIGN.md).

## Running it locally

1. Install Rust with [rustup](https://rustup.rs). On Windows it also needs the Visual Studio C++ Build Tools, which
   the installer offers.
2. Make a bot: [Discord developer portal](https://discord.com/developers/applications) > New Application > Bot >
   Reset Token, and copy the token.
3. On the same Bot page, under **Privileged Gateway Intents**, turn on **Message Content Intent** and save. Without
   it Discord refuses the connection ("disallowed intents").
4. Invite it to a test server: OAuth2 > URL Generator, tick `bot` and `applications.commands`, open the URL.
5. Copy `.env.example` to `.env` and paste the token into `DISCORD_TOKEN`. To have commands appear at once, set
   `DEV_GUILD_ID` to the test server's ID too. `.env` is ignored by git: never commit it.
6. `cargo run`, then type `/ping` in the server, or mention the bot.

If a token is ever committed or shared, reset it in the developer portal at once.
