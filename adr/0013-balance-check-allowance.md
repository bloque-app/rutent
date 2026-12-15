---
status: Accepted (Pablo, 2026-11-06, decision-form item `balance-check-allowance-priority`); amended 2026-12-15 (the per-account bound is built, T-012-04)
decision_item: balance-check-allowance-priority
supersedes: adopts suggestions/ADR-010-balance-check-allowance.md
---

# ADR-0013: Balance-check allowance (low priority)

## Context

`INV-9`/`GUA-4` require a balance verification to reveal only whether funds suffice for a stated amount, nothing
else. `suggestions/ADR-010` proposed a platform-kept allowance bucket per account, debiting a higher rate for
unmatched checks and refunding the difference if a matching order follows within a stated window, so that probing
sufficiency repeatedly stays slower than honest use while `R20`'s "thresholds are free" rule holds. Its own text
already notes that ruling `R96` — restricting balance checks to inside a user/delegate session — makes most of
this moot for v1: the abuse case this ADR defends against (an outside party probing sufficiency without being the
account holder) mostly can't happen once checks are session-scoped.

## Options considered

1. **A flat allowance**, same rate whichever outcome. Rejected: a patient prober costs the same as an honest
   user, defeating the point.
2. **Checks only for real orders, or fixed coarse thresholds.** Both conflict directly with `R20`'s ruling that
   thresholds themselves must stay free to check.
3. **A platform-kept allowance bucket per account**, higher debit rate for unmatched checks, refunded if a
   matching order follows within a window; dry-runs or refusals that reveal sufficiency debit identically.

## Decision

Option 3 is kept as the design of record, but **deprioritized**: not built for v1 given `R96` already closes most
of the exposure this ADR addresses. It is retained for a possible future open-protocol scenario (`REQ-EXT-1`,
deferred past v1 per `OVERVIEW.md`), where a check might no longer be session-scoped.

## Consequences

- No construction work is scheduled against this ADR for the current milestone plan; it exists so the design
  isn't lost if open operation is ever built.
- Rate and window values have no data behind them in any report — if this is ever built, those numbers need
  real measurement, not a guess carried over from this ADR.
- An asker could still open-and-drop orders purely to earn refunds under this design — a new, minor abuse surface
  this ADR itself would introduce, worth noting for whoever eventually implements it.
- Timing-based leaks (inferring sufficiency from response latency rather than the yes/no answer itself) remain
  explicitly out of scope, as `suggestions/ADR-010` already stated.

## Amendment: the per-account bound is built (2026-12-15)

Recorded after the compliance review of 14 Dec 2026 (finding F5), checked against the code at `m4` `2af2f52f`. The
allowance bucket above stays unbuilt (`DEC-15`); what this amendment records is a simpler bound that is built.

- `REQ-CAT-3` (`SPEC.md:175`) requires how often balance checks happen to be bounded and logged, per account, with
  checks for the holder's own order not counting. `T-012-04` (`PLAN.md:466`) built that bound, so the requirement is
  met by a mechanism this ADR did not decide: a fixed count per account per window, with no refund and no higher rate
  for unmatched checks.
- **As built.** `CheckBound { max_counted, window_secs }` and the per-account count
  (`components/prov/src/catalogue/balance.rs:22-27`, `:147-157`); a check over the bound is refused, and with no bound
  set every check is refused (`:339-351`); own-order checks don't count. The bound comes from the core host's settings
  (`components/core-host/src/settings.rs:737-747`).
- **"Logged" is the catalogue's own record.** The count and the check log are kept in memory in the catalogue
  (`balance.rs:147-157`, `:292`), so a restart resets them. Separately, each question Core signs and sends to a
  provider in a routing round is appended to the authenticated log (`components/core-orch/src/rounds/mod.rs:1189-1201`).
  Whether a count that resets on restart meets `REQ-CAT-3` is held (ARCHITECTURE.md §11).
