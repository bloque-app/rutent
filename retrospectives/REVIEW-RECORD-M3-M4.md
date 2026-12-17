# Review record: merged pull requests into `m3` and `m4`

Counted on 2026-12-15 against `bloque-app/rutent`, for the pull requests merged into `m3` and `m4` as of `m4` at
`2af2f52f`; the counts are as of that commit, and pull requests merged since are not in them. It records what GitHub holds. It does not re-review anything.

## Method

1. List merged pull requests per base branch:
   `gh pr list --repo bloque-app/rutent --base m3 --state merged --limit 200 --json number` (same for `m4`, limit 300).
2. For each number: `gh pr view <n> --json reviews,comments`.
3. For those with neither, `gh api repos/bloque-app/rutent/pulls/<n>/comments` (inline review comments).
4. A pull request counts as **reviewed** when it has at least one GitHub review, and as **commented** when it has no
   review but at least one pull request comment. **No record** means no review, no comment and no inline comment.

The counts do not read every comment body; the four comment-only pull requests sampled each
hold a reviewer's verdict ("Verdict: CHANGES", "Clean review: CHANGES at <sha>"). A review not posted on the pull request is not in the public record, and this count does not see it.

## Result

| Base | Merged | With a GitHub review | Comment only | No record on GitHub |
|---|---|---|---|---|
| `m3` | 108 | 45 | 11 | **52** |
| `m4` | 197 | 35 | 150 | **12** |

An earlier count (14 Dec) gave 52 of 108 for `m3`, which reproduces exactly. For `m4` it said 12 of 194 merged; the count at that commit is
12 of 197, since three more merged. No pull request into `m3` or `m4` has an inline review comment that the other
two counts missed.

## Merged with no review, comment or inline comment

**`m3` (52):** #174 (2026-11-17), #175 (2026-11-17), #176 (2026-11-17), #177 (2026-11-17), #178 (2026-11-17), #179 (2026-11-17), #182 (2026-11-17), #183 (2026-11-17), #185 (2026-11-17), #186 (2026-11-17), #187 (2026-11-17), #188 (2026-11-17), #189 (2026-11-17), #190 (2026-11-17), #191 (2026-11-17), #192 (2026-11-17), #194 (2026-11-17), #195 (2026-11-18), #196 (2026-11-18), #197 (2026-11-18), #198 (2026-11-18), #199 (2026-11-18), #201 (2026-11-18), #202 (2026-11-18), #203 (2026-11-18), #204 (2026-11-18), #205 (2026-11-18), #206 (2026-11-18), #211 (2026-11-18), #212 (2026-11-18), #213 (2026-11-18), #214 (2026-11-18), #215 (2026-11-18), #216 (2026-11-18), #225 (2026-11-18), #226 (2026-11-18), #227 (2026-11-18), #228 (2026-11-18), #229 (2026-11-18), #230 (2026-11-18), #231 (2026-11-18), #232 (2026-11-18), #233 (2026-11-18), #234 (2026-11-18), #235 (2026-11-18), #237 (2026-11-18), #238 (2026-11-18), #239 (2026-11-18), #241 (2026-11-18), #242 (2026-11-18), #265 (2026-11-24), #267 (2026-11-25).

**`m4` (12):** #375 (2026-12-02), #376 (2026-12-02), #453 (2026-12-05), #455 (2026-12-06), #561 (2026-12-08), #563 (2026-12-08), #564 (2026-12-08), #568 (2026-12-08), #569 (2026-12-08), #588 (2026-12-08), #596 (2026-12-08), #625 (2026-12-12).

## What this does and does not show

- It shows which merges leave no review trail on GitHub. It does not show the change was unreviewed: a review not
  posted on the pull request is not in the public record.
- `m3` took per-task pull requests from 17 Nov (HOUSE-RULES.md, "Commits, branches and pull requests"). 50 of the 52
  with no record merged on 17 and 18 Nov, the first two days of that practice; one each merged on 24 and 25 Nov. `m4`
  is much better, mostly because a reviewer's verdict is posted as a pull request comment there (HOUSE-RULES.md,
  "Recording a review").
- Nothing here was re-reviewed or reopened.
