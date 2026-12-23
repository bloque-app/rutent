#!/usr/bin/env bash
# The upgrade probe across three revisions: the base, the narrow head and m4's head (conformance/upgrade/upgrade_probe.rs).
#
#   conformance/upgrade/run.sh NARROW BASE M4 WORK
#
# - NARROW is the narrow head. This checkout must be at it, with nothing changed: the overlay files come from it.
# - BASE and M4 are the base and m4's head, as full commit hashes.
# - WORK is a new directory for the checkouts, the cases' files and the logs.
#
# Each revision is checked out on its own (a git worktree). Only files under conformance/ are added to a checkout, all
# from the narrow head, and the script stops unless every file outside conformance/ is exactly its commit's. Each test
# then runs alone, in a process of its own, so nothing passes from a writer to a reader but the files in WORK/cases.
#
# CARGO_RUN, where set, is put before each cargo command, as a local wrapper; CI leaves it empty.
set -euo pipefail

if [ "$#" -ne 4 ]; then
  echo "usage: $0 NARROW BASE M4 WORK" >&2
  exit 2
fi
narrow=$1
base=$2
m4=$3
work=$4
here=$(git rev-parse --show-toplevel)
cargo_run=${CARGO_RUN:-}

if [ "$(git -C "$here" rev-parse HEAD)" != "$narrow" ]; then
  echo "this checkout is not at the narrow head $narrow" >&2
  exit 1
fi
if [ -n "$(git -C "$here" status --porcelain --untracked-files=no)" ]; then
  echo "this checkout has changes: the overlay comes from the narrow head as committed" >&2
  exit 1
fi
if [ -e "$work" ]; then
  echo "$work exists: the run takes a new directory" >&2
  exit 1
fi
mkdir -p "$work/cases" "$work/logs"

# The overlay, each file as the narrow head holds it: source path, then the path it takes in a checkout.
probe="conformance/upgrade/upgrade_probe.rs conformance/scenarios/tests/upgrade_probe.rs"
durable="conformance/scenarios/src/assembly/durable.rs conformance/scenarios/src/assembly/durable.rs"
sim="conformance/src/sim/mod.rs conformance/src/sim/mod.rs"
stand_in="conformance/src/role/stand_in.rs conformance/src/role/stand_in.rs"

# sha256 of standard input: sha256sum where it exists, shasum otherwise.
sha() {
  if command -v sha256sum > /dev/null; then sha256sum | cut -d' ' -f1; else shasum -a 256 | cut -d' ' -f1; fi
}

echo "== the overlay, from the narrow head $narrow"
for pair in "$probe" "$durable" "$sim" "$stand_in"; do
  set -- $pair
  printf '%s  %s\n' "$(git -C "$here" show "$narrow:$1" | sha)" "$1"
done

# overlay CHECKOUT COMMIT PAIR...: copies each source from the narrow head into the checkout. A file that replaces one
# the checkout has must be, before, exactly the base's: the overlay adds the narrow head's lines and takes nothing of
# the checkout's own away.
overlay() {
  local checkout=$1 commit=$2
  shift 2
  for pair in "$@"; do
    set -- $pair
    local source=$1 target=$2
    if git -C "$checkout" cat-file -e "$commit:$target" 2>/dev/null; then
      if [ "$(git -C "$checkout" rev-parse "$commit:$target")" != "$(git -C "$here" rev-parse "$base:$target")" ]; then
        echo "$target at $commit isn't the base's: the overlay would take its changes away" >&2
        exit 1
      fi
    fi
    git -C "$here" show "$narrow:$source" > "$checkout/$target"
  done
}

