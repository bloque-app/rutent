# Value stuck in a provider's reserve: hand-on or deliver?

Clean-room design note. Every reference is to the public repository at `33a6030a` (on `m4`). No code was written.

## 1. The gap, as the code has it

A part is stuck after a segment settled into inner node `N`, and the next segment never ran. That next segment was
provider `Q`'s, and its tuple starts at `N`. The value now sits in `Q`'s reserve, and only `Q` can move it.

- **`hand_on` can't reach it.** The mover holds a hand-on's `by` to the node's registered holding account
  (`mover.rs:1074`, `Withdrawals::holder`). It then asks that account's wallet for the withdrawal
  (`handing.rs:133-151`, `226-272`, `Holdings::start_handed_on`). Value in `Q`'s reserve is in no wallet. Registering
  the reserve as a wallet would hand the wallet's signer authority over `Q`'s reserve, which is forbidden.
- **`deliver` can't reach it either.** `resting_node` (`mover.rs:394-428`) reads only the settled segments whose
  provider is `by`. `Q` has none, because its segment never ran, so `write` gets no node and answers `Failed`
  (`mover.rs:564-566`). With `by` set to the provider whose segment brought the value in (`P`), the tuple lookup wants
  `P`'s reserve tuple from `N` (`mover.rs:567-581`). That is the wrong reserve.
- **The decide step already accepts `Q`.** `within` admits a deliver's `by` that is a provider of any of the part's
  segments, the never-run one included (`stuck/mod.rs:2883`; segments listed at `2639-2647`). Policy's R-MOVER admits
  `Q` as a holder the order involves: `holder_of_the_order` counts a provider on a route the log gave
  (`contracts/src/core_internal/standing.rs:48-85`, used at `core-authz/src/stuck/mod.rs:509-535`). Only the mover
  stops it.

Two findings along the way. Both are **hypotheses**: no test has run them.

- **H1, a stale node.** `resting_node` takes the *latest settled segment of `by`'s*. It never checks that the value
  is still there. If a later segment of another provider moved the value on, a deliver by the first provider would
  ask that provider to deposit from a node where none of the order's value rests. The state machine's own reading,
  `value_at` (`contracts/src/state_machine/mod.rs:958-969`), wouldn't do that. Contract and policy already use it
  (`standing.rs:28-34`).
- **H2, a test green for the wrong reason.**
  `stuck_delivery_whose_reliance_the_log_refuses_sends_nothing` (`conformance/scenarios/tests/stuck_mover.rs:1704`)
  runs in the two-party world with `by` = the last reserve. Today `resting_node` answers `None` there, so nothing is
  sent whatever the reliance guard does. A rule-off of the guard would show it.

## 2. Shape B: `deliver` by the reserve's own provider

The resolution is a `deliver` whose `by` is `Q`. `Q`'s module carries out `Q`'s deposit tuple from `N` to the end's
outer node. Everything else is the existing T-020-16 mover: the question, the begin, one hand-over, the drains, the
answer, and the `Unknown`/`Failed`/`Done` mapping.

### 2.1 Code changes (none under `contracts/`, none in `core-authz/`)

All the changes are in `components/core-orch/src/stuck/mover.rs`.

1. **Replace `resting_node` (`394-428`) with `resting_from(parts, order, part, by, asset)`.** It reads the node from
   Core's followed part through `stm::value_at`, the same reading as `hand_on::at_rest` (`hand_on/mod.rs:1696-1718`)
   and the contract's `standing::resting_node`. It answers `Some((node, basis))` only where all of these hold:
   - `value_at` is `Inner(N)`, in `asset`.
   - The amount is the last settled segment's `handed_on` amount (`Segments::handed_on`, `segments/mod.rs:1795`).
     `within` already holds the decided amount to what the part holds.
   - `by` is tied to `N` by Core's own records, in one of two ways. **Next:** the part's first unsettled segment is
     `Pending`, or is a deposit that failed. Its `from` is `Inner(N)`, and its provider is `by`. This is the new case:
     Core's accepted plan put the value at `N` for `by`. **Brought:** the last settled segment's provider is `by`,
     and its destination is `N`. This is T-020-16's case, now held to where the value is now, which fixes H1.
   - Where `N` is a declared private node, `by`'s publisher is `N`'s publisher
     (`Catalogue::publisher_of_node` and `publisher_of_provider`, `prov/src/catalogue/publisher.rs:133-141`).
   - No holding account holds the value. The settled segment into `N` has no landing
     (`Segments::landed`, `segments/mod.rs:1479`). Value that landed in a wallet goes through the wallet's hand-on,
     never a deliver.
2. **Add a guard in `write` (`543-658`): `by == to.reserve`.** A `Deposit`'s destination is the asking reserve's own
   outer node (`provider_role/operation.rs:88-105`; `OuterNode` names only the network). A `Destination` names its
   reserve (`core_internal/types.rs:294-302`). Without this guard, a deliver by one reserve to another reserve's end
   lands at the wrong outer node. Every existing test already meets the guard.
3. **Leave `inputs_for` (`356-365`) unchanged in the first PR.** It fills one input, from `to.account`. Lifting the
   limit is section 2.6.
4. **Update the module docs (`1-39`).** They say `by` is where "Core's own record of the part says it went to". They
   should name the two bases and the new guards.
5. **Leave `within`, policy and the hand-on arm unchanged.**

### 2.2 How Core proves where the value rests, and whose it is

Each check reads Core's records, never the call:

| Claim | How it is proven |
| --- | --- |
| The value is at `N` | `value_at` of the followed part, the state machine's reading, the same one the log and policy use |
| The amount is right | the settled segment's recorded `amount_out` |
| The value is `Q`'s | the plan Core accepted names `Q`'s segment from `N` as next, and it never ran (or is a failed deposit) |
| It is in no wallet | no landing of the into-segment |
| `Q` publishes `N` | for a private node, the catalogue's publisher record |
| `Q` can move it | `Q`'s accepted advertisement has a reserve tuple from `Inner(N)` to the end's outer node, in the asset and unit (existing check) |
| `Q` is the end's reserve | `to.reserve == Q` |

The value moves only by `Q`'s own tuple, in `Q`'s module. No holding withdrawal happens, and no new party gains
authority over the reserve.

### 2.3 The two-party rule

It is unchanged and applies as written:

- Decider and mover are different accountable actors (`one_actor`, `core-authz/src/stuck/mod.rs:448`).
- `Q` never decides (THR-70).
- The mover isn't `Q`'s desk (`move_check`, `539`).
- `Q` must be a holder the order involves, which it is as a provider on the route.
- A report of an unknown outcome rests on `Q`'s own word, the maker equal to `by`
  (`relations.rs`, `outcome-report-rests-on-its-move`, `1478`).
- The confirmer is not `Q`'s party, either way.
- Nothing comes from the caller: every field comes from the effect the log admitted, or from Core's records.

### 2.4 Failure semantics and resumability

These are the existing rules, untouched:

- **`Failed`** only where Core saw that nothing passed out: any guard of section 2.1, no tuple, a unit mismatch, the
  question refused or unattributed, a refusal on `nothing_passed_out` (`mover.rs:340-352`).
- **`Unknown`** for everything else, `Q`'s own "failed" or final refusal included (`mover.rs:944-949`). Only another
  party's confirmation frees the part.
- **`Done`** only for a result that counts and says it settled.
- **Resuming.** Each step runs once, through the per-effect flight. A mover with no memory of an acted-on effect
  answers `Lost` and `Unknown` (`mover.rs:728-746`). A begin that the platform refuses as a duplicate is `Unknown`
  (INV-8).
- **INV-7.** The question is in the log, attributed, before anything is handed over.

### 2.5 What can go wrong, and the test that pins each

All tests go in `conformance/scenarios/tests/stuck_mover.rs`, with unit tests in `mover.rs`. Every scenario test ends
with `core.admitted(...)`.

