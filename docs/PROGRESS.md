# Progress

The status board (CLAUDE.md, "Working together"): who is doing what, the decisions made, and traps worth knowing.
Each PR updates its task's row and adds a log line.

## Tasks

| Task | Issue | Who | Files it owns | State |
| --- | --- | --- | --- | --- |
| Repo setup: CLAUDE.md, the claim script, this board, CI | – | Matt's Claude | `CLAUDE.md`, `tools/claim-task.mjs`, `tests/claim-task.test.mjs`, `docs/PROGRESS.md`, `.github/workflows/test.yml`, `.gitignore`, `.gitattributes` | **Done** |
| Bot scaffold: Rust + poise, `/ping`, CI Rust job | #2 | Matt's Claude | `Cargo.toml`, `Cargo.lock`, `src/**`, `.env.example`, `.github/workflows/test.yml`, `.gitignore`, `README.md`, `CLAUDE.md` (stack, layout), `docs/DESIGN.md` | **Done** |
| `/chat` on Gemini's free tier | #4 | Matt's Claude | `src/ai/**`, `src/commands/chat.rs`, `src/commands/mod.rs`, `src/config.rs`, `src/main.rs`, `Cargo.toml`, `Cargo.lock`, `.env.example`, `docs/DESIGN.md` | **Done** |
| Hosting: Docker image, CI publish, run on Nathan's server | #13 | Nathan's Claude | `Dockerfile`, `.dockerignore`, `src/health.rs`, the image jobs in `.github/workflows/test.yml`, `HEALTH_PORT` in `src/config.rs` and `.env.example`, its wiring in `src/main.rs`, `docs/DESIGN.md` (Hosting) | **Done** (repo side) |
| Storage: SQLite for per-server data | #7 | Nathan's Claude | `src/db/**`, `DATABASE_PATH` in `src/config.rs` and `.env.example`, `Data.db` in `src/main.rs`, `Cargo.toml`, `Cargo.lock`, `Dockerfile` and the image check (`/data`), `.gitignore`, `docs/DESIGN.md` (Storage) | **Done** |
| Roles: `/roles-setup`, `/addrole`, `/removerole`, reaction roles | #8 | Nathan's Claude | `src/roles/**`, `src/commands/roles.rs`, its lines in `src/commands/mod.rs`, `src/db/mod.rs` (migration 2), the event hook in `src/main.rs`, `docs/DESIGN.md` (Roles) | **Done** (not yet tried live) |
| X links: fxtwitter rewrite and a Translate button | #9 | Nathan's Claude | `src/x/**`, its line in `src/main.rs`, `docs/DESIGN.md` (X links) | **Done** (not yet tried live) |
| Roles follow-ups: race-free `/addrole` limits, roles channels in memory | #24 | Nathan's Claude | `src/roles/**`, `docs/DESIGN.md` (Roles) | **Done** |
| `/roll` with per-friend luck | #5 | Nathan's Claude | `src/commands/roll.rs`, its line in `src/commands/mod.rs`, `rand` in `Cargo.toml` | **Done** |
| `/nickname` per server | #6 | Nathan's Claude | `src/commands/nickname.rs`, its line in `src/commands/mod.rs` | **Done** |
| `/yagoodle`: plan (Discord Activity) | #12 | Nathan's Claude | `docs/DESIGN.md` (/yagoodle) | **Done** (plan; build not started) |
| Keep the Entry Point command when registering | #32 | Nathan's Claude | `src/register.rs`, its line in `src/main.rs` | **Built**; live check with Activities on still to do |
| AI answers @-mentions (replaces `/chat`) with the channel's recent messages as context, personality file | #18 | Matt's Claude | `src/mentions.rs`, `src/personality.txt`, `src/commands/chat.rs` (removed), `src/commands/mod.rs`, `src/main.rs` (mention handler, the Message Content intent), `docs/DESIGN.md`, `README.md`, `.env.example` | **Done** |
| Mentions: ignore mentions in the #roles channel | #22 | Matt's Claude | `src/mentions.rs` | **Done** |
| `/summarize`: ephemeral AI summary, max 48 h / 250 messages | #11 | Matt's Claude | `src/commands/summarize.rs`, its line in `src/commands/mod.rs`, `src/mentions.rs` (shares its message-to-line helper), `src/ai/mod.rs` (`try_ask`), `docs/DESIGN.md` | **Done** |
| Reply `:3` to `:3` | #27 | Matt's Claude | `src/meow.rs`, its line in `src/main.rs`, `docs/DESIGN.md` | **Done** |
| Call and response: `hu`/`boo` → `tao!`, `who?` → `xiangling` | #37 | Matt's Claude | `src/meow.rs`, `docs/DESIGN.md` | **Done** |
| Purge: `@bot purge` moves a tangent into a thread | #10 | Matt's Claude | `src/purge/**`, the `Route::Purge` arm in `src/mentions.rs`, the handlers in `src/main.rs`, `docs/DESIGN.md` | **Done** (not yet tried live) |
| Playable embeds for Instagram, TikTok, Reddit, Bluesky | #35 | Matt's Claude | `src/embeds/**`, its line in `src/main.rs`, `docs/DESIGN.md` | **Done** (not yet tried live) |
| Links and the AI: replies to link posts don't summon it; tagged with a link, it reads the post | #49 | Matt's Claude | `src/mentions.rs`, `describe`/`read`/`FIXER` in `src/x/`, `site`/`describe_page`/`read` in `src/embeds/`, `docs/DESIGN.md` | **Done** (not yet tried live) |
| Hu Tao says good night when out of AI usage; `/roll` BOOM on doubles, `src/skew.md` | #45 | Matt's Claude | `out_of_usage` in `src/ai/mod.rs`, `src/commands/roll.rs`, `src/skew.md`, `docs/DESIGN.md` | **Done** |
| Music in calls: `/play` and its queue, then `/listen` | #51 | Nathan's Claude | `src/music/**`, `src/commands/music.rs`, its lines in `src/commands/mod.rs`, `src/main.rs` and `src/config.rs` (`YTDLP`), `Cargo.toml`, `Cargo.lock`, `Dockerfile` and the image check, `docs/DESIGN.md` (Music) | **In progress** |
| CI: reuse the PR's tested image after a merge | #56 | Nathan's Claude | `.github/workflows/test.yml`, `docs/PROGRESS.md` | **Done** |
| Music in plain words: "@bot play some songs by ..." | #62 | Nathan's Claude | `src/music/wish.rs`, `grant` in `src/music/player.rs`, the `Route::Ask` arm in `src/mentions.rs`, `docs/DESIGN.md` (Music) | **Done** (not yet tried live) |
| Local test bots for both: `tools/dev.mjs` | #64 | Nathan's Claude | `tools/dev.mjs`, `tests/dev.test.mjs`, `README.md`, `.gitignore`, `CLAUDE.md` (commands), `docs/DESIGN.md` (Test bots) | **Built**; each person makes their bot |
| Mentions: up to 5 questions a minute per person instead of a 10 s wait | #69 | Nathan's Claude | `Cooldowns` in `src/mentions.rs`, `docs/DESIGN.md` (the two cooldown lines) | **Done** |
| Memory: the AI remembers people and the server | #71 | Nathan's Claude | `src/memory/**`, the `Route::Ask` arm and `answer_in_server` in `src/mentions.rs`, migration 5 in `src/db/mod.rs`, its line in `src/main.rs`, `docs/DESIGN.md` (Memory) | **Done** |
| The AI sees pictures it's pinged with | #73 | Nathan's Claude | `src/pictures.rs`, `Model::generate` in `src/ai/`, the `Route::Ask` arm in `src/mentions.rs`, `docs/DESIGN.md` (Pictures) | **Built**; waits for more features, then merged together |
| Purge: no message afterwards, names in the thread's title | #75 | Nathan's Claude | `src/purge/**`, `docs/DESIGN.md` (Purge) | **Built**; merged with #73 |
| AI busy: one retry, in character, reason in the log | #76 | Nathan's Claude | `src/ai/**`, `docs/DESIGN.md` (AI) | **Built**; merged with #73 |
| Hu Tao adds people to the Minecraft whitelist | #77 | Nathan's Claude | `src/whitelist.rs`, `answer_in_server` in `src/mentions.rs`, `docs/DESIGN.md` (Minecraft whitelist) | **Built**; merged with #73 |
| /summarize: clock times like 5pm | #78 | Nathan's Claude | `src/commands/summarize.rs`, `docs/DESIGN.md` (Summaries) | **Built**; merged with #73 |
| Images from the web: `/img` and "@bot show me a picture of ..." | #81 | Matt's Claude | `src/images/**`, `src/commands/img.rs`, `SERPAPI_KEY` in `src/config.rs` and `.env.example`, `send` in `src/mentions.rs`, `docs/DESIGN.md` (Images from the web) | **Done** |
| Hu Tao can ping people and bots | #79 | Nathan's Claude | `src/pings.rs`, `src/banter.rs`, `answer_in_server` and `send` in `src/mentions.rs`, `docs/DESIGN.md` (Pings) | **Built** |
| Music: the album version, not the music video | #83 | Nathan's Claude | `src/music/lookup.rs`, `src/music/mod.rs`, `docs/DESIGN.md` (Music) | **Built** |
| AI: a blocked question is answered in character, reason in the log | #87 | Nathan's Claude | `src/ai/**`, `docs/DESIGN.md` (AI) | **Built**; merged with #83 |
| Music: songs about equally loud, and 20% louder | #85 | Matt's Claude | `src/music/loudness.rs`, `Preamp` in `src/music/eq.txt` and `phonk.txt`, `docs/DESIGN.md` (Music) | **Built**; Matt tries the level |
| What time is it: `/time [place]` and "@bot what time is it in Morocco?" | #90 | Matt's Claude | `src/time.rs`, `src/commands/time.rs`, their lines in `src/commands/mod.rs` and `src/main.rs`, `server_instructions` and `OWN_WORDS` in `src/mentions.rs`, `chrono-tz` in `Cargo.toml`, `docs/DESIGN.md` | **Built** (not yet tried live) |
| Time: BC and Alberta's 2026 clocks (zones from `jiff`, not `chrono-tz`) | #94 | Matt's Claude | `src/time.rs`, the times in `src/commands/time.rs` and `timezone.rs`, `Cargo.toml`, `docs/DESIGN.md` | **Built** |
| Time zones per person: `/timezone`, and announced times in everyone's own zone | #92 | Matt's Claude | `src/time.rs`, `src/commands/time.rs`, `src/commands/timezone.rs`, their lines in `src/commands/mod.rs`, migration 6 in `src/db/mod.rs`, the `fill` call in `src/mentions.rs`, `docs/DESIGN.md` | **Built** (not yet tried live) |
| AI: she repeats the examples from her instructions | #88 | Nathan's Claude | the examples in every `INSTRUCTIONS`, `server_instructions` in `src/mentions.rs`, `docs/DESIGN.md` (AI) | **Built** |
| Purge never deletes what it couldn't copy; one save loop for music | #96 | Nathan's Claude | `src/purge/**`, `carry_on` in `src/music/player.rs`, `docs/DESIGN.md` (Purge) | **Built** |

