#!/usr/bin/env bash
# Self-test of m4-audit.sh on a throwaway repository and a stand-in `gh`: the audit must pass a green pull request's
# merge and must name a direct push, a merge of another head than the pull request's, a merge on a red or unfinished
# check, a merge with no check at all, and honour the accepted list. Run before the real audit, so a broken audit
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
      1) printf 'ci\tcompleted\tsuccess\nlint\tcompleted\tskipped\n' ;;
      2) printf 'ci\tcompleted\tsuccess\ndeployment-settings\tcompleted\tfailure\nslow\tin_progress\tnone\n' ;;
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
green=$(awk '$1 == 1 {print $3}' "$work/prs")
absent "$green" "the green merge"

# Accepting the findings (by the owner's list) makes the audit pass; a reason is required on each line.
{ git rev-list --first-parent m4 | while read -r sha; do echo "$sha accepted in the self-test"; done; } > "$work/accepted"
run "$work/accepted" || { echo "self-test: accepted commits still failed the audit"; cat "$work/findings"; exit 1; }
echo "m4-audit self-test: ok"
