#!/usr/bin/env bash
# Self-test of m4-audit.sh on a throwaway repository and a stand-in `gh`: the audit must pass a green pull request's
# merge and must name a direct push, a merge of another head than the pull request's, a merge on a red or unfinished
# check (the latest completed run of each check name: a cancelled or failed run that ran again green passes, a green run
# followed by a red one does not), a merge with no check at all, and honour the accepted list. Run before the real audit, so a broken audit
# fails loudly instead of passing everything.
set -euo pipefail

# The throwaway repository takes no setting from the machine it runs on.
export GIT_CONFIG_GLOBAL=/dev/null GIT_CONFIG_SYSTEM=/dev/null

audit="$(cd "$(dirname "$0")" && pwd)/m4-audit.sh"
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
mkdir "$work/bin" "$work/repo"
cd "$work/repo"
git init -q -b m4
git config user.email audit@example.invalid
git config user.name audit
git commit -q --allow-empty -m base
base=$(git rev-parse HEAD)

# merge <name> <pr>: a side branch with one commit, merged with a merge commit.
merge() {
  git checkout -q -b "side-$1" "$base"
  git commit -q --allow-empty -m "side $1"
  head=$(git rev-parse HEAD)
  git checkout -q m4
  git merge -q --no-ff -m "Merge pull request #$2" "side-$1"
  printf '%s %s %s\n' "$2" "$head" "$(git rev-parse HEAD)" >> "$work/prs"
}
merge green 1
merge red 2
merge wronghead 3
git commit -q --allow-empty -m "direct push"
direct=$(git rev-parse HEAD)
merge nochecks 4
merge rerun 5
merge regressed 6