| Risk | Guard | Test (red first) |
| --- | --- | --- |
| Gap: `Q` can't deliver | the **Next** basis | **B1** `delivery_by_the_reserve_the_value_was_handed_to_is_carried_out`: `World::two_parties()`, `to_destination` (`by` = last reserve). Red today (`Failed`); then `Done`. One `deposit` by the last reserve from the ledger node; question, then answer; admitted. Model: `decided_delivery_to_the_destination_is_carried_out_on_the_platform` (`:307`) |
| Wrong provider | **Next**/**Brought**, `to.reserve` | **B2** `delivery_naming_a_reserve_the_value_was_not_handed_to_fails_before_anything_is_handed_over`: a third reserve with a tuple from the same node, and `by != to.reserve`. Also a unit test of `resting_from` with a hand-built followed part. Model: `move_the_provider_cant_be_asked_fails_before_anything_is_handed_over` (`:1402`) |
| Stale node (H1) | `value_at` reading | **B3** unit test: `P` brought the value to `N1`, `R`'s transfer settled to `N2`; a deliver by `P` fails with nothing handed over. Red today if H1 holds |
| Double payment: `Q`'s own segment later runs too | the stuck part is never handed over (`SegmentsError::Stuck`, `segments/mod.rs:2295`); `value_at` is `None` for a started or unknown segment | **B4** `delivery_while_the_reserves_own_segment_may_have_moved_is_refused`: `Q`'s segment handed over, outcome unknown. The decide step is refused (`part-waits-for-value-in-motion`), and a direct `resolve` fails with nothing handed over |
| Double payment: value in a wallet | the landing check | **B5** `delivery_of_value_landed_in_a_holding_account_fails`. Model: `assembly_real_wallet.rs` landing test |
| `Q` says "failed" after paying | provider failure maps to `Unknown` | **B6**: `provider_stated_failure_does_not_free_the_part_until_another_party_confirms_it` (`:1034`), rerun in the two-party world with `by` = last reserve |
| Replay or restart | flight, `Lost` | **B7**: `move_taken_on_by_a_mover_with_no_memory_of_it_is_never_handed_over_again` (`:1197`) and `resolution_acted_on_once_is_not_acted_on_again_after_a_retried_append` (`:805`), with `by` = last reserve |
| Two-party rule | policy, unchanged | **B8**, `assembly_stuck.rs`, next to `:135`: with `by` = `Q` and the real engine, `Q` deciding, `Q`'s desk moving and the same actor are each refused with nothing handed over; the permitted move is done once |
| H2 | the reliance guard | Rule-off of `guards_reliance` must turn `:1704` red after B1 |

Then a rule-off table: switch off each new guard alone and name the test that goes red, as the T-020-16 and T-020-33
notes do.

### 2.6 Second PR: lifting the one-input limit

A tuple that needs more inputs than the destination's account takes the rest from the order's own recorded inputs.
That record is the operator's statement kept at intake, read back through the evidence store and held to the
commitment in the log (`intake/mod.rs:778-796`; `intake/linked.rs:436-458` for a linked order). Every required key
must be present there. The key that names the account must equal `to.account`. Nothing comes from the caller.

A delivery to the origin keeps the one-input rule: intake records no inputs for the origin's tuples. The reliance
write (`segments.resting(order, keys)`) covers the added keys as it does today. Tests: one with a two-input tuple
filled, and one with a key missing that fails before the hand-over.

### 2.7 Estimate

| Work | Hours |
| --- | --- |
| PR 1 (2.1 and tests B1-B8, with the rule-off table) | 16-20 |
| PR 2 (2.6) | 8-10 |
| Optional: the `by == to.reserve` guard as a log relation (`contracts/`, DEC-20) | 6-8 |

## 3. Shape A: a hand-on whose linked route starts with `Q`'s tuple, with no withdrawal

`Q` is named as the hand-on's holder. The linked order's accepted route starts at `Inner(N)` with `Q`'s tuple, and
`Q`'s module runs that first segment. Nothing asks a wallet.

### 3.1 Code and contract changes

- **SPEC text.** `REQ-ORD-16`, `REQ-ORD-40`, `REQ-ORD-43`, `REQ-CAT-17` and `INV-5` (`SPEC.md:165, 218, 242, 245,
  387`) all say that the holding account is a handed-on route's origin reserve, and that its own record proves the
  start. Shape A needs a second kind of start: the reserve holding the value, its start proven by something other
  than a holding account's record. That is the owner's ruling.
- **`contracts/` (DEC-20; a released contract changes):**
  - `core_internal/types.rs`: the docs of `Resolution::HandOn.by` (`1222-1224`), and either a new start record
    (`What::ReserveStart { order, handed_on_from, reserve, node, settled: Receipt, amount }`) or a widened
    `HoldingWithdrawal` (`3321-3343`) whose `record` needn't be the holder's statement.
  - `relations.rs`: `handed-on-route-starts-on-its-holding-record` (`697`), `holding-withdrawal-rests-on-its-record`
    (`5548`), `holding-withdrawal-starts-a-handed-on-route` (`5611`), `stuck-resolved-follows-a-done-resolution`, and
    the outcome-report rows, which hold a hand-on's evidence to `by`'s statement (`6405-6420`, `6560-6600`).
  - `standing.rs::holder_of_the_order`, `check.rs`'s allows table, the JSON schemas, fixtures, the CHANGELOG and a
    version bump.
- **`core-orch`:**
  - `Mover::plan_hand` (`mover.rs:1011-1095`) gains a no-wallet arm with the guards of section 2.1, plus the linked
    route's first provider `== by`.
  - A new kind of flight that asks nothing and writes the start.
  - `hand_on::prove_start`, `proves_start` (`hand_on/rule.rs:329`) and `recover_starts` learn the new record.
  - The segments' `StartUnproven` gate (`segments/mod.rs:2314`) accepts it.
- **Linked-order acceptance:** `accept_linked` (`intake/linked.rs:109`) with `holder` = `Q` (`:51`); `Q`'s dry-run
  yes is already the acceptance's basis. The transport for `accept_linked` (`core-host/src/intake.rs:41`, `CALLS`) is
  assumed to land separately.

### 3.2 Proof, two-party rule and semantics

- **Proof.** Where the value rests, and that it is `Q`'s, is proven as in section 2.2. But REQ-ORD-40's start proof
  has no record of `Q`'s to rest on. There are two options:
  1. Core's own record of the settled into-segment. This is weaker: Core vouching for itself.
  2. A new signed statement from `Q`: "I hold this for order O at `N`, now for linked order L". That changes the
     provider-role contract, and every reserve module.
- **Two-party rule.** The `resolve_stuck` effect moves nothing. It only records the start. The value moves later, in
  the linked order's first `move_value`, under that order's ordinary policy. The decide/move gate still guards the
  start, as it guards the wallet's attribution change today.
- **Semantics.** The effect is `Done` once the start is recorded, and `Failed` if refused before. It is never
  `Unknown`. The first move has the ordinary segment semantics. If that first move gets stuck, the linked order is
  stuck at `N` in `Q`'s reserve, and then needs Shape B anyway.

### 3.3 What can go wrong

- **Double payment through a take-back.** `hand_on_taken_back` after the linked first move was handed over would
  re-stick the first order while the move may have happened. The take-back must stay limited to a linked order that
  never opened. Pin it with a test.
- **A start with no provider's word behind it.** Option 1 lets Core alone assert the start.
- **Liveness.** It needs the customer's acceptance (REQ-ORD-43). An operator can't finish the resolution alone.
- **Tests.** Models: `stuck_hand_on.rs` (`:538`, `:691`, `:942`, `:1036`, `:1107`), `hand_on_record.rs`,
  `assembly_hand_on.rs`, and `contracts/tests/core-internal.rs` fixtures for each changed relation.

### 3.4 Estimate

About 50-65 hours: 20-25 for the contract and spec text, 15-20 for `core-orch`, 12-15 for tests. On top of that come
the owner's rulings and the separate DEC-20 security review.

## 4. Recommendation: Shape B

1. **It closes the stated gap with no contract, policy or spec change.** `within`, R-MOVER, the two-party rule and
   the log's deliver rows already admit `by` = `Q` (section 1). Only the mover's reading of the node changes.
2. **It keeps every security invariant by construction.** `Q`'s own tuple runs in `Q`'s module. No holding
   withdrawal happens, and no new authority over the reserve is created. The existing flight gives INV-7, INV-8 and
   the `Unknown`-first mapping for free.
3. **It fixes H1** and makes the test of H2 meaningful.
4. **It needs no customer acceptance:** the delivery goes to the authorised destination
   (`delivery-goes-to-the-parts-ends`, `relations.rs:1960`).
5. **Shape A is still needed** where `Q`'s next tuple from `N` doesn't reach the end: a ramp or an exchange segment
   next, or a destination several hops on. Even then, A's own failure mode falls back on B. So build B first, and
   take A only on a demonstrated case and the owner's ruling.

### Minimal first PR

- `mover.rs`:
  - `resting_from` replaces `resting_node`, with the `value_at` reading, the **Next** and **Brought** bases, the
    private-node publisher check and the no-landing check.
  - `write` holds `by == to.reserve`.
  - The module docs are updated.
- Unit tests in `mover.rs` for `resting_from` (B2, B3).
- `stuck_mover.rs`: B1, B2, B4, B5, B6, B7, and the H2 rule-off. `assembly_stuck.rs`: B8.
- A row note in `features/F-020-order-orchestration/notes.md` with the rule-off table.
- Nothing under `contracts/` or `core-authz/`.

## 5. Open questions (for the owner)

1. **Custody at a shared public node.** When the segment that brought the value in (`P`) and the next segment (`Q`)
   are run by different providers, both with tuples at `N`, who holds the value? The default admits both bases, held
   to `value_at`. Restricting it to **Next** would change the tested back-to-origin path in the two-party world
   (`stuck_mover.rs:394`).
2. **Should `by == to.reserve` become a log relation for every deliver?** That is a contract change (DEC-20).
3. **Back to the origin from `Q`'s reserve.** With `to.reserve` = the origin reserve and the value in `Q`'s reserve,
   the only way back is `Q`'s tuple to the origin's outer node, which the `to.reserve` guard forbids. Is "deliver
   onward only" acceptable for this case?
4. **For a private node, is the publisher match enough proof of custody,** or should the plan's **Next** basis also
   be required (the default requires both)?
5. **Shape A's start proof:** Core's record, or a new statement from the reserve (a provider-role change)? This
   question only arises if A is taken up.

## 6. Shape A, question 5: what proves the start? (on paper only)

The owner ruled that Shape A is not to be coded. This section answers only question 5, for a later decision: if a
hand-on ever starts a linked route from a reserve that holds the value (`Q`, at inner node `N`), with no wallet in
between, what proves its start?

Today the start of a route handed on is proven by the holding account's own record. That record is a `WithdrawalRecord`
from `Holdings::start_handed_on` (`prov/src/holding/wallet/handed_on.rs:26-39`). `hand_on::proves_start` holds it
(`core-orch/src/hand_on/rule.rs:324-356`), and the log keeps it as `What::HoldingWithdrawal` with these rules:

- `holding-withdrawal-rests-on-its-record` (`relations.rs:5548`): the record is a verified result made by the holder,
  about the linked order, naming a transaction, and labelled with the publisher at a private node.
- `holding-withdrawal-starts-a-handed-on-route` (`relations.rs:5611`).
- `one-start-per-holding-record`.
- `handed-on-route-starts-on-its-holding-record` (`relations.rs:697`).

`REQ-ORD-40` says the same in words: the holding account's own record proves the start, and at a private node that
record is its publisher's word, labelled as such.

### 6.1 Option 1: Core's own record

Core would write a new verified entry, for example
`What::ReserveStart { order, handed_on_from, reserve, node, into, amount }`. It would cite three things Core already
holds:

- the settled segment that brought the value into `N`: its `segment_settled` input and the graded evidence it rests
  on;
- the accepted plan that names `Q`'s segment from `N` as next;
- the absence of any landing of that segment in a holding account.

What it needs:

- **SPEC text.** `REQ-ORD-40`, `REQ-ORD-16`, `REQ-ORD-43`, `REQ-CAT-17` and `INV-5` all say a holding account's own
  record proves the start.
- **A core-internal change (DEC-20).** The new `What` arm; its own versions of the four relations above; a
  `one-start-per-into-segment` rule, keyed by `(order, segment)`, so that one settlement starts at most one linked
  route; `standing::holder_of_the_order` learning the new arm; and the schemas, fixtures and a version bump.
- **No provider-role or module change.** `Q` is asked nothing until the linked order's first segment.

What is wrong with it:

- **Nobody but Core says the value is there for the linked order.** `Q` never states that it holds the value for
  order `O`, or that the value now stands for linked order `L`. Core would be re-attributing value in another
  party's reserve on its own word. `INV-5` says rutent holds no customer value, and `THR-126` says a private node's
  word is all there is. The start would rest on neither.
- **The resolution's move is empty.** The `resolve_stuck` effect hands nothing to anyone, so the two-party gate
  guards only a book entry.
- **Any mismatch surfaces late.** If `Q` does not hold the value (the settlement went elsewhere, or `Q` already
  re-used it), that shows up only at the linked order's first segment, as `Q`'s refusal or an unknown outcome. The
  first order's part has already ended `handed_on`.

### 6.2 Option 2: the reserve's own statement

`Q`'s module is asked to state that it holds the value for the linked order. This is the T-020-17 gap 5 path, "a
private node's holder (a provider's module)". `Q` answers with a signed result carrying a record shaped like
`WithdrawalRecord`: `by` = `Q`, the node, the asset, the first order, the amount, and its own reference.

What it needs:

- **provider-role (DEC-20).** A new operation, for example
  `HandOnStart { transaction, provider, node, asset, amount, from_order, to_order }`, with its result and evidence
  piece, schema and fixtures. None of the existing operations fits:
  - `Withdrawal` (`provider_role/operation.rs:58-83`) means value entering from `Q`'s outer node, which would be false.
  - `HoldingBalance` (`:179-188`) is per node, not per order, and changes nothing.
  - `BalanceVerification` (`:158-171`) is a customer-session question bounded by `INV-9`.
- **module-interface and the simulated reserves.** The new operation is dispatched to reserve modules, and the kit's
  reserves answer it. Every reserve that can hold value between segments would implement it.
- **core-orch.** `Withdrawals` gains a holder that is a provider's module, beside the wallet. `plan_hand`'s holder
  check (`mover.rs:1074`) reads Core's records as section 2.1 does (the **Next** basis, the publisher of a private
  node, no landing) instead of the wallet register. The mover's arm otherwise stays as it is: the question shown
  first and recorded attributed, the module asked once, and `Unknown` unless the record proves the start.
- **core-internal: no new arm and no relation change.** `HoldingWithdrawal` with `holder` = `Q` already satisfies
  every relation above. The record is a verified result whose maker is the holder, about the linked order, under the
  transaction the operator's question bound, labelled with the publisher at a private node. In
  `handed-on-route-starts-on-its-holding-record`, `Q` is both the named holder and the first segment's provider,
  which is exactly the customer hand-on's reading of that rule.
- **SPEC: none at a private node.** `REQ-CAT-23` already makes a private node's holding account "its publisher's"
  interface, and `REQ-ORD-40` already makes the record its publisher's word. A public node is different; see 6.4.

What it buys:

- `Q` itself says the value is there and now stands for `L`. Its word, signed and checkable against its
  advertisement and publisher, is the evidence, and Core vouches for nothing it can't see.
- The two-party gate guards a real question to the party holding the value.
- The existing `Unknown`/`Failed`/`Done` mapping, the known-outcome path (T-020-26) and INV-8 all apply unchanged.
- A mismatch shows up at the start, before the first order's part ends.

### 6.3 Recommendation for question 5: Option 2

Option 2 keeps the evidence with the party holding the value, as `REQ-ORD-40` and `INV-5` already require. It also
leaves core-internal's relations and the SPEC text as they are, for private nodes. Option 1 is cheaper in modules,
but it changes the spec and makes Core's own entry the proof of value in another party's reserve.

Estimates:

| Option | Work | Hours |
| --- | --- | --- |
| 2 | provider-role operation and schema | 10-14 |
| 2 | module-interface and the simulated reserves | 8-10 |
| 2 | core-orch holder arm (T-020-17 gap 5) | 10-12 |
| 2 | tests | 10 |
| 2 | **total** | **about 40-46**, plus the DEC-20 review of provider-role |
| 1 | everything, before the spec change | about 30-40 |

The test models for Option 2 are the ones Shape A already lists in section 3.3. Two new tests:

- a record whose `by` is not `Q`, or that is about another order, proves nothing, and the part stays held;
- `Q`'s attributed refusal of `hand_on_start` is `Failed` (section 8.3.4, QA5), since the operation moves no value. A
  later `started` under the same transaction is never taken as a known outcome after it. Any other failure, silence
  included, frees nothing until another party confirms it.

### 6.4 What stays open

- **A public node.** `INV-5` says value between segments rests in a node's holding account, and at a public node
  that is the operator's wallet. Value that rests in `Q`'s reserve at a public node therefore reads as outside
  `INV-5`'s own picture. Before any shape A is built there, the owner should rule whether a reserve's own account
  at a public node may count as the node's holding account for value handed to it. Option 2 would then need
  `REQ-CAT-23`'s wording for public nodes widened. Option 1 would need it as well.
- **Every reserve that can hold value between segments must implement the operation.** A reserve that answers it
  "not handled" fails closed, and the platform refuses the operation before anything passes out
  (`nothing_passed_out`). Its stuck value then stays deliverable only by Shape B.

## 7. A node whose registered holding account is a provider's own reserve (on paper only)

The case: the register of holding accounts (`registers.holding_accounts`, `core-host/src/settings.rs:783-800`, `:827`)
names, at node `N`, an account that is reserve `Q`'s own. `Q` must never get a plain-wallet module: that would give a
new party authority over `Q`'s reserve. So the reads Core makes of `N`'s holding account have no module to answer
them. This section lists those reads, says what each does unanswered, and says what shapes A and B read instead.

All references are at `33a6030a`.

### 7.1 What reads the holding account today, and what an unanswered read does

| # | Path | What it reads or asks | Unanswered or absent |
| --- | --- | --- | --- |
| 1 | The holding check: `schedule/jobs.rs:548-660` (`read_accounts`), `:752-815` (`read_balance`), `segments/balances.rs:53-130` (`read_holding_balance`) | `holding_balance`, the operator's question to the account's module (`provider_role/operation.rs:179-188`); public accounts from the register (`core-host/src/ports.rs:301-320`), private ones from `publisher_accounts` | Fails closed. Raised to the operator once a spell as `holding_not_read` (`jobs.rs:1136-1199`): not permitted, not answered, another answer, or refused. Nothing is compared, nothing moves, routing is untouched. A node the catalogue or Core's segments hold that the register doesn't name is raised as `NotRegistered` (`jobs.rs:665-694`). |
| 2 | Restoring an order's value after the account's module restarted: `prov/src/holding/wallet.rs:232-276` (`held_by_wallet`), `:283-300` (`restore`); called from `core-host/src/holding.rs:142` (`Landings::restore`, run by `segments/mod.rs:1238` `reconcile_landings` on reopening) and from `stuck/handing.rs:226-265` (`Wallets::withdraw`, before a hand-on's withdrawal) | `balance_verification`, a binary search over the amount, with `account` = the order and `session` = a transaction of Core's (the plain wallet's own convention) | Fails closed. The landing is left `Unconfirmed` (nothing is landed blind), and the hand-on starts nothing, so the part stays held. |
| 3 | Landing and releasing: `segments/mod.rs:1063` (`land_settled`), `core-host/src/holding.rs:99-140`, `prov/src/holding/wallet.rs:400-475` (`movement`), `:582-597` | Not a read: the account's module is handed a `deposit` (landing) or a `withdrawal` (release), each carrying only the order as input | A landing it can't take now is asked again; one refused or unknown is never asked again, and is counted (`segments/landing.rs:1-24`). The segment and the route go on. |
| 4 | The hand-on's holder: `stuck/mover.rs:1074` (`plan_hand`), `stuck/handing.rs:220-224` (`Wallets::holder`), `prov/src/holding/wallet/handed_on.rs:146-185` (`start_handed_on`) | The provider the register names at the node, then a wallet `withdrawal` from that provider's outer node into `N` | No holder named: the hand-on is refused before anything is asked. |
| 5 | Policy's holder check: `core-host/src/policy.rs:482-486` (`Source::HoldingAccount`), `core-authz/src/stuck/mod.rs:509-535` (`holder_check`) | Whether the register's provider at the node the part rests at is the decision's `by`, where the log ties `by` to nothing | Fails closed: `Missing` refuses the decision. |
| 6 | The catalogue's holding entry, built from the register (`core-host/src/host.rs:906-925`; private nodes `core-host/src/grants.rs:146-160`): routing `prov/src/catalogue/snapshot.rs:166-174`, admission `closing/mod.rs:542-559`, reversals `reversal/judge.rs:320-326`, `reversal/mod.rs:1533`, `:2815-2832` | Whether `N` has a holding account at all | **Blocks routing.** A tuple with an inner end at a node with no holding account is left out of the snapshot (`NoHoldingAccount`), a segment into one is not admitted, and a reversal there stays owed and held. |

Two more facts change the picture before any read is made:

- **The catalogue already refuses a provider's module as a public node's holding account** (`T-016-04`):
  `register_public_holding` takes only a module the operator publishes (`prov/src/catalogue/mod.rs:365-377`,
  `nodes.rs:131-133`).
- **Listing a reserve in the register would make it the operator's module.** On start and on reopening, the holding
  accounts are listed before any advertisement (`schedule/reopen.rs:8-10`, `:282-283`). `host.rs:910` calls
  `publish_operator_module(Q)` first. That succeeds while no advertisement stands behind `Q`
  (`prov/src/catalogue/publisher.rs:99-111`). From then on, the catalogue names the operator as `Q`'s publisher, and
  "no advertisement may name it" (`catalogue/operator.rs:16-22`). `Q`'s own publisher's advertisement would be
  refused, `Q`'s tuples would leave the catalogue, and admission would take `Q`'s releases only on the operator's
  signature. This is a hypothesis from reading the code; no test was run. If it holds, a reserve in
  `holding_accounts` is worse than unanswered reads: it is exactly the new authority the rule forbids, taken through
  the catalogue instead of a wallet module. Paths 3 and 4 would also hand `Q`'s own module wallet-shaped deposits and
  withdrawals with only an order as input.

### 7.2 What shapes A and B read

**Shape B** (built on `m-stuck-deliver-by-reserve`) reads no balance.

- *Where the value rests* comes from Core's own records: `stuck/mover.rs::resting_from` uses `value_at`, the
  operation Core signed for the segment into `N`, and no landing of it.
- *How much* is the decided amount, which the log holds to the resolution. `Q`'s deposit is the check. A refusal
  before anything passes out answers `Failed`. `Q` stating "failed" answers `Unknown`, which frees nothing on `Q`'s
  word.
- Its one dependence on the holding account is the no-landing condition (path 3). That is only sound if nothing tries
  to land the value at `N` into `Q`. Section 7.3's register kind guarantees it.

**Shape A** (paper only) reads no balance in either option of section 6.

- Option 2's `HandOnStart` record is `Q`'s own signed word for the amount, the node and the order.
- Option 1 reads Core's records, as shape B does.
- What shape A must avoid is path 4. Today, a register naming `Q` at `N` would let `plan_hand` take `Q` as a wallet.
  `Wallets::withdraw` would then send `Q` a wallet `withdrawal` from `Q`'s outer node into `N`, which for a reserve
  means value entering `N`. After a restart, it would first run path 2's search with `account` = the order. So
  `Withdrawals::holder` must never answer a reserve; section 6's holder arm takes its place.

**The suggested reading, `Q`'s own `balance_verification` under its tuple, in its own module, doesn't fit.**

- That operation is a customer's question: `session` and `account` are the account holder's at the reserve
  (`provider_role/operation.rs:158-171`, `REQ-CAT-3`). It answers yes or no (`INV-9`), only once the catalogue's
  check lets it, and it counts against the account's bound.
- Its one honest use today is the arrival confirmation (`arrival/confirm.rs:1-13`, `:110-140`): the order's own
  account, in the order's session.
- A stuck move is the operator's action, with no customer session. "Does `Q` hold this order's value at `N`" names no
  account of `Q`'s, and a per-order search would spend the customer's bound on the operator's question.
- It can corroborate only where `Q` keeps the value in an account of the order's own holder. That is not the general
  case.
- For "how much is at `N`", the fit is `holding_balance` asked of `Q`'s own module, under `Q`'s own provider id. That
  operation already exists (no `provider-role` change). It is the operator's question, carries no session, and changes
  nothing. `Q`'s module would have to implement it.

### 7.3 Recommendation: answer (2), the register does not list a reserve as a holding account

The register's `holding_accounts` must not list a provider's reserve: `T-016-04` already says so, and 7.1 shows the
listing hands `Q`'s module to the operator. What Core uses instead depends on the node:

1. **`N` is inside `Q`'s publisher's books, and only that publisher's providers route through it.** This is a
   private node, and the register already has its kind: `publisher_accounts` (`settings.rs:801-814`, `:829`).
   - The catalogue takes it from `Q`'s publisher's advertisement (`grants.rs:146-160`). Routing admits only that
     publisher's providers there (`snapshot.rs:166-170`).
   - The holding check asks `holding_balance` of the module the register names, as the publisher's word
     (`jobs.rs:634-650`). Until that module answers, path 1 raises it once a spell and nothing else is blocked.
   - Shape B's private-node guard applies here (`by` must be a provider of `N`'s publisher declaring `N`).
   - Section 6's Option 2 needs no SPEC change at such a node.
   - **Nothing to build in Core.** `Q`'s module answers `holding_balance`.
2. **`N` is a public node, and another publisher's reserve hands value straight into `Q`'s reserve there, with no
   operator wallet in between.** Today's code has no shape for this. Without a holding account, path 6 leaves every
   route through `N` out, which is the safe default today. Allowing it is the owner's ruling already open in section
   6.4 (`INV-5`, `REQ-CAT-23`). If the owner allows it, the proposal is a separate register kind, "a reserve's
   receiving account at a public node" (`node`, `reserve`, `address`, `asset`, `decimals`):
   - **Routing.** It gives `N` a catalogue holding entry whose source is the reserve (a third `HoldingSource`, beside
     `Operator` and `Publisher`), so path 6 routes through it. It is never `publish_operator_module`.
   - **No landing, no wallet hand-on.** `Landings::holds(N)` is false, so nothing is landed in it (path 3). This keeps
     shape B's no-landing condition true. `Withdrawals::holder(N)` is none (paths 2 and 4).
   - **No standing from the register.** `Source::HoldingAccount` doesn't answer for it (path 5). `Q` stands for an
     order only by the log (`holder_of_the_order`: its segment on the route).
   - **The holding check** asks `Q`'s module for `holding_balance` under `Q`'s id, as the reserve's word. It compares
     "covers what Core's segments rest at `N`" rather than "equals", since `Q`'s books hold others' value too.
     Unanswered, it is raised once a spell, like path 1.
   - **Shape B** could add one guard: where the register names a reserve's receiving account at `N`, `by` must be
     that reserve.
   - **Estimate.** About 24-32 hours: settings and policy, the catalogue's holding source, the landing and hand-on
     skips, the holding check's reading, and tests. That is on top of the SPEC wording, which the owner rules first.

Under both answers, nothing reads a balance to decide where stuck value rests or how much may move. Those stay with
Core's log (shape B) or `Q`'s own signed record (shape A, Option 2). A balance read serves only the operator's audit
check, `REQ-AUD-15`, and an unanswered one is raised, never guessed.

## 8. Shape A: detail for implementation

This section is on paper, for the owner's ruling and for Shape A's own security review. That review is still needed: the
review on #627 cleared Shape B only. References are to `m4` at `64f2c1be` and to #628 at `72afd54b`. The scope change
of section 8.1a (a public node whose holding account is a reserve's own) was checked against `m4` at `a59e4ab5`. The
fixes for the clean security review of `4bc33bbf` (#627, findings 1 to 10) are marked F1 to F10 where they land.

Shape A builds on section 6.3 (option 2: the reserve's own statement) and on section 7.3 (a reserve is never listed in
`holding_accounts`, the wallet register; section 8.1a gives it a register of its own). A stuck part's value rests at
inner node `N` in reserve `Q`'s books: at a private node of `Q`'s publisher, or in `Q`'s own account registered as a
public node's holding account. The operator hands it on to a
linked order `L` that the customer accepted. `L`'s route starts at `N` with `Q`'s own tuple. Its start is proven by two
things, and both are required: Core's own records place the value at `N` with `Q`, and `Q`'s own signed record says it
holds that value for the stuck order `O`, and now for `L`.

Shape A reaches what Shape B can't: a new destination, or a route of several hops, accepted by the customer, out of a
reserve that #628 delivers from only to the end's own outer node.

### 8.0 Where Shape A applies

| Where the value rests (Core's records) | Path |
| --- | --- |
| An operator-held public node: the wallet register (`holding_accounts`) names a holder at `N`, or the catalogue's holding entry at `N` has source `Operator` | The wallet's hand-on (`T-020-17`) only. Shape A refuses (G5), as #628 does for a deliver. |
| A private node whose publisher is `Q`'s publisher, with the value handed to `Q` there (**Next** or **Brought**, as in #628) | Shape A. Shape B also applies, if the end is `Q`'s outer node and the destination is unchanged. |
| A public node whose holding account is registered as reserve `Q`'s own, and the into-segment's **kept holder** (section 8.1a.3) is `Reserve { owner: Q }` | Shape A by `Q` only (G6, G13, G14). Shape B by `Q` only (section 8.1a, rule 6). The wallet's hand-on refuses: no wallet module is ever lent for it. Any other provider is refused, at the mover and at the segments' start gate (rule 8). |
| A public node where value rests but the live entry was dropped or changed since the into-segment settled (F2) | The kept holder governs, never the live entry. Every arm refuses, and it is raised, until the live entry equals the kept one again. Then only the kept owner may move the value (rule 7). |
| A public node whose live entry is `Reserve`, with no kept holder: the into-segment settled with no tied movement, a shared movement, a statement grade or another address (R2-2) | Every reserve arm refuses (Shape A, Shape B by any provider, a reserve's segment out of `N` at the gate), and the case is raised. The value was raised when it settled (QA10). The wallet arm refuses too, since `holder(N)` is none. |
| A public node with no holding account and no kept holder | Not routable (`snapshot.rs:172`), so no value rests there. Shape A refuses (G6). |
| Value in motion: a segment handed over, an outcome unknown, or a resolution in motion | Refused at decide time (`within`, `idle`, `in_motion`), and again by G2. |

### 8.1 Spec amendment text

Every change is the owner's ruling. `SPEC.md` is edited only in PR A1 (section 8.6), under a task that says so. Line
numbers are at `64f2c1be`.

**`REQ-ORD-16`** (`SPEC.md:218`), last sentence.

- Before: "A route handed on under `REQ-ORD-43` starts instead from the holding account where the value sits, which
  counts as its origin reserve."
- After: "A route handed on under `REQ-ORD-43` starts instead where the value sits, with no withdrawal: from that
  node's holding account, or from the reserve to which Core's records hand the value there, at a private node of that
  reserve's publisher or in that reserve's own holding account at a public node (`REQ-CAT-23`), whose own tuple is
  then the route's first segment. Either counts as its origin reserve."
- Why: today the only start of a route handed on is a holding account. Shape A's start is a reserve, and its first
  segment is that reserve's own tuple, so no other provider takes the value out of the reserve's books on the start's
  word.

**`REQ-ORD-40`** (`SPEC.md:242`), last sentence.

- Before: "For a route handed on under `REQ-ORD-43`, the holding account's own record proves the withdrawal; at a
  private node, that's its publisher's word, labelled as such."
- After: "For a route handed on under `REQ-ORD-43`, the starting reserve's own signed record proves the start: the
  holding account's record of its withdrawal, or the resting reserve's record that it holds the value of the order
  handed on, now for the new order. Before that record is asked for, Core's own records MUST show the value resting
  at that node, with that reserve: the segment that brought it there settled, and nothing has moved it since. A
  balance read MUST NOT stand in for either. At a private node, the record is its publisher's word, and at a
  reserve's own holding account that reserve's word, labelled as such."
- Why: this names the second record kind. It keeps option 1 of section 6.1 (Core's word alone) out. It makes the
  reviewer's constraint normative: no holding-balance read.

**`REQ-ORD-43`** (`SPEC.md:245`), the clause on handing on.

- Before: "or the value MAY be handed on to a new order that starts from that node's holding account as its origin
  reserve."
- After: "or the value MAY be handed on to a new order that starts where the value sits, from that node's holding
  account or from the reserve holding it there (`REQ-ORD-16`), as its origin reserve."
- Why: this keeps `REQ-ORD-43` in step with `REQ-ORD-16`. The customer's acceptance, the operator's right under
  `REQ-AUZ-4`, and the records pointing to each other are unchanged.

**`REQ-CAT-17`** (`SPEC.md:165`), last sentence.

- Before: "A holding account standing as origin reserve for a route handed on (`REQ-ORD-16`) is the one reserve at an
  inner node."
- After: "Two things stand as a reserve at an inner node, and only as origin reserve for a route handed on
  (`REQ-ORD-16`): a holding account, or the reserve that holds the value there: at a private node, a reserve of that
  node's publisher; at a public node, the reserve that owns the node's holding account (`REQ-CAT-23`)."
- Why: the sentence's "the one reserve" excludes Shape A in so many words.

**`REQ-CAT-23`** (`SPEC.md:171`), second sentence.

- Before: "For a public node the operator MUST register it, by default a plain wallet, as a module outside the core."
- After: "For a public node the operator MUST register it: by default a plain wallet, as a module outside the core; or
  a reserve's own account at that node, which the operator registers as that reserve's and the reserve declares as its
  own. Value MUST leave such an account only by that reserve's own tuples, and no wallet module MAY act on it. A
  provider's declaration alone MUST NOT make, move or widen a node's holding account."
- Why: a deployment's public node may hold value in a reserve's own account. Today that has no holding-account kind,
  and value resting there has no exit (sections 7.1 and 8.1a).

**`REQ-AUD-15`** (`SPEC.md:265`).

- Before: "rutent MUST be able to verify, for each holding account, that its balance equals the sum of the value held
  there for each order. A difference MUST raise to the operator, and only detects (as `REQ-ORD-9`). At a private node
  the balance is its publisher's word, labelled as such."
- After: "rutent MUST be able to verify, for each holding account, that its balance equals the sum of the value held
  there for each order, or, for a holding account a reserve owns (`REQ-CAT-23`), which may also hold value outside
  rutent, that its balance covers that sum. A difference MUST raise to the operator, and only detects (as
  `REQ-ORD-9`). An account that can't be read MUST be raised as not read, never taken as empty, and MUST NOT change
  routing or what moves. At a private node the balance is its publisher's word, and at a reserve's own account that
  reserve's word, labelled as such."
- Why: a reserve's own account holds others' value too, so "equals" would raise forever. "Not read is not zero" is the
  reviewer's routing condition (section 8.1a, S4).

**`INV-1`** (`SPEC.md:383`), second sentence.

- Before: "Across all orders, value evidenced at a node MUST equal its holding account's balance, and a difference MUST
  be raised under `REQ-AUD-15`."
- After: "Across all orders, value evidenced at a node MUST equal its holding account's balance, or, for a holding
  account a reserve owns, be covered by it, and a difference MUST be raised under `REQ-AUD-15`."

**`AC-39`** (`SPEC.md:438`), one sentence added at the end: "For a holding account a reserve owns, a balance that
covers the sum raises nothing, a short one raises, and one not read is raised as not read. Nothing else changes, and
routing through the node goes on."

**`INV-5`** (`SPEC.md:387`), first sentence.

- Before: "rutent MUST hold no customer value, and so every route MUST start and end at a reserve, a holding account
  counting as one for a route handed on (`REQ-ORD-16`)."
- After: "rutent MUST hold no customer value, and so every route MUST start and end at a reserve, a holding account or
  the reserve holding the value at the node (`REQ-CAT-17`) counting as one for a route handed on (`REQ-ORD-16`)."
- The second sentence stays as it is. At a private node, the holding account is the publisher's record of funds
  (`REQ-CAT-23`), and `Q`'s reserve is in those books. At a public node with a reserve-owned holding account, that
  account is the node's holding account under the amended `REQ-CAT-23`.
- Why: the invariant names the start kinds. rutent still holds nothing: the value never leaves `Q`'s books on the start.

**`AC-40`** (`SPEC.md:439`).

- Before: "when the value is handed on instead, a new order starts from that node's holding account, and the two
  records point to each other."
- After: "when the value is handed on instead, a new order starts where the value sits, from that node's holding
  account or from the reserve holding it there, whose own record proves the start, and the two records point to each
  other."

**The table of requirements that go further than a ruling** (`SPEC.md:371`).

- The row "Adds to `REQ-ORD-40`" changes. Before: "A holding account's own record proves a handed-on withdrawal".
  After: "A holding account's own record, or the resting reserve's own record, proves a handed-on start, after
  Core's records place the value there. A balance read never does."
- New row: "Adds to `REQ-CAT-17`: the reserve holding the value at a private node, or owning a public node's holding
  account, may stand as a handed-on route's origin reserve. Reason: `PS-168` leaves the start to the node's holder."
- New row: "Adds to `REQ-CAT-23`: a public node's holding account may be a reserve's own account, registered by the
  operator and declared by the reserve, which only its own tuples move value from. Reason: a deployment holds value in
  such accounts, and a wallet module over a reserve would give a new party authority over it."
- New row: "Adds to `REQ-AUD-15`: a reserve's own account is checked to cover, not equal, and an unread account is
  never read as empty. Reason: the account holds value outside rutent."

**A new threat row, `THR-137`.**

- Who: "Resting reserve at a private node, or owning a public node's holding account".
- What: "States that it holds a stuck order's value for a linked order when it doesn't, or uses that value twice".
- Impact: "The linked order's first segment is refused or its outcome is unknown, and the linked order is stuck in that
  reserve. Customer, operator."
- Mitigation: "Mitigated (bounds): `REQ-ORD-40`, `REQ-ORD-39`, `REQ-AUZ-4`. Core's records must place the value there
  first. The start is the reserve's own signed word, labelled. One record starts one route. Its first segment is its
  own."

**A second new threat row, `THR-138`.**

- Who: "Provider, or whoever controls its advertisement".
- What: "Claims a public node's holding account as its own reserve's, or widens its claim to another node, address or
  asset, so that value resting there moves on its tuples".
- Impact: "Value resting at the node is moved by a party that doesn't hold it. Customers, operator."
- Mitigation: "Mitigated (prevents): `REQ-CAT-23`. Only the operator's reviewed register names a reserve-owned account.
  The reserve's declaration must match it and can't create or widen it. Only the owner's tuples leave the node."

**Unchanged, and why.**

- `INV-1`'s first sentence: the hand-on re-attributes value within `Q`'s books and moves none, so the node's evidenced
  total is unchanged.
- `REQ-ORD-12` and `REQ-ORD-13`: the first order still ends `handed_on`. The linked order keeps the customer as
  requester, and records the operator acting under `REQ-AUZ-4`.
- `REQ-AUZ-4`: the decide and move rules are unchanged, and `core-authz` is untouched.
- `REQ-CAT-3` and `INV-9`: kept by construction. Shape A asks no balance verification (section 8.2.5).
- `INV-7` and `INV-8`: the question enters the log before the send, and the send happens once.
- `REQ-CAT-22`: a public node stays on the operator's public list. A reserve-owned holding account doesn't make it
  private.

### 8.1a The register kind: a public node's holding account owned by a reserve

This is the case a deployment needs first. The deployment's settings name, as a public node's holding account, an
account that is a reserve provider's own. Value rests there after a segment settles into the node. Today it has no
exit:

- Shape B refuses it, because the node is held (#628).
- The wallet's hand-on can't run, because no plain-wallet module may ever be lent over a reserve (section 7.1, paths 3
  and 4).
- Listed in `holding_accounts`, it would make the operator the reserve's publisher (section 7.1, the `host.rs:910`
  hypothesis).

#### 8.1a.1 Its rules

1. **A register of its own.** The deployment's registers gain `reserve_holding_accounts` (`core-host/src/settings.rs`,
   beside `holding_accounts` at `:834`). Each entry is `{ node, reserve, address, asset, decimals }`, where `reserve`
   is the owning reserve provider. It is a separate list, so nothing that reads `holding_accounts` ever sees it:
   - `Holdings::reopen_account` (`host.rs:508`), which would lend a wallet module;
   - `publish_operator_module` and `register_public_holding` (`host.rs:906-917`);
   - policy's `Source::HoldingAccount` (`policy.rs:193`, `:483`);
   - the holding check's `public_accounts` (`ports.rs:301`).
2. **Who may write it: the operator only.** It lives in the deployment's reviewed settings, as `holding_accounts`
   does. It is loaded once at start (`Registers::from_settings`, `policy.rs:193`), and no transport call writes it:
   `set_setting` has no kind for it (`SettingKind`, `core_internal/types.rs:622`). A provider's advertisement, grant or
   declaration never creates, moves or widens an entry (S1).
3. **It must equal the reserve's own declared account.** The reserve's accepted advertisement declares, in its
   `ReserveDeclaration` (`provider_role/types.rs:628`), a new optional list `holding_accounts: [{ node, address, asset }]`.
   This is a later optional field, which 4.0.0 readers admit. It is recorded once and attributable, and a change is a
   new declaration (`REQ-CAT-6`). The catalogue takes the register's entry only where the entry's `reserve` has an
   accepted advertisement declaring that exact `(node, address, asset)`. Addresses are compared in canonical form
   (`canonical_address`, `nodes.rs:69`). It is refused otherwise:
   - with no matching declaration;
   - where the declaration names another address, node or asset;
   - where the reserve's advertisement is withdrawn or replaced by one that drops it.

   Start-up refuses the register outright if two entries, or an entry here and one in `holding_accounts`, name one
   node or one address (as `policy.rs:193-222` does today). A declaration with no register entry is inert (S1).

   **The address is the owner's alone (F7).** The catalogue also leaves the entry out, and raises it, where its address
   (canonical) is declared by any other provider's accepted advertisement, or is in `holding_accounts`. Otherwise the
   operator could register `N` with owner `R` but `Q`'s address, `R` could declare `Q`'s address, and the two-sided
   match would pass. G13 makes the same check again at plan time.
4. **No wallet module, ever.** The entry is never given to `Holdings`, so these all answer none or false: the wallet
   register's `holder(N)`, `Landings::holds(N)` (nothing is landed into it), and `Wallets::withdraw` (no wallet
   hand-on). `T-016-04` stays true: no provider's module is registered as a node's holding account. The entry names the
   reserve as its owner, and no module is published for it (S2).
5. **Routing reads it, and the node stays routable (S4).**
   - The catalogue gains a third `HoldingSource` (`nodes.rs:45`): `Reserve { owner, publisher }`. Its `address` is the
     entry's. Today, Core asks the reader about it and keeps nothing (F1, section 8.1a.3). For a segment into such a
     node, closing compares the movement's destination with the address and keeps the result in the log.
   - The snapshot's check (`snapshot.rs:172`) passes: the node has a holding account.
   - One new rule: a tuple that **starts** at such a node is left out of the snapshot unless its provider is the owner
     (a new `LeftOutReason::NotTheHoldersTuple`). Tuples into the node, of any provider, stay. Only the owner's tuples
     take value out (S2).
   - The holding check asks `holding_balance` of the owner's module under the owner's id, as the reserve's word, and
     compares "covers" (`REQ-AUD-15` amended).
   - An unanswered, refused or not-handled reading is raised once a spell as `holding_not_read` (`jobs.rs:1176`). It is
     never recorded as zero, never removes the catalogue's entry, and never changes routing or a move (S3, S4).
   - The register-to-catalogue drift check (`T-020-63`) learns the kind, so a reserve-owned node isn't raised as
     `NotRegistered`.
6. **Who moves value from it: the owner, by its own tuples.**
   - **Shape A:** the hand-on's `by` must be the owner (G6(b), G13, G14).
   - **Shape B (#628):** the held guard reads the into-segment's **kept holder** (section 8.1a.3), never the live
     catalogue alone, and whether or not a hand is lent. It follows rule 7's one rule, "permit only on the kept holder,
     refuse on either" (R2-2). At a public inner node, a provider's deliver goes ahead only where the kept holder is
     `Reserve { owner: by }` with a Core-checked address equal to the live entry's (the same checks as G13 and G14),
     and under #628's other guards: the end's reserve, the tied basis and its own tuple. Only then is it shown, not
     asserted, that the into-segment paid the owner's address, so the owner's deposit pays from where the value is.
     It is refused in these cases (F1, R2-2):
     - the kept holder is absent or statement-only;
     - the kept holder or the live entry names another reserve;
     - the kept holder and the live entry differ.

     An absent kept holder is never read as "not held".
   - **The wallet's hand-on:** refused, since `holder(N)` is none. It is also refused wherever the kept holder is
     `Reserve`, even if the wallet register now names a holder at `N` (F2). Otherwise a restore (section 7.1, path 2)
     would credit a wallet with value that sits in the reserve's account.
   - **Policy:** unchanged. The owner stands for the order by the log (a provider on its route, `holder_of_the_order`),
     never by the register.
7. **What the into-segment paid governs, not the live register (F2).** For value resting at `N`, every reader that
   decides who may move it reads the into-segment's kept holder:
   - Shape A's G5, G6(b), G13 and G14;
   - Shape B's held guard;
   - the wallet arm's `plan_hand`;
   - the segments' start gate (rule 8).

   **One rule for all of them: permit only on the kept holder, refuse on either (R2-2).** It applies **only where the
   kept holder or the live entry is a reserve's account (`Reserve`)** (C1, the condition on round 3's PASS). Where
   neither is, the node is operator-held or has no entry. There the start gate and the wallet arm stay exactly as on
   `m4`, apart from the wallet arm's existing refusal on a kept `Reserve`, and routing out of an operator-held node is
   unchanged. An operator node's into-segment often keeps no `held`, since non-final segments settle on the provider's
   word and many grade as statements. Read without this scope, the "absent" and "differ" clauses would stall every
   operator node.
   - A reserve arm (Shape A, Shape B's deliver) or a segment out of `N` is permitted only where the kept holder allows
     the actor and equals the live entry.
   - It is refused where the kept holder **or** the live entry is `Reserve` and the actor isn't that owner.
   - At a public inner node whose **live entry is `Reserve`**, an **absent** kept holder permits no reserve arm and no
     segment out of `N`. An absent kept holder next to a live `Operator` entry, or next to no entry, is not refused by
     this rule (C1). That covers no movement tied, a shared movement, a statement grade, or another address (section 8.1a.3).
     It refuses and raises. This costs no liveness: a public inner node with no holding account isn't routable
     (`snapshot.rs:172`), so value rests at one with no kept holder only in this case.
   - The wallet arm keeps its existing guard at operator nodes: it refuses on a kept `Reserve`, and doesn't require a
     kept `Operator`. So `wallet_hand_on_is_unchanged` stays green.

   If the live entry was dropped, reassigned, or changed in address since that settlement, the case is raised to the
   operator (`reserve_holding_changed_under_resting_value`, once a spell), and every arm refuses. Once the live entry
   equals the kept one again, only the kept owner may move the value. This holds across a restart: the kept holder is
   in the log.

   **With the F4 rebuild.** A rebuild after a done hand-on reads the log only, so it still writes the start after a
   drop. `L`'s first segment, by the kept owner, then waits at the gate (rule 8) until the live entry equals the kept
   one again. The two don't contradict each other: the start records what already happened, and the gate holds the
   next move.
8. **The segments' start gate refuses a non-owner's segment out of the node (F3).** The snapshot rule (rule 5) only
   keeps new routes clean. A route chosen before the entry existed, for example while `N` was operator-held, is
   refused at the gate. So is any route not built from the current snapshot: recalculated, linked or resumed. The gate
   (`segments/mod.rs:2314`, beside `StartUnproven`) applies rule 7's one rule to a segment whose `from` is `Inner(N)`
   at a public node, and only where the kept holder or the live entry is `Reserve` (C1). There it refuses in three
   cases (R2-2):
   - the kept holder or the live entry is `Reserve`, and the segment's provider isn't that owner;
   - the two differ;
   - the live entry is `Reserve`, and the kept holder is absent.

   An absent kept holder next to a live `Operator` entry is **not** a difference: the gate lets the segment go, as on
   `m4`. It
   raises the case (`out_of_a_reserve_owned_node_by_another`), and nothing is handed over.
9. **Reversals back into a reserve-owned node (F9).**
   - Today `later_confirmer` (`reversal/mod.rs:2819-2833`) needs only `holding(node)`. It would name the deliverer,
     for example the ramp, as the confirmer of a reversal back into the owner's account.
   - `judge.rs:317-325` counts only a `Publisher` source.
   - The ruling: a reversal back into a node under a `Reserve` holding source is confirmed only by the public read of
     a movement to the kept address, compared by Core as in section 8.1a.3, or by the owner's own statement. Never by
     the deliverer. `later_confirmer` answers the owner there, or none, so the reversal stays owed and held (`INV-2`).
   - The judge counts `Reserve { owner }` only for the owner.
   - Test: `reversal_back_into_a_reserve_owned_node_is_confirmed_only_by_its_public_read_or_its_owner`.

#### 8.1a.2 The reviewer's binding conditions, and the test that holds each

| # | Condition | How it is met | Test |
| --- | --- | --- | --- |
| S1 | Only an operator writes the reserve-owned entry: the operator role, in reviewed settings, naming the node and the reserve. A provider's advertisement never claims or widens it. | Rules 2 and 3. The declaration only has to match. It never creates, and a mismatch drops the entry (fail closed, raised). | `reserve_owned_holding_account_comes_only_from_the_operators_register`: (a) a declaration with no entry gives no holding entry, and Shape A and B by that reserve are refused; (b) an entry whose reserve declares another address, node or asset is left out and raised; (c) a re-advertisement that widens its list changes nothing; (d) `set_setting` and every transport call can't write it (operator-transport catalogue fixture); (e) an entry whose address another provider declares, or `holding_accounts` holds, is left out and raised (F7). |
| S2 | Value leaves only by the owner's own tuple. Never a wallet module, and never another provider's tuple. | Rules 4 to 8, and G6(b), G13 and G14, all reading the kept holder | `wallet_hand_on_from_a_reserve_owned_holding_account_is_refused` (nothing is asked and nothing is written). `only_the_owner_moves_value_from_its_reserve_owned_holding_account`: Shape A and Shape B by another provider are refused before the question, and by the owner are done. `routing_out_of_a_reserve_owned_node_admits_only_its_owners_tuples`. `a_route_chosen_before_the_register_switch_is_refused_at_its_out_segment` (F3). `a_reserve_owned_entry_dropped_or_reassigned_while_value_rests_lets_no_other_provider_move_it` (F2): Shape A, Shape B and the wallet arm, before and after a restart. |
| S3 | No holding read decides what moves. The amount comes from Core's log or the reserve's signed record. A missing or unanswered read never blocks or widens a move. | Section 8.2.5, and rule 5 | `reserve_hand_on_reads_no_holding_balance`, run at both node kinds. `an_unanswered_or_larger_holding_read_neither_blocks_nor_widens_a_move_from_a_reserve_owned_account`: the read is unanswered, then over-reported; the move is done both times, for the log's amount exactly. |
| S4 | The node stays routable. Its holding read is answered by the reserve's own module, or treated as not read, never as zero-and-drop. | Rule 5 | `reserve_owned_node_stays_routable_when_its_holding_read_is_unanswered`: `holding_not_read` is raised, no zero is recorded, the snapshot still holds the owner's tuples through the node, and a new order routes through it. `reserve_owned_holding_read_is_asked_of_its_owner_and_checked_to_cover`. |

#### 8.1a.3 What the into-segment paid: the kept holder (log contract, DEC-20; F1, F2)

**On `m4` (F1), Core keeps no address.**
- `Matching` is built at grading time from the live catalogue entry (`closing/mod.rs:854-889`), and nothing keeps it.
- `PublicMovement` (`core_internal/types.rs:2673-2692`) keeps only the network, the id, the private node and the
  reader.
- For a non-final segment, the expected destination is the reader's own (`closing/mod.rs:941-945`), so it is compared
  with itself. Such a segment also settles on its provider's word (`:959-962`).

So no guard can tell, from the log, where the into-segment's value went. Section 8's earlier G14 hypothesis was false.
The fix is a new field in the log contract (DEC-20):

```text
PublicMovement {                     // core_internal/types.rs:2673, the movement kept on What::Evidence
    ...existing fields...,
    held: Option<HeldAt>,            // new, optional; absent unless Core made the comparison below
}
HeldAt {
    node: Id,                        // the inner node the segment went into: its plan's `to`
    address: String,                 // canonical: the registered holding account's address Core compared the movement's destination with
    holder: Holder,                  // Operator { reference: String } | Reserve { owner: Id, publisher: Id }
}
```

**Written only when Core itself made the comparison.** Closing writes `held` for a segment into a public node with a
registered holding account only where all of these hold:
- the evidence grades as a public record, not a statement;
- the reader **tied a movement** to the segment's transaction, and that movement is this segment's alone (not shared
  with another segment, `free_for`);
- Core compared **the tied movement's own `destination`** with the registered address at grading time, in canonical
  form, and they are equal. That destination is `Tied.destination` (`reader/types.rs:511-516`), which a tied answer
  always carries, kept as `Moved.destination` (`closing/mod.rs:142`).

**What Core never compares (R2-1).** It never compares the question's `to`, or the answer's echo of it. A reader's
answer must echo the question exactly (`check.rs:117-120`, `MatchesByOtherFields`), and the question's `to` is built
from the live entry (`closing/mod.rs:858-866`). Comparing it with the registered address would compare the entry with
itself.

`held` is therefore absent in each of these cases:
- no movement was tied;
- the tied movement is shared with another segment;
- the evidence grades as a statement;
- the tied movement's `destination` is another address.

The segment settles as it does today, but nothing downstream will let a reserve move the value (rule 7), and the value
is raised when it settles (QA10). A new log row, `held-at-names-the-segments-node`, holds
`held.node` to the segment's plan `to`. The register isn't in the log, so the comparison itself is Core's word, kept in
Core's own verified entry.

**Who reads it.**
- G14, Shape B's owner exception, the wallet arm, and the segments' gate read `held` from the log.
- In memory, they read it from the segments' copy, which `Segments::reopened` rebuilds from the log.
- None of them reads the live catalogue for it.
- Absent, statement-only or different means refuse, before the question.

### 8.2 The Core start record

#### 8.2.1 Shape

There is a new core-internal kind, beside `HoldingWithdrawal` (`core_internal/types.rs:3324`). Question QA4 weighs
widening that kind instead.

```text
What::ReserveStart {
    order: Id,             // L, the linked order whose route it starts
    handed_on_from: Id,    // O, the stuck order
    part: Id,              // O's part handed on
    reserve: Id,           // Q: the effect's Resolution::HandOn.by, and L's first segment's provider
    node: Id,              // N, the inner node where the value rests and L's route starts
    into: Receipt,         // Core's log basis: O's taken segment_settled input of the segment that brought the value to N
    effect: Receipt,       // the resolve_stuck effect (HandOn { by: Q, linked_order: L }) whose result is done
    record: Receipt,       // Q's own record: its stated entry, the signed hand_on_start result (section 8.4)
    publisher: Id,         // whose word the record is: N's publisher at a private node; at a reserve-owned public
                           // node, p where Catalogue::publisher(by) == Party(p), the kept holder's publisher (F10)
    account: Option<String>, // at a reserve-owned public node, the registered account's address; absent at a private node
}
```

`Resolution::HandOn` keeps its shape. Only the doc of its `by` changes: "the provider whose holding account holds the
value, or the reserve that holds it there". The mover picks the arm from Core's records. If the node is
operator-held, it takes the wallet's arm. If the node is a private node with no holder, or a public node whose holding
account is reserve-owned, it takes the reserve's arm. G5 and G6 make the two arms exclusive.

#### 8.2.2 Who signs what

| Piece | Signed by | Kept as |
| --- | --- | --- |
| The decision | the decider, under policy's permit (`stuck_decide`) | verified entry |
| The move | the mover, another accountable actor (`stuck_move`) | verified entry |
| The `resolve_stuck` effect | Core, on the move's permit | verified entry |
| The question: the `hand_on_start` operation | the operator key (`OperatorSigns`, `handing.rs`) | the operator's stated entry, about `{order: L, transaction: T}`, naming no segment |
| `Q`'s answer and the `ReserveRecord` inside it | `Q`'s statements key, from `Q`'s accepted advertisement | `Q`'s stated entry, about `{order: L, transaction: T}` |
| `ReserveStart` | Core: a verified entry with `Role::Core` and `Outcome::Observed`, signed by the log and checkpointed (`core-audit`) | verified entry |

No single signer can make a start. The decision and the move are two actors. The question is the operator's. The
record is `Q`'s. The start is Core's, and it cites all of them.

#### 8.2.3 When it is written

The order relative to the operator's decision and the send:

1. `stuck_decide` is permitted, with `Resolution::HandOn { by: Q, linked_order: L, asset, amount }`. `within` holds the
   amount to what the part still holds.
2. `stuck_move` is permitted, by another actor.
3. The `resolve_stuck` effect is admitted to the log.
4. The mover runs guards G1 to G14 (section 8.3.3), all of them before step 5. A refusal answers `Failed` and writes
   nothing (F5).
5. The operator's question is appended, attributed. One that is unattributed hands nothing over (as `mover.rs:1229`'s
   model test pins).
6. The question is handed to `Q`'s module once (section 8.4). This is the send.
7. What came back is kept: the drains, and `Q`'s answer as `Q`'s stated entry.
8. The effect's result is written: `Done`, `Failed` or `Unknown` (section 8.3.4).
9. If the result is `Done`, Core's run (`schedule/run.rs:1009`, `hand_on`) records `O`'s `handed_on`.
10. It records `L`'s `route_chosen`, with `handed_on_from = O`.
11. It records **`ReserveStart`**, which cites `into`, `effect` and `record`.
12. The segments' start gate (`segments/mod.rs:2314`, `StartUnproven`) opens for `L`. `L`'s first segment, `Q`'s own
    tuple, goes under `L`'s own `move_value` policy.

`ReserveStart` is never written before the send, and never without `Q`'s `started` record. Core alone never starts a
route. It is written after the done result and `route_chosen`, which its rows require, and before `L`'s first move,
whose row requires it.

#### 8.2.4 What proves where the value rests

These are the two halves of question 5. Each is checked before the start is written. The mover checks before the
question, and the log rows check before the start is kept.

- **Core's log.** `standing::resting_node(O, part)` (`standing.rs:28`) is `N`. This is `value_at` over the log's taken
  inputs, the same reading policy and the mover use. `into` is the taken `segment_settled` of `O`'s segment whose
  plan's `to` is `Inner(N)`, and no later input of the part settled or began a segment. The operation Core signed for
  that segment took the value to `N`: the mover's `sent` check, as in `resting_from` on #628. Core's accepted plan ties
  `Q` to the value: `Q` provides the segment out of `N` (**Next**), or the one that brought it in (**Brought**). At
  a reserve-owned public node, the into-segment closed on the public movement to the registered account's address
  (G14), which places the value in `Q`'s own account.
- **The reserve's own signed record.** `Q`'s `ReserveRecord` (section 8.4) names `N`, the asset, the amount, `O`,
  `into`'s transaction and `L`. It is made by `Q`, under the question's transaction, and labelled as `N`'s publisher's
  word.

Neither half is enough alone. Core's records without `Q`'s word is option 1, rejected in section 6.1. `Q`'s word
without Core's records would let a reserve start a route for value Core never placed there.

#### 8.2.5 The binding constraint: no holding-balance read

Shape A reads no balance of `Q`'s reserve, or of `N`'s holding account. It doesn't ask `holding_balance`. It doesn't
ask `balance_verification`, whether directly, as a dry run, or through a wallet restore. That restore is path 2 of
section 7.1, `Holdings::restarted`/`restore` in `Wallets::withdraw` (`handing.rs:226`). Three things guarantee it:

1. **The arm can't send anything else.** The reserve arm reaches `Q` only through a new port, `ReserveStarts`
   (section 8.4.4). Its one call builds a `hand_on_start` operation and no other kind. The arm's ports
   (`ReserveHanding`) hold no `Withdrawals`, `Holdings`, `Wallets` or holding-check reader. The held-node check (G5)
   reads the register's names (`holder(node)`) and the catalogue's holding source. Both are lookups, and neither asks
   a module.
2. **No guard or record takes a balance as input.** The amount comes from the admitted effect, which `within` held to
   Core's exposure. `Q`'s record must equal it. Where the value is comes from section 8.2.4. The holding check
   (`REQ-AUD-15`, path 1) stays an audit job, off the hand-on's path. A missing, unanswered or over-reported reading
   neither blocks a move nor widens it (S3). At a reserve-owned public node, the holding check's question goes to the
   same owner's module, but on its own schedule, never from the reserve arm.
3. **A test holds it**, with a rule-off:
   - **`reserve_hand_on_reads_no_holding_balance`** (`conformance/scenarios/tests/stuck_hand_on.rs`). `Q`'s module
     records every operation it is handed. It refuses `holding_balance` and `balance_verification` as not handled. The
     publisher's holding-account module in `publisher_accounts` is unreachable, so the holding check raises
     `holding_not_read` during the run. The test runs in two worlds: a private node, and a public node whose holding
     account is `Q`'s own.
   - The test asserts that the hand-on is `Done`, and that `ReserveStart` is recorded once.
   - It asserts that, from the effect's admission to the start, the platform handed every module exactly one operation:
     `Q`'s `hand_on_start`. It also asserts there is no `holding_balance` or `balance_verification` statement under
     any transaction in the log.
   - Rule-off: a test-only switch makes the arm ask `Q` for `holding_balance` before the question. The test then goes
     red twice: the operation count, and the `Done` (`Q` refuses).
   - A second, static guard is a unit test in `stuck::mover` that the reserve arm's source names none of
     `HoldingBalance`, `BalanceVerification`, `Holdings`, `Wallets` or `restore`. This follows `entry_points`'s
     source-scan precedent.

#### 8.2.6 How a restart replays it

| Cut | What the log holds | After reopening |
| --- | --- | --- |
| After the effect, before the question | the effect | The mover's existing rule (`mover.rs`, `Kept::Lost`): with no memory of an acted-on effect, the result is `Unknown`, and `Q` is never asked. The part stays held until another party's confirmation. |
| After the question, before `Q`'s answer is kept | the effect and the question | The same: `Unknown`, and `Q` is never asked again (`INV-8`). The known-outcome path (`T-020-26`): `Q`'s report under `T` (maker = `by`, `outcome-report-rests-on-its-move`), confirmed by another party. |
| After the answer, before the result | the above, and `Q`'s stated answer | `Unknown`, as above. The answer is already in the log, as the report's evidence. |
| After the done result, before `handed_on`, `route_chosen` or the start | a done result | Core's run rebuilds from the log alone, through a new `reserve_started_in_the_log` (F4). (1) It takes the done effect, and the operator's question bound to `L` after that effect and before its result. Its transaction `T` is read as `about_the_linked_order` reads it (`relations.rs:6659`). (2) It takes `Q`'s stated answer about `{order: L, transaction: T}`: that transaction only, never the first answer about `L`. (3) It checks the answer against the logged question with `check_hand_on_start_answer`. It reads Core's basis from the log (`into`, the kept holder, `publisher` from the answer's attributed maker). It reads no live state: no G10, no live register or catalogue, no live publisher. (4) It records what is missing, each once. A rebuild that still fails is raised to the operator, never re-asked, and never taken back. `HandOn::reopened` already rebuilds a half-done `handed_on`. |
| After `route_chosen`, before the start | the above, and `route_chosen` | Core's run treats the hand-on as not proven unless a `ReserveStart` or a `HoldingWithdrawal` of `L` is in the log. Today's check, `run.rs:~990`, reads only `HoldingWithdrawal`, and must learn the new kind. It then writes the start once, from the log alone, as in the row above. |
| After the start | `ReserveStart` | `HandOn::recover_starts` (`hand_on/mod.rs:1520`, called at `schedule/reopen.rs:374`) learns the kind and proves `L`'s start in the segments. It reads only Core's own observed entry, for an `L` opened by a `route_chosen` naming `O`, with an `O` `handed_on` naming `L`, at the node the record names, where the done effect's `by` = `reserve` = `L`'s first provider, once per order. |

`Stuck::reopened` rebuilds the part's in-motion state from the log, as #628's condition-4 test pins for a deliver.
Every append is retried as built, and the log's `NoneOther` rows refuse a second start, whichever kind it is.

**Follow-up, outside this change (F4).** The wallet's own rebuild on `m4`, `withdrawn_in_the_log`
(`hand_on/withdrawn.rs:117-129`), has the same first-match pattern: it takes the first stated result by the holder
about the linked order, with no transaction check. That deserves a ticket of its own, binding it by the question's
transaction. It is not part of Shape A's PRs.

#### 8.2.7 Log rows: core-internal relations (DEC-20)

New rows:

- `reserve-start-rests-on-its-record`. `record` is a verified stated result made by `reserve`, about `order`. Its
  transaction is the one the operator's question bound to `order` after `effect` and before its result, as
  `about_the_linked_order` reads it (`relations.rs:6659`). Its maker's party is `publisher`.
- `reserve-start-follows-its-done-hand-on`. `effect` is a `resolve_stuck` with `HandOn { by: reserve, linked_order:
  order }` on `handed_on_from`, and its result is done.
- `reserve-start-rests-on-its-settled-into-segment`. `into` is a taken `segment_settled` of `handed_on_from`'s part
  `part`, whose plan's `to` is `Inner(node)`. No later taken input of that part settles or begins a segment.
- `reserve-start-starts-a-handed-on-route`. A `route_chosen` of `order` names `handed_on_from`. Every part's first
  segment is from `Inner(node)`, and its provider is `reserve`.
- `one-reserve-start-per-record` (`NoneOther`): by the record's transaction.
- `one-start-per-resting-value` (`NoneOther`): by `into`. One settlement into `N` starts at most one linked route.

Widened rows:

- `one-start-per-linked-order` (`relations.rs:5680`). A `ReserveStart` and a `HoldingWithdrawal` of one linked order,
  in either order, are two starts.
- `handed-on-route-starts-on-its-holding-record` (`:697`). A route handed on may also start on its `ReserveStart`, and
  then its first move's provider must be `reserve`.
- `hand-on-taken-back-rests-on-the-linked-orders-refusal` (`:2309`). A new field, "unstarted": no `started` record of
  the hand-on's reserve about the linked order is in the log (question QA6).
- `standing::holder_of_the_order` (`standing.rs:48`). It learns the kind, as for `HoldingWithdrawal`. The
  `ReserveStart` kind joins `What::allows`' table, the schema and the fixtures.

### 8.3 State machine changes

#### 8.3.1 The published state machine (`contracts/state-machine`)

There is no new `OrderState` and no new `Observed` kind. `handed_on` (`rules.rs:346`) and `hand_on_taken_back`
(`:363`) are unchanged. So is `handed_on_route_starts_where_value_sits` (`components/stm/src/hand_on.rs:47`). Which
start a route has belongs to the log and the segments, not to the order's state. Keeping the state machine as it is
keeps its contract out of the release.

#### 8.3.2 The mover's reserve flight (`core-orch`, `stuck/mover.rs`)

A new kept kind, `Kept::Reserve(ReserveFlight)`, sits beside `Kept::Hand`. Its states:

| State | Entered when | Next |
| --- | --- | --- |
| `Planned` | G1 to G14 all hold (section 8.3.3) | `Questioned`, or `Failed` if the question isn't recorded attributed |
| `Questioned` | the operator's `hand_on_start` statement is in the log, attributed | `Sent` |
| `Sent` | handed to `Q`'s module once (`asked = true` before the platform is called) | `Answered`; or `Unknown` if the call stopped |
| `Answered` | the drains, and `Q`'s answer kept as its stated entry | a verdict (section 8.3.4) |
| `Lost` | no memory, on an acted-on effect | `Unknown`, for good |

Refusals:

- A flight is never taken from `Sent` back to `Questioned`.
- A second effect for the same part while one is in motion (not yet answered, or `Unknown`) is refused by `idle` (`stuck/mod.rs:2562`).
- A deliver's flight under a hand-on effect, or the other way round, is `Lost`, as today.

#### 8.3.3 The guards: each refuses before the question enters the log

Each guard answers `Failed`. The log keeps the effect and its `Failed` result, and nothing else under the transaction:
no question, no hand-over and no reliance. This is #628's `refused_before_the_question` assertion.

| # | Guard | Read from |
| --- | --- | --- |
| G1 | The effect is a `resolve_stuck` `HandOn`, and the reserve ports are lent. Lending none fails closed (#628 review, round 2). | the effect |
| G2 | `value_at` of the followed part is `Inner(N)`, in the decided asset, and the part holds exactly the decided amount (`hand_on::resting`). | Core's segments |
| G3 | **Next** or **Brought** ties `by` to `N`. The into-segment settled to `N`, and the operation Core signed for it (`sent`) took the value there. | Core's plan and its operations |
| G4 | `into` has a taken `segment_settled` in the log, and no later taken input settles or begins a segment of the part. This is the log-side twin of G2 and G3. | the log |
| G5 | `N` is not operator-held. The wallet register names no holder at `N`, the catalogue's holding entry at `N` isn't `Operator`, and the into-segment's kept holder isn't `Operator`. The into-segment has **no landing at all: not owed, not unconfirmed (`NotNow` or unknown) and not placed (F8)**. `landed()` alone reads only `is_placed` (`segments/mod.rs:1479-1482`), so G5 reads the landing's full state, as `reconcile_landings` rebuilds it on reopening (`segments/mod.rs:1238`); a state that can't be rebuilt counts as in doubt and refuses. An operator or plain-wallet holding account refuses: those take the wallet's hand-on only. This is read whether or not a hand is lent. | wallet register, catalogue, the log's kept holder, segments |
| G6 | `N` is one of two kinds, and nothing else. (a) A declared private node (`publisher_of_node` is `Some(p)`), where `Catalogue::publisher(by)` is `Party(p)` and `by`'s accepted advertisement declares `N`. (b) A public node where the into-segment's kept holder is `Reserve { owner, publisher: p }` with `owner == by`, the live catalogue entry is the same `Reserve { owner: by }`, and `Catalogue::publisher(by)` is `Party(p)` (F10; an operator module carries no advertisement, `catalogue/operator.rs:16-20`). The start's `publisher` is `p`. Anything else is refused. | the log's kept holder, catalogue |
| G7 | Core doesn't follow `L` yet. Core's register of linked routes holds `L`'s accepted route, of one part. | segments, `Linked` |
| G8 | `L`'s first segment isn't a withdrawal, starts at `at` (node, asset and unit), and is run by `by`. `by`'s accepted advertisement has that tuple. | `Linked`, catalogue |
| G9 | The customer accepted `L` in the log: `requester_of`, then `linked_accepted` (decision record, acceptance, plan within the acceptance). | the log |
| G10 | `by`'s admitted release lists `hand_on_start` in `handles`. | the platform's admission record |
| G11 | No `ReserveStart` or `HoldingWithdrawal` of `L`, and none from `into`, is in the log. | the log |
| G12 | Every field of the operation can be built from the sources above. A field that can't is refused. | section 8.4.2 |
| G13 | Kind (b) only: the operator's `reserve_holding_accounts` entry at `N` names `by`, and `by`'s accepted declaration names that entry's `(node, address, asset)` now. Its address is declared by no other provider and is in no `holding_accounts` entry (F7). It is read again at plan time, since the advertisement may have changed. | register, catalogue |
| G14 | Kind (b) only: **refuse unless the log holds a Core-checked address** for the into-segment (F1). Its evidence entry grades as a public record, and its `movement.held` (section 8.1a.3) names `N`, holder `Reserve { owner: by }`, and an address equal (canonical form) to the live entry's. A `held` that is absent, statement-only, of another owner, or of another address refuses. So does a live entry that changed since the settlement, which is also raised (rule 7). | the log (`What::Evidence`) |

G2, G5 and G6 also hold the wallet arm's exclusivity. Only one of the two arms can ever plan a given effect.

#### 8.3.4 Verdicts after the question

| What happens | Verdict |
| --- | --- |
| `Q` answers `started`, `check_hand_on_start_answer` passes, and the answer is kept attributed in the log | `Done` |
| `Q` answers an attributed `refused` under `T`, made by `Q` | `Failed`. `hand_on_start` moves no value, and no start can rest on a refusal (`reserve-start-rests-on-its-record`). Question QA5 asks whether to map it to `Unknown` instead. |
| The platform refuses in a way that proves nothing passed out (`nothing_passed_out`, `mover.rs:340`) | `Failed` |
| The log couldn't take the question now | `AppendFailure::Unavailable`, retried. Nothing was handed over. |
| Anything else: no answer, an answer that doesn't parse, an unattributed answer, a maker other than `Q`, a record that differs from the question, an inner record not made and signed by `Q` (F6), or an answer Core can't keep | `Unknown`. The part is held, and only the known-outcome path frees it. |

**The known outcome, for the reserve arm.** The analogue of `hand_statement` (`mover.rs:1382-1408`) is a statement
that counts as the hand-on's known outcome. It is `Done` only for a `started` answer that passes
`check_hand_on_start_answer` against the logged question, with its inner record's signature verified as section 8.4.1
says. After a `Failed` (`Q`'s attributed refusal), a later `started` under the same transaction is never taken as a known
outcome. The effect's result stays failed, and `reserve-start-follows-its-done-hand-on` refuses a start on it.

**A silent reserve stalls nothing else.** The platform call carries the platform's own deadline. A reserve that never
answers leaves its own part `Unknown` and held by `idle`. That is today's stuck state, and no worse. The mover goes on
with other parts.

#### 8.3.5 The start gate and the hand-on's records

- `Segments::prove_start(L)` (`segments/mod.rs:1854`) has two callers: `HandOn::prove_start`, for `HoldingWithdrawal`,
  and a new `HandOn::prove_reserve_start`, for `ReserveStart`.
- The `StartUnproven` gate refuses `L`'s segments until one of them has run.
- `HandOn`'s `started` and `spent` maps hold both kinds under one key per linked order, so one linked order has one
  start (`one-start-per-linked-order`).
- **The take-back.** Once `Q`'s `started` answer is in the log, `hand_on_taken_back` of `L` is refused, both by Core
  and by the widened row. Before Core asks `Q`, it has checked everything `route_chosen` needs (G7 and G9). A
  `route_chosen` the log then refuses outright leaves `O`'s part handed on to an `L` that never opened. That part is
  raised to the operator, and `route_chosen` is retried. It is never taken back while `Q`'s word ties the value to `L`
  (question QA6).

### 8.4 The transport call: `hand_on_start`

This is the linked-order call by which Core asks the resting provider's module to start the hand-on. It is a new
provider-role operation, sent as the operator's signed `Statement<Operation>` through the module platform, like every
other operation. No new operator-transport call is added: the operator acts through `decide_stuck` and `move_stuck`.
The customer's acceptance of `L` uses `accept_linked` (`intake/linked.rs`), whose transport is still owed separately
(section 3.1).

#### 8.4.1 Shape (provider-role, DEC-20)

The model is `HoldRequest` and `Hold` (`operation.rs:263`, `outcome.rs:853`, `check_hold_answer` at `:953`): a request,
and an answer carrying the provider's own inner signed statement.

```text
Operation::HandOnStart(HandOnStart {
    transaction: String,   // T, Core's fresh transaction; the operator's question binds it to L
    provider: String,      // Q
    node: String,          // N
    asset: String,
    amount: String,        // in the origin unit
    from_order: String,    // O
    into: String,          // the transaction of the operation Core signed for the segment that brought the value to N
    to_order: String,      // L
    first_segment: String, // L's first segment id: Q's own tuple from N
    account: Option<String>, // at a reserve-owned public node, the registered account's address; absent otherwise
})                         // never a dry run, and it moves no value out of Q's books

ResultBody::HandOnStart(HandOnStartResult {
    transaction: String,   // T
    outcome: Started { record: Box<Statement<ReserveRecord>> } | Refused(Refused),
})

ReserveRecord {            // Q's own word, signed with its statements key
    transaction, provider, node, asset, amount, from_order, into, to_order, account,
    reference: String,     // Q's own reference for the re-attribution; one reference starts one route
}
```

The module interface's `handles` gains the kind `hand_on_start` (DEC-20). `check_hand_on_start_answer(question,
answer)` returns a `Vec<HandOnStartMismatch>`. The mismatches are:
- `NotAHandOnStart`;
- `OfAnotherReserve`: the outer answer's maker ≠ `provider`;
- `RecordOfAnotherProvider`: the inner `Statement<ReserveRecord>`'s maker ≠ `provider` (F6);
- `RecordOutOfContext`: the inner record fails `check_as_nested` (`provider_role/envelope.rs:272-286`): another
  deployment, protocol version or shape than the answer's (F6);
- `AnswersAnotherQuestion`: the transaction;
- `RecordsAnotherStart`: any record field ≠ the question's;
- `NoReference`.

`check_hold_answer`, the model, checks only the outer maker (`outcome.rs:963`). The inner record's **signature** is
verified outside the pure check. Both the `ReserveStarts` implementation (A3) and the known-outcome analogue
(section 8.3.4) verify it under `Q`'s statements key in force at the question's time, read from the flight's versions,
as `hand_statement` does (`stuck/mover.rs:1382-1408`). One that doesn't verify is `Unknown`. The fixture is "another
provider's record inside the reserve's answer".

#### 8.4.2 Where every field comes from: nothing from the caller

| Field | Source | Who checks it |
| --- | --- | --- |
| `transaction` | Core's fresh id, bound to `L` by the question (`stuck-resolution-transaction-is-unbound-or-its-orders`) | the log |
| `provider` | the admitted effect's `HandOn.by` | policy (decide and move), G3, G6, G8 |
| `node`, `asset`, `amount` | `value_at`, the effect, and `within` | G2, G4 |
| `from_order` | the effect's order | the log |
| `into` | the transaction of `Segments::sent(O, into-segment)`, an operation Core signed | G3, G4 |
| `to_order` | the effect's `HandOn.linked_order` | G7, G9 |
| `first_segment` | `L`'s accepted route in Core's register | G7, G8 |
| `account` | the operator's `reserve_holding_accounts` entry at `N`, equal to `by`'s declaration | G13 |

The operator's request body names none of these. Who and what come from the permits and the effect. The rest come from
Core's records and the log.

#### 8.4.3 Refusals

- **Before the call**: G1 to G14 answer `Failed`, and nothing is written (F5).
- **By the caller's own showing**: as for the wallet (`handing.rs`, `Asking`), the statement is shown first. If the
  showing answers no, which happens when the question was unattributed or the log refused it, nothing is handed to
  `Q`.
- **By the platform**: not handled, a release not accepted, or a refusal before the module runs. This is
  `nothing_passed_out`, so the answer is `Failed`.
- **By `Q`**: `refused`, with a class. The new classes are `not_held` (no value of `from_order` from `into` at
  `node`), `another_amount`, `already_started` (that value already stands for another order) and `not_now`. All are
  `Failed` under section 8.3.4. `not_now` is retried only through a new decision, never by the same effect.
- **By the check**: any `HandOnStartMismatch` gives `Unknown`.

#### 8.4.4 The core-orch port: the interface PRs A2 and A3 both build on

```text
trait ReserveStarts {
    fn handles(&self, provider: &str) -> bool;                                   // G10
    fn ask(&mut self, ask: &HandOnStartAsk, shown: &mut Show<'_>)
        -> Result<ReserveStarted, ReserveStartError>;
}
// ReserveStarted { reserve, node, asset, amount, from_order, into, to_order, reference, transaction, answer: Vec<u8> }
// ReserveStartError { NotShown, NothingPassedOut(PlatformRefusal), Refused { class, answer }, Mismatch { answer }, NoAnswer }
```

PR A2 defines the trait and tests the mover against a fake. PR A3 implements it over the platform in `prov`, which
calls `check_hand_on_start_answer`, the way `Holdings::start_handed_on` holds the wallet's record. The core-host
assembly lends it.

### 8.5 Conformance: red-first, per PR

Each test is first committed red, for the reason given, and then made green. Scenario tests end with
`core.admitted(...)`.

**PR A1: the spec amendment.** No tests of its own. The `records` check must stay green. Its acceptance text is what
A2 to A5 cite in `// verifies:` tags: `REQ-ORD-16`, `REQ-ORD-40`, `REQ-ORD-43`, `REQ-CAT-17`, `REQ-CAT-23`,
`REQ-AUD-15`, `INV-1`, `INV-5`, `AC-39` and `AC-40`.

**PR A2: the Core start record and the state machine.**

- `contracts/tests/core-internal.rs` has a valid `reserve_start` fixture. Each new or widened row has one invalid
  fixture per field. They are red until the kind exists:
  - the record is made by another provider;
  - the record is about another order;
  - the record names no transaction;
  - the publisher label differs;
  - the effect failed, or its outcome is unknown;
  - the effect's `by` ≠ `reserve`;
  - the effect's `linked_order` ≠ `order`;
  - `into` is not `O`'s;
  - `into`'s `to` ≠ `node`;
  - a later input moved the value;
  - there is no `route_chosen`;
  - the first segment's provider ≠ `reserve`;
  - a second start of `L` after a `HoldingWithdrawal`, and the other way round;
  - a second start from the same `into`;
  - a take-back after `Q`'s `started` answer;
  - the first move run by another provider.
- `stuck::mover` unit tests, with a fake `ReserveStarts`:
  - one test per guard, G1 to G14, each refused with the log unchanged (F5). G13 and G14 run against the frozen
    `HeldAt` shape of section 8.1a.3. G14 covers three cases: no public movement kept, a movement to another address,
    and the entry changed after the settlement (F1);
  - the flight asks `Q` once, and a retried call never asks again;
  - `Lost` gives `Unknown`;
  - the verdict table of section 8.3.4, row by row;
  - the static scan of section 8.2.5.
- `hand_on` unit tests:
  - `prove_reserve_start` holds each field;
  - `recover_starts` proves a `ReserveStart` once, and refuses one that isn't Core's, isn't observed, or names another
    node or another reserve;
  - `reserve_started_in_the_log` rebuilds the start after a done result, from the log alone (F4). Two further tests,
    each writing one start: `refused_then_started_on_the_same_linked_order_rebuilds_from_the_bound_answer` (effect 1
    refused, effect 2 done, a restart before the start), and
    `a_cut_after_done_with_the_owners_declaration_dropped_still_writes_the_start`.
  - The known-outcome analogue: a `started` after `Failed` under the same transaction is not taken. A `started` whose
    inner record is another provider's, or isn't signed by `Q`, gives `Unknown` (F6).

**PR A3: the transport call.**

- provider-role schema fixtures: a valid `hand_on_start` and a valid answer; one invalid fixture per field, a dry run
  included (refused).
- `check_hand_on_start_answer`: one test per mismatch, `RecordOfAnotherProvider` and `RecordOutOfContext` included, and
  the fixture "another provider's record inside the reserve's answer" (F6).
- The `ReserveStarts` implementation: an inner record signed with a key not in force at the question's time gives
  `Unknown` (F6).
- module-interface: a `handles` fixture with `hand_on_start`.
- `prov`:
  - a module whose release doesn't list the kind is refused by the platform, with nothing passed out;
  - the kit's simulated reserve answers from its book, by `(from_order, into)`. Its handler is checked to read no
    balance;
  - the `ReserveStarts` implementation shows the statement before it hands it over, and a no hands nothing.

**PR A5: the reserve-owned holding account** (section 8.1a).

- `core-host` settings and policy tests:
  - an entry in both registers at one node, or one address in both, is refused at start-up;
  - an entry with a non-canonical address is refused;
  - the entry never reaches `Holdings`, `publish_operator_module` or `Source::HoldingAccount`. This is a unit test over
    the three readers, red until the lists are separate.
- Catalogue tests:
  - an entry with no matching declaration, or a mismatched one, is left out;
  - a declaration with no entry is inert;
  - `HoldingSource::Reserve { owner }` carries the entry's address;
  - the snapshot keeps tuples into the node and the owner's tuples out of it, and leaves out other providers' tuples
    out of it (`NotTheHoldersTuple`).
- The holding-check job: the owner's module is asked, `covers` is compared, and an unanswered read is raised as not
  read, with no zero recorded and routing unchanged. The drift check knows the kind.
- #628's mover: the held guard reads the kept holder (F2), with unit tests: owner done (with a Core-checked address),
  owner refused (address absent, statement-only or different, F1), other provider refused. Each runs with and without
  a hand lent.
- The log contract (A5's first commit, F1): valid and invalid fixtures for `PublicMovement.held`, and the row
  `held-at-names-the-segments-node`.
- Closing: `held` is written only for a public record whose tied movement's own `destination` equals the registered
  address in canonical form. It is absent for a statement, no tied movement, a shared movement, or another address.
  The R2-1 test: a reader answer echoing `to` = the registered address, but tying a movement whose `destination` is
  another address, writes no `held`.
- `held_not_kept` (QA10): raised when a segment settles into a held public node with no `held`.
- `routing_out_of_an_operator_held_node_is_unchanged_with_no_kept_holder` (C1): at an operator-held public node, with
  a statement-grade into-segment and with a public-record one, each with no `held`, the next segment out of the node
  passes the gate and is handed over as on `m4`. The wallet arm is unchanged there.
- The kept holder rebuilt by `Segments::reopened`.
- The wallet arm refused under a kept `Reserve`, even with a wallet now registered at `N` (F2).
- The segments' gate (rule 8, F3): a non-owner's segment out of `N` is refused and raised, with nothing handed over.
- Uniqueness (F7): an entry whose address another provider declares, or `holding_accounts` holds, is left out and
  raised.
- Reversals (F9): `later_confirmer` answers the owner or none under a `Reserve` source, and the judge counts it only
  for the owner.
- The provider-role `ReserveDeclaration.holding_accounts` field is A3's (one contract, one major). A5's declaration
  match codes against it and rebases on A3's contract commit.

**PR A4: conformance scenarios** (`stuck_hand_on.rs`, `stuck_mover.rs`, `assembly_stuck.rs`, `assembly_hand_on.rs`).
There are two worlds:

- **Private:** one reserve at its own private ledger. That reserve withdraws into `N` and fails its final deposit,
  which is the single-reserve case. Where a world with two providers of one publisher at one private node exists, the
  **Next** case runs there too. Otherwise the gap is recorded in the F-020 notes, as #628's review asks.
- **Reserve-owned public:** a public node whose holding account the operator's register names as reserve `Q`'s own,
  which `Q` declares. A ramp `P` settles into `N`, paying `Q`'s address. A second reserve `R` has a tuple from `N` too,
  admitted only in the rule-off of the routing rule. An operator-held public node `M` sits beside it, with its plain
  wallet.

| Test | What it pins | Red today because |
| --- | --- | --- |
| `operators_hand_on_from_a_reserve_at_its_private_node_starts_the_linked_route_on_the_reserves_record` | The whole path: question, one `hand_on_start`, `Q`'s record, done, `handed_on`, `route_chosen`, `ReserveStart`, and `L`'s first segment by `Q` handed over | `plan_hand` finds no holder and answers `Failed` |
| **`reserve_hand_on_reads_no_holding_balance`** | Section 8.2.5 | no reserve arm |
| **two-party rule**: `reserve_hand_on_keeps_the_two_party_rule`, in `assembly_stuck.rs`, with the real engine and `by = Q` | `Q`'s party deciding, `Q`'s desk moving, one actor deciding and moving, the customer deciding, and `Q`'s party confirming an unknown outcome are each refused, with nothing handed over. The permitted pair is done once. | no reserve arm |
| **no double resolution**: `a_reserve_hand_on_left_unknown_keeps_any_second_resolution_from_moving_the_value_even_after_a_restart` | With the first hand-on `Unknown`, a second hand-on by `Q` to `L2`, a deliver by `Q` (Shape B) and a wallet hand-on are each refused at decide time, before and after `Stuck::reopened`. At most one is in motion. | no reserve arm |
| `reserve_hand_on_is_carried_out_once_across_a_restart` | A cut at each row of section 8.2.6: `Q` is asked once, and there is one `ReserveStart` | no reserve arm |
| `a_reserves_refusal_or_silence_frees_nothing_it_shouldnt` | An attributed refusal gives `Failed`, and a new decision may follow. Silence, or a mismatched record, gives `Unknown` and the part held. | no reserve arm |
| `reserve_hand_on_at_an_operator_held_public_node_is_refused_before_the_question` | G5: a wallet-register holder, a catalogue `Operator` source, or a landing owed, unconfirmed or placed. Node `M` takes the wallet's hand-on only. | refused today, but by the wrong check: rule-off G5 turns it red once the arm exists |
| `reserve_hand_on_at_a_node_of_neither_kind_is_refused_before_the_question` | G6: a public node with no holding entry, another publisher's private node, or a reserve-owned node by a non-owner | as above |
| `operators_hand_on_from_a_reserve_owned_public_holding_account_starts_the_linked_route_on_its_owners_record` | The whole path at the reserve-owned public node, by `Q`: done, `ReserveStart` with `account` set | the catalogue has no such kind, so routing leaves `N` out |
| `only_the_owner_moves_value_from_its_reserve_owned_holding_account` (S2) | At the reserve-owned node: Shape A by `Q` done and by `R` refused; Shape B deliver by `Q` done and by `R` refused. Each refusal is before the question, with the log unchanged. | no such kind; #628 refuses every held node |
| `wallet_hand_on_from_a_reserve_owned_holding_account_is_refused` (S2) | A decided hand-on naming a wallet at `N` asks nothing and writes nothing: `holder(N)` is none | the register would lend a wallet if `Q` were listed in `holding_accounts` |
| `routing_out_of_a_reserve_owned_node_admits_only_its_owners_tuples` (S2) | The snapshot holds `P`'s tuple into `N` and `Q`'s out of it, never `R`'s out of it | no such kind |
| `reserve_owned_holding_account_comes_only_from_the_operators_register` (S1) | Section 8.1a.2, items (a) to (d) | no such kind |
| `an_unanswered_or_larger_holding_read_neither_blocks_nor_widens_a_move_from_a_reserve_owned_account` (S3) | The move is done for the log's amount, with the read unanswered and then over-reported | no such kind |
| `reserve_owned_node_stays_routable_when_its_holding_read_is_unanswered` (S4) | `holding_not_read` is raised, no zero is recorded, and a new order routes through `N` | no such kind |
| `reserve_owned_holding_read_is_asked_of_its_owner_and_checked_to_cover` (S4) | `holding_balance` goes to `Q`'s module under `Q`'s id. A covering balance raises nothing, and a short one raises. | no such kind |
| `a_reserve_owned_entry_dropped_or_reassigned_while_value_rests_lets_no_other_provider_move_it` (F2) | The entry is dropped, then reassigned to `R`, then switched to a wallet, while value rests at `N`. Shape A by `R`, Shape B by `R` and the wallet arm are each refused, and raised, before and after a restart. Once the entry is restored, `Q` alone is done. | no kept holder |
| `a_route_chosen_before_the_register_switch_is_refused_at_its_out_segment` (F3) | A route through `N` with `R`'s segment out of it, chosen while `N` was operator-held, is refused at the gate once value rests there under `Q`, with nothing handed over | no gate rule |
| `reserve_hand_on_whose_into_segment_closed_elsewhere_fails` (F1), in the world | The reader's `to` is another address, or there is no public movement: Shape A and Shape B by `Q` are refused before the question | G14 has nothing to read |
| `refused_then_started_on_the_same_linked_order_rebuilds_from_the_bound_answer` (F4), in the world | Across a restart, one start is written, from effect 2's answer | no reserve arm |
| `routing_out_of_an_operator_held_node_is_unchanged_with_no_kept_holder` (C1) | At node `M` (operator-held), into-segments with a statement grade and with a public record, each with no `held`: the next segment out of `M` is handed over as on `m4`, and nothing is raised by rule 7 or rule 8 | the gate rule doesn't exist yet. Red only in the rule-off that drops C1's scope. |
| `a_settled_into_segment_with_no_kept_holder_lets_no_reserve_move_the_value` (R2-2) | With the live entry `Reserve { Q }` and no `held`, each of these is refused before the question, with the log unchanged: Shape A by `Q` and by `P`, Shape B by `Q` and by `P` (`P` tied by **Brought**, `P == to.reserve`), and `P`'s out-segment at the gate. `held_not_kept` was raised at the settlement. | an absent kept holder reads as "not held" |
| `reserve_start_at_a_reserve_owned_node_is_labelled_with_the_owners_publisher` (F10) | The start's `publisher` is `Q`'s publisher, not the public node's `None` | no reserve arm |
| `reversal_back_into_a_reserve_owned_node_is_confirmed_only_by_its_public_read_or_its_owner` (F9) | A reversal back into `N`, confirmed by the ramp's word, stays owed and held. Confirmed by the public read at the kept address, or by `Q`, it counts. | `later_confirmer` names the ramp |
| `reserve_hand_on_whose_first_segment_is_another_providers_is_refused_before_the_question` | G8 | no reserve arm |
| `reserve_hand_on_is_not_taken_back_after_the_reserves_start` | Section 8.3.5, and question QA6 | no reserve arm |
| `wallet_hand_on_is_unchanged` | The existing `stuck_hand_on.rs` tests (`:538`, `:942`, `:1036`, `:1107`, `:1482`), rerun unchanged | green, kept green |

**Rule-off table** (recorded in the F-020 notes). Switch off one guard at a time. The named test must go red:

| Guard off | Test that goes red |
| --- | --- |
| G1 (ports lent) | `stuck::mover` unit `reserve_arm_without_ports_fails` |
| G2 (`value_at`) | unit `reserve_hand_on_of_value_moved_on_fails` (H1's twin) |
| G3 (**Next**/**Brought** and `sent`) | `reserve_hand_on_by_a_reserve_the_value_was_not_handed_to_is_refused` |
| G4 (the log's `into`) | unit `reserve_hand_on_without_a_settled_into_segment_in_the_log_fails` |
| G5 (operator-held node, read without a hand) | `reserve_hand_on_at_an_operator_held_public_node_is_refused_before_the_question` |
| G6(a) (private node, publisher) | `reserve_hand_on_at_a_node_of_neither_kind_is_refused_before_the_question` |
| G6(b) (reserve-owned node, `owner == by`) | `only_the_owner_moves_value_from_its_reserve_owned_holding_account` (Shape A by `R`) |
| G13 (entry and declaration agree now) | `reserve_owned_holding_account_comes_only_from_the_operators_register` (c), and unit `reserve_hand_on_after_the_owner_drops_its_declaration_fails` |
| G14 (a Core-checked address in the log) | unit and scenario `reserve_hand_on_whose_into_segment_closed_elsewhere_fails` |
| G13's uniqueness (F7) | `reserve_owned_holding_account_comes_only_from_the_operators_register` (e) |
| G7 (`L` not followed, accepted route) | unit, modelled on `stuck_hand_on.rs:1378` |
| G8 (first segment is `Q`'s) | `reserve_hand_on_whose_first_segment_is_another_providers_is_refused_before_the_question` |
| G9 (the customer's acceptance) | unit, modelled on `stuck_hand_on.rs:1312` |
| G10 (`handles`) | unit `reserve_that_doesnt_handle_hand_on_start_is_never_asked` |
| G11 (one start) | unit `second_start_of_a_linked_order_or_a_resting_value_fails` |
| The arm's sole operation (section 8.2.5) | `reserve_hand_on_reads_no_holding_balance` |
| The take-back field | `reserve_hand_on_is_not_taken_back_after_the_reserves_start` |
| `idle` across a restart | `a_reserve_hand_on_left_unknown_keeps_any_second_resolution_from_moving_the_value_even_after_a_restart` |
| Rule 1: separate registers (feed the entry to `Holdings` too) | `wallet_hand_on_from_a_reserve_owned_holding_account_is_refused` |
| Rule 3: declaration match (take the entry without it) | `reserve_owned_holding_account_comes_only_from_the_operators_register` (b) |
| Rule 5: `NotTheHoldersTuple` | `routing_out_of_a_reserve_owned_node_admits_only_its_owners_tuples` |
| Rule 5: not read is not zero (record zero, or drop the entry, on no answer) | `reserve_owned_node_stays_routable_when_its_holding_read_is_unanswered` |
| Rule 5: covers, not equals | `reserve_owned_holding_read_is_asked_of_its_owner_and_checked_to_cover` |
| Rule 6: Shape B's owner exception (drop the owner test) | `only_the_owner_moves_value_from_its_reserve_owned_holding_account` (Shape B by `R`) |
| Rule 6: Shape B's checked-address condition | `reserve_hand_on_whose_into_segment_closed_elsewhere_fails` (the Shape B case) |
| Rule 7: the kept holder (read the live entry instead) | `a_reserve_owned_entry_dropped_or_reassigned_while_value_rests_lets_no_other_provider_move_it` |
| Rule 8: the segments' gate | `a_route_chosen_before_the_register_switch_is_refused_at_its_out_segment` |
| Rule 9: the reversal confirmer | `reversal_back_into_a_reserve_owned_node_is_confirmed_only_by_its_public_read_or_its_owner` |
| Closing's comparison (write `held` without comparing, or compare the question's echoed `to`) | `reserve_hand_on_whose_into_segment_closed_elsewhere_fails` (another address), and closing's R2-1 unit test |
| C1's scope (apply rule 7's "absent" and rule 8's "differ" at every public node) | `routing_out_of_an_operator_held_node_is_unchanged_with_no_kept_holder` |
| Rule 7: an absent kept holder permits nothing (read it as "not held") | `a_settled_into_segment_with_no_kept_holder_lets_no_reserve_move_the_value` |
| QA10's raise | closing unit `held_not_kept_is_raised_when_the_segment_settles` |
| The rebuild's binding by transaction (take the first match) | `refused_then_started_on_the_same_linked_order_rebuilds_from_the_bound_answer` |
| The inner record's maker and signature | unit `a_started_answer_carrying_another_providers_record_is_unknown` |

### 8.6 PR split: five PRs, red-first in parallel

| PR | Content | DEC-20 paths | Depends on |
| --- | --- | --- | --- |
| **A1 spec amendment** | `SPEC.md` text of section 8.1 (`REQ-CAT-23`, `REQ-AUD-15`, `INV-1` and `AC-39` included), the F-020 and F-016 notes' reading | none (`SPEC.md` is edited only on a task that says so) | the owner's ruling on QA2 and QA3 of section 8.7 |
| **A2 Core start record and state machine** | core-internal: `What::ReserveStart`, its rows and the widened ones, `holder_of_the_order`, the schema, fixtures, CHANGELOG and a major. core-orch: the mover's reserve arm and flight, G1 to G14 (G13 and G14 against the frozen `HeldAt`), the `ReserveStarts` trait (section 8.4.4) with a fake, `prove_reserve_start`, `recover_starts`, `reserve_started_in_the_log`, Core's run learning the kind, the take-back guard | `contracts/` | none to start, since the trait (section 8.4.4) and `HeldAt` (section 8.1a.3) are frozen. It merges after A1 and after A5's first commit. |
| **A3 transport call** | provider-role: `HandOnStart` (with `account`), the result, `ReserveRecord`, `check_hand_on_start_answer`, the optional `ReserveDeclaration.holding_accounts` (its own first commit, so A5 can rebase on it), schemas, fixtures, CHANGELOG and a major. module-interface: the `handles` kind. prov: dispatch, the kit reserve's handler, and `ReserveStarts` over the platform. core-host: lending it. | `contracts/`, and `components/prov/src/module/platform.rs` if dispatch touches it | none to start. It shares only the frozen trait with A2. |
| **A5 reserve-owned holding account** | **First commit, log contract (F1):** `PublicMovement.held` (`HeldAt`, section 8.1a.3), its schema, fixtures, the row `held-at-names-the-segments-node` and the CHANGELOG. Then core-host: `reserve_holding_accounts` in settings and `Registers::from_settings`, kept apart from `holding_accounts` and its three readers; the holding check's reading and "covers"; the drift check and the kept-versus-live raise (rule 7). prov catalogue: `HoldingSource::Reserve { owner, publisher }`, the declaration match and the address uniqueness (F7), the snapshot's `NotTheHoldersTuple`. core-orch: closing's comparison and `held` (F1); the kept holder in `Segments` and its rebuild; the segments' gate (rule 8, F3); #628's held guard on the kept holder, with its owner exception (F1, F2); the wallet arm refusing under a kept `Reserve` (F2); `later_confirmer` and the judge for a `Reserve` source (F9) | **`contracts/` (core-internal, F1)**. `components/prov/src/catalogue/signature.rs` only if the declaration match touches it (it shouldn't: the match reads the accepted advertisement) | the declaration field from A3's first commit, for its catalogue part only. Its contract commit goes first, since A2 rebases on it. It merges before A4. |
| **A4 conformance** | The scenario tests and rule-off table of section 8.5, in both worlds, and the F-020 notes | none | written in parallel, red. Green only once A2, A3 and A5 are in. It merges last. |

Every PR is red first: the tests are committed failing, then made green. A2, A3 and A5 run in parallel. A3 owns the
provider-role major. A2 and A5 both change core-internal, so they share **one** core-internal major:
- A5's first commit (`HeldAt`) opens it;
- A2 adds `ReserveStart` to the same version's CHANGELOG entry;
- if the contract guard demands a bump for each merge into `develop`, A2 takes the next major, and both ship in QA1's
  one release.

The contract guard forces the majors of the contracts that reference these. Merge order:
1. A1;
2. A5's contract commit and A3's declaration commit;
3. A2, A3 and A5 in any order;
4. A4.

All five land on `develop`. The DEC-20 paths of A2, A3 and A5 reach `main` only with Shape A's own security review,
which covers section 8.1a and the log contract's `HeldAt`, and the owner's click on the release.

**Critical path.**
1. The owner's ruling on QA1 to QA3.
2. A5's contract commit (`HeldAt`, about 4-6 hours).
3. A5's remainder, the longest PR (about 34-42 hours).
4. A4's last tests go green on A5 (about 6-8 hours after A5).

That is about 44-56 hours of serial work. A2, A3 and A4's writing run alongside it.

Estimate:

| PR | Hours |
| --- | --- |
| A1 | 6-8 |
| A2 | 28-36 (G13 and G14 on `HeldAt`, the log-only rebuild bound by transaction, the known-outcome analogue) |
| A3 | 20-24 (the declaration field, the inner record's maker and signature) |
| A5 | 38-48 (the `HeldAt` contract commit 4-6, closing's comparison, the kept holder and its rebuild, the segments' gate, Shape B and the wallet arm on the kept holder, reversals, uniqueness, and section 7.3's register work) |
| A4 | 28-34 (the second world, S1 to S4, and the F1 to F4, F9 and F10 scenarios) |
| **Total** | **about 120-150** |

On top of that come the security review and the owner's rulings.

### 8.7 Open questions for the owner (release of a contract change, DEC-20)

Each question has a recommended default. Until the owner rules, nothing of Shape A is built beyond these paper
sections.

| # | Question | Recommended default |
| --- | --- | --- |
| QA1 | Release. Ship the core-internal major (A2's `ReserveStart` and A5's `HeldAt`), the provider-role major and the guard's forced majors together in one release into `main`? | Yes: one release, listing its DEC-20 paths (A2, A3 and A5), after Shape A's own security review (section 8.1a and `HeldAt` included). No feature switch: the arm refuses everything outside the two node kinds of G6, and a reserve-owned account exists only where the operator's register names it. |
| QA2 | Accept the spec wording of section 8.1, for private nodes and reserve-owned public holding accounts, `REQ-CAT-23`, `REQ-AUD-15`, `INV-1` and `AC-39` included? | Yes, as drafted. |
| QA3 | May Shape A start at a public node whose holding account is registered as the resting reserve's own? | **Yes, in this change**, by that reserve only, under section 8.1a's rules and S1 to S4. Public nodes with operator holding accounts stay out: their value goes by the wallet's hand-on only (G5). |
| QA4 | Should the Core start record be a new kind (`ReserveStart`), or `HoldingWithdrawal` widened with `holder = Q`? | A new kind. It carries Core's log basis (`into`, `effect`), which `HoldingWithdrawal` lacks, so the log can hold it. It leaves the wallet's released rows as they are, and it matches the spec's wording of two start kinds. |
| QA5 | Should `Q`'s attributed refusal of `hand_on_start` be `Failed` or `Unknown`? | `Failed`. The operation moves no value, and no start can rest on a refusal. Silence and mismatches stay `Unknown`. |
| QA6 | Take-back once `Q`'s `started` answer is in the log? | Refused. The part stays handed on, the case is raised to the operator, and `route_chosen` is retried. Never taken back while `Q`'s word ties the value to `L`. |
| QA7 | Must `L`'s first segment be `Q`'s own tuple, or may it be another provider of the same publisher (`T-020-33`'s reading for wallets)? | `Q`'s own. One party's word then covers the start and the first move, and no value changes hands inside the private node on a start Core can't see. |
| QA8 | Must every reserve that can hold value at a private node, or own a public node's holding account, implement `hand_on_start`? | No, it is optional. A reserve whose release doesn't list it is never asked (G10). Its stuck value moves by Shape B (by the owner, at a reserve-owned node), or by the customer's choice of another destination. |
| QA9 | At a reserve-owned public node, may Shape B deliver by the owner (section 8.1a, rule 6)? | Yes, but only where the log holds a Core-checked address for the into-segment (G14's check): only then does Core know the value is in the owner's account. Every other provider stays refused, as on #628. |
| QA10 | A non-final segment into a reserve-owned or operator-held public node whose reader gives no `to`, or another address: should it still settle on its provider's word (as on `m4`, `closing/mod.rs:959-962`), with `held` absent? | Yes, in this change, and **the value is raised to the operator when it settles** (`held_not_kept`, once per segment), since it has no exit: under rule 7, nothing moves value with no `held` out of a reserve-owned node. Whether such a segment should settle at all is a separate ruling on closing. Also for the owner (liveness, not security): `held` follows the evidence grade, so a provider that declares statements only never produces it. Basing `held` on Core's own check of the tied movement instead is an option. |
