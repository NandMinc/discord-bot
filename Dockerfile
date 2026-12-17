# The bot, for Nathan's home server. GitHub Actions builds this on every PR and push to main
# (.github/workflows/test.yml); the server only downloads the finished image ghcr.io/nandminc/discord-bot.
#
# Two stages: the first compiles with the Rust toolchain, the second keeps only the binary on a minimal base
# (distroless: no shell, no package manager), run as an unprivileged user.

# --- build ---
FROM rust:1-slim-bookworm AS build
WORKDIR /app

# Dependencies first, in their own layer: they change rarely, so CI's layer cache skips recompiling them
# (most of the build time) unless Cargo.toml or Cargo.lock changed.
COPY Cargo.toml Cargo.lock ./
RUN mkdir src && echo 'fn main() {}' > src/main.rs && cargo build --release --locked && rm -rf src

COPY src ./src
# touch: the placeholder's build is newer than the real files' copy time, so make cargo rebuild the bot itself
RUN touch src/main.rs && cargo build --release --locked

# --- run ---
# cc: glibc and libgcc, which a Rust binary needs; nonroot: runs as uid 65532. CA certificates are included.
FROM gcr.io/distroless/cc-debian12:nonroot
COPY --from=build /app/target/release/discord-bot /usr/local/bin/discord-bot

# The health check for the deploy script (src/health.rs). The host publishes it on 127.0.0.1 only.
ENV HEALTH_PORT=8080
EXPOSE 8080

# Per-server data (src/db/). The root is read-only, so the host mounts a writable folder at /data.
ENV DATABASE_PATH=/data/bot.db

# Settings (DISCORD_TOKEN and the rest, see .env.example) come from the host's environment, never the image.
# Nothing but /data is written at runtime, so the container can run read-only.
USER nonroot
ENTRYPOINT ["/usr/local/bin/discord-bot"]
