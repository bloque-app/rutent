# intake changelog

## 3.0.0
- Breaking, forced by provider-role 6.0.0, module-interface 8.0.0 and router-api 7.0.0 (`T-030-21`; the contract guard's major rule): its schemas reference, and its Rust module uses, their shapes, so its shapes changed with their majors. No shape, type or rule of its own changed. `VERSION` is `3.0.0`. (DEC-4, DEC-20, T-030-21)

## 2.0.0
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
