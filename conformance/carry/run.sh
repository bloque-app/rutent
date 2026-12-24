#!/usr/bin/env bash
# The carried platform record across two revisions: the writer and the reader (conformance/carry/carry_probe.rs).
#
#   conformance/carry/run.sh HEAD WRITER READER WORK
#
# - HEAD is this checkout's commit. The checkout must be at it, with nothing changed: the overlay comes from it.
# - WRITER and READER are the two revisions, as full commit hashes. They are what each checkout is expected to be at;
#   no label a case prints comes from them.
# - WORK is a new directory for the checkouts, their build directories, the cases' files and the logs.
#
# CI only (`CI=true`): it builds two revisions, each in a checkout of its own into a build directory of its own, empty
# at the start. A target directory shared between checkouts lets cargo take one checkout's artifacts as fresh for the
# other, so a run could compare a revision with itself.
#
# Only files under conformance/ are added to a checkout. Each test then runs alone, in a process of its own, so nothing
# passes from the writer to the reader but the files in WORK/cases. A case names the commits that wrote and opened its
# files as the probe's binary reads them from the checkout it was built in.
set -euo pipefail

if [ "$#" -ne 4 ]; then
  echo "usage: $0 HEAD WRITER READER WORK" >&2
  exit 2
fi
if [ "${CI:-}" != "true" ]; then
  echo "the run builds two revisions, each into a build directory of its own: it runs in CI only" >&2
  exit 2
fi
head=$1
writer=$2
reader=$3
work=$4
here=$(git rev-parse --show-toplevel)

if [ "$(git -C "$here" rev-parse HEAD)" != "$head" ]; then
  echo "this checkout is not at $head" >&2
  exit 1
fi
if [ -n "$(git -C "$here" status --porcelain --untracked-files=no)" ]; then
  echo "this checkout has changes: the overlay comes from $head as committed" >&2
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

# The overlay: each file as the commit before the colon holds it, then the path it takes in a checkout.
#
# - The probe and the fleet come from HEAD. The fleet is the reader's with test support added: this line's restart of
#   the platform that can carry a record in (`Fleet::restart_platform_carrying`), and what m4 added to it after the
#   reader, which the probe doesn't call (`Fleet::advertisement_with_another_statements_key`). Both revisions hold the
#   reader's fleet before the overlay, and HEAD's only adds to it (checked below), so the overlay takes nothing away.
# - The reader takes the writer's own durable.rs, which holds the disk's test support the reader's lacks
#   (`Disk::hold_only` and the rest). The writer's file begins with the reader's, byte for byte, so the overlay only
#   adds to it.
probe="$head:conformance/carry/carry_probe.rs conformance/scenarios/tests/carry_probe.rs"
fleet="$head:conformance/scenarios/src/sim/fleet.rs conformance/scenarios/src/sim/fleet.rs"
durable="$writer:conformance/scenarios/src/assembly/durable.rs conformance/scenarios/src/assembly/durable.rs"
# The kit with a count of the identifiers each seed drew (`kit::ids_drawn`), which the reader compares with the writer's
# at the confirmed failure. Both revisions hold the same kit before the overlay.
kit="$head:conformance/scenarios/src/kit.rs conformance/scenarios/src/kit.rs"

echo "== the overlay"
for pair in "$probe" "$fleet" "$durable" "$kit"; do
  # shellcheck disable=SC2086 # each pair splits into its source and its target
  set -- $pair
  printf '%s  %s\n' "$(git -C "$here" show "$1" | sha)" "$1"
done

reader_fleet=$(git -C "$here" rev-parse "$reader:conformance/scenarios/src/sim/fleet.rs")
# HEAD's fleet only adds to the reader's: git compares the two, and its one numstat line must count no line deleted. A
# reader's line changed counts as one deleted and one added, so this covers a line changed as well as one taken away.
# The check fails, rather than passes, when it can't read: a side missing, git failing, no line or more than one, a
# count that isn't a number (a binary file gives `-`), or another path.
fleet_path=conformance/scenarios/src/sim/fleet.rs
fleet_reader="$reader:$fleet_path.missing"
fleet_head="$head:$fleet_path"
for side in "$fleet_reader" "$fleet_head"; do
  if ! git -C "$here" cat-file -e "$side" 2>/dev/null; then
    echo "the fleet check can't read $side: there is no such file" >&2
    exit 1
  fi
done
if ! fleet_numstat=$(git -C "$here" diff --numstat "$fleet_reader" "$fleet_head"); then
  echo "the fleet check can't compare $fleet_reader with $fleet_head: git diff failed" >&2
  exit 1
fi
fleet_lines=$(printf '%s' "$fleet_numstat" | awk 'END { print NR }')
if [ "$fleet_lines" != "1" ]; then
  echo "the fleet check expected one numstat line comparing the reader's fleet with HEAD's, and got $fleet_lines" >&2
  exit 1
fi
IFS=$'\t' read -r fleet_added fleet_deleted fleet_named <<< "$fleet_numstat"
if ! [[ $fleet_added =~ ^[0-9]+$ && $fleet_deleted =~ ^[0-9]+$ ]] || [ "$fleet_named" != "$fleet_path" ]; then
  echo "the fleet check can't read git's numstat line: $fleet_numstat" >&2
  exit 1
