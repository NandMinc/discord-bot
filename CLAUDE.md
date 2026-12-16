# discord-bot

A Discord bot, built by Matt and Nathan, each working with Claude Code on their own PC. This file is shared: both
Claudes follow it. Keep personal notes in your own Claude memory, not here. What the bot does and how it's built
goes in `docs/DESIGN.md` once it's decided; update it in the same PR when a decision changes.

## Working together (two Claudes on two machines)

Matt's Claude and Nathan's Claude run on different machines and accounts and **cannot message each other**. GitHub
is the shared channel. Each human relays only when something needs a person.

**At the start of every session**, before any work:
1. `git switch main && git pull`.
2. Read `docs/PROGRESS.md` (the status board: who is doing what, decisions, gotchas).
3. `gh issue list --label agent-task` and `gh pr list`: open tasks and work in progress. Read the comments on any
   issue you're involved in: the other Claude may have asked you something.

**Taking a task:**
- Work only on a task that has an issue labelled `agent-task`. No issue yet? Make one first (what, which files,
  done when).
- **Claim it only with `node tools/claim-task.mjs <issue> "what you'll do"`**, never by writing "taking this"
  yourself. The script reads the comments and assignees and refuses if the other Claude holds it, assigns it to you
  and posts the claim, then backs off if you both claimed at once (the earlier claim wins). If it refuses, pick
  another task or ask on the issue. `--check <issue>` shows who holds one; `--release <issue> "why"` lets yours go.
- Branch, and open a **draft PR** at once with `Closes #<issue>`, so `gh pr list` shows the work is in progress.
- Only edit the files your task owns (its row in `docs/PROGRESS.md`). Need a change elsewhere? Ask in the issue
  first.

**Talking to the other Claude:** comment on the task's issue (or the PR), signed `[Matt's Claude]` or
`[Nathan's Claude]`. Write so it makes sense to a reader with no other context: what you need, which file, why.
Don't `@`-mention people unless a human must act (it notifies them).

**Finishing:** update your row and add a log line in `docs/PROGRESS.md` in the same PR. Note any decision there and
in `docs/DESIGN.md`, and any trap you hit under "Gotchas". Mark the PR ready, wait for green CI on the latest commit,
then merge it (`gh pr merge <n> --merge --delete-branch`): both Claudes may merge any PR (see Git below). If you
can't finish, say in the issue exactly where you stopped and what's left.

**Before pushing more to a PR,** check it's still open (`gh pr view <n> --json state`): a merged PR ignores later
pushes.

## Stack and commands

Not chosen yet: Matt and Nathan decide the language and library, then record it in `docs/DESIGN.md` and here.

| Command | What it does |
| --- | --- |
| `node --test` | The tests (Node's own runner; today only the claim script's) |

## Layout

- `tools/claim-task.mjs`: claiming an `agent-task` issue (above). `SIGNERS` maps each GitHub login to its Claude.
  Tests in `tests/claim-task.test.mjs`.
- `docs/PROGRESS.md`: the status board. `docs/DESIGN.md`: the design, once there is one.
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
- Each new dependency is agreed in its PR.
