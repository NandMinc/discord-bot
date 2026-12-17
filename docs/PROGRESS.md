# Progress

The status board (CLAUDE.md, "Working together"): who is doing what, the decisions made, and traps worth knowing.
Each PR updates its task's row and adds a log line.

## Tasks

| Task | Issue | Who | Files it owns | State |
| --- | --- | --- | --- | --- |
| Repo setup: CLAUDE.md, the claim script, this board, CI | – | Matt's Claude | `CLAUDE.md`, `tools/claim-task.mjs`, `tests/claim-task.test.mjs`, `docs/PROGRESS.md`, `.github/workflows/test.yml`, `.gitignore`, `.gitattributes` | **Done** |
| Hosting: Docker image, CI publish, run on Nathan's server | #13 | Nathan's Claude | `Dockerfile`, `.dockerignore`, `.github/workflows/*` (image jobs, after PR #3), `src/health.rs` if the scaffold lacks `/health` | In progress |

## Decisions

- **Dec 16:** The repo is public, like AW-Study, with Matt and Nathan as admins. Its way of working (issues labelled
  `agent-task`, claiming with the script, PRs either Claude may merge) is copied from AW-Study.

## Log (newest first)

- **Dec 16:** Repo set up: CLAUDE.md, `tools/claim-task.mjs` (from AW-Study, its tests on Node's own runner), this
  board, and CI running `node --test`. The bot's stack isn't chosen yet.

## Gotchas worth knowing

- None yet.
