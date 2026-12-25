#!/usr/bin/env bash
set -euo pipefail

# Publish a crate with exponential backoff retries for crates.io index propagation.
# Already-published versions are treated as a clean skip so partial re-runs are idempotent.
# Usage: publish-with-retry.sh <crate-name>

CRATE="$1"
MAX_RETRIES=10
DELAY=5

for attempt in $(seq 1 "$MAX_RETRIES"); do
  output=""
  if output=$(cargo publish --locked -p "$CRATE" 2>&1); then
    printf '%s\n' "$output"
    echo "Successfully published $CRATE"
    exit 0
  fi

  printf '%s\n' "$output" >&2

  if printf '%s\n' "$output" | grep -qiE 'already uploaded|already exists'; then
    echo "$CRATE is already published on crates.io, skipping."
    exit 0
  fi

  if [ "$attempt" -eq "$MAX_RETRIES" ]; then
    echo "Failed to publish $CRATE after $MAX_RETRIES attempts" >&2
    exit 1
  fi

  echo "Publish of $CRATE failed, retrying in ${DELAY}s (attempt $attempt/$MAX_RETRIES)..." >&2
  sleep "$DELAY"
  DELAY=$((DELAY * 2))
done
