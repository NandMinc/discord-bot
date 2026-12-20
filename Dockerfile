# The bot, for Nathan's home server. GitHub Actions builds this on every PR and push to main
# (.github/workflows/test.yml); the server only downloads the finished image ghcr.io/nandminc/discord-bot.
#
# The first stage compiles with the Rust toolchain, the second fetches yt-dlp (music, src/music/), and the last
# keeps only the results on a minimal base (distroless: no shell, no package manager), run as an unprivileged user.

# --- build ---
FROM rust:1-slim-bookworm AS build
WORKDIR /app
# For libopus, which songbird compiles
RUN apt-get update && apt-get install -y --no-install-recommends cmake make g++ && rm -rf /var/lib/apt/lists/*

# Dependencies first, in their own layer: they change rarely, so CI's layer cache skips recompiling them
# (most of the build time) unless Cargo.toml or Cargo.lock changed.
COPY Cargo.toml Cargo.lock ./
RUN mkdir src && echo 'fn main() {}' > src/main.rs && cargo build --release --locked && rm -rf src

COPY src ./src
# touch: the placeholder's build is newer than the real files' copy time, so make cargo rebuild the bot itself
RUN touch src/main.rs && cargo build --release --locked

# --- yt-dlp ---
# YouTube changes often and old versions stop working: when /play starts failing, raise these two first
# (https://pypi.org/project/yt-dlp/ and yt-dlp-ejs, whose version must be the one that yt-dlp asks for).
FROM python:3.11-slim-bookworm AS ytdlp
RUN pip install --no-cache-dir --no-compile --target=/opt/yt-dlp yt-dlp==2026.12.12 yt-dlp-ejs==0.9.0

# --- run ---
# python3: for yt-dlp, on top of the glibc and libgcc a Rust binary needs; nonroot: runs as uid 65532. CA
# certificates are included.
FROM gcr.io/distroless/python3-debian12:nonroot
COPY --from=build /app/target/release/discord-bot /usr/local/bin/discord-bot
COPY --from=ytdlp /opt/yt-dlp /opt/yt-dlp
# Deno runs YouTube's own JavaScript for yt-dlp, with no access to files or the network.
COPY --from=denoland/deno:bin-2.9.9 /deno /usr/local/bin/deno
ENV YTDLP="python3 -m yt_dlp" PYTHONPATH=/opt/yt-dlp PYTHONDONTWRITEBYTECODE=1
# Their caches: the host mounts a small in-memory /tmp. Nothing there matters after a restart.
# WORKDIR: yt-dlp looks for plugins where it starts, and the base image starts in a folder only nonroot may open.
WORKDIR /
ENV HOME=/tmp DENO_DIR=/tmp/deno DENO_NO_UPDATE_CHECK=1

# The health check for the deploy script (src/health.rs). The host publishes it on 127.0.0.1 only.
ENV HEALTH_PORT=8080
EXPOSE 8080

# Per-server data (src/db/). The root is read-only, so the host mounts a writable folder at /data.
ENV DATABASE_PATH=/data/bot.db

# Settings (DISCORD_TOKEN and the rest, see .env.example) come from the host's environment, never the image.
# Nothing but /data and /tmp is written at runtime, so the container can run read-only.
USER nonroot
ENTRYPOINT ["/usr/local/bin/discord-bot"]
