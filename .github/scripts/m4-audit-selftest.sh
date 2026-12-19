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
