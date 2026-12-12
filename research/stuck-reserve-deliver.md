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
- `Q`'s "failed" frees nothing until another party confirms it.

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
