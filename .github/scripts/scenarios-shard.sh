#!/usr/bin/env bash
# Runs one shard of rutent-scenarios' tests (ci.yml's `test` job). The split is `.github/ci-shards.json`.
#
#   scenarios-shard.sh <shard>      shard is 0, 1, 2 or 3
#
# Every test target of the package runs in exactly one shard:
#   - a target the file lists runs in its shard;
#   - a target the file does not list runs in the LAST shard, so a new test file runs without a change here;
#   - a target the file lists that the package no longer has FAILS the job, so a rename or a removal cannot drop a test
#     without someone noticing and editing the file.
# Shard 0 also runs the library's unit tests, the binaries, the examples and the doc tests, which `cargo test -p` runs
# beside the integration targets (the doc tests in a second call). What `cargo test` prints is passed through unchanged: the evidence table reads it.
set -euo pipefail

shard="${1:?usage: scenarios-shard.sh <shard>}"
file=".github/ci-shards.json"
shards=$(jq '.scenarios | length' "$file")
last=$((shards - 1))
case "$shard" in '' | *[!0-9]*) echo "shard must be a number" >&2; exit 2 ;; esac
if [ "$shard" -gt "$last" ]; then echo "shard $shard: the file has $shards shards" >&2; exit 2; fi

have=$(cargo metadata --no-deps --format-version 1 \
  | jq -r '.packages[] | select(.name == "rutent-scenarios") | .targets[] | select(.kind | index("test")) | .name' | sort)
listed=$(jq -r '.scenarios[][]' "$file" | sort)

stale=$(comm -13 <(echo "$have") <(echo "$listed"))
if [ -n "$stale" ]; then
  echo "::error::ci-shards.json lists test targets rutent-scenarios no longer has: $(echo "$stale" | tr '\n' ' ')"
  echo "Remove or rename them in .github/ci-shards.json, in the same change." >&2
  exit 1
fi
twice=$(jq -r '.scenarios[][]' "$file" | sort | uniq -d)
if [ -n "$twice" ]; then
  echo "::error::ci-shards.json lists a target in two shards: $(echo "$twice" | tr '\n' ' ')"
  exit 1
fi

mine=$(jq -r --argjson s "$shard" '.scenarios[$s][]' "$file")
if [ "$shard" -eq "$last" ]; then
  unlisted=$(comm -23 <(echo "$have") <(echo "$listed"))
  [ -n "$unlisted" ] && echo "unlisted targets run in the last shard: $(echo "$unlisted" | tr '\n' ' ')"
  mine=$(printf '%s\n%s\n' "$mine" "$unlisted")
fi

args=()
while read -r target; do
  [ -n "$target" ] && args+=(--test "$target")
done <<< "$mine"
# `--doc` can't be mixed with other target options, so shard 0 runs it in a second call. Both calls run whatever the
# first does, and the shard fails if either did.
if [ "$shard" -eq 0 ]; then args+=(--lib --bins --examples); fi
echo "shard $shard of $shards: ${#args[@]} arguments"

status=0
cargo test -p rutent-scenarios --no-fail-fast "${args[@]}" || status=$?
if [ "$shard" -eq 0 ]; then
  cargo test -p rutent-scenarios --no-fail-fast --doc || status=$?
fi
exit "$status"
