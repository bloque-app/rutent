# reader changelog

## 5.0.0
- Added to the unreleased 5.0.0: the `transaction_read` question and its answer, what a transaction did by its hash: `final` with its block, `block_time_ms` (required), index, outcome and at most 256 transfers, or `not_seen` over the blocks read. A reader host holds a pool's reader to its pool's agreement for it, as for a movement. (DEC-28)
- Added to the unreleased 5.0.0: a `light_client` trust rule may name `history`, archive endpoints of blocks older than its peers serve, `https` only, each once and on a host of its own. The reader proves what they give; they are no quorum. (DEC-28)
- Breaking, forced by provider-role 7.0.0 and router-api 8.0.0 (`AMD-025`; the contract guard's major rule): this contract names provider-role's URNs or uses a contract that does, so its shapes changed with that major. No shape, type or rule of its own changed. Stacked after the open provider-role 6.0.0 (#521), which claims this contract's next major too, so this is the major after it (`AMD-025`'s design note). `VERSION` is `5.0.0`. (DEC-4, DEC-20, AMD-025)

## 3.0.0
- Breaking, forced by router-api 6.0.0, itself forced by module-interface 7.0.0 (`T-031-11`; the contract guard's major rule): its Rust module uses `crate::router_api`, so its shapes changed with router-api's major. No shape, type or rule of its own changed. `VERSION` is `3.0.0`. (DEC-4, DEC-20, T-031-11)

## 2.0.0
- Breaking: `movement_of` carries what a reader matches a segment's movement by, and may answer that it is ambiguous
  (`T-031-09`, the milestone reviewer's rulings of 2026-12-02 and 2026-12-03; the review of plan PR #375, H1).
  - **The question.** Beside Core's transaction, it carries:
    - the asset and the amount;
    - `to`, the address the movement reaches: the route's destination at a part's final deposit, or the holding
      account's where the segment leaves value at a public node;
    - `from`, the address it leaves: the holding account's where the segment takes value from one;
    - `reported`, the on-chain transaction the provider named (provider-role 5.0.0's `public_transaction`).
  - **Its rules.** It names a reported transaction, or both addresses, so the fallback never ties a stranger's
    transfer to the shared holding address alone. With a reported transaction its addresses are optional: a
    withdrawal from a customer's account names neither, since Core knows neither, and rests on the reported
    transaction alone, a residual until reserves register their receiving addresses (the milestone reviewer,
    2026-12-03). Core names every address it knows. The rule is in the schema and in `Asked::check`.
    `ReaderQuestion` checks itself when read, as `ReaderAnswer` does.
  - **The ambiguous answer.** `Ambiguous {candidates, more}`, beside `movement` and never with it. It names two
    candidates or more, at most `MOST_CANDIDATES` (8), each once, and `more` is true only when it names eight. So a
    stranger's dust can't make the answer, or the difference Core raises from it, any larger. It settles nothing and
    grades nothing down, as an unreadable answer doesn't.
  - **The answer check.** `check_reader_answer` refuses an answer about the transaction asked about that names other
    fields to match by (`MatchesByOtherFields`).
  - **Fixtures.** Every fixture names protocol version 5.0.0. Counted from the files, there are 14 valid fixtures
    and 44 invalid ones; the same five as before are refused by the Rust types alone.
  (DEC-4, DEC-13, DEC-28, REQ-ORD-38, REQ-ORD-39, T-031-09)

## 1.0.0
- `T-020-60` (the milestone reviewer's check of `T-020-59` at `a45e302b`, routed here): `TrustRule::check`'s refusals go
  through the contracts' rule switch, so each invalid listing breaks its one rule alone (core-internal's fixtures for a pool
  naming one host twice and one with fewer endpoints than its quorum); the README says an answer arriving exactly at its
  deadline is accepted; a test's vendor host is an `.example` one. No shape or rule changed. (DEC-4, DEC-20, T-020-60)
- The seventh contract, the protocol Core and a reader host speak over mTLS (`T-020-59`; `DEC-28`, ADR-0007 as amended
  on the owner's finding 7 on the demo of 2026-11-25 and his form answers `reader-registration-path` and
  `reader-answer-trust` of 2026-11-26). Each public network's reader is a reader service outside Core, and outer code
  never names Core's internal contract, so the protocol is a contract of its own. Three schemas: `common` (the request
  id, a network's identity, its finality and reorg rule, a reader's trust rule, an RPC endpoint, the question asked),
  `question` (`ReaderQuestion`: the reader, the network, `network_rules`, `movement_status` or `movement_of`, each
  read-only, under a `RequestId` Core draws at random, never a counter, and a deadline Core checks on its own clock) and
  `answer` (`ReaderAnswer`, a statement in the contracts' envelope, shape `urn:rutent:reader:answer`, made by the reader
  and signed with its statement key, naming the request, the network, the reader's version and what was asked, and
  answering it or saying it is unreadable). `check_reader_answer` refuses an answer to another request, question,
  network, movement or transaction, from another reader, under another key or version, or past its deadline on Core's
  clock (`ReaderMismatch`). The trust rule is `light_client`, or `rpc_pool` with its endpoints and a quorum of at least
  two (`LEAST_QUORUM`); a pool with a quorum below two, an endpoint twice, or fewer endpoints than its quorum is refused.
  With the review's rounds below, 12 valid fixtures and 37 invalid, five of them refused by the Rust types alone
  (counted from the files). (DEC-4, DEC-28, REQ-ORD-39, REQ-AUD-4, T-020-59)
- The review of `T-020-59` (#343), folded into this unreleased version: a network's identity is paired with its trust
  rule, a chain id read from an RPC pool and a genesis hash by a light client (`check_pairing`, `NetworkRules::check`,
  `network_rules`' `allOf`; M1); a pool names each host once, whatever the scheme, port or trailing `/`
  (`RpcEndpoint::host`; M2); an endpoint names a host's DNS name of two labels or more, never an IP literal
  (`is_host_name`; L1), with no path beyond `/`, so nothing that could be a key is in a listing (L2); and
  `check_reader_answer` takes `Expected` (the deployment, the protocol versions in force, the listed key and version),
  holding the envelope's deployment and protocol version and the answer's own rules (`OfAnotherDeployment`,
  `UnderAProtocolVersionNotInForce`, `BreaksItsShape`; L4). Its round 2 (L8): a host name's last label starts with a
  letter, so a hexadecimal IP literal (`0x7f.0x1`) is no name either. (DEC-4, DEC-28, REQ-ORD-39, REQ-PRT-1, REQ-MDL-6,
  T-020-59)
