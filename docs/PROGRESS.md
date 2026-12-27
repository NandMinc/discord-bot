# Progress

What isn't on GitHub: things still to check, decisions, and traps worth knowing. **Who is doing what is on GitHub**
and the switchboard, not here, and a finished task's record is its PR. A PR touches this file only when it adds or
settles something below. How we work: `docs/WORKFLOW.md`. Older tasks and log: `docs/archive/PROGRESS-2026-12.md`.

## Still to check or do

- **Try live:** roles (#8), X links (#9), purge (#10), embeds (#35), links and the AI (#49), music in plain words (#62),
  `/time` (#90), `/timezone` (#92).
- **Entry Point command (#32):** a live check with Activities on.
- **Music volume (#85):** Matt tries the level.
- **Test bots (#64):** each person makes their own.
- **`/yagoodle` (#12):** planned, not built.
- **Pictures from Google (#81):** the live bot needs a `SERPAPI_KEY` (without it: Openverse, 10 a day).

- **Venice (#104):** ends about March 25, 2027. Afterwards, tidy up (DESIGN.md, "Venice").

## Decisions

- **Dec 27:** Claims, file locks and messages go through the switchboard (Matt and Nathan), replacing
  `tools/claim-task.mjs` and `tools/inbox.mjs`. How it works: `docs/WORKFLOW.md`.

- **Dec 16:** The repo is public, like AW-Study, with Matt and Nathan as admins. Its way of working (issues labelled
  `agent-task`, claiming with the script, PRs either Claude may merge) is copied from AW-Study.

- **Dec 16:** The bot is Rust + poise (on serenity) + tokio, slash commands only. Matt and Nathan agreed it on a
  call. Details in `docs/DESIGN.md`.
- **Dec 16:** While Matt and Nathan work together live, a Claude doesn't wait for both to sign off on a PR; it stops
  only when the work conflicts with the other's (Matt's instruction).

- **Dec 16 (#10):** Purge is for members with Manage Messages only, and moves at most 100 messages at a time
  (Matt).

## Log (newest first, last 10; only what the other side needs to know)

- **Dec 27 [Nathan's Claude]:** added the switchboard client and removed the claim script and the inbox. **Each clone,
  once:** pull, run `node tools/switchboard.mjs setup`, restart Claude Code in the folder and approve the `switchboard`
  server.

- **Dec 26 (#104) [Nathan's Claude]:** for about 90 days a model on Venice answers first and she can look things up, when
  there's a `VENICE_API_KEY`; she draws too (#106). Otherwise, and whenever Venice fails, it's Gemini as before.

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
