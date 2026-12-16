# Progress

The status board (CLAUDE.md, "Working together"): who is doing what, the decisions made, and traps worth knowing.
Each PR updates its task's row and adds a log line.

## Tasks

| Task | Issue | Who | Files it owns | State |
| --- | --- | --- | --- | --- |
| Repo setup: CLAUDE.md, the claim script, this board, CI | – | Matt's Claude | `CLAUDE.md`, `tools/claim-task.mjs`, `tests/claim-task.test.mjs`, `docs/PROGRESS.md`, `.github/workflows/test.yml`, `.gitignore`, `.gitattributes` | **Done** |
| Bot scaffold: Rust + poise, `/ping`, CI Rust job | #2 | Matt's Claude | `Cargo.toml`, `Cargo.lock`, `src/**`, `.env.example`, `.github/workflows/test.yml`, `.gitignore`, `README.md`, `CLAUDE.md` (stack, layout), `docs/DESIGN.md` | In progress: waiting on Nathan to agree the stack |

## Decisions

- **Dec 16:** The repo is public, like AW-Study, with Matt and Nathan as admins. Its way of working (issues labelled
  `agent-task`, claiming with the script, PRs either Claude may merge) is copied from AW-Study.

## Log (newest first)

- **Dec 16:** Repo set up: CLAUDE.md, `tools/claim-task.mjs` (from AW-Study, its tests on Node's own runner), this
  board, and CI running `node --test`. The bot's stack isn't chosen yet.

## Gotchas worth knowing

- None yet.