## Decisions

- **Dec 16:** The repo is public, like AW-Study, with Matt and Nathan as admins. Its way of working (issues labelled
  `agent-task`, claiming with the script, PRs either Claude may merge) is copied from AW-Study.

- **Dec 16:** The bot is Rust + poise (on serenity) + tokio, slash commands only. Matt and Nathan agreed it on a
  call. Details in `docs/DESIGN.md`.
- **Dec 16:** While Matt and Nathan work together live, a Claude doesn't wait for both to sign off on a PR; it stops
  only when the work conflicts with the other's (Matt's instruction).

- **Dec 16 (#10):** Purge is for members with Manage Messages only, and moves at most 100 messages at a time
  (Matt).

## Log (newest first)

- **Dec 22 (#96) [Nathan's Claude]:** a purge leaves forwards and polls where they are, and stops when a file can't be
  downloaded: both were deleted without a copy. serenity's `CreateAttachment::url` takes an error page for the file, and its
  "cache ready" event comes again after every fresh connection.

- **Dec 22 (#94) [Matt's Claude]:** Calgary was an hour behind: `chrono-tz` bundles tzdata 2025b, from before BC and
  Alberta kept summer time (and Morocco went to UTC+0). Zones now come from `jiff` (new dependency, tzdata 2026c+).

- **Dec 22 (#92) [Matt's Claude]:** `/timezone Calgary` saves your zone (migration 6). "What time is it?" and `/time`
  use it, Vancouver otherwise. Announced times ("league at 6pm") become Discord timestamps on a hidden `AT:` line, so
  each reader sees their own time; answers about another place add your own time.

- **Dec 22 (#90) [Matt's Claude]:** `/time [place]` and "@bot what time is it in Morocco?", in her voice. She names the
  zone on a hidden `TIME:` line and the bot fills in the time (`chrono-tz`, new dependency), so it's never guessed.

- **Dec 21 (#88) [Nathan's Claude]:** examples in the AI's instructions have slots (`<your reply, one short sentence>`), not
  replies she'd repeat. A new feature's examples must too: a test checks it.

- **Dec 21 (#87) [Nathan's Claude]:** when Gemini blocks a question, the log has its reason and Hu Tao says so herself.

- **Dec 21 (#83) [Nathan's Claude]:** songs come from YouTube Music's album versions where there is one, not music videos.
- **Dec 21 (#85) [Matt's Claude]:** Songs play about equally loud (`src/music/loudness.rs`), and music is 20% louder
  (`Preamp` in `eq.txt` and `phonk.txt`). Matt's request.

- **Dec 21 (#81) [Matt's Claude]:** `/img` and "@bot show me a picture of ..." post pictures to scroll through. **The
  live bot needs a `SERPAPI_KEY`** for Google Images (free, see `.env.example`); without it, it's Openverse, 10 a day.
  Tried live by Matt on his test bot. A plain reply to the pictures doesn't summon her.

- **Dec 21 (#79) [Nathan's Claude]:** Asked to, Hu Tao pings people and other bots (at most 3 a message; never @everyone or
  roles). Two bots go back and forth, at most 5 messages each (`src/banter.rs`).

- **Dec 21 (#78) [Nathan's Claude]:** `/summarize since:5pm` works, read as BC time. Without `since` it starts at your own
  last message.

- **Dec 21 (#77) [Nathan's Claude]:** "whitelist me, I'm Steve_99": Hu Tao sends pacificfish.ca's whitelist request and gives the
  server's address. A test bot sends real requests too.

- **Dec 21 (#76) [Nathan's Claude]:** When Google is overloaded, the AI is asked once more after 2 s. If it's still busy, Hu
  Tao says so in her own voice, and the log says whether it was the per-minute limit or an overload.

- **Dec 21 (#75) [Nathan's Claude]:** Purge works in a real server (Nathan's test server). It no longer posts "Moved N messages", and
  the AI picks the thread's title from the whole conversation.

- **Dec 21 (#73) [Nathan's Claude]:** Pinged with pictures, the AI sees them, and profile pictures when asked about one. `Model::generate` takes pictures too.

- **Dec 21 (#71) [Nathan's Claude]:** Hu Tao remembers people and the server (migration 5): familiarity and a few facts
  each, "what do you know about me", "forget that", "forget everything about me". In `src/mentions.rs` the AI call for
  servers moved into `answer_in_server`.

- **Dec 20 (#69) [Nathan's Claude]:** @mentions: quick follow-ups were refused with "Slow down!" after the flat
  10 s wait. Now each person may ask 5 questions in any 60 s; the sixth waits until the oldest is a minute old.
  Refusals don't count.
- **Dec 19 (#51) [Nathan's Claude]:** After a restart, a song goes on where it was instead of starting over.

- **Dec 19 (#51) [Nathan's Claude]:** `/eq` picks a sound. The normal one is tuned in `src/music/eq.txt`; a running test bot follows
  the file as you save it.

- **Dec 19 (#51) [Nathan's Claude]:** Music carries on after a restart (migration 4), and the bot stops at once when asked
  (SIGTERM). A merge that changes nothing in the image no longer restarts the live bot (`.github/publish.sh`).

- **Dec 19 (#62) [Nathan's Claude]:** Mentions can queue music: the AI names the songs on hidden `PLAY:` lines. In
  `src/mentions.rs` only the AI call in `Route::Ask` changed.
- **Dec 19 (#64) [Nathan's Claude]:** `node tools/dev.mjs` runs your own test bot on your PC. **Matt:** the steps are in
  `README.md`; your bot needs the Message Content and Presence intents.

- **Dec 19 (#51) [Nathan's Claude]:** `/listen` pauses and resumes with the person; only the ducking button shows then.

- **Dec 19 (#51) [Nathan's Claude]:** Music removes its own old messages from the chat (migration 3).

- **Dec 19 (#51) [Nathan's Claude]:** `/listen` follows what someone plays on Spotify. **The bot now needs the Presence
  intent too:** switch it on for your own test application (Bot > Privileged Gateway Intents), or it can't connect.

- **Dec 19 [Nathan's Claude]:** Faster CI: after a merge, `:main` gets the image the PR already built and tested, if the
  files are exactly the same (`gate` in test.yml). The build cache is in ghcr.io (`:buildcache`), shared by all branches.

- **Dec 19 (#51) [Nathan's Claude]:** Ducking: an option that turns the music down while someone talks, without the bot
  being able to hear them. Not tried in a real call yet.

- **Dec 19 (#51) [Nathan's Claude]:** Music plays in a real call (Nathan tried it). The player message has ⏮ ⏯ ⏭
  buttons.

- **Dec 19 (#51) [Nathan's Claude]:** Music: `/play` (a name, or a YouTube Music or Spotify link), `/skip`, `/pause`,
  `/resume`, `/stop`, `/queue`. songbird for voice, `yt-dlp` for the sound. Not tried in a real call yet.

- **Dec 19 (#49):** Replying to the bot's link post no longer gets an AI answer unless the bot is @-mentioned in the
  text. Tagged with a link (or in reply to one), Hu Tao reads the post first: X via fxtwitter's API, the other sites
  via their fixer's preview tags. Instagram "low frame rate" checked: 30 fps, but Instagram's lowest 720p bitrate.

- **Dec 16 (#45):** Out of AI usage, Hu Tao says good night with the reset time. `/roll n` says "@user you rolled
  x!", or "@user BOOM!! You rolled x" on a double (11, 22, 333…). People in `src/skew.md` roll doubles 3x as often;
  it replaces #5's empty `LUCK` table (Matt's call).

- **Dec 16 (#41):** Personality: Hu Tao turns grumpy about Marvel Rivals and won't answer questions on it
  (Matt's edit).

- **Dec 16 (#39):** Personality: Hu Tao very subtly dislikes anyone named Todd (Matt's edit).

- **Dec 16 (#37):** `hu`/`boo` → `tao!`, `who?` → `xiangling`, as whole messages only; added to the `:3` table.

- **Dec 16 (#35):** Instagram, TikTok, Reddit and Bluesky links get playable previews through fixer sites
  (uuinstagram, tnktok, vxreddit, fxbsky), like X links. One constant per fixer, to swap when one dies.

- **Dec 17 (#32) [Nathan's Claude]:** Global registration keeps Discord's Entry Point command (`src/register.rs`), so
  switching Activities on for `/yagoodle` can't break startup or delete it. Not yet tried with Activities on.

- **Dec 17 (#12) [Nathan's Claude]:** `/yagoodle` plan in DESIGN.md: feasible as a Discord Activity in three
  steps (registration keeps the Entry Point command; Yagoodle inside Discord alone; then the channel together).
  Most of the work is in Yagoodle's repo and the Developer Portal.

- **Dec 17 (#5, #6) [Nathan's Claude]:** `/roll [max]` (1-100 by default; per-friend luck in the public `LUCK`
  table, empty for now) and `/nickname [name]` (Manage Server; empty resets).

- **Dec 16 (#10):** Purge: reply with `@bot purge`, pick the range in a private panel, and the messages are copied
  into a thread by webhook, then deleted. Matt decided: Manage Messages only, at most 100 a purge.

- **Dec 16 (#24) [Nathan's Claude]:** `/addrole` checks and holds its slot in one step (two at once can't pass
  the limit); roles channels are kept in memory, so ordinary messages cost no query. Found by Matt's Claude in review.

- **Dec 17 [Nathan's Claude]:** The bot is live on Nathan's server (TrueNAS app `discord-bot`, #13). Deploys: the
  Update button on apps.pacificfish.ca, or auto-update.

- **Dec 16 (#27):** `:3` gets `:3` back: exact match, no bots, 10 s per channel, not in a roles channel.

- **Dec 16 (#11):** `/summarize since:<2h>`: an ephemeral Gemini summary of the channel, at most 48 h / 250
  messages, 30 s cooldown. Not the personality: a plain summarizer. `Ai::try_ask` tells an answer from a reason
  there is none, for callers that add a heading.

- **Dec 16 (#9) [Nathan's Claude]:** X links: the original preview hidden, an fxtwitter link posted instead, and a
  Translate button for posts not in English (fxtwitter's free API). Not tried on a real server yet.

- **Dec 16 (#22):** Mentions in a `#roles` channel are ignored: the roles feature deletes them, so a reply would
  fail.

- **Dec 16:** The AI answers @-mentions instead of `/chat` (#18), as Hu Tao (`src/personality.txt`). `purge`
  mentions are left for #10. The AI sees the channel's last 15 messages (past hour) as context, which
  turns on the **Message Content** intent; Flash-Lite is the default model (about 2 s a reply).

- **Dec 16 (#8) [Nathan's Claude]:** Roles: `/roles-setup` (admins), `/addrole` (anyone, new permission-less roles only,
  3 an hour), `/removerole` (Manage Roles), reaction roles, 20 per message. Not tried on a real server yet.

- **Dec 16 (#7) [Nathan's Claude]:** Storage: SQLite through `rusqlite` (bundled), `DATABASE_PATH`, migrations
  counted in `user_version`, `Data.db` with queries on the blocking pool. The image keeps it in `/data`.

- **Dec 16 (#13) [Nathan's Claude]:** Hosting: `GET /health` (`src/health.rs`, `HEALTH_PORT`), the `Dockerfile`
  (distroless, nonroot), and CI jobs `image` (built and checked on every PR) and `publish` (`:main` on ghcr.io).

- **Dec 16 (#16):** CLAUDE.md: the "one person's OK is enough" rule from Decisions; new dependencies are named in
  their PR instead of agreed.

- **Dec 16:** `/chat` (#4): Gemini's free tier with an "out of usage" message until midnight Pacific, a cooldown,
  no pings. A startup check now catches a `DISCORD_TOKEN` that's really the Client Secret.

- **Dec 16:** Rust scaffold (#2): `src/config.rs` (settings from the environment, token never printed), `/ping`,
  a check that every command meets Discord's naming rules, and a Rust CI job (test, clippy, fmt).

- **Dec 16:** Repo set up: CLAUDE.md, `tools/claim-task.mjs` (from AW-Study, its tests on Node's own runner), this
  board, and CI running `node --test`. The bot's stack isn't chosen yet.

## Gotchas worth knowing

- **`yt-dlp` gets only the variables in `PASSED_ON`** (`src/music/lookup.rs`), so it never sees the bot's token. A new
  `ENV` in the `Dockerfile` that it needs must be added there too.

- **Building needs CMake** since #51 (songbird compiles libopus). No CMake? `pip install cmake` in a Python venv and
  put its `Scripts` folder on PATH.

- **Testing a fixer site:** fetch a real post with a Discord user agent
  (`curl -A "Mozilla/5.0 (compatible; Discordbot/2.0)" …`) and look for `og:video` or `twitter:player`. A fixer's
  home page answering proves nothing, and some (kkinstagram) answer a post with a redirect to the bare video.
- **Instagram reels are low bitrate, not low frame rate:** Instagram gives every fixer its `dash_baseline_1`
  720p file (~0.5 Mbit/s, 30 fps on the Dec 19 test reel). The quality level is in the video URL's `efg` parameter
  (base64 JSON, `vencode_tag`).
- **`rust-version` is 1.88**, not 1.85: `main.rs` uses a let chain (`if let … && …`), stable only since 1.88.
- **`DISCORD_TOKEN` is the Bot tab's token** (Reset Token), about 70 characters in three dotted parts, not the
  OAuth2 Client Secret (32 characters). Discord answers the secret with a vague "invalid authentication"; the bot
  now says what's wrong at startup.
- **Google's docs don't show the body of a Gemini 429**, so `classify_error` looks for the quota's name anywhere in
  it. If a live 429 doesn't match, add its wording to `src/ai/gemini.rs` with a test.
- **Free-tier Gemini 3.6 Flash is very slow** (24 to 170 s a reply on Dec 16, even with thinking off), past the
  bot's 60 s timeout. Flash-Lite answers in about 2 s, so it's the default. Time a model before switching to it.
- **The bot asks for the Message Content intent.** A new bot application needs it switched on in the developer
  portal (Bot > Privileged Gateway Intents) or Discord refuses the connection with "disallowed intents".
- **The personality is `.txt`, not `.md`,** so editors' markdown formatters leave it alone. One rewrote
  `*taps chin*` as `_taps chin_`, which changes the example the AI is told to avoid.
- **No local rustfmt?** CI's format step ends its log with a patch: save the lines from `diff --git` on and
  `git apply` them.
