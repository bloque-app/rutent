#!/usr/bin/env bash
# B-M-CI-3: m4 has no branch protection (the owner ruled it out, 2026-12-07), so this is the detection that stands in
# for it. Every first-parent commit of the branch since AUDIT_SINCE must be the merge of a pull request into that
# branch, whose second parent is the head the pull request had, and every check that ran on that head must have
# finished green (the latest completed run of each check name). Anything else is a finding: a direct push, a merge of another head than the one reviewed, a merge on
# red. Findings are written to $FINDINGS, one per line (`<sha> <why>`), and the exit status is 1 if there are any.
#
# A finding the owner looked at and accepted is waived in .github/m4-audit-accepted.txt, one line each:
#   `<full 40-hex sha> <the exact finding text the audit prints for it> -- <one-line reason>`
# (the first ` -- ` after the text separates it from the reason). The commit is still audited: its finding is computed,
# and it is waived only when the computed text equals the listed text exactly. Every waiver used is printed. The audit
# fails on any finding not waived exactly, on a waiver whose sha is not a first-parent commit of the branch in the
# window, on a waiver whose text no longer matches what the audit computes (stale, including a commit that now has no
# finding), and on a line of the file that is not in that form (there is no whole-commit form). The file is an owner
# path (.github/): waiving a finding is the owner's change, never the audited merger's.
#
# Needs: GH_TOKEN (pull-requests, checks and contents read), GH_REPO, git history of the branch, jq, gh.
set -euo pipefail

branch="${AUDIT_BRANCH:-m4}"
since="${AUDIT_SINCE:?AUDIT_SINCE is the start of the audited window (an ISO date)}"
accepted_file="${AUDIT_ACCEPTED:-.github/m4-audit-accepted.txt}"
findings="${FINDINGS:-m4-audit-findings.txt}"
tip="${AUDIT_TIP:-origin/$branch}"
: > "$findings"

finding() {
  printf '%s %s\n' "$1" "$2" >> "$findings"
  echo "::error::$1 $2"
}

# Load the waivers into $waivers as `<sha>\t<finding text>\t<reason>`; a malformed or repeated line is a finding.
workdir=$(mktemp -d)
trap 'rm -rf "$workdir"' EXIT
waivers="$workdir/waivers"
: > "$waivers"
if [ -f "$accepted_file" ]; then
  lineno=0
  while IFS= read -r line || [ -n "$line" ]; do
    lineno=$((lineno + 1))
    case "$line" in '' | '#'*) continue ;; esac
    sha=${line%% *}
    rest=${line#* }
    text=${rest%% -- *}
    reason=${rest#* -- }
    if ! [[ "$sha" =~ ^[0-9a-f]{40}$ ]] || [ "$rest" = "$line" ] || [ "$text" = "$rest" ] || [ -z "$text" ] || [ -z "$reason" ]; then
      finding "$(basename "$accepted_file")" "line $lineno is not '<40-hex sha> <finding text> -- <reason>'"
    elif grep -q "^$sha	" "$waivers"; then
      finding "$sha" "is waived twice in $(basename "$accepted_file")"
    else
      printf '%s\t%s\t%s\n' "$sha" "$text" "$reason" >> "$waivers"
    fi
  done < "$accepted_file"
fi
waiver_field() { awk -F'\t' -v s="$1" -v f="$2" '$1 == s { print $f; exit }' "$waivers"; }

# The first-parent commits of the window: the only ones a waiver may name.
shas=$(git rev-list --first-parent --since="$since" "$tip")
for w in $(cut -f1 "$waivers"); do
  printf '%s\n' "$shas" | grep -qx "$w" || finding "$w" "has a waiver but is not a first-parent commit of $branch in the audited window"
done

# report <sha> <finding text>: waived when a waiver names this sha with exactly this text, else a finding.
report() {
  local listed
  listed=$(waiver_field "$1" 2)
  if [ -n "$listed" ] && [ "$listed" = "$2" ]; then
    echo "waived: $1 $2 -- $(waiver_field "$1" 3)"
    echo "$1" >> "$workdir/used"
  elif [ -n "$listed" ]; then
    finding "$1" "has a stale waiver: it lists \"$listed\" but the audit computes \"$2\""
    echo "$1" >> "$workdir/used"
  else
    finding "$1" "$2"
  fi
}

checked=0
for sha in $shas; do
  checked=$((checked + 1))
  read -r -a parents <<< "$(git rev-list --parents -n 1 "$sha")"
  if [ "${#parents[@]}" -ne 3 ]; then
    report "$sha" "is not the merge of a pull request (it has $((${#parents[@]} - 1)) parent(s)): a direct push or a rebase"
    continue
  fi
  # The pull request whose merge this is. GitHub can take a few seconds to link a fresh merge to it.
  pr=
  for try in 1 2 3; do
    pr=$(gh api "repos/$GH_REPO/commits/$sha/pulls" \
      --jq "[.[] | select(.merge_commit_sha == \"$sha\" and .base.ref == \"$branch\")] | first | .number // empty") || pr=
    [ -n "$pr" ] && break
    sleep $((try * 10))
  done
  if [ -z "$pr" ]; then
    report "$sha" "is a merge commit that no pull request into $branch names as its merge"
    continue
  fi
  head=$(gh api "repos/$GH_REPO/pulls/$pr" --jq .head.sha)
  if [ "$head" != "${parents[2]}" ]; then
    report "$sha" "merges ${parents[2]}, not pull request #$pr's head $head"
    continue
  fi
  # Every check run on that head, judged by the latest completed run of each check name: a run that was cancelled or
  # failed and then ran again is superseded by the rerun (a close/reopen or a rerun leaves such runs for good), and a
  # green run followed by a red one is red. A name with no completed run at all is not green either.
  runs=$(gh api --paginate "repos/$GH_REPO/commits/$head/check-runs?per_page=100" \
    --jq '.check_runs[] | [.name, .status, (.conclusion // "none"), (.started_at // "")] | @tsv')
  if [ -z "$runs" ]; then
    report "$sha" "merged pull request #$pr at $head, on which no check ran"
    continue
  fi
  bad=$(printf '%s\n' "$runs" | awk -F'\t' '
    !($1 in seen) { seen[$1] = 1; order[++n] = $1 }
    { last[$1] = $2 }
    $2 == "completed" && (!($1 in at) || $4 >= at[$1]) { at[$1] = $4; result[$1] = $3 }
    END {
      for (i = 1; i <= n; i++) {
        name = order[i]
        if (name in result) {
          if (result[name] != "success" && result[name] != "skipped" && result[name] != "neutral") {
            printf "%s%s (%s)", sep, name, result[name]; sep = ", "
          }
        } else {
          printf "%s%s (%s)", sep, name, last[name]; sep = ", "
        }
      }
    }')
  if [ -n "$bad" ]; then
    report "$sha" "merged pull request #$pr at $head with checks not green: $bad"
  fi
done

# A waiver in the window whose commit produced no finding at all is stale as well.
for w in $(cut -f1 "$waivers"); do
  printf '%s\n' "$shas" | grep -qx "$w" || continue
  grep -qx "$w" "$workdir/used" 2>/dev/null || finding "$w" "has a stale waiver: it lists \"$(waiver_field "$w" 2)\" but the audit computes no finding for it"
done

echo "audited $checked first-parent commit(s) of $branch since $since: $(wc -l < "$findings" | tr -d ' ') finding(s)"
[ ! -s "$findings" ]
