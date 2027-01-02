# provider-role changelog

## 7.0.0
- What a repeat answers: the outcome of the operation under that transaction, so a provider that can't tell it, or
  refuses only the repeat, answers `unknown`. Wording only: no shape, schema or fixture changes. A refusal answering a
  move left unknown is read as unknown. Ignorable: no. (DEC-4, DEC-20, T-020-63)
- The platform's record gains `ask_after`, written only when a lifting refusal is kept: an earlier build can't open a
  record that holds it (`operations/runbooks/restart-and-reopen.md`, "Going back to an earlier build"). Ignorable: no.
  (DEC-4, DEC-20, T-020-63)
- Breaking: pay-ins, and the one funding a withdrawal names (`AMD-025`, `REQ-ORD-44`, `REQ-ORD-45`, `REQ-ORD-46`).
  Adds a protection: a withdrawal rests on exactly one funding, spent once, and a pay-in counts only as its reserve
  confirmed it, for its own order, under its instructions' method and check. Stacked after the open 6.0.0 (#521), which claims this contract's next
  major too, so this is the major after it (`AMD-025`'s design note); nothing of 6.0.0's is changed.
  - Two operator's requests of a reserve, each one operation with one result, idempotent by its transaction:
    `pay_in_instructions` (`PayInInstructionsRequest {transaction, provider, order, origin, destination, asset, amount,
    session?}`), answered `issued` with the reserve's signed `PayInInstructions` whole (shape
    `urn:rutent:provider-role:pay-in-instructions`) or refused; and `pay_in_confirmation`
    (`PayInConfirmationRequest {transaction, provider, instructions}`), answered `confirmed` with the reserve's signed
    `PayInConfirmation` whole (shape `urn:rutent:provider-role:pay-in-confirmation`), `not_confirmed` (not yet, which
    rejects nothing and carries nothing), `rejected` by reason class (`expired`, with nothing paid and no amount;
    `paid_after_expiry` and `amount_differs`, each naming the `amount` that arrived, which funds nothing by itself;
    `returned`; `reversed`), or refused. `check_pay_in_answer` refuses a late payment or another amount with no amount
    (`RejectedWithoutTheAmountPaid`) and an expiry naming one (`ExpiredNamingAnAmount`).
  - Instructions name their own id, the order, origin, destination, asset, exact amount, the method (`kind`:
    `account_transfer`, `mobile_payment`, `chain_address`, `provider_charge`; `value` 1 to 1024 characters, the
    receiver's side only), how the reserve checks (`automatic` or `by_hand`) and `expires_at`, at least 10 minutes
    (`PAY_IN_MIN_SECONDS_LEFT`, `HoldsTooShortToPay`) and at most 24 hours after they were made
    (`PAY_IN_INSTRUCTIONS_MAX_SECONDS`); `instructions_may_be_shown` says whether 10 minutes of them are left. Every field and the signing key are bound to the id:
    `check_one_instructions` refuses two statements of one id that differ (`RestatedUnderOneId`); a change is new
    instructions under a new id.
  - A confirmation names the pay-in's own id, the instructions, origin, destination, asset, amount, method kind, how it
    was checked, `arrived_at` and at least one evidence piece; a chain pay-in names its `public_transaction` with its
    `log_position` (`ChainPayInWithoutItsTransaction`); one checked by hand is graded 4, the reserve's word, never
    above (`ByHandGradedAboveTheReservesWord`). `check_one_pay_in(earlier, later)` holds one payment to one pay-in:
    one pay-in id is one confirmation (`RestatedUnderOneId`), one instructions id has one pay-in
    (`TwoPayInsUnderOneInstructions`), and one public movement, by transaction and position, backs one pay-in
    (`OneMovementBacksTwoPayIns`).
  - `Withdrawal` gains `funding`, exactly one `Funding` by `kind`: `pay_in` (`{pay_in}`), `arrival` (`{transaction}`,
    the arrival notice's, `REQ-ORD-13`) or `account` (`{authorisation}`, `REQ-AUZ-3`), each closed, so two are
    refused. From protocol 7.0.0 a live withdrawal must name one (the operation schema's top-level rule, and
    `check_withdrawal_names_its_funding`, which reads an unreadable version as 7.0.0 or later:
    `requires_funding`, `FUNDING_REQUIRED_FROM_MAJOR`); a dry run, "can a withdrawal be made", is a hint that need
    not and decides nothing; a withdrawal under an older version still in force is read under that version's rules
    until its cutover (`REQ-PRT-4`).
  - `check_withdrawal_funding(context, instructions, confirmation, withdrawal)` holds a live withdrawal funded by a
    pay-in to a `confirmed` answer of its own reserve for the pay-in it names, under those instructions, for the
    order Core holds for the withdrawal's transaction (`FundingContext.order`, `AnotherOrder`), of the same asset,
    amount and ends, with the instructions' method and check (`AnotherMethod`, `AnotherCheck`), arrived before the
    instructions expired. On a public network (`FundingContext.public_node`) the confirmation names its movement
    whatever method it states (`PublicPayInWithoutItsTransaction`) and is never checked by hand
    (`ByHandOnAPublicNode`); its best evidence is at or above the tuple's floor (`FundingContext.floor`,
    `BelowTheFloor`). `check_funding_spent_once(first, second)` refuses two withdrawals naming one funding under two
    transactions (`FundingSpentTwice`), and one transaction naming two requests (`TransactionReused`). A pay-in's id
    is the reserve's per-credit reference (`REQ-ORD-23`), the one an arrival notice of that credit carries as its
    `transaction`, so one credit is one funding whether named as a pay-in or as an arrival (`Funding::credit`); an
    account authorisation is no credit, and stands apart. `check_pay_in_answer` holds an answer to its question.
  - Ignorable: no. Every object it adds to is closed, and a 7.0.0 withdrawal without `funding` is refused. (DEC-4,
    DEC-13, DEC-20, AMD-025, REQ-ORD-23, REQ-ORD-44, REQ-ORD-45, REQ-ORD-46, INV-8)
- A provider's pause and its lift (`AMD-025`, `REQ-CAT-24`): a new statement shape, `urn:rutent:provider-role:pause`,
  `Pause` tagged by `status`: `paused` names the provider, the pause's own id, its reason by class only
  (`maintenance`, `upstream_unavailable`, `capacity`, `compliance`, `funding`) and an optional, informative
  `expected_end` at most 30 days ahead (`PAUSE_EXPECTED_END_MAX_SECONDS`); `lifted` names the provider and the pause.
  Closed: it carries no amount, operation or order, so it moves nothing and cancels nothing. `check_pause` and
  `check_lift`: made by its provider, lifted only by that provider's own lift of that pause, after it was made.
  `check_pause_arrival(held, arriving)`: a lifted pause id never pauses again, even when its old pause arrives later
  (`PausedAgainAfterItsLift`), and one pause id is one pause (`RestatedUnderOneId`). Adds a protection. Ignorable: no. (DEC-4, DEC-20, AMD-025, REQ-CAT-24)
- Information requests, optional (`AMD-025`, `REQ-CAT-25`). Adds a protection: a provider's schema is untrusted.
  - `Declarations` gains `information_schemas`, at most eight (`TooManyInformationSchemas`), each `{id, version, about,
    schema}` (`InformationSchema`), one id and version declared once (`InformationSchemaDeclaredTwice`) and never
    changed under its version by a later advertisement (`InformationSchemaChangedUnderItsVersion`).
  - The schema is in a closed subset (`urn:rutent:provider-role:information-schema`, and
    `check_information_schema`): a closed object at the root, whose properties are bounded strings (`maxLength` 1 to
    1024, `pattern` at most 128 characters), integers, booleans, string enumerations or closed objects, at most three
    objects deep and 32 properties each; no `$ref`, `$id`, `$defs`, `$anchor` or any other keyword, so no remote
    reference and no recursion; at most 8192 bytes of canonical JSON. Its `title`, `description`s and enumeration
    options are plain text, with no link or markup (`TextNotPlain`); no property name asks for card data, a password,
    a one-time code or a key (`SensitiveField`, by the closed lists `REFUSED_FIELD_WORDS` and
    `REFUSED_FIELD_PHRASES`); no `pattern` uses a backreference, lookaround, atomic group or possessive quantifier (`PatternNotLinearTime`); `required` names only
    properties the object has (`RequiredNotAProperty`).
  - A new statement shape, `urn:rutent:provider-role:information-request` (`InformationRequest {request, provider,
    about, schema, expires_at}`): the provider's request about an order or a holder, naming one declared schema by id
    and version, fixed when it is made, at most 72 hours. The operator's `information_answer` operation hands back
    the document (`InformationAnswer`), at most 16384 bytes, which must validate against that schema at that version;
    its result is `received` or refused. `check_information_request(request, declared, accepted)`, which refuses a
    schema the operator hasn't accepted for that provider (`SchemaNotAccepted`; the list's shape is
    `information-request#/$defs/accepted_schemas`), and `check_information_answer`.
  - Ignorable: no. (DEC-4, DEC-20, AMD-025, REQ-CAT-25, REQ-CPL-10)
