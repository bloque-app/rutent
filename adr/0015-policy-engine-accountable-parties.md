---
status: Accepted, records built behaviour (2026-12-15). Written after the fact, from the code at `m4` `2af2f52f`; the decisions it records were made in `F-021`'s task rows and the owner's rulings they cite.
decision_item: none of its own (found missing when the ADRs were checked against the code; no ADR decided this mechanism)
supersedes: none
---

# ADR-0015: The policy engine and the accountable-party chain

## Context

`REQ-AUZ-1` requires every action that moves value, posts a route or changes the catalogue to pass rutent's own
policy decision, with no path around it. `REQ-AUZ-8` requires every agent to act for an identified accountable party,
with limits binding at that party, and `REQ-OPS-1` bounds the work one caller can cause, the requests it fans out to
providers included. `REQ-AUZ-4` and `OBL-2` (as amended by `AMD-005` and `AMD-009`) need two actors to be told
apart by who is accountable for them, not by their logins. The SAD allocates all of this to `CMP-CORE-AUTHZ` (§2,
§7), and ADR-0011 relies on it, but no ADR said how the engine decides or how parties are compared. `F-021` built it
(`PLAN.md:375`; `T-021-01`, `PLAN.md:773`; `T-021-05`, `:777`; `T-021-06`, `:778`; `T-021-09`, `:781`;
`T-021-17`, `:789`).

## Decision (as built)

1. **One consultation for every decision.** Every call reaches `Engine::consult`
   (`components/core-authz/src/engine/mod.rs:666`). The fixed rules `SPEC.md` sets are asked first, then the
   deployment's policy service, each in three steps (`engine/mod.rs:6-21`): the service names the inputs it needs;
   each input is asked of its source (a verifier or a provider) in that order, and the first that fails decides; then
   the service rules over the request and every input. A judgement's or a provider's yes is an input, never the
   decision (`REQ-CPL-3`).
2. **Three outcomes.** A permit; a refusal, which is also the answer when an input is missing; and "not known" when
   the policy service or a source can't be reached (`REQ-AUZ-5`, `AC-17`). Value never moves on "not known"
   (`engine/mod.rs:13-17`, `Reply` at `:119`, `Ruling` at `:308`).
3. **Recorded before it answers.** Only a permitting verdict in `consult` mints a permit, and each answer's entry is
   appended to the log, through a handle only the engine holds, before the answer is given (`engine/mod.rs:23-30`,
   `INV-7`). External authentication says who the caller is and nothing more.
4. **Policy is code and data, not a rule language.** The deployment supplies a `Policy` service (`needs`, `rule`,
   `engine/mod.rs:318`) and the sources of inputs. The engine with no service permits nothing. Permissions are named
   in `components/core-authz/src/roles/mod.rs`.
5. **The accountable party.** An actor's accountable party is its `party` (`components/core-authz/src/parties/mod.rs:201-203`).
   Two actors are one when they act for one party or are one login (`same_accountable_actor`, `:209-211`). An agent
   with no party above it is refused, and an agent acts only within the scope its party set.
6. **Chains, compared up to the operator.** Each party's chain of who acts for whom is a policy input
   (`Source::ActsFor`, `Reaches`, `MeetsBelowOperator` in `engine/mod.rs`). Where two actors must differ (the stuck
   order's steps, ADR-0011), they count as one when either's chain reaches the other's party or when their chains meet
   anywhere below the operator's own party; only desks directly under the operator stay two
   (`components/core-authz/src/stuck/mod.rs:19-33`, `:445-458`).
7. **Limits bind at the party.** Two limits, on work and on asking about people. Work counts the caller's own
   requests and the requests its orders fan out to providers, together, keyed by party, never by agent (`AC-18`), over
   a fixed window. The defaults are an hour, 10,000 work units and 1,000 people asks
   (`parties/mod.rs:82-88`); the deployment sets its own. The count is rebuilt from the log's `charge` entries on
   restart, and a charge counts only once its entry is logged.

## Consequences

- No action of the kinds `REQ-AUZ-1` names can skip the engine: the log's split append surface lets only the engine
  write a decision entry.
- A fixed window allows up to twice the bound across a window's edge. This is documented in the code as accepted
  (`parties/mod.rs`, module notes).
- The policy service is the deployment's code. rutent fixes how it is asked and recorded, not what it rules.
- `REQ-AUZ-1`, `REQ-AUZ-4`, `REQ-AUZ-5`, `REQ-AUZ-8`, `REQ-OPS-1` and `OBL-2` now have this ADR as their mechanism.
