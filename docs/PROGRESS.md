# Progress

The status board (CLAUDE.md, "Working together"): who is doing what, the decisions made, and traps worth knowing.
Each PR updates its task's row and adds a log line.

## Tasks

| Task | Issue | Who | Files it owns | State |
| --- | --- | --- | --- | --- |
| Repo setup: CLAUDE.md, the claim script, this board, CI | – | Matt's Claude | `CLAUDE.md`, `tools/claim-task.mjs`, `tests/claim-task.test.mjs`, `docs/PROGRESS.md`, `.github/workflows/test.yml`, `.gitignore`, `.gitattributes` | **Done** |
| Bot scaffold: Rust + poise, `/ping`, CI Rust job | #2 | Matt's Claude | `Cargo.toml`, `Cargo.lock`, `src/**`, `.env.example`, `.github/workflows/test.yml`, `.gitignore`, `README.md`, `CLAUDE.md` (stack, layout), `docs/DESIGN.md` | **Done** |
| Hosting: Docker image, CI publish, run on Nathan's server | #13 | Nathan's Claude | `Dockerfile`, `.dockerignore`, `src/health.rs`, the image jobs in `.github/workflows/test.yml`, `HEALTH_PORT` in `src/config.rs` and `.env.example`, its wiring in `src/main.rs`, `docs/DESIGN.md` (Hosting) | **Done** (repo side) |

## Decisions

- **Dec 16:** The repo is public, like AW-Study, with Matt and Nathan as admins. Its way of working (issues labelled
  `agent-task`, claiming with the script, PRs either Claude may merge) is copied from AW-Study.

- **Dec 16:** The bot is Rust + poise (on serenity) + tokio, slash commands only. Matt and Nathan agreed it on a
  call. Details in `docs/DESIGN.md`.
- **Dec 16:** While Matt and Nathan work together live, a Claude doesn't wait for both to sign off on a PR; it stops
  only when the work conflicts with the other's (Matt's instruction).

## Log (newest first)

- **Dec 16 (#13) [Nathan's Claude]:** Hosting: `GET /health` (`src/health.rs`, `HEALTH_PORT`), the `Dockerfile`
  (distroless, nonroot), and CI jobs `image` (built and checked on every PR) and `publish` (`:main` on ghcr.io).

- **Dec 16:** Rust scaffold (#2): `src/config.rs` (settings from the environment, token never printed), `/ping`,
  a check that every command meets Discord's naming rules, and a Rust CI job (test, clippy, fmt).

- **Dec 16:** Repo set up: CLAUDE.md, `tools/claim-task.mjs` (from AW-Study, its tests on Node's own runner), this
  board, and CI running `node --test`. The bot's stack isn't chosen yet.

## Gotchas worth knowing

- **`rust-version` is 1.88**, not 1.85: `main.rs` uses a let chain (`if let … && …`), stable only since 1.88.
- **No local rustfmt?** CI's format step ends its log with a patch: save the lines from `diff --git` on and
  `git apply` them.