- Observation of outer nodes (`AMD-025`, `REQ-CAT-26`): the operator's `observation` operation names one outer node
  and fields from a closed list (`height`, `freshness`, `reference_status`), each once, at most three, and one known
  `reference` exactly where it asks `reference_status`; never a free-form query. Its result `observed` carries only
  the fields asked (`FieldNotAsked`), for the node asked (`AnotherNode`), and no address, credential or amount fits
  it. It is the provider's word about its node, never evidence of value, and no decision rests on it
  (`check_observation_answer`). Adds a protection. Ignorable: no. (DEC-4, DEC-20, AMD-025, REQ-CAT-26)
- The clean review's rules (`AMD-025`'s fourth round). Adds a protection. Ignorable: no.
  - `FundingContext` gains `funded_by`, an `OrderFunding` (`pay_in`, `arrival {transaction}`, `account
    {authorisation}`; schema `pay-in-confirmation#/$defs/order_funding`): what Core holds funds the order.
    `check_withdrawal_funds_its_order`, which `check_withdrawal_funding` runs too, refuses a withdrawal naming another
    kind (`AnotherKindThanItsOrder`), another arrival (`AnotherArrivalThanItsOrder`) or another authorisation
    (`AnotherAuthorisationThanItsOrder`).
  - `check_withdrawal_funding` counts each evidence piece of a by-hand confirmation, or one under by-hand
    instructions, as grade 4 whatever it claims (`BelowTheFloor`).
  - `check_confirmed_payment(instructions, answer)` names how a `confirmed` answer differs from its instructions:
    `PaymentDiffers::{OfAnotherReserve, OtherInstructions, PaidLate, PaidShort, PaidOver, AmountUnreadable,
    AnotherAsset, AnotherEnd}`; such an answer is never counted as confirmed.
  - The operator's accepted schemas are `SchemaDigest {id, version, digest}` (schema
    `information-request#/$defs/schema_digest`), the digest being the lowercase hex SHA-256 of
    `information_schema_content`, the RFC 8785 canonical JSON of the declared entry. `check_information_request` takes
    the caller's SHA-256 and refuses a schema whose content no longer digests to the accepted value
    (`AcceptedUnderOtherContent`). `check_information_schemas_against_history(seen, declared, sha256_hex)` refuses a
    declared id and version whose digest differs from the one Core kept
    (`InformationSchemaChangedUnderItsVersion`).
  - `check_one_information_request(earlier, later)` refuses other content under one request id
    (`InformationRestated::RestatedUnderOneId`).
  - `REFUSED_FIELD_PHRASES` adds `password`, `passwd`, `passcode`, `passphrase`, `pincode`, `cardpin`, `cvv` and
    `secret`, matched anywhere in a name with its separators removed. Plain text also refuses `//`, a bare host name
    (its dot `.` or U+FF0E, its ending in any script, the general combining marks beside its dot skipped, and only
    `EE.UU`, `p.ej` and `P.ej` exempt as whole words), a numeric address followed by a path or a port (its dots also
    U+3002 and U+FF61, its digits ASCII or fullwidth, starting after anything but an ASCII letter or digit, a fullwidth
    digit or a dot after a digit), the `tel:`, `data:`, `sms:` and `file:` schemes, and every `Cf` and default-ignorable
    character of Unicode 16.0.0. A pattern also refuses conditionals, recursion, subroutine calls and `\g`.
  - An outcome's and a pay-in confirmation's `evidence` (the shared `result#/$defs/outcome_evidence`) holds at most
    16 pieces (`maxItems`). No outcome, fixture or provider in this repository carries more than two.
  - (DEC-4, DEC-20, AMD-025, REQ-ORD-13, REQ-ORD-33, REQ-ORD-45, REQ-ORD-46, REQ-AUZ-3, REQ-CAT-25)
- Fixtures: 149 new ones, valid and invalid, for each new shape and bundle (`funded-withdrawal`, which carries Core's
  `context` as `pay-in-confirmation#/$defs/funding_context`; `withdrawals-against-one-funding`,
  `pay-in-instructions-pair`, `pay-in-confirmations-pair`, `paused-and-lifted`, `pauses-in-arrival-order`,
  `answered-information-request`, `answered-observation`, `answered-pay-in`). The new fixtures carry `protocol_version` `7.0.0`, the one older
  withdrawal fixture beside them `5.0.0`. Ignorable: no. (DEC-4, DEC-20, AMD-025)
- Docs only: `plain_text`'s doc comment gives `pay．example` (U+FF0E) as a refused host, in place of `pay。example`,
  which the host rules above let pass as a known limit. No behaviour changes. Ignorable: yes. (DEC-20, AMD-025,
  REQ-CAT-25)

