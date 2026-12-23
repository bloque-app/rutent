#!/usr/bin/env bash
# The upgrade probe across three revisions: the base, the narrow head and m4's head (conformance/upgrade/upgrade_probe.rs).
#
#   conformance/upgrade/run.sh NARROW BASE M4 WORK
#
# - NARROW is the narrow head. This checkout must be at it, with nothing changed: the overlay files come from it.
# - BASE and M4 are the base and m4's head, as full commit hashes. They are what each checkout is expected to be at;
#   no label a case prints comes from them.
# - WORK is a new directory for the checkouts, their build directories, the cases' files and the logs.
#
# CI only (`CI=true`): it builds three revisions, each in a checkout of its own into a build directory of its own,
# empty at the start. A target directory shared between checkouts lets cargo take one checkout's artifacts as fresh for
# another, so a run could compare a revision with itself.
#
# Only files under conformance/ are added to a checkout, all from the narrow head. A checkout's tree must be clean but
# for exactly those files, each byte for byte the narrow head's. Each test then runs alone, in a process of its own, so
# nothing passes from a writer to a reader but the files in WORK/cases. A case names the commits that wrote and opened
# its log as the probe's binary reads them from the checkout it was built in.
set -euo pipefail

if [ "$#" -ne 4 ]; then
  echo "usage: $0 NARROW BASE M4 WORK" >&2
  exit 2
fi
if [ "${CI:-}" != "true" ]; then
  echo "the run builds three revisions, each into a build directory of its own: it runs in CI only" >&2
  exit 2
fi
narrow=$1
base=$2
m4=$3
work=$4
here=$(git rev-parse --show-toplevel)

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

# sha256 of standard input: sha256sum where it exists, shasum otherwise.
sha() {
  if command -v sha256sum > /dev/null; then sha256sum | cut -d' ' -f1; else shasum -a 256 | cut -d' ' -f1; fi
}

# The overlay, each file as the narrow head holds it: source path, then the path it takes in a checkout.
probe="conformance/upgrade/upgrade_probe.rs conformance/scenarios/tests/upgrade_probe.rs"
durable="conformance/scenarios/src/assembly/durable.rs conformance/scenarios/src/assembly/durable.rs"
sim="conformance/src/sim/mod.rs conformance/src/sim/mod.rs"
stand_in="conformance/src/role/stand_in.rs conformance/src/role/stand_in.rs"

echo "== the overlay, from the narrow head $narrow"
for pair in "$probe" "$durable" "$sim" "$stand_in"; do
  set -- $pair
  printf '%s  %s\n' "$(git -C "$here" show "$narrow:$1" | sha)" "$1"
done

# overlay ROLE COMMIT PAIR...: copies each source from the narrow head into the role's checkout, and lists them in
# WORK/logs/ROLE.overlay. A file that replaces one the checkout has must be, before, exactly the base's, so the overlay
# changes in it only what the narrow line changed in it. At the base, the overlaid sim/mod.rs and stand_in.rs each
# replace one line, besides the lines they add: #719's own test-side change (a doc line of the world list, and the
# stand-in's settled evidence).
overlay() {
  local role=$1 commit=$2
  local checkout="$work/$role"
  shift 2
  : > "$work/logs/$role.overlay"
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
    echo "$source $target" >> "$work/logs/$role.overlay"
  done
}

# held ROLE EXPECTED: the role's checkout is at EXPECTED, as its own `git rev-parse HEAD` says, and its tree is clean
# but for the overlay's files, each the narrow head's byte for byte. Prints the commit and what is changed.
held() {
  local role=$1 expected=$2
  local checkout="$work/$role"
  local commit
  commit=$(git -C "$checkout" rev-parse HEAD)
  if [ "$commit" != "$expected" ]; then
    echo "$role's checkout is at $commit, not at $expected" >&2
    exit 1
  fi
  local found wanted stray
  found=$(git -C "$checkout" status --porcelain --untracked-files=all | sed 's/^...//' | sort)
  wanted=$(cut -d' ' -f2 "$work/logs/$role.overlay" | sort)
  # A file the overlay left as the checkout had it isn't listed as changed; every one listed must be the overlay's.
  stray=$(comm -23 <(printf '%s\n' "$found" | sed '/^$/d') <(printf '%s\n' "$wanted"))
  if [ -n "$stray" ]; then
    echo "$role's checkout has changes the overlay didn't make:" >&2
    printf '%s\n' "$stray" >&2
    exit 1
  fi
  while read -r source target; do
    if [ "$(sha < "$checkout/$target")" != "$(git -C "$here" show "$narrow:$source" | sha)" ]; then
      echo "$role's $target isn't the narrow head's $source" >&2
      exit 1
    fi
  done < "$work/logs/$role.overlay"
  echo "== $role: checkout at $commit (its own HEAD); clean but for the overlay:"
  printf '%s\n' "$found" | sed '/^$/d; s/^/   /'
}