# The stand-in gh answers the three calls the audit makes from the table in $work/prs.
cat > "$work/bin/gh" <<'STUB'
#!/usr/bin/env bash
prs="$(dirname "$0")/../prs"
path=
for a in "$@"; do case "$a" in repos/*) path=$a ;; esac; done
row() { awk -v k="$1" -v v="$2" '$k == v' "$prs"; }
case "$path" in
  */commits/*/pulls)
    sha=${path#*/commits/}; sha=${sha%/pulls}
    row 3 "$sha" | awk '{print $1}' ;;
  */pulls/*)
    n=${path##*/pulls/}
    if [ "$n" = 3 ]; then echo ffffffffffffffffffffffffffffffffffffffff; else row 1 "$n" | awk '{print $2}'; fi ;;
  */commits/*/check-runs*)
    h=${path#*/commits/}; h=${h%%/*}
    case "$(row 2 "$h" | awk '{print $1}')" in
      1) printf 'ci\tcompleted\tsuccess\t2026-12-08T01:00:00Z\nlint\tcompleted\tskipped\t2026-12-08T01:00:00Z\n' ;;
      2) printf 'ci\tcompleted\tsuccess\t2026-12-08T01:00:00Z\ndeployment-settings\tcompleted\tfailure\t2026-12-08T01:00:00Z\nslow\tin_progress\tnone\t2026-12-08T01:00:00Z\n' ;;
      # A run cancelled or failed and then run again, in any order of the listing: the latest completed run counts.
      5) printf 'ci\tcompleted\tcancelled\t2026-12-08T01:00:00Z\nci\tcompleted\tsuccess\t2026-12-08T02:00:00Z\ndeployment-settings\tcompleted\tsuccess\t2026-12-08T03:00:00Z\ndeployment-settings\tcompleted\tfailure\t2026-12-08T01:00:00Z\n' ;;
      # Green first, red after: the red one is the latest.
      6) printf 'ci\tcompleted\tsuccess\t2026-12-08T01:00:00Z\nci\tcompleted\tfailure\t2026-12-08T02:00:00Z\n' ;;
    esac ;;
esac
STUB
chmod +x "$work/bin/gh"

run() { PATH="$work/bin:$PATH" GH_REPO=x/y AUDIT_SINCE=2000-01-01 FINDINGS="$work/findings" AUDIT_TIP=m4 AUDIT_ACCEPTED="$1" "$audit" > "$work/out" 2>&1; }
expect() { grep -q "$2" "$work/findings" || { echo "self-test: expected a finding for $1 ($2)"; cat "$work/findings"; exit 1; }; }
absent() { ! grep -q "^$1 " "$work/findings" || { echo "self-test: $2 was flagged"; exit 1; }; }

if run /nonexistent; then echo "self-test: the audit passed a history with faults"; exit 1; fi
expect "the direct push" "^$direct is not the merge"
expect "the wrong head" "not pull request #3's head"
expect "the red check" "deployment-settings (failure), slow (in_progress)"
expect "the merge with no check" "on which no check ran"
expect "a green run followed by a red one" "merged pull request #6 at .* with checks not green: ci (failure)"
green=$(awk '$1 == 1 {print $3}' "$work/prs")
absent "$green" "the green merge"
rerun=$(awk '$1 == 5 {print $3}' "$work/prs")
absent "$rerun" "the merge whose cancelled and failed runs were run again green"

# The accepted list exempts exactly the commits it names by full hash: one entry clears that commit only, every other
# finding still fails the audit, and a prefix of a hash exempts nothing.
red=$(awk '$1 == 2 {print $3}' "$work/prs")
echo "$red accepted in the self-test" > "$work/accepted-one"
if run "$work/accepted-one"; then echo "self-test: one accepted commit made the audit pass"; exit 1; fi
absent "$red" "the accepted commit"
expect "a commit that is not accepted" "^$direct is not the merge"
echo "${red:0:12} a prefix is not a full hash" > "$work/accepted-prefix"
if run "$work/accepted-prefix"; then echo "self-test: a prefix exempted a commit"; exit 1; fi
expect "a commit named only by a prefix" "^$red "

# Waived findings: `<full sha> <the exact finding text> -- <reason>`. The commit is still audited; its finding is waived
# only when the computed text equals the listed text exactly, and every waiver used is printed in the log.
direct_why='is not the merge of a pull request (it has 1 parent(s)): a direct push or a rebase'
prhead() { awk -v n="$1" '$1 == n {print $2}' "$work/prs"; }
prsha() { awk -v n="$1" '$1 == n {print $3}' "$work/prs"; }
wrong_why="merges $(prhead 3), not pull request #3's head ffffffffffffffffffffffffffffffffffffffff"
red_why="merged pull request #2 at $(prhead 2) with checks not green: deployment-settings (failure), slow (in_progress)"
nochecks_why="merged pull request #4 at $(prhead 4), on which no check ran"
regressed_why="merged pull request #6 at $(prhead 6) with checks not green: ci (failure)"
# exact_waivers <file>: one exact waiver for every finding of the fixture history.
exact_waivers() {
  {
    echo "$base is not the merge of a pull request (it has 0 parent(s)): a direct push or a rebase -- self-test: the root commit"
    echo "$direct $direct_why -- self-test: a direct push"
    echo "$(prsha 2) $red_why -- self-test: red merge"
    echo "$(prsha 3) $wrong_why -- self-test: wrong head"
    echo "$(prsha 4) $nochecks_why -- self-test: no checks"
    echo "$(prsha 6) $regressed_why -- self-test: regressed"
  } > "$1"
}

# An exact waiver passes, and the audit prints every waived entry.
exact_waivers "$work/w-exact"
run "$work/w-exact" || { echo "self-test: exact waivers did not pass the audit"; cat "$work/findings" "$work/out"; exit 1; }
for n in 2 3 4 6; do
  grep -qF "waived: $(prsha $n) " "$work/out" || { echo "self-test: the waiver of pull request #$n was not printed"; cat "$work/out"; exit 1; }
done
grep -qF "waived: $direct $direct_why -- self-test: a direct push" "$work/out" \
  || { echo "self-test: the waived direct push was not printed with its finding and reason"; cat "$work/out"; exit 1; }

# A waiver whose text changed is stale: the audit fails and names it.
sed "s|with checks not green: deployment-settings (failure), slow (in_progress)|with checks not green: deployment-settings (failure)|" "$work/w-exact" > "$work/w-stale"
if run "$work/w-stale"; then echo "self-test: a stale waiver passed the audit"; exit 1; fi
expect "a stale waiver" "^$(prsha 2) .*stale"
absent "$(prsha 3)" "an exactly waived merge next to a stale waiver"

# A waiver for a commit that has no finding is stale too.
{ cat "$work/w-exact"; echo "$green $direct_why -- self-test: nothing to waive"; } > "$work/w-nofinding"
if run "$work/w-nofinding"; then echo "self-test: a waiver for a clean commit passed"; exit 1; fi
expect "a waiver for a clean commit" "^$green .*stale"

# A waiver for a sha outside the first-parent set (the head of a side branch) fails.
side=$(git rev-parse side-green)
{ cat "$work/w-exact"; echo "$side $direct_why -- self-test: not first-parent"; } > "$work/w-outside"
if run "$work/w-outside"; then echo "self-test: a waiver outside the first-parent set passed"; exit 1; fi
expect "a waiver outside the first-parent set" "^$side .*first-parent"

# A finding that is not waived still fails, next to waived ones.
grep -v "^$direct " "$work/w-exact" > "$work/w-missing"
if run "$work/w-missing"; then echo "self-test: an unwaived finding passed"; exit 1; fi
expect "the unwaived direct push" "^$direct is not the merge"
absent "$(prsha 2)" "an exactly waived merge"

# The repository's own list holds only full 40-hex hashes, each with a reason, and exactly the two merges of the
# 2026-12-15 history rewrite (the re-merge of #670 and #669).
listed=$(grep -v '^#' "$(dirname "$audit")/../m4-audit-accepted.txt" | grep -v '^$' || true)
if printf '%s\n' "$listed" | grep -qvE '^[0-9a-f]{40} .+'; then
  echo "self-test: an entry of m4-audit-accepted.txt is not '<40-hex hash> <reason>'"; exit 1
fi
want=$(printf '%s\n' 2af2f52f23cdb089d1c9b889ff78ea912f4e06ec 37469be57a4a7c5d4fd2db7d3768b29949e8653c)
[ "$(printf '%s\n' "$listed" | awk '{print $1}' | sort)" = "$(printf '%s\n' "$want" | sort)" ] \
  || { echo "self-test: m4-audit-accepted.txt must list exactly the two re-merged commits"; exit 1; }

# Accepting the findings (by the owner's list) makes the audit pass; a reason is required on each line.
{ git rev-list --first-parent m4 | while read -r sha; do echo "$sha accepted in the self-test"; done; } > "$work/accepted"
run "$work/accepted" || { echo "self-test: accepted commits still failed the audit"; cat "$work/findings"; exit 1; }
echo "m4-audit self-test: ok"
