#!/usr/bin/env bash
# Moves :main to a finished image, unless the bot itself hasn't changed since the image that's live: then the server
# would restart it, stopping the music, for nothing. Any doubt means publish.
#   publish.sh ghcr.io/owner/name:commit        (in a checkout with the whole history)
set -euo pipefail
image=$1
main="${image%:*}:main"
# What goes into the image (Dockerfile, .dockerignore).
parts=(src Cargo.toml Cargo.lock Dockerfile .dockerignore)
live=$(docker buildx imagetools inspect "$main" --format '{{ index .Image.Config.Labels "org.opencontainers.image.revision" }}' 2> /dev/null || true)
if [[ "$live" =~ ^[0-9a-f]{40}$ ]] && git cat-file -e "$live^{commit}" 2> /dev/null && git diff --quiet "$live" HEAD -- "${parts[@]}"; then
  echo "The bot is the same as in $live, which is live: :main stays, and nothing restarts."
  exit 0
fi
echo "Live is ${live:-unknown}: moving :main to $image"
docker buildx imagetools create -t "$main" "$image"
