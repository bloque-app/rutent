# host changelog

## 7.0.0
- Breaking, forced by state-machine 7.0.0, itself forced by provider-role 7.0.0 (`AMD-025`; the contract guard's major rule): this contract names provider-role's URNs or uses a contract that does, so its shapes changed with that major. No shape, type or rule of its own changed. Stacked after the open provider-role 6.0.0 (#521), which claims this contract's next major too, so this is the major after it (`AMD-025`'s design note). `VERSION` is `7.0.0`. (DEC-4, DEC-20, AMD-025)

## 5.0.0
- Breaking, forced by state-machine 5.0.0, itself forced by router-api 6.0.0 and module-interface 7.0.0 (`T-031-11`; the contract guard's major rule): its schemas reference, and its Rust module uses, `crate::state_machine`, so its shapes changed with state-machine's major. No shape, type or rule of its own changed. `VERSION` is `5.0.0`. (DEC-4, DEC-20, T-031-11)

## 4.0.0
- Breaking, following state-machine 4.0.0, which is forced by provider-role 5.0.0 / reader 2.0.0 (`T-031-09`; the
  contract guard's major rule; the milestone reviewer, 2026-12-03): the host's schemas reference the state machine's,
  so their shapes changed with it. No shape, type or rule of its own changed. `VERSION` is `4.0.0`. (DEC-4, T-031-09)

## 3.0.0
- Breaking, following state-machine 3.0.0: the host's schemas reference the state machine's order and recorded
  input, so their shapes changed with it. A transition record or snapshot may now hold a `waiting_at_floor`
  input, and every waiting part in it carries `waiting_since`; a snapshot built for 2.1.0 holding a waiting order
  without it is refused now, so this is a major bump. No host fixture held a waiting order, so none gains
  `waiting_since`; the fixtures' headers now name host 3.0.0 and state machine 3.0.0, the versions they are valid
  for, where they named 2.0.0 and 1.0.0. No Rust type of the host changes. (DEC-4, DEC-20, T-020-01)

## 2.1.0
- The Rust code behind this contract (`contracts/src/state_machine/host`) is `no_std` with `alloc`:
  it uses `core` and `alloc` paths, and the crate's
  default `std` feature turns on `std` only for its dependencies and tests. Minor, not major: no schema, Rust type or
  behaviour changes, and every consumer that builds with default features builds unchanged. Fixtures keep naming
  their current version. (DEC-4, DEC-20, DEC-26, T-010-01)

## 2.0.0
- Breaking, after the M1 security review: a transition record's `seq`, a refusal record's `seq` and the `seq` it
  points to are at most 2^53 - 1 (`MAX_SEQ`), in the schemas and in Rust, so they survive RFC 8785 canonical
  JSON. A record above it was valid at 1.0.0 and is refused now, so this is a major bump; the Rust field types
  are unchanged; a fixture covers each of the three. Fixtures name host version 2.0.0. (DEC-4, DEC-20, T-002-03)

## 1.0.0
- Frozen at C1: from here a change needs a version bump, a changelog entry naming a DEC-*, and the owner's click. (DEC-3, DEC-4, DEC-20, T-006-01)

## 0.1.1
- No change to the host's shapes: its fixtures carry the state machine's 0.4.0 segment plans, the router's typed
  operation, and its tests resolve the router and provider-role schemas those refer to. (DEC-4, T-005-01)

## 0.1.0
- The host contract: the `Host` and `FaultSeam` traits, the six guarantees (durable, exactly-once,
  per-order-sequence, no-effect-without-record, swap, replay) with how the suite tests each, and schemas and
  fixtures for the transition record and the snapshot. (DEC-3, DEC-4, T-005-02)
- After review: `exactly-once` is at most one record per record id, with equal inputs the same canonical JSON;
  the crash after durability is scored and the in-flight record's fate stated; `halt` and `resume` are durable and
  can fail; effects get at least one attempt per record id, and without `safe_retry` at most one; `orders` lists the
  host's orders. (DEC-4, T-005-02)
- After review: `FaultSeam` moves to a `testing` module outside the production contract; `export` and `import`
  stream JSON Lines of snapshot entries, with a refusal record schema and a stream check; a reused record id's
  refusal is recorded; writes are atomic and a crash during an import leaves a store `open` refuses. (DEC-4,
  T-005-02)
- After re-review: what happens to effects is the effect driver's obligation (`EFFECT_DRIVER`), not a host
  guarantee: at least one attempt per record id, and without `safe_retry` no automatic repeat, the segment left
  outcome unknown for the operator. Equal inputs are equal under RFC 8785 (JCS), and a retry resends the input
  unchanged. `testing::Harness` (fresh store, start, kill, reopen) drives in-process and out-of-process
  candidates alike; `FaultSeam` extends it, and `Crashed` leaves `HostError` for the harness-only
  `HarnessError`. (DEC-4, T-005-02)
- After a third review: the effect driver makes at most one attempt per record id without `safe_retry`, never
  repeats a confirmed attempt, and drives effects only from released records, a duty moved out of
  `no-effect-without-record`. `Harness` drives imports (`import`, `import_crashing_after`), so a stop during an
  import is scored out of process too. `StreamCheck::push` runs each entry's own check. (DEC-4, T-005-02)