## 5.0.0
- A withdrawal hands the payer the instruction the module created for that order, signed with its answer, for a
  payment method where the payer acts. Part of the unreleased 5.0.0, so no major is added; under the repository's rules
  it would be one, since both objects it is added to are closed.
  - `payer_instruction` is a new optional field of `ReserveDryRunAnswer` (`dry_run_accepted`) and of
    `ReserveMovementResult`, beside its `outcome`, so a live withdrawal's result hands it while its outcome is still
    `unknown`. Its type is `PayerInstruction {kind, value, valid_until}` (`common.schema.json`'s `payer_instruction`):
    `kind` is `key`, `qr` or `reference` (`PayerInstructionKind`), `value` 1 to 1024 characters
    (`PAYER_INSTRUCTION_VALUE_MAX`), `valid_until` an RFC 3339 UTC time. The object is closed.
  - It is part of the provider's signed statement. Core returns it to the caller unchanged, never rebuilds it, and
    never reads `value`. It carries only the per-order instruction the module created, never the payer's or the
    payee's own key, name or account (`REQ-CPL-11`).
  - `check_payer_instruction(result)` returns a `Vec<PayerInstructionMismatch>`: `NotAWithdrawal` (a deposit shares a
    withdrawal's types; every other result is closed to it), `BesideARefusal`, `BesideADryRunAnswer`, `EmptyValue`,
    `ValueTooLong`, `MalformedValidUntil` and `ValidUntilBeforeMadeAt` (the last is Rust's alone). A status answer's
    carried result is held against its own `made_at`. `ResultBody::payer_instruction()` names a withdrawal's, and a
    status query's answer's, from the withdrawal result it carries; its doc says that carried result's own signature
    must be verified before the instruction is used.
  - `PayerInstruction::holds_at(now)`: whether the instruction still holds at `now`, the platform's own time (equal to
    `valid_until` still holds); `false` on a time either side can't read, so a payer is never shown a stale one.
  - The README says an instruction is never replaced by one made earlier (`made_at`); of two made at the same time, the
    one valid until later replaces it, and otherwise the first stays, so a refresh needs a later `made_at` or at least a
    later `valid_until`. Once the reserve's word says the transaction ended (succeeded, failed, or refused, for good or
    until a known time, settled on or not), none is handed on again for it. A reopened Core holds none after a kept
    statement it can't read back or verify, and still finds a verified word after it saying the transaction ended; it
    passes over one whose signature verifies but that a live Core passes over too. One told while the order is `quoted`
    is only a preview: the payer doesn't pay until it is `accepted`.
  - The README and the doc of `ResultBody::payer_instruction()` say Core rests a status answer's instruction on the
    carried result's own signature, its maker and transaction held to the withdrawal's, not on the outer answer's.
  - The README names the module's conformance duty: Core can't see inside `value`, so carrying only the per-order
    instruction the module created is the module's to keep (`REQ-CPL-11`).
  - Absent, nothing changes: every existing statement and fixture reads and checks as before.
  - Valid fixtures: a dry run with a QR payload, a result waiting on the payer with a per-order key, and a succeeded
    result after the payer quoted a reference. Invalid fixtures: twelve that break a schema rule (an unknown kind, an
    empty value, a value over the bound, a time outside UTC, a payee's account named in it, no validity, `null`, beside
    a refusal, beside a dry run's answer, on a deposit's result and its dry run, on a transfer's result) and one that
    breaks the Rust rule alone (valid until before it was made).
  - Ignorable: no. Both objects are closed, so an older reader refuses the field. (DEC-4, DEC-20, REQ-PRT-2,
    REQ-CAT-14, REQ-ORD-40)
- A reserve starts a linked order's route from value it holds for a stuck order, on a transport call of its own
  (`REQ-ORD-16`, `REQ-ORD-40`; Shape A, lane A3). Part of the unreleased 5.0.0, so no major is added. Ignorable: no, since
  `Operation`, `ResultBody` and the refusal are closed.
  - `Operation::HandOnStart(HandOnStart {transaction, provider, node, asset, amount, from_order, into, to_order,
    first_segment, account?})` (`hand_on_start`): the operator's request that the reserve holding the value start the
    linked order's route from it. Never a dry run, and it moves no value out of the reserve's books. `account` is the
    registered account's address at a public node whose holding account is the reserve's own, and absent otherwise.
  - `ResultBody::HandOnStart(HandOnStartResult {transaction, outcome})`: `started`, carrying the reserve's own
    `Statement<ReserveRecord>` (a new shape, `urn:rutent:provider-role:reserve-record`, `reserve-record.schema.json`,
    `RESERVE_RECORD_SHAPE`: every field of the request but `first_segment` and the reserve's own `reference`), or `refused` with a
    `StartRefusal`: the three classes every refusal has, and `not_held`, `another_amount`, `already_started` and
    `not_now`.
  - `check_hand_on_start_answer(question, answer)` returns a `Vec<HandOnStartMismatch>`: `NotAHandOnStart`,
    `OfAnotherReserve`, `RecordOfAnotherProvider`, `RecordOutOfContext`, `AnswersAnotherQuestion`,
    `RecordsAnotherStart` and `NoReference`. The record's signature is verified outside this pure check.
  - Valid fixtures: the request at a private node and at a reserve-owned public node, the record at each, the started
    answer, each refusal class, and three answered bundles. Invalid fixtures: nine that break a schema rule and six
    answered bundles that break one rule of the check; the check's own test holds the other mismatches.
  (DEC-4, DEC-20, REQ-ORD-16, REQ-ORD-40)
- A reserve declaration may list the holding accounts it owns (`REQ-CAT-6`, `REQ-CAT-23`; Shape A, lane A3):
  `holding_accounts` is a new optional list of `{node, address, asset}` in `ReserveDeclaration`
  (`reserve-declaration.schema.json`, `DeclaredHoldingAccount`), each the account of one public node that the reserve
  says is its own. It is recorded once and attributable, and a change is a new declaration. Core's catalogue matches the
  operator's own register against it and never creates an entry from it, so a declaration with no register entry is
  inert. The list holds no entry twice (a Rust rule, `ReserveDeclaresAHoldingAccountTwice`, which the schema leaves to it), and an entry carries no field beyond the three. Absent, the reserve
  declares none. This is part of the unreleased 5.0.0, so no major is added. One valid fixture declares an account,
  and four invalid ones break its shape (null, no address, an entry twice, an extra field). Ignorable: yes, since the
  declaration's schema admits a later version's optional field (4.0.0). (DEC-4, DEC-20, REQ-PRT-2, REQ-CAT-6)
- Breaking: a succeeded movement or conversion names the on-chain transaction at its public end (`T-031-09`, the
  milestone reviewer's rulings of 2026-12-02 and 2026-12-03). The only link a reader had from a segment to its movement
  was `EvidencePiece.reference`, which is free text, and at a public node every order shares one holding wallet that
  anyone can send to, so the address alone never singles out a segment's transfer (the review of plan PR #375, H1).
  - `public_transaction` is a new optional field of `MovementSettlement`, `ConversionSettlement` and
    `ReversalSettlement` (`movement_succeeded`, `conversion_succeeded`, `reversal_succeeded`), typed as
    `PublicTransaction {hash, log_position}` (`common.schema.json`'s `public_transaction`). The hash is in one canonical
    spelling, `0x` and 64 lower-case hexadecimal characters (the schema's pattern, `PublicTransaction::is_canonical`),
    so a provider's casing slip fails certification, not a live segment (the review agent's review of `T-031-03`, M1;
    the milestone reviewer, 2026-12-03). `log_position` is the transfer's position among its transaction's own logs,
    counted from zero, and is optional.
  - A segment that reaches the route's destination or a holding account on a public network names it, or its provider
    fails certification. So does a reversal back at a public node, since the value reaches the node's holding account
    (the milestone reviewer, 2026-12-03).
  - Core passes the field to the network's reader, which verifies the transaction itself, so a provider's word on it
    proves nothing.
  - One valid fixture names it, and three invalid ones break its shape: one without its hash, one in upper case (refused
    by the schema; Rust holds the hash as a string), and one with a negative log position.
  - `VERSION` is `5.0.0`. Every contract that references this one takes its major (module-interface 6.0.0, router-api
    5.0.0, state-machine 4.0.0 and core-internal 3.0.0), and so does reader 2.0.0. The test that a statement under the
    older version is taken only while that version is in force now names 4.0.0 and 5.0.0.
  - Ignorable: no. Both objects are closed, so an older reader refuses the field. (DEC-4, DEC-13, DEC-20, REQ-PRT-2,
    T-031-09)

## 4.0.0
- A reserve declaration admits the optional fields a later version adds (`T-020-54`, the milestone reviewer's Low of
  2026-11-26): `reserve-declaration.schema.json` no longer closes the object, and `ReserveDeclaration` no longer denies
  unknown fields, so an older reader ignores a field a later version adds, as that version's entry says. The arrival
  question's schema says what a provider states of it and no more of Core's log (the review's Low). The contract guard
  holds an entry that says `Ignorable: yes` to the schema's older text: it refuses an entry that names a field added to
  an object the older schema closes (`tools/contract-guard`), which is why three entries (the reserve's hold-request answer, whose blame a failed outcome shows
  and a fee's separate billing) now say `Ignorable: no`. One valid fixture reads a declaration with a field of a
  later version in the contract's test. Ignorable: yes. (DEC-4, DEC-20, REQ-PRT-2, T-020-54)
- Breaking: the unreleased 3.1.0 is this major (finding 9 of `M3`'s milestone review of 2026-11-24, `T-020-45`).
  `check_context` matched the protocol version exactly, so 3.1.0's optional fields, under a new protocol version, made
  every provider re-sign its statements, its advertisement among them: not a compatible addition, whatever the
  fields. Every bullet below, 3.1.0's included, is part of this major; `VERSION` is `4.0.0`, and module-interface
  (5.0.0) and router-api (its unreleased 4.0.0) move with it. Fixtures keep naming protocol 2.0.1, as every major
  since 2.0.1 has, so a bump leaves them standing. Ignorable: no. (DEC-4, DEC-20, REQ-PRT-1, REQ-PRT-4, T-020-45)
- A private node's record is asked of its publisher's provider (`T-020-58`, the review of `T-020-48`'s first build, its
  S3; `REQ-ORD-41`). No operation asked a provider for its record of the segments that ran inside a private node, so
  the record `CMP-EVIDENCE`'s replay reads, a statement since `T-020-18` (`InnerSegments`, `check_inner_segments`), was
  read by the deployment from the world it ran in. Now:
  - `Operation::InnerSegmentsQuery(InnerSegmentsQuery {transaction, provider, node, about})`, `inner_segments_query`: the
    operator's question, under a transaction of its own, of the record of `node`, asked of a provider whose module's
    `handles` lists it. `about` lists the transactions asked about, at least one, each once (the schema and `asks_about_each_once` hold it, and an answer to a question that doesn't is `AboutNotAList`): the provider answers with the segments it ran
    under those transactions alone, never its whole book of the node, so a second order through a node asks for its own
    segments and gets them (the review of `T-020-58`, M2). It is read-only and never a dry run, and it moves nothing.
    `ResultBody::InnerSegmentsQuery(InnerSegmentsQueryResult {transaction, node, outcome})`, its outcome `answered`
    (the provider's own `InnerSegments` for the node, whole, as a nested statement of the answer's maker),
    `not_known` (it has recorded no segment inside the node) or `refused`.
  - `check_inner_segments_answer(question, answer)` takes the question and the signed answer and holds the answer to the question
    (`InnerSegmentsMismatch {AnsweredByAnotherProvider, AnswersAnotherQuestion, OfAnotherNode, RecordOfAnotherMaker,
    SegmentNotAsked, AboutNotAList, NotAnInnerSegmentsQuestion}`): an answer to another question, transaction, node or provider is no record of the node
    asked about. That the record's key is one its maker's advertisement lists and that the node is one the maker
    declares for its publisher stay `check_inner_segments`'s, which the reader runs against the advertisement its
    catalogue accepted; that its figures add up stays the replay's.
  - `ResultBody::transaction()` names the question's transaction for it; a result of this kind nested in a status
    answer is `CarriesNoOperationsResult`, as a status answer and a hold are.
  - Five valid fixtures and ten invalid, counted from the files: valid `operation-inner-segments-query`, `result-inner-segments-query-answered-with-the-providers-record`,
    `result-inner-segments-query-not-known`, `answered-inner-segments-query-by-the-providers-record` and
    `answered-inner-segments-query-not-known`; invalid fixtures `operation-inner-segments-query-without-the-node-asked-about`,
    `result-inner-segments-query-without-the-node-asked-about`, `result-inner-segments-query-carrying-another-makers-record`,
    `answered-inner-segments-query-under-another-transaction`, `-about-another-node`, `-carrying-a-record-of-another-node`,
    `-by-another-provider`, `-carrying-a-segment-not-asked` and `-by-an-answer-to-another-question`, and
    `operation-inner-segments-query-without-the-transactions-asked-about`. Not ignorable: a reader that ignored the question
    would take a private node's record from where it can't be asked for, which is the seam this closes, and a module
    that doesn't handle it is never asked it. Ignorable: no. (DEC-4, DEC-20, REQ-ORD-41, REQ-ORD-3, T-020-58)
- A reserve may declare that it answers hold requests (`T-020-56`, finding 4 of `M3`'s milestone review; `T-020-47`'s
  gap 1): `ReserveDeclaration.answers_hold_requests`, optional, read as `false` where absent
  (`ReserveDeclaration::answers_hold_requests`). Nothing in an advertisement or a declaration said which reserves answer
  the operator's `hold` request, so a reader could only ask every reserve at every quote. The operator asks a reserve
  for a hold only where its declaration says it answers them. A reader that ignores the field asks no reserve for a
  hold, and every quote is shown unheld, as before this major: it loses a hold, never a protection. One valid fixture,
  `advertisement-reserve-answering-hold-requests`; one invalid, `advertisement-reserve-declaring-hold-requests-as-null`
  (an optional field is never `null`). Not ignorable by a 3.0.0 reader: its reserve declaration schema closes the
  object (`additionalProperties: false`), so it refuses the field, and the contract guard holds the entry to that
  (`T-020-54`); from 4.0.0 the declaration admits the optional fields a later version adds, which an older reader
  ignores. Ignorable: no. (DEC-4, DEC-20, REQ-QTE-15, REQ-PRT-2, T-020-56, T-020-54)
- A reader takes statements under the protocol versions in force (finding 11, `REQ-PRT-4`): `check_context(deployment,
  versions, at)` takes `ProtocolVersions`, the current version and each older one still in force with its `Cutover`,
  the date from which a statement under it is void, in place of one exact version. A statement under the current
  version is taken; under an older one only while `at` is before its cutover, and from the cutover on it is void
  (`ContextMismatch::PastCutover`, a holdout, `THR-64`); under any other it is refused as before
  (`ContextMismatch::ProtocolVersion`). A time that can't be ordered voids it, failing closed. Nested statements are
  read the same way, at the same `at`. `ProtocolVersions::only(version)` is a reader with no older version, which takes
  what it took before. Which versions are in force, and the per-segment reading across a cutover, are Core's
  (`T-020-54`). Rust only. Ignorable: no. Adds a protection. (DEC-4, DEC-20, REQ-PRT-1, REQ-PRT-4, THR-64, T-020-45)
- Each entry of this changelog says whether a party may ignore the change (finding 11, `REQ-PRT-2`), as `Ignorable:`
  followed by yes or no, and an entry bringing a new protection says so and is never ignorable. The contract
  guard refuses a new entry of this changelog that says neither, or that brings a new protection and says a party may
  ignore it (`tools/contract-guard`). 3.1.0's entries, folded here, now say it. Ignorable: yes. (DEC-4, DEC-20,
  REQ-PRT-2, T-020-45)
- An arrival notice may name where its automatic deposit goes (finding 5, `T-020-50`): an optional `destination`
  (`DepositDestination {reserve, node, account, asset, set_by, set_for}`), the destination its reserve set from the
  customer's parameters, and who set them for whom (`REQ-AUZ-9`). Absent, the reserve names none, and the deposit goes
  to its holder; the reader still resolves the destination (`REQ-ORD-24`) and holds it inside the deposit's
  authorisation. Two notices of one credit naming different destinations restate it (`same_figures`). One valid
  fixture, `arrival-notice-naming-its-automatic-deposits-destination`; one invalid, a destination that doesn't say who
  set it. Not ignorable: it decides where a deposit goes, inside its authorisation (`REQ-AUZ-9`), so a reader that
  ignored it would send the deposit to its holder against the customer's parameters (the review of `1bb5f4cb`).
  Ignorable: no. (DEC-4, DEC-20, REQ-ORD-13, REQ-AUZ-9, T-020-45)
- The carriers Core's own callers need (finding 4, `T-020-47`, `T-013-11`). Read first: a provider's terms
  (`TupleTerms`, `terms`) and a reserve's hold (`Hold`, `hold`) were already statements of their own, and
  `Tracking::StatusQuery` already declared that a provider answers status queries; no operation carried any of them
  to or from a module. Now:
  - `Operation::StatusQuery(StatusQuery {transaction, provider, about})`, `status_query`: the operator's question,
    under a transaction of its own, of where the transaction `about` stands, for a provider that declares
    `status_query` tracking. `ResultBody::StatusQuery(StatusQueryResult {transaction, about, outcome})`, its outcome
    `answered` (the provider's own result for `about`, whole, as a nested statement of the answer's maker),
    `not_known` or `refused`. `check_status_answer(question, answer)` takes both signed statements and holds the
    answer to the question (`StatusMismatch {AnsweredByAnotherProvider, AnswersAnotherQuestion,
    AboutAnotherTransaction, CarriesAnotherTransactionsResult, CarriesNoOperationsResult, NotAStatusQuestion}`), the
    answer's maker the provider asked (the review of `1bb5f4cb`). It moves nothing.
  - `Operation::Hold(HoldRequest {transaction, provider, record, candidate, for, valid_until})`, `hold`: the
    operator's request that a reserve hold a chosen quote. `ResultBody::Hold(HoldResult {transaction, outcome})`, its
    outcome `held` (the reserve's own `Hold`, whole) or `refused`. `check_hold_answer(request, answer)` takes both
    signed statements and holds it to the request (`HoldMismatch {OfAnotherReserve, AnswersAnotherRequest,
    HoldsAnotherQuote, PastTheValidityAsked, NotAHoldRequest}`), the answer's maker the reserve asked.
  - A withdrawal's, deposit's, transfer's and conversion's dry-run answer may hand back its provider's own signed terms
    (`terms`, optional, a nested statement of the result's maker; `ResultBody::terms`).
  - `ResultBody::transaction()` names the transaction a result answers.

  New variants of `Operation` and `ResultBody`, so module-interface's `OperationKind` gains them (5.0.0). Valid
  fixtures: `operation-status-query`, `operation-hold-of-a-chosen-quote`,
  `result-status-query-answered-with-the-providers-result`, `result-status-query-not-known`, `result-hold-held`,
  `result-withdrawal-handing-back-its-terms`, and two bundles, `answered-status-query-` and `answered-hold-` (a
  question or request and its answer); seventeen invalid, one per rule. Ignorable: no. (DEC-4, DEC-20, REQ-ORD-1,
  REQ-QTE-6, REQ-QTE-15, REQ-CAT-16, T-020-45)
- Docs (the review's Low on this README's wording): the README and the schema descriptions say what a provider states,
  and no more of Core's internal log, which core-internal's README says instead (`hold.schema.json`,
  `arrival-notice`, `arrival-answer` and `inner-segments` among them). No shape or rule changed. Ignorable: yes.
  (DEC-4, DEC-20, T-020-45)
- A deposit tuple says how it pays out (item `shared-movement-reading`, `T-020-39`): `ReserveTuple.payouts`, optional,
  `per_order` or `batched` (`Payouts`), read as per order where absent, as reserves were built (`ReserveTuple::payouts`).
  Only a deposit tuple declares it (`RuleViolation::PayoutsOnAWithdrawal`). A final movement evidences one order's
  close, so a reserve paying several orders with one movement could never close them; routing drops a route ending
  there (router-api's `batched_payout`, `T-020-43`). One valid fixture, `advertisement-reserve-paying-out-deposits-in-batches`;
  two invalid, a withdrawal declaring payouts (the Rust validation) and a declaration of no kind (the schema). Folded
  into this unreleased minor while `develop` holds 3.0.0. Ignorable: no. Adds a protection. (DEC-4, DEC-20, REQ-ORD-33, T-020-39)
- Docs (`T-020-18`'s review, item 4): two arrival notices under different transactions are two signed claims, each
  attributable to its reserve, which neither this contract nor the log can tell from two real credits; a reserve
  stating one credit twice under two references bears the loss (`arrival.rs`, the README's "Arrivals"). No shape or
  rule changed. Ignorable: yes. (DEC-4, DEC-20, REQ-AUD-2, REQ-ORD-23, T-020-18)
- An arrival question names its asset with its unit, and an answer is held to both (`T-020-18`'s review, item 3).
  `check_answer` compared a notice's asset by its id alone, so a notice of the asset counted in another unit, whose
  amount means another quantity, answered the question. `ArrivalQuestion.asset` is now a `Denomination` (the schema's
  `asset` the advertisement's `denomination`), and `check_answer` compares the whole denomination (`InAnotherAsset`).
  One invalid fixture, `answered-arrival-question-in-another-unit`; the question fixtures name `COP` at 2 decimals.
  Ignorable: no. Adds a protection. (DEC-4, DEC-20, REQ-ORD-1, REQ-ORD-23, REQ-CAT-11, T-020-18)
- A record of inner segments is made by a provider stating for its publisher (`T-020-18`'s review, item 2). A
  publisher holds no key, so `check_inner_segments` requiring its maker to be the publisher refused every record a
  real publisher could sign. `check_inner_segments(record, advertisement) -> Result<(), Vec<InnerSegmentsViolation
  {NotItsMakersAdvertisement, OfAnotherPublisher, NodeNotDeclared}>>` now takes the maker's advertisement, the one
  the catalogue accepted last for it: the advertisement is the maker's own, its `publisher` is the record's, and it
  declares the record's `node` among its `private_nodes`. `OfAnotherMaker` is gone. The label stays
  `publishers_word`. The record fixtures are made by `acme-internal-rail` for `acme` at `acme-ledger`; a bundle,
  `published-inner-segments-` (an advertisement and a record), with one valid fixture and three invalid, replaces
  `inner-segments-made-by-another-party`. Ignorable: no. (DEC-4, DEC-20, REQ-ORD-41, REQ-ORD-3, REQ-CAT-20, REQ-CAT-22, T-020-18)
- A publisher's record of the segments inside its private node is a signed statement of its own (`F-015`'s and
  `T-020-09`'s gap: `CMP-EVIDENCE`'s replay read a record no contract shaped, which the assembly's `Books` filled by
  hand). One schema, `inner-segments` (`urn:rutent:provider-role:inner-segments`, `INNER_SEGMENTS_SHAPE`,
  `InnerSegments {node, publisher, standing: Standing {PublishersWord}, segments: Vec<InnerSegment {transaction,
  asset_in, amount_in, asset_out, amount_out, fee}>}`), made by a provider stating for its
  publisher, held to its advertisement by `check_inner_segments` (the bullet above). `standing` is a label that travels with the record, always
  `publishers_word`: inside a private node there is no other witness, so a replay shows consistency with the public
  exit and never that the segments happened (`REQ-ORD-3`, `AC-35`, `THR-131`). Each segment names the transaction it
  ran under, as `Books::recorded` asks by node and transactions; the record names none of its own, so its stated
  entry is about nothing. The contract refuses no figure: a record whose segments don't add up or don't chain is
  still the publisher's record, and the replay records the mismatch (`REQ-ORD-41`). Minor, folded into 3.1.0 before
  its release: a shape and a check added, nothing changed. Two valid fixtures, twelve invalid. Ignorable: no. (DEC-4, DEC-20,
  REQ-ORD-41, REQ-ORD-3, T-020-18)
- The operator's question to a reserve of what arrived for an order, and the reserve's answer, are signed statements
  of their own (`T-020-04`'s gap). Core bound an arrival to its order on a balance verification, which says only that
  funds suffice. Two schemas:
  - `arrival-question` (`urn:rutent:provider-role:arrival-question`, `ARRIVAL_QUESTION_SHAPE`, `ArrivalQuestion
    {transaction, provider, session, account, node: OuterNode, asset: Denomination}`), signed with the deployment's operator key
    (`Statement<ArrivalQuestion>::check_signed_by_operator`, the operation's `NotSignedByOperator`). It names its own
    transaction, fresh for the order it is asked for, and no order, as no operation does; and the holder's session,
    since what arrived at an account tells whether its funds suffice for that much (`REQ-CAT-3`, `REQ-CAT-4`).
  - `arrival-answer` (`urn:rutent:provider-role:arrival-answer`, `ARRIVAL_ANSWER_SHAPE`, `ArrivalAnswer {transaction,
    outcome: ArrivalOutcome {Arrived(ArrivedCredits {notices: Vec<Statement<ArrivalNotice>>}), NothingArrived,
    Refused(BalanceRefused)}}`), made by the reserve asked. It names the question's transaction, so its stated entry
    is about it (`REQ-ORD-1`), and carries the reserve's notice of each credit whole: the same notice it sends of its
    own accord, under the question's transaction. Its notices are checked as nested statements (`check_shape`,
    `check_context`: `NestedMaker`), and a refusal never says when it lifts (`INV-9`). A reader keeps each notice
    it carries as its own stated entry, about its credit's transaction, which an arrival cites: a deposit is keyed
    on a notice, never on an answer (core-internal's `arrival-names-its-notice`, `T-020-18`'s review, item 1).
  - `check_answer(question, answer) -> Result<(), Vec<AnswerMismatch {AnswersAnotherQuestion, OfAnotherReserve,
    AtAnotherNode {notice}, InAnotherAsset {notice}, ToAnotherAccount {notice}}>>` holds the answer to the question.

  Shapes of their own, not an operation kind and a result kind, so `Operation` and `ResultBody` keep their variants:
  a kind would be a major (3.0.0's ruling), carrying module-interface, released at 4.0.0, to a major with it. Minor,
  folded into 3.1.0 before its release: two shapes and two checks added, nothing changed. Six valid fixtures, seventeen
  invalid (`answered-arrival-question-` is a bundle of a question and its answer). Ignorable: no. (DEC-4, DEC-20, REQ-ORD-1,
  REQ-ORD-23, REQ-CAT-3, REQ-CAT-4, INV-9, T-020-18)
- A reserve's notice of value arriving is a signed statement of its own (`T-020-04`'s gap). Before it, provider-role
  had no statement a reserve makes of value arriving, so Core took the outer node, asset, amount, account and holder
  from the assembly's port and kept the reserve's notice as bytes it read only for the transaction its body names.
  One schema, `arrival-notice` (`urn:rutent:provider-role:arrival-notice`, `ARRIVAL_NOTICE_SHAPE`, `ArrivalNotice
  {transaction, node: OuterNode, asset: Denomination, amount, account, holder}`), made by the reserve. Its
  `transaction` is the one the reserve gives the credit, its per-credit reference, the same in every notice of the
  credit: the deposit's signed transaction core-internal's log already keys on (`arrival-names-its-notice`,
  `one-order-per-deposit`), so the notice's stated entry is about it. `check_one_credit(earlier, later) ->
  Result<Credits {One, Two}, CreditRestated {OtherFigures}>` knows two notices of one credit, signed at different
  times, as one: the same maker, the same transaction, the same figures (`ArrivalNotice::same_figures`); another
  maker or transaction is another credit, and the same transaction with other figures is refused. Minor, folded into
  3.1.0 before its release: a shape and a check added, nothing changed. Three valid fixtures, eleven invalid
  (`arrival-notices-` is a bundle of two notices). Ignorable: no. (DEC-4, DEC-20, REQ-ORD-14, REQ-ORD-23, REQ-AUD-2, T-020-18)
- A hold names its own `transaction`, its id (the review of round 3, item 2), required in the schema and `Hold`, so
  Core appends its stated entry about it and the log keys the hold on it: a hold kept again under a new commitment is
  the same hold. One invalid fixture, `hold-without-its-transaction`. Ignorable: no. (DEC-4, DEC-20, REQ-QTE-15, T-020-01)
- A valid fixture, `hold-of-another-records-candidate-of-the-same-id`: a hold of `c1` of record `dr-0099`, which
  router-api's `HeldQuote::check_hold` refuses for the choice round's `c1` of `dr-0004` (the review of round 3,
  item 1). No shape or rule changed here. Ignorable: yes. (DEC-4, DEC-20, REQ-QTE-15, T-020-01)
- A provider's terms and a reserve's hold are signed statements of their own (round 3 of the contract, item q).
  Core kept a provider's fee terms and a held quote only in memory, with nothing signed behind them. Two schemas:
  `terms` (`urn:rutent:provider-role:terms`, `TupleTerms {tuple: TermsTuple {provider, from, to: TupleEnd {node,
  asset}}, fee: FeeFormula {flat, proportional: Proportion {numerator, denominator}, maximum}, slippage}`), made by
  the tuple's provider, its slippage regime present exactly where the tuple sets a rate (`check_terms`,
  `TermsViolation`); and `hold` (`urn:rutent:provider-role:hold`, `Hold {record: HeldRecord {id, digest:
  RecordDigest}, candidate, for: HeldFor, valid_until}`), made by the reserve that starts each part, redeemed only
  for its order or an order accepted in its session (`check_redemption`, `RedemptionRefused`). Shapes
  `TERMS_SHAPE` and `HOLD_SHAPE`. Terms bind from the later of `made_at` and Core's `received_at`. The fee formula
  and the tuple's ends restate router-api's in this contract's own atoms, since this contract refers to no other;
  router-api's `fee_formula` and `endpoint` keep their own definitions. Minor, folded into 3.1.0 before its release:
  two shapes added, nothing changed. Four valid fixtures, seven invalid. Ignorable: no. Adds a protection. (DEC-4, DEC-20, REQ-QTE-5, REQ-QTE-6,
  REQ-QTE-15, T-020-01, T-020-07)
- "Less the charge" has a stated unit (round 3 of the contract, item s). Under a tuple that reports `gross`, a
  segment that keeps its asset delivers its `amount_out` less its charge; `amount_out` is in the out unit and the fee
  in the origin unit, which differ where a reserve's two ends count in different decimals, so Core's reading
  (`segments::judge::handed_on`) subtracted unlike units. The charge subtracted is the fee restated in the
  operation's out asset's unit: multiplied out exactly where it is finer, divided and rounded up where it is
  coarser, so what arrives is never overstated. Two functions, `charge_in_out_unit(fee, origin_decimals,
  out_decimals)` and `less_the_charge(amount_out, fee, origin_decimals, out_decimals)`, which router-api's
  confirmation rule reads, with unit tests across 2, 6 and equal decimals. The fee's own unit, the origin unit, and
  `check_amounts` are unchanged. Minor, folded into 3.1.0 before its release: two functions added. Ignorable: yes. (DEC-4, DEC-20,
  REQ-CAT-11, INV-1, T-020-01)
- A failed result may show whose fault the failure was, the customer's or the operator's: an optional `fault` on
  the `failed` outcome (`REQ-ORD-11`). Until the party it names accepts it, the provider carries the reversal.
  Before it, no shape carried it, so `T-020-12`'s Core read a stopgap prefix (`fault:`) in an evidence piece's
  reference. Minor, folded into 3.1.0 before its release: an optional field, absent on the wire where not shown. A
  valid and an invalid fixture. The 3.0.0 schema closes the `failed` outcome, so a 3.0.0 reader refuses the field:
  not ignorable (the contract guard's check of an entry against the older schema, `T-020-54`). Ignorable: no.
  (DEC-4, DEC-20, REQ-ORD-11, T-020-01, T-020-12, T-020-54)
- A fee may say whether its provider bills it separately, outside the amounts it reports: an optional
  `billed_separately` on the result's `fee`. Absent means the provider doesn't say. Before it, no shape carried it, so
  a fee record (`REQ-AUD-11`) had to state what no provider said. Minor: an optional field, absent on the wire where
  not given, so a 3.0.0 statement reads the same. A valid and an invalid fixture. The protocol version moves with
  it, and `check_context` matches it exactly, so a statement made under 3.0.0 is refused under 3.1.0: a provider
  re-signs its statements, its advertisement among them, under 3.1.0. The 3.0.0 schema closes the `fee`, so a 3.0.0
  reader refuses the field: not ignorable (`T-020-54`). Ignorable: no. (DEC-4, DEC-20, REQ-AUD-11, T-020-54, T-020-09)

## 3.0.0
- Breaking: a holding account's balance gets its own operation and result, `holding_balance`, so `CMP-CORE-AUDIT`
  reads the balance from the account's module and not from the host's own record of what it sent it. Before, no
  shape carried a balance (a `balance_verification` answers yes or no for a stated amount, `INV-9`), so the plain
  wallet's host side could report only the sum it had itself recorded, and a wallet that lost its record (a
  restarted provider process) still looked whole. The operation names the provider, the node and the asset, and no
  session: it is the operator's own question and changes nothing. The result is the balance in whole units of the
  asset, zero included, or a refusal with its class. `Operation` and `ResultBody` gain a variant and the schemas
  gain the kind, so a reader on 2.x rejects it on the wire and an exhaustive Rust match breaks: a major (`DEC-4`).
  Valid and invalid fixtures, and Rust tests. Fixtures keep naming protocol 2.0.1. (DEC-4, DEC-20, T-016-02)

## 2.4.0
- A verifier gets the statement's bytes as received: `signing_input(received)` gives the bytes a maker signs under
  the signing rule, the RFC 8785 canonical form of the statement's text with only the top-level `signature.value`
  removed, refusing text that isn't an envelope (`NotAnEnvelope`) or isn't I-JSON. `member(json, path)` gives a
  nested statement's own text exactly as it sits in the outer one, such as a judgement in a verifier's result.
  The role suite's `SignatureVerifier` is handed those bytes (`T-010-03`; F-002's notes: the verifier canonicalises
  the JSON as received, never a re-serialisation). Minor: two functions added, no schema, type or rule changes.
  (DEC-4, DEC-20, T-010-03)

## 2.3.0
- One canonical JSON encoder, `provider_role::canonical`, written to RFC 8785, the scheme the signing rule and the
  host contract's `exactly-once` name: `canonicalize(json)` and `to_canonical(value)`, which refuses a value holding
  NaN or an infinity (`NonFiniteNumber`) before `serde_json` could write it as `null`. Members sort by their names'
  UTF-16 code units; numbers are written as the doubles they denote, as ECMAScript writes them, ties to even; strings
  escape only `"`, `\` and the C0 controls. Its own parser refuses duplicate member names, lone surrogates,
  noncharacters (RFC 7493 §2.1), numbers beyond a double and nesting past 128, where `serde_json::Value` would keep
  the last of two members silently. It passes RFC 8785's §3.2.2, §3.2.3 and Appendix B vectors, the NaN and Infinity
  rows included, and expands a number's exact value only where an even neighbour of its shortest digits reads back, so
  a long array of short numbers costs no expansion. Before, both rules named RFC 8785 and no code in `contracts/`
  wrote it; the VOS program's dedup and the native client wrote `serde_json`'s own form (`EXP-1` outcome, finding 7).
  Minor: added, no schema, type or rule changes, and the host contract's wording now has the encoder it names. (DEC-4,
  DEC-20, DEC-26, T-010-03)

## 2.2.0
- The Rust code behind this contract (`contracts/src/provider_role`) is `no_std` with `alloc`:
  it uses `core` and `alloc` paths, and the crate's
  default `std` feature turns on `std` only for its dependencies and tests. Minor, not major: no schema, Rust type or
  behaviour changes, and every consumer that builds with default features builds unchanged. Fixtures keep naming
  their current version. (DEC-4, DEC-20, DEC-26, T-010-01)

## 2.1.0
- After review round 1 on the M1 pull request (findings 3 and 6): `check_amounts(operation, result, terms)`
  publishes the rules that tie a result's amounts to the operation it answers, and returns the segment's
  `Remainder`. A result's `amount_in` is what left the origin, the charge included, whether the tuple reports gross
  or net. Its fee is in the asset the segment takes in (a conversion's `from`), in the origin unit, and at most
  `amount_in`, as the router counts it. For `exact_in`, and always for withdrawals and deposits, `amount_in` is at
  most the stated amount; the difference is the remainder at the origin node, below the tuple's fill increment, or
  zero where it declares none (`INV-1`, `REQ-CAT-11`, `REQ-QTE-5`, `THR-108`). Dry-run answers are held to the same
  rules. `answered-operation-` bundle fixtures; the role suite applies the check. Minor, not major: no schema or
  Rust type changes, every valid fixture stays valid, and the fee rule asks of a result what the router already
  asks of every quote and operation. Fixtures keep naming 2.0.1. (DEC-4, DEC-20, T-002-03)

## 2.0.1
- The newer-than check for `made_at` now fails closed: a time that isn't in the schema's form (UTC `Z`, at most 9
  fraction digits, so no `+05:00` offset) is never newer, instead of being compared as text. The README adds that
  the catalogue refuses an advertisement made more than a bounded skew ahead of its own clock. Every fixture's
  `protocol_version` names 2.0.1. (DEC-4, DEC-20, T-002-03)

## 2.0.0
- Breaking, after the M1 security review: every advertised key states its `purpose`, required, `advertising` or
  `statements`. An advertisement is signed with an `advertising` key it lists (`SignedWithStatementsKey`), and a
  key is listed once by its bytes, whatever the purposes (`KeyListedTwice`). `validate_successor(previous, next)`
  checks a later advertisement against the accepted one: same provider and deployment, made after it
  (`SuccessorNotNewer`, so a replayed older advertisement can't undo a key's removal), signed with a key the
  accepted one lists for `advertising`, scheme and bytes, and promoting none of its `statements` keys. So a module's outside part,
  which resolves its statement key, can no longer sign an advertisement that adds a key and then sign its
  successor release with it, nor rewrite the offers. The README states what the catalogue (`F-012`) must hold:
  the first advertisement's keys by the operator's grant, no replay of an older advertisement or a dropped
  statements key, and a key's purpose across the whole history, every deployment and every provider; and that the
  credential proxy (`F-014`) resolves only a release's declared statements key.
  (DEC-4, DEC-20, T-002-03)
- Breaking: every key in the Rust envelope and types is a `PublicKey`: `Deployment.operator_key`,
  `Signature.key`, `SigningKey.public_key` and a judgement's `holder_key`. It is built only from the canonical
  encoding and compares by its decoded bytes, so an alias with nonzero unused bits can't pass a "differs from"
  check; the docs state that the verifier (`M2`) must refuse non-canonical base64 and non-canonical points.
  Fixtures name protocol version 2.0.0. (DEC-4, DEC-20, T-002-03)

## 1.0.0
- Frozen at C1: from here a change needs a version bump, a changelog entry naming a DEC-*, and the owner's click. (DEC-3, DEC-4, DEC-20, T-006-01)

## 0.4.0
- The reversal operation, added in T-002-03 after review, since T-002-02's operation list lacked it: an
  exchange's or ramp's `reversal` of a segment, answered by a true undo with evidence, outcome unknown, or a
  refusal that leaves it owed, never a failure (REQ-CAT-15, REQ-ORD-3); and the reserve's
  `reversal_confirmation`, answered by its own signed statement (`urn:rutent:provider-role:reversal-confirmation`)
  that one credit arrived, naming only the segment's transaction, amount and asset, or by `not_confirmed`.
  A nested confirmation shares its result's context and maker. (DEC-4, DEC-14, ADR-0008, T-002-03)
- No optional field accepts `null`: a judgement's `holder_key`, a withdrawal's `session`, a tuple's `increment`,
  the `evidence` and `safe_retry` declarations and each offer are either present with a value or absent, in Rust
  as in the schemas. (DEC-4, T-002-03)

## 0.3.0
- Operation and result schemas per role, with the statement envelope every party statement travels in:
  withdrawal, deposit, transfer, conversion with a detailed quote, balance verification and judgement; dry runs;
  outcome unknown as its own result; refusal classes. Fixtures are now named by shape. (DEC-4, DEC-16, T-002-02)
- Tightened after review: the signing rule (RFC 8785 canonical JSON, Ed25519, integers at most 2^53 - 1); a
  deployment bound to its operator's key; the advertisement enveloped, with the provider's signing keys; a
  standalone enveloped judgement with an optional holder key, and a judgement question without a transaction;
  evidence as a list naming whose each piece is; the signed quote's direction, slippage regime, what voids it and
  settlement time; a session on withdrawal dry runs; no lifting time on balance refusals. (DEC-4, T-002-02)
- Makers bound to keys: an advertisement is made by its provider and signed with a key it publishes; an
  operation is signed with its deployment's operator key; a nested judgement shares its result's context and
  maker. Keys and signatures have one canonical encoding. A reserve's dry-run answer states what voids it and
  its settlement time. The signing rule says the top-level signature.value, the JSON as received, and no
  duplicate member names. (DEC-4, T-002-02)

## 0.2.0
- Tightened after review: a tuple listed twice is invalid; the evidence grade is the provider's weakest; private
  nodes are unique identifiers and an outer node names only its network, both implied by the advertisement; ramp
  and reserve tuples declare their unit at each end; a verifier-only provider needn't declare evidence or safe
  retry; the node schema is removed. (DEC-4, DEC-13, DEC-16, T-002-01)
- Integers must be plain JSON integers, which the Rust types enforce and the README records; a reserve tuple
  listed twice gets its own invalid fixture. (DEC-4, T-002-01)

## 0.1.0
- Advertisement and declaration schemas: the four categories, tuples per role, private nodes and their
  publisher, per-tuple terms, evidence, safe retry, tracking, required inputs and a reserve's declaration.
  (DEC-4, DEC-13, DEC-16, T-002-01)
