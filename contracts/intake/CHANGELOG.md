# intake changelog

## 4.0.0
- Breaking, forced by provider-role 7.0.0 (`AMD-025`; the contract guard's major rule): this contract names provider-role's URNs or uses a contract that does, so its shapes changed with that major. No shape, type or rule of its own changed. Stacked after the open provider-role 6.0.0 (#521), which claims this contract's next major too, so this is the major after it (`AMD-025`'s design note). `VERSION` is `4.0.0`. (DEC-4, DEC-20, AMD-025)

## 2.0.0
- Folded into this unreleased major (provider-role 5.0.0's payer instruction; a new field of a closed output object is
  breaking for a strict client): `quoted` and `accepted` gain the optional `payer_instructions`, a non-empty list of
  `{part, instruction}` (`told.schema.json`'s `part_payer_instruction`, Rust `PartPayerInstruction`), each
  `instruction` provider-role's `payer_instruction` as the part's reserve signed it: in its yes while quoted, in its
  withdrawal's result once accepted. Core hands it on unchanged, never rebuilds it and never reads its value; it is no
  part of the quote, so none of its digest. It never carries the payer's or the payee's own key, name or account.
  Absent where none is, never present and empty. Told only while it holds: not once the withdrawal ended, the part
  was cancelled or recalculated, or its `valid_until` passed on Core's own clock; never again once the reserve said
  the withdrawal ended (succeeded, failed, or refused, for good or until a known time), even where Core doesn't settle
  on that word (a success below the evidence floor); after a restart, none until the reserve's next answer where a
  kept statement can't be read back or verified, though a verified word after it saying the withdrawal ended still
  retires it; of two, the one made later is told, or of two made at the same time the one valid until later.
  One told while `quoted` is only a preview: the payer doesn't pay until `accepted`. Fixtures: 2 valid and 3 invalid
  added (written empty, an unknown kind, a payee's account named), each invalid one breaking one rule. (DEC-4, REQ-ORD-19, REQ-ORD-40)
- Folded into this unreleased major (Rutent's ruling of 2026-12-17, `REQ-ORD-24`, `REQ-ORD-43`; a new value of an output
  enum belongs in a major): a new `wait`, `destination_refused`, for an order whose destination, confirmed again right
  before the last segment would move value, no longer resolves. Nothing moved and the value rests where it is; the order
  is the customer's to act on. Rust: `Wait::DestinationRefused`. Fixture: 1 valid added.
  (DEC-4, REQ-ORD-24, REQ-ORD-43)
- Additive, folded into this unreleased major (#635): the call `accept_linked`, by which the customer hands the value of
  a stuck part of its own order on to a linked order, from the holding account where the value rests, in its open
  session. Its body is `AcceptLinkedRequest` (`accept-linked-request.schema.json`): `from` (the original order),
  `holder`, `session`, `route` (`LinkedRouteAsked`: `from`, `to`, `objective`, and no amount), optional `inputs`, and
  `floor`, required. Core takes the amount from its own record of the value resting there, so a body naming one is
  refused, and holds the caller the transport authenticated to the original order's requester. Its answer is
  `LinkedTold` (`linked-told.schema.json`, tag `linked`): `accepted` (the linked order, the acceptance, the quote's
  digest and the acceptance's `LogReceipt`), `already_linked` (the order the stuck part has: one per part), or
  `refused` with a `LinkedRefusal`. Fixtures: 5 valid and 6 invalid added, each invalid one breaking one rule.
  (DEC-4, REQ-ORD-43, REQ-AUZ-1, #635)
- Folded into this unreleased major (#635, the review of #641, L1; a new output variant belongs in a major, as
  `delivered` and `stuck` do): a new `Status`, `handed_on`, with `linked_orders`, required and never empty: the linked
  orders an order's stuck value went on to, once the operators handed it on. Such an order was told `accepted` before,
  so a customer whose answer to `accept_linked` was lost couldn't find the order its value went to once the hand-on
  completed. `stuck` gains the optional `linked_orders` too, for an order stuck still in another part or settled to its
  origin after a part was handed on; absent where none was, never present and empty. A hand-on taken back names none.
  Rust: `Status::HandedOn`, and `linked_orders` on `Status::Stuck`. Fixtures: 2 valid and 2 invalid added, each
  invalid one breaking one rule. (DEC-4, REQ-ORD-43, #635)
- Breaking, forced by module-interface 7.0.0 (`T-031-11`; the contract guard's major rule): its schemas reference module-interface's URNs and its Rust module uses `crate::module_interface`, so its shapes changed with module-interface's major (the declaration's required
  `response_cap_bytes`, `sensitive_response_headers` and `state`, the outbound call record's `response` and
  `state_writes`, the refusal reason `response_too_large`). No shape, type or rule of its own changed. `VERSION` is
  `2.0.0`. (DEC-4, DEC-20, T-031-11)
- The told stream follows an order to its end (`T-030-15b`), folded into this unreleased major by Rutent's ruling of
  2026-12-08 (a new output variant is breaking for a strict client, so it belongs in a major, not a minor). Until now it
  stopped at `accepted`. Two statuses are added to `Status`:
  - `delivered`: the value reached the destination. It carries `evidence`, the id the log's record of the last
    settlement cites, and `at`, when the log recorded it.
  - `stuck`: the operators have the order to settle (`REQ-ORD-6`). It carries `class` (`over_time` or `dispute`,
    intake's own copy of Core's two reasons) and, once the operators have settled it, `resolution` (`to`, `origin`
    alone, with the `evidence` it rests on and `at`; an order settled on to the destination completes, so it is told
    `delivered`). `resolution` is absent while the order is stuck.
  - New definitions in `told.schema.json`: `stuck_class`, `settled_to` and `resolution`. Rust: `Status::Delivered`,
    `Status::Stuck`, `StuckClass`, `SettledTo`, `Resolution`.
  - Fixtures: 3 valid and 3 invalid added; the new invalid ones each break one rule.
  (DEC-4, REQ-ORD-6, T-030-15b)

## 1.0.0
- The eighth contract, Core's order intake on the core host's transport: the surface an integrator's SDK pins to
  (`T-030-15`, the milestone reviewer's rulings of 2026-12-03 on the row and on its contract). It is versioned on its
  own, so Core's internal contract changes without moving an integrator: it names none of Core's internal types or
  URNs, only provider-role's, router-api's and module-interface's.
  - **The calls.** Each a JSON body sent as `POST /v1/<call>`: `open_session` (`OpenSessionRequest`, carried by the
    engineer's ruling of 2026-12-03, so the SDK can open the session an order names), `open` (`OpenRequest`),
    `quote` (`QuoteRequest`), `accept` (`AcceptRequest`, with its optional owner and hold) and `told`
    (`ToldRequest`). No body names its caller: the transport takes it from the certificate.
  - **The key.** An open names the caller's own idempotency key, required, in provider-role's identifier grammar (128
    characters at most). The same body again under it is told the first order; another body is refused as
    `conflicting`, with nothing recorded; `told` by the key finds an order whose answer was lost (`REQ-ORD-19`).
  - **The answers.** `SessionTold` (tag `answer`: `opened` or `refused`, with `SessionRefusal`, policy's classes copied
    and `not_known` of intake's own), `Told` (tag `told`: `refused` with no order, or `exists` with its `Status`) and
    `NotTold` (tag `not_told`: why nothing is told). `RefusalClass` and `ShownAs` are intake's own copies of Core's
    lists. The quote shown is `Quote`, with its `Price` line by line.
  - **Its rules.** Every struct refuses unknown fields; optional fields refuse `null`; inputs and needs are absent or
    non-empty; an input's name and value hold to provider-role's grammar for them. The Rust types alone hold a quote
    to its price (`shown_as`, `delivers`) and a quote told to the order it is told of.
  - **Fixtures.** Counted from the files, 30 valid and 44 invalid; three are refused by the Rust types alone. Each
    invalid fixture is one change from a valid one, and breaks only the rule it names.
  (DEC-4, REQ-ORD-19, REQ-ORD-18, REQ-AUZ-1, T-030-15)