for role in base narrow m4; do
  case $role in
    base) commit=$base ;;
    narrow) commit=$narrow ;;
    m4) commit=$m4 ;;
  esac
  git -C "$here" worktree add --quiet --detach "$work/$role" "$commit"
done
overlay base "$base" "$probe" "$durable" "$sim" "$stand_in"
overlay narrow "$narrow" "$probe"
overlay m4 "$m4" "$probe" "$durable"
held base "$base"
held narrow "$narrow"
held m4 "$m4"

# build ROLE EXPECTED: builds the probe in the role's checkout into WORK/target-ROLE, a build directory of its own and
# empty at the start. Checks the checkout again once built, and that the test binary lies inside that directory.
build() {
  local role=$1 expected=$2
  local target="$work/target-$role"
  if [ -e "$target" ]; then
    echo "$target exists: each revision builds into an empty directory of its own" >&2
    exit 1
  fi
  mkdir "$target"
  echo "== $role: building the probe into $target"
  (
    cd "$work/$role"
    env CARGO_TARGET_DIR="$target" \
      cargo test -p rutent-scenarios --test upgrade_probe --no-run --message-format=json-render-diagnostics
  ) > "$work/logs/$role.build.json"
  held "$role" "$expected"
  local binary
  binary=$(grep -o '"executable":"[^"]*upgrade_probe[^"]*"' "$work/logs/$role.build.json" | tail -n 1 | cut -d'"' -f4)
  if [ -z "$binary" ] || [ ! -x "$binary" ]; then
    echo "the probe's test binary for $role wasn't found" >&2
    exit 1
  fi
  case $binary in
    "$target"/*) ;;
    *)
      echo "$role's test binary $binary isn't inside its own build directory $target" >&2
      exit 1
      ;;
  esac
  echo "$binary" > "$work/logs/$role.binary"
  echo "   commit  $(git -C "$work/$role" rev-parse HEAD)"
  echo "   binary  $binary"
  echo "   sha256  $(sha < "$binary")"
}

build base "$base"
build narrow "$narrow"
build m4 "$m4"
# A supporting check only: the ones that count are each checkout's own commit and its binary's place.
if [ "$(for role in base narrow m4; do sha < "$(cat "$work/logs/$role.binary")"; done | sort -u | wc -l)" -ne 3 ]; then
  echo "two revisions built the same probe binary" >&2
  exit 1
fi

# probe_test ROLE TEST: one test of the probe, alone, in a process of its own, from the role's own binary.
probe_test() {
  local role=$1 test=$2
  echo "== $role: $test"
  (
    cd "$work/$role/conformance/scenarios"
    RUTENT_UPGRADE_DIR="$work/cases" \
      "$(cat "$work/logs/$role.binary")" --ignored --exact "$test" --nocapture --test-threads 1
  ) 2>&1 | tee -a "$work/logs/$role.log"
}

for test in write_a write_d1 write_e0; do probe_test base "$test"; done
for test in read_a read_d1_and_confirm read_e0_and_use write_b baseline_reads_b write_c write_f baseline_reads_f; do
  probe_test narrow "$test"
done
for test in read_b read_d2 read_f; do probe_test m4 "$test"; done
for test in read_c read_e1 control_reads_b; do probe_test base "$test"; done

grep -h -e '^UPGRADE-' "$work"/logs/*.log > "$work/summary.txt" || true
echo "== summary"
cat "$work/summary.txt"
missing=0
for case in "(a)" "(b)" "(c)" "(d)" "(e)" "(f)" "control"; do
  if ! grep -qF "UPGRADE-CASE $case " "$work/summary.txt"; then
    echo "no summary line for case $case" >&2
    missing=1
  fi
done
exit "$missing"