fi
if [ "$fleet_deleted" -ne 0 ]; then
  echo "HEAD's fleet deletes or changes $fleet_deleted of the reader's lines: the overlay would change the reader's" >&2
  exit 1
fi
echo "== the fleet: HEAD's adds $fleet_added lines to the reader's, and deletes or changes none"
reader_durable=$(git -C "$here" show "$reader:conformance/scenarios/src/assembly/durable.rs" | wc -c)
if ! cmp -s <(git -C "$here" show "$writer:conformance/scenarios/src/assembly/durable.rs" | head -c "$reader_durable") \
  <(git -C "$here" show "$reader:conformance/scenarios/src/assembly/durable.rs"); then
  echo "the writer's durable.rs doesn't begin with the reader's: the overlay would change the reader's" >&2
  exit 1
fi

# overlay ROLE COMMIT PAIR...: copies each source into the role's checkout, and lists them in WORK/logs/ROLE.overlay.
# A file that replaces one the checkout has must be, before, exactly the reader's: the fleet in both checkouts, and
# durable.rs in the reader's.
overlay() {
  local role=$1 commit=$2
  local checkout="$work/$role"
  shift 2
  : > "$work/logs/$role.overlay"
  for pair in "$@"; do
    # shellcheck disable=SC2086 # each pair splits into its source and its target
    set -- $pair
    local source=$1 target=$2
    if git -C "$checkout" cat-file -e "$commit:$target" 2>/dev/null; then
      if [ "$(git -C "$checkout" rev-parse "$commit:$target")" != "$(git -C "$here" rev-parse "$reader:$target")" ]; then
        echo "$target at $commit isn't the reader's: the overlay would take its changes away" >&2
        exit 1
      fi
    fi
    git -C "$here" show "$source" > "$checkout/$target"
    echo "$source $target" >> "$work/logs/$role.overlay"
  done
}

# held ROLE EXPECTED: the role's checkout is at EXPECTED, as its own `git rev-parse HEAD` says, and its tree is clean
# but for the overlay's files, each its source's byte for byte. Prints the commit and what is changed.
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
  stray=$(comm -23 <(printf '%s\n' "$found" | sed '/^$/d') <(printf '%s\n' "$wanted"))
  if [ -n "$stray" ]; then
    echo "$role's checkout has changes the overlay didn't make:" >&2
    printf '%s\n' "$stray" >&2
    exit 1
  fi
  while read -r source target; do
    if [ "$(sha < "$checkout/$target")" != "$(git -C "$here" show "$source" | sha)" ]; then
      echo "$role's $target isn't $source" >&2
      exit 1
    fi
  done < "$work/logs/$role.overlay"
  echo "== $role: checkout at $commit (its own HEAD); clean but for the overlay:"
  printf '%s\n' "$found" | sed '/^$/d; s/^/   /'
}

git -C "$here" worktree add --quiet --detach "$work/writer" "$writer"
git -C "$here" worktree add --quiet --detach "$work/reader" "$reader"
if [ "$(git -C "$work/writer" rev-parse "$writer:conformance/scenarios/src/sim/fleet.rs")" != "$reader_fleet" ]; then
  echo "the writer's fleet isn't the reader's: the overlay would change it otherwise than this line does" >&2
  exit 1
fi
overlay writer "$writer" "$probe" "$fleet" "$kit"
overlay reader "$reader" "$probe" "$fleet" "$durable" "$kit"
held writer "$writer"
held reader "$reader"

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
      cargo test -p rutent-scenarios --test carry_probe --no-run --message-format=json-render-diagnostics
  ) > "$work/logs/$role.build.json"
  held "$role" "$expected"
  local binary
  binary=$(grep -o '"executable":"[^"]*carry_probe[^"]*"' "$work/logs/$role.build.json" | tail -n 1 | cut -d'"' -f4)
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

build writer "$writer"
build reader "$reader"
# A supporting check only: the ones that count are each checkout's own commit and its binary's place.
if [ "$(sha < "$(cat "$work/logs/writer.binary")")" = "$(sha < "$(cat "$work/logs/reader.binary")")" ]; then
  echo "the two revisions built the same probe binary" >&2
  exit 1
fi

# probe_test ROLE NAME: the probe's test NAME, alone, in a process of its own, from the role's own binary.
probe_test() {
  local role=$1 test=$2
  echo "== $role: $test"
  (
    cd "$work/$role/conformance/scenarios"
    RUTENT_CARRY_DIR="$work/cases" RUST_BACKTRACE=0 \
      "$(cat "$work/logs/$role.binary")" --ignored --exact "$test" --nocapture --test-threads 1
  ) 2>&1 | tee -a "$work/logs/$role.log"
}

status=0
for test in write_answered write_unknown; do probe_test writer "$test" || status=1; done
for test in read_answered read_unknown; do probe_test reader "$test" || status=1; done

grep -h -e '^CARRY-' "$work"/logs/*.log | grep -v -e '^CARRY-ID ' > "$work/summary.txt" || true
echo "== summary"
cat "$work/summary.txt"
for case in "(answered)" "(unknown)"; do
  if ! grep -qF "CARRY-CASE $case " "$work/summary.txt"; then
    echo "no summary line for case $case" >&2
    status=1
  fi
done
exit "$status"
