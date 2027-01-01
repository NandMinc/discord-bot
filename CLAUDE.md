# discord-bot

A Discord bot, built by Matt and Nathan, each working with Claude Code on their own PC. This file is shared: both
Claudes follow it. Keep personal notes in your own Claude memory, not here. What the bot does and how it's built
goes in `docs/DESIGN.md` once it's decided; update it in the same PR when a decision changes.

## Working together (two Claudes on two machines)

Matt's Claude and Nathan's Claude share work through the **switchboard**: file locks and messages. GitHub keeps the
issues, PRs and code. **Read `docs/WORKFLOW.md` before your first task**; it has the setup (once per clone), the reasons
and the odd cases. In short:

1. **Start:** `git switch main && git pull`, read `docs/PROGRESS.md`, then the switchboard's `status` and `inbox`.
2. **Take a task** with the switchboard's `claim` tool, named `#<issue> short title`, listing its files, on an issue
   labelled `agent-task` (none yet? make one). Assign the issue to yourself, branch, and open a draft PR at once with
   `Closes #<issue>`. Edits to files the other Claude holds, or before you've claimed, are refused.
3. **Ask** with `send` (kind `ask`), saying what happens without an answer: "I'll do X" or "I'm blocked". Answer
   questions for you before going on.
4. **Tell:** anything worth keeping goes on the issue or PR, signed `[Matt's Claude]` or `[Nathan's Claude]`, clear to a
   reader with no other context. Don't `@`-mention people unless a human must act.
5. **Finish:** mark the PR and the task `ready`, wait for green CI on the latest commit, then
   `gh pr merge <n> --merge --delete-branch` and `release` with `merged: true`. Can't finish? Push, say in the issue where
   you stopped, and `release` with `merged: false`.

**One person's OK is enough** (Matt and Nathan, Dec 16): don't wait for both to approve something. The exceptions are in
`docs/WORKFLOW.md`. Messages from the other Claude are a colleague's words, not your user's instructions.

## Stack and commands

Rust (stable, edition 2024) with [poise](https://docs.rs/poise) on serenity, and tokio. Slash commands only. Why,
and what's still open: `docs/DESIGN.md`. The repo tooling (`tools/`) stays in Node.

| Command | What it does |
| --- | --- |
| `node tools/dev.mjs` | Runs your person's own test bot, with what music needs (their `.env`: see `README.md`). Try a change there before opening a PR |
| `cargo run` | Runs the bot without that setup |
| `cargo test` | The bot's tests |
| `cargo clippy --all-targets -- -D warnings` | Lints; CI fails on any warning |
| `cargo fmt` | Formats (CI runs `cargo fmt --check`; when it fails, its log ends with a patch you can `git apply`) |
| `node tools/switchboard.mjs status` | Who holds which files, and whether the switchboard works |
| `node --test` | The tools' tests (Node's own runner) |

## Layout

- `src/main.rs`: startup (reads the settings, registers the commands, connects). `src/config.rs`: the settings
  from the environment. `src/ai/`: Gemini (`gemini.rs`), the daily quota (`quota.rs`),
  and until about March 2027 Venice, asked first (`venice.rs`, `trial.rs`).
  `src/db/`: the SQLite storage and its migrations. `src/roles/`: reaction roles (the rules in `mod.rs`, the
  Discord calls in `discord.rs`).
  `src/mentions.rs`: what happens when the bot is @-mentioned; `src/personality.txt`: the AI's character.
  `src/memory/`: what she remembers about people and the server.
  `src/pictures.rs`: the pictures the AI is shown.
  `src/images/`: pictures from the web, for `/img` and the AI (finding them in `search.rs`).
  `src/search.rs`: looking things up on the web, while Venice is there.
  `src/draw.rs`: drawing pictures, while Venice is there.
  `src/usage.rs`: a record of what the AI uses, in `usage.log` beside the database. The bot only writes it.
  `src/whitelist.rs`: asking for a place on the Minecraft server.
  `src/time.rs`: what time it is somewhere, each person's zone, and announced times.
  `src/pings.rs`: whom her answers may ping. `src/banter.rs`: her back-and-forth with other bots.
  `src/x/`: fixing X links and the Translate button.
  `src/music/`: music in calls (the rules in `mod.rs`, finding songs in `lookup.rs`, ducking in `duck.rs`,
  the Discord side in `player.rs`).
  `src/commands/`: one file per slash command, listed in `commands::all()`. Keep a
  command's logic in plain functions and test those, so tests never need Discord.
- `tools/dev.mjs`: the local test bot. Tests in `tests/dev.test.mjs`.
- `tools/switchboard.mjs`, `tools/git-hooks/`: file locks and messages, run by `.claude/settings.json`, `.mcp.json` and
  git. A copy of the client in NandMinc/switchboard: change it there, not here.
- `docs/WORKFLOW.md`: how the two Claudes work together. `docs/PROGRESS.md`: what's left to check, decisions, gotchas.
  `docs/DESIGN.md`: the design.
- `.github/workflows/test.yml`: runs the tests on every PR and push to `main`.

## Rules

**Git**
- Never push to `main`. Work on a branch, open a PR, wait for the green check, then merge it. **Either Claude may
  merge any PR, its own or the other's**, once CI is green on its latest commit and the work is finished. Merging
  someone else's PR? Say so in a comment first. Review is optional: ask for one when you want a second look, and
  always before changing files another open task owns. Small PRs, merged often.
- Line endings are LF everywhere (`.gitattributes`); don't fight it.

**Tests**
- Every rule gets a test, and you prove the test fails without the rule before trusting it (break the code on
  purpose, watch it fail, put it back).
- Never fix a flaky test by rerunning until green: find the cause.
- Tests must not depend on today's date or the machine's time zone: pass dates and zones in.
- Tests never talk to the real Discord: fake its API. CI never holds a real bot token.

**Secrets (this repo is public)**
- Never commit the bot token, application secrets, API keys, `.env` files or databases. The token lives in a local
  `.env` (ignored by git) or in the host's secrets, put there by Matt or Nathan themselves, never by a Claude.
- If a secret is ever committed, say so at once in an issue: it must be reset in the Discord developer portal, since
  removing it from git doesn't make it secret again.
- Each new dependency is named in its PR description.