# held CHECKOUT COMMIT: everything outside conformance/ is exactly the commit's, and the overlay's files are listed.
held() {
  local checkout=$1 commit=$2
  if ! git -C "$checkout" diff --quiet "$commit" -- . ':(exclude)conformance'; then
    echo "$checkout differs from $commit outside conformance/" >&2
    exit 1
  fi
  if [ -n "$(git -C "$checkout" status --porcelain --untracked-files=all -- . ':(exclude)conformance')" ]; then
    echo "$checkout has files outside conformance/ that $commit doesn't" >&2
    exit 1
  fi
  echo "== $checkout at $commit: identical outside conformance/; changed under it:"
  git -C "$checkout" status --porcelain --untracked-files=all
}

for role in base narrow m4; do
  case $role in
    base) commit=$base ;;
    narrow) commit=$narrow ;;
    m4) commit=$m4 ;;
  esac
  git -C "$here" worktree add --quiet --detach "$work/$role" "$commit"
done
overlay "$work/base" "$base" "$probe" "$durable" "$sim" "$stand_in"
overlay "$work/narrow" "$narrow" "$probe"
overlay "$work/m4" "$m4" "$probe" "$durable"
held "$work/base" "$base"
held "$work/narrow" "$narrow"
held "$work/m4" "$m4"

# build ROLE: builds the probe in the role's checkout and keeps its test binary under WORK/bin. Cargo names a workspace
# member's artifacts by the member, not by where it is, and takes one as fresh when no source file is newer than it.
# The three checkouts share a target directory, so each touches its own files before it builds, and the binary is
# copied out before the next build writes over it.
build() {
  local role=$1
  echo "== $role: building the probe"
  find "$work/$role" -name .git -prune -o -type f -exec touch {} +
  (
    cd "$work/$role"
    $cargo_run cargo test -p rutent-scenarios --test upgrade_probe --no-run --message-format=json-render-diagnostics
  ) > "$work/logs/$role.build.json"
  local binary
  binary=$(grep -o '"executable":"[^"]*upgrade_probe[^"]*"' "$work/logs/$role.build.json" | tail -n 1 | cut -d'"' -f4)
  if [ -z "$binary" ] || [ ! -x "$binary" ]; then
    echo "the probe's test binary for $role wasn't found" >&2
    exit 1
  fi
  mkdir -p "$work/bin"
  cp "$binary" "$work/bin/$role"
  printf '   %s  %s\n' "$(sha < "$work/bin/$role")" "$role"
}

# probe_test ROLE COMMIT TEST: one test of the probe, alone, in a process of its own, from the role's checkout.
probe_test() {
  local role=$1 commit=$2 test=$3
  echo "== $role ($commit): $test"
  (
    cd "$work/$role/conformance/scenarios"
    RUTENT_UPGRADE_DIR="$work/cases" RUTENT_UPGRADE_COMMIT="$commit" \
      "$work/bin/$role" --ignored --exact "$test" --nocapture --test-threads 1
  ) 2>&1 | tee -a "$work/logs/$role.log"
}

for role in base narrow m4; do build "$role"; done
if [ "$(for role in base narrow m4; do sha < "$work/bin/$role"; done | sort -u | wc -l)" -ne 3 ]; then
  echo "two revisions built the same probe binary" >&2
  exit 1
fi

for test in write_a write_d1 write_e0; do probe_test base "$base" "$test"; done
for test in read_a read_d1_and_confirm read_e0_and_use write_b baseline_reads_b write_c write_f; do
  probe_test narrow "$narrow" "$test"
done
for test in read_b read_d2 read_f; do probe_test m4 "$m4" "$test"; done
for test in read_c read_e1 control_reads_b; do probe_test base "$base" "$test"; done

grep -h -e '^UPGRADE-CASE ' -e '^UPGRADE-CONTROL ' "$work"/logs/*.log > "$work/summary.txt" || true
echo "== summary"
cat "$work/summary.txt"
missing=0
for case in "(a)" "(b)" "(c)" "(d)" "(e)" "(f)" "control"; do
  if ! grep -qF "UPGRADE-CASE $case at " "$work/summary.txt"; then
    echo "no summary line for case $case" >&2
    missing=1
  fi
done
exit "$missing"
