# AMD-025: pauses, information requests, observation of outer nodes, and pay-ins a withdrawal spends once

| Field | Value |
|---|---|
| id | `AMD-025` |
| date | 2026-12-24 |
| changes | new `REQ-CAT-24`, `REQ-CAT-25`, `REQ-CAT-26`, `REQ-ORD-44`, `REQ-ORD-45`, `REQ-ORD-46`; changed `REQ-ORD-40` |
| status | applied |
| source | The owner's ruling of 2026-12-24 on the provider contract: a pause for every provider, optional information requests validated against a schema the provider declares, four separate and atomic reserve actions (pay-in instructions, the confirmation of a pay-in, whether a withdrawal can be made, and the withdrawal), a withdrawal only against a confirmed pay-in, and a bounded view of outer nodes. The contract is provider-role 7.0.0 (`contracts/provider-role/CHANGELOG.md`, `contracts/src/provider_role/pay_in.rs`, `pause.rs`, `information.rs`, `observation.rs`), as PR #733 merged it into `m4` as `b5b70fc0` |

## The problem

The provider contract had no way to say five things that a reserve where a payer pays in needs:

1. **How to pay, and that it arrived.** Before this amendment, the only statement about money arriving at a reserve
   was the arrival notice (`REQ-ORD-23`). An arrival notice names the credit, not the order it pays.
   - Nothing bound what the payer was shown (the account, the reference, the amount, the expiry) to the reserve's
     key.
   - Nothing tied the arrival to what the payer was shown.
   - Nothing stopped a payer's or an operator's "I paid" from standing in for the reserve's own word.
2. **That a withdrawal spends what arrived, once.** A withdrawal named no funding. Two withdrawals, for example a
   retry under a new transaction or a second order, could rest on one arrival. Matching reserve, asset and amount
   doesn't prevent that.
3. **That a provider has stopped taking work for a while.** A provider that is down for maintenance, or whose rail
   is down, could only refuse each request one by one (`REQ-CAT-18`). It could not say, once, that it is paused and
   why. Core could not tell the pause from a fault.
4. **That a provider needs more information.** Some rails need a detail from the payer before they can confirm, such
   as the reference of a mobile payment. There was no channel for asking, so a provider would ask out of band,
   outside any schema, with personal data passing through places it shouldn't (`REQ-CPL-11`).
5. **What an outer node looks like.** The operator had no bounded way to see a provider's view of its outer node,
   such as its height, how fresh its sight is, or the status of a reference. Without one, a free-form query would
   be the only way, and a free-form query can leak addresses and amounts, or be read as evidence.

## The decision

The decision has six parts.

1. **Four reserve actions,** each one operation with one result, idempotent by its transaction:
   1. **Pay-in instructions.** The reserve signs them. They are bound to their id and key. A change is new
      instructions under a new id, never an edit.
   2. **The confirmation of a pay-in.** It is the reserve's signed word, tied to its instructions.
   3. **Whether a withdrawal can be made.** This is the existing dry run. It keeps its meaning and is now named a
      hint, with an expiry.
   4. **The withdrawal.** It names exactly one funding it rests on, by kind: the confirmed pay-in it spends, the
      arrival that opened its order (`REQ-ORD-13`), or the authorisation of the holder's own account. The reserve
      takes it atomically, and each funding is spent once.
   - The word is *pay-in*, not *deposit*: in this contract a deposit is a segment from an inner node to an outer one.
2. **A pause,** a provider's signed statement with a reason class and an informative expected end, and its lift. A
   pause moves nothing and cancels nothing.
3. **Information requests.** The provider asks only with a schema its advertisement declares. The schema must be in
   a closed subset of JSON Schema, and it is fixed by id and version when the request is made. The answer goes to
   the provider alone. Core keeps a keyed digest of it, never the answer itself.
4. **Observation** of an outer node: a closed list of fields, capped in rate, size and time. It is never evidence of
   value, and no decision rests on it.
5. **Every cap and time limit** has a bounded default, stated with its reason below.
6. **Compatibility.** Statements under older protocol versions keep being read under those versions' rules until
   their cutover (`REQ-PRT-4`). Nothing installed has to change, and no release changes.

### Design note: the version, stacked after 6.0.0

Another open pull request into `m4` (#521, the withdrawal's proof pulled by Core) already takes provider-role 6.0.0,
with majors for the contracts that reference it.

There were two ways to proceed:

- (a) take 7.0.0 and stack this change after #521;
- (b) fold #521's shapes into 6.0.0 and replace its contract part.

**This amendment takes (a).** The two changes are independent: #521 adds an arrival outcome to the status answer,
and this change adds new shapes and one field of the withdrawal. Folding them together would make one review carry
both, and would rewrite a pull request already under review.

The forced majors follow the same choice:

- module-interface 9.0.0, router-api 8.0.0, state-machine 7.0.0, host 7.0.0, core-internal 6.0.0, reader 5.0.0 and
  intake 4.0.0, each one past #521's;
- operator-transport 3.0.0, leaving 2.0.0 for #521, which doesn't bump it on its current base.

Whichever merges second moves onto the other's base. Neither changes the other's shapes.

## Alternatives considered

The alternatives were weighed against the reviewer's conditions, listed in the next section.

- **A withdrawal checked against the reserve, asset and amount of a confirmed pay-in, with no id.** Refused. Two
  withdrawals could spend one pay-in, a retry under a new transaction among them.
- **A withdrawal that names only a pay-in, optionally.** Refused in the review's second round. A withdrawal for the
  holder's own authorised account, or for an arrival that opened the order, has no pay-in, so an optional field let
  any live withdrawal name nothing. Exactly one funding, by kind, is required instead, and each kind is spent once.
- **The order carried inside the withdrawal.** Not taken. The withdrawal's transaction already names the order Core
  holds for it, so the funding check takes that order as an input and refuses a pay-in under another order's
  instructions; the wire carries nothing new to keep in step.
- **Withdrawals keyed to pay-ins by the order alone.** Refused. A pay-in confirmed for one order and reused by a
  linked order would pass. The pay-in's own id is what is spent.
- **The payer's "I paid" carried as a status of the pay-in.** Refused. A claim is not value (`REQ-ORD-45`). It goes
  as an information answer, to the provider, which may then confirm or not.
- **Information requests carrying their own schema.** Refused. The provider could ask for anything at any time. A
  declared schema is published, reviewed with the advertisement, and fixed by version.
- **Full JSON Schema for the provider's schema.** Refused. `$ref` reaches the network or recurses, and an unbounded
  pattern is a denial of service. The closed subset holds what a form needs: strings, integers, booleans,
  enumerations and small objects.
- **A plain hash of the answer kept in the log.** Refused. A plain hash of a document number can be guessed by
  hashing every number. The digest is keyed per request, under a key held outside the log and destroyed on erasure.
- **A pause that cancels work in flight, or a pause the operator may lift.** Refused. A pause moves no money and
  cancels nothing. The operator's own restriction (`REQ-CAT-1`) is a separate thing, which only the operator lifts.
- **A free-form observation, or one that carries a balance.** Refused. It would leak addresses and amounts, and it
  would invite a decision resting on a provider's unverified word.
- **Not included: a holding account per provider for pay-ins.** That would change where value rests (`REQ-CAT-23`,
  `INV-1`) and is not part of this ruling.

## Security conditions

These are the reviewer's conditions. Each one is met in the SPEC text below and in the contract types. Each "no" has
an invalid fixture that is refused. The second round's conditions follow the first's.

1. **A confirmed pay-in is spent once.**
   - The withdrawal names the pay-in's own id, and the reserve takes it atomically (`REQ-ORD-46`).
   - Two withdrawals can never use one pay-in. A second request under a new transaction is refused, whether it is a
     retry or a second order (`withdrawals-against-one-funding-spending-a-pay-in-under-two-transactions`). Matching
     reserve, asset and amount isn't enough (`funded-withdrawal-naming-another-pay-in`).
   - A pay-in reversed after it was confirmed:
     - before a withdrawal spent it, nothing is withdrawn and the order is cancelled (`REQ-ORD-40`);
     - after, the reserve carries the loss (`REQ-ORD-30`).
2. **Who proves it.** The reserve is an interested party.
   - Its confirmation counts as value only when graded at or above the tuple's floor (`REQ-ORD-39`).
   - For a pay-in on a public chain, it counts only once a reader has seen the transaction it names. The statement
     alone never counts where independent evidence exists (`REQ-ORD-45`).
   - A confirmation checked by hand is grade 4, the reserve's bare word, and never above
     (`pay-in-confirmation-checked-by-hand-graded-above-the-reserves-word`). So it counts only where the operator's
     floor admits grade 4.
   - A confirmation on a chain that names no transaction is refused
     (`pay-in-confirmation-on-a-chain-without-its-transaction`).
3. **Whether a withdrawal can be made is a hint,** with an expiry (15 minutes by default). Only the withdrawal
   decides, and it checks everything again (`REQ-ORD-46`).
4. **No answer isn't a refusal.**
   - The withdrawal carries a stable transaction (`INV-8`). A lost answer leads to a status question by that
     transaction (`REQ-ORD-1`), never to a second request.
   - A pay-in confirmation's `not_confirmed` rejects nothing. Silence neither confirms nor rejects. Core's asking is
     bounded and ends with the order raised to the operator (`REQ-ORD-45`).
5. **Pay-in instructions are bound** to the order, amount, asset, both ends, expiry and signing key. Any change
   after they are shown is a new instruction with a new id
   (`pay-in-instructions-pair-restated-with-another-amount-under-one-id`,
   `pay-in-instructions-pair-signed-with-another-key-under-one-id`,
   `pay-in-instructions-pair-moving-its-expiry-under-one-id`).
6. **A pause never moves money or cancels anything,** and neither does its lift by itself.
   - Its shape is closed (`pause-naming-an-amount-to-move`, `pause-cancelling-an-operation`).
   - Its expected end is optional and only informative.
   - Only the provider reports its pause, and only its own lift lifts it (`paused-and-lifted-by-another-provider`).
   - A withdrawal already accepted runs to its outcome.
   - After a lift, Core checks the provider again before it sends new work (`REQ-CAT-24`).
   - A pause without a reason class is refused (`pause-without-its-reason-class`).
7. **The provider's JSON Schema isn't trusted.**
   - It must be in a closed subset, with no `$ref` of any kind (`advertisement-information-schema-with-a-remote-ref`,
     `-referring-to-itself`) and no `$defs` (`-carrying-definitions`).
   - Its depth is bounded at three objects (`-four-objects-deep`), its size at 8192 bytes (`-over-8192-bytes`), its
     patterns at 128 characters (`-with-a-pattern-over-128-characters`), and every string has a length bound
     (`-with-an-unbounded-string`).
   - The schema's version is fixed when the request is made. An answer under another version is refused
     (`answered-information-request-under-another-schema-version`), and so is one that fails its schema
     (`answered-information-request-failing-its-schema`).
   - The answer is never logged. Core's only digest of the operation carrying it is HMAC-SHA-256, keyed per request
     (`REQ-CAT-25`).
8. **Outer-node observation is a closed list of fields,** with no addresses, credentials or amounts
   (`result-observation-carrying-an-amount`, `-naming-an-address`, `-naming-a-credential`).
   - A free-form query is refused (`operation-observation-with-a-free-form-query`), and so is an unbounded field list
     (`operation-observation-asking-every-field-and-more`).
   - What an observation says never enters a decision (`REQ-CAT-26`).

The second round:

1. **The funding a withdrawal names** is exactly one, by kind: `pay_in` (its id), `arrival` (the arrival notice's
   transaction) or `account` (the authorisation it rests on). From protocol 7.0.0 none is refused, in the schema and
   in Rust (`operation-withdrawal-live-under-protocol-7-naming-no-funding`; `check_withdrawal_names_its_funding`),
   and two are refused, since each kind is a closed object (`operation-withdrawal-naming-two-fundings`). Each funding
   is spent once (`check_funding_spent_once`;
   `withdrawals-against-one-funding-spending-a-pay-in-under-two-transactions`, `-an-arrival-`,
   `-an-account-authorisation-`). A pay-in's id is the reserve's per-credit reference (`REQ-ORD-23`), the one an
   arrival notice of that credit carries as its `transaction`, so one credit is one funding whether a withdrawal names
   it as a pay-in or as an arrival (`withdrawals-against-one-funding-spending-one-credit-as-a-pay-in-and-as-an-arrival`;
   two credits are two, `withdrawals-against-one-funding-of-two-credits-as-a-pay-in-and-an-arrival`). An account
   authorisation is no credit, and stands apart.
2. **One payment never backs two pay-ins** (`check_one_pay_in`): one instructions id has one pay-in at most
   (`pay-in-confirmations-pair-of-two-pay-ins-under-one-instructions`); one pay-in id carries the same content for
   good (`pay-in-confirmations-pair-restated-with-another-amount-under-one-id`); and one public movement, by its
   transaction and its position in it, backs one pay-in at most, whichever reserves confirm them
   (`pay-in-confirmations-pair-of-one-public-movement-backing-two-pay-ins`). A chain pay-in names its position
   (`pay-in-confirmation-on-a-chain-without-its-position`); where one of two names none, one transaction is held one
   movement.
3. **The order is tied to the withdrawal.** `check_withdrawal_funding` takes the order Core holds for the
   withdrawal's transaction, and refuses a pay-in under another order's instructions
   (`funded-withdrawal-for-another-order-than-its-instructions`).
4. **The confirmation can't change the method.** Its method and check must equal the instructions'
   (`funded-withdrawal-against-a-chain-pay-in-confirmed-as-an-account-transfer`,
   `-against-a-hand-checked-pay-in-confirmed-as-automatic`). Whether a reader is needed follows from the node: on a
   public network (a node the reserve doesn't declare private counts as one) the confirmation names its movement,
   whatever method it states (`funded-withdrawal-on-a-public-node-confirmed-without-its-transaction`), and one checked
   by hand never counts there (`-against-a-hand-checked-pay-in-on-a-public-node`). Elsewhere, one checked by hand is
   grade 4 and counts only where the floor admits grade 4 (`-against-a-hand-checked-pay-in-below-the-floor`).
5. **Late, short or over payments.** `paid_after_expiry` joins `expired`, which now means nothing was paid. A late
   payment and another amount name the amount that arrived
   (`result-pay-in-confirmation-rejected-as-paid-after-it-expired-without-its-amount`,
   `-as-another-amount-without-its-amount`); `expired` names none (`-as-expired-naming-an-amount`); `not_confirmed`
   carries nothing (`-not-confirmed-carrying-an-amount`). A
   rejection funds nothing by itself (`funded-withdrawal-against-a-pay-in-paid-after-it-expired`) and reaches the
   operator. Instructions hold at least the least time to pay, 10 minutes
   (`pay-in-instructions-holding-under-10-minutes`), and Core shows none with less left (`instructions_may_be_shown`).
6. **The answer's only digest is keyed.** The answer travels inside the operator's signed operation; the only digest
   ever kept of that operation, in the log, the transport and receipts, is keyed per request; no plain digest and no
   stored copy exist; a retry after a restart asks the holder again (`REQ-CAT-25`). The test is Core's.
7. **What a schema may ask and show** (`check_information_schema`): `title`, `description` and each enumeration's
   options are plain text, with no link or markup (`advertisement-information-schema-with-a-link-in-a-description`,
   `-with-markup-in-its-title`, `-with-a-link-in-an-option`); no
   property asks for card data, a password, a one-time code or a key, by a closed list of refused names
   (`REFUSED_FIELD_WORDS`, `REFUSED_FIELD_PHRASES`; `-asking-for-a-card-number`, `-a-one-time-code`, `-a-password`,
   `-a-private-key`); the subset has no `format` keyword at all; every `pattern` uses only what a linear-time matcher
   runs (`-with-a-pattern-using-a-lookahead`, `-a-backreference`) and compiles in it at publishing; `required` names
   only properties the object has (`-requiring-a-field-it-does-not-have`); and the operator accepts each schema id and
   version for its provider before a request with it is shown to anyone
   (`answered-information-request-naming-a-schema-the-operator-has-not-accepted`).
8. **A pause id is one pause** (`check_pause_arrival`): a lifted pause id never pauses again, even when its old pause
   arrives after the lift (`pauses-in-arrival-order-a-lifted-pause-arriving-again`), and other content under one
   pause id is refused (`pauses-in-arrival-order-one-pause-id-restated-with-another-reason`).

The third round, folded into items 1 and 7 above:

1. **One credit funds one withdrawal, by any kind.** The spent-once check compared the whole funding, so one credit
   named once as `pay_in` and once as `arrival` passed, against `REQ-ORD-23`. It now holds one reserve's one
   per-credit reference as one funding under either kind; an account authorisation stays apart.
2. **Options are shown to a person.** Each enumeration option is held to plain text, as titles and descriptions are.

The fourth round:

1. **An accepted schema is bound to its content.** The operator's acceptance names a schema's id, version and digest:
   the lowercase hex SHA-256 of the RFC 8785 canonical JSON of the declared entry `{about, id, schema, version}`
   (`information_schema_content`), computed by Core from the declaration it holds and never taken from the provider.
   A request is refused when the schema it names no longer digests to the accepted value, whatever the history says
   (`AcceptedUnderOtherContent`;
   `answered-information-request-under-a-schema-dropped-and-redeclared-with-other-fields`). Apart from that, Core
   keeps the digest of every id and version any advertisement of the provider ever declared, dropped ones included,
   for good, a provider that leaves and is admitted again included, and refuses an advertisement that declares one again with other content
   (`check_information_schemas_against_history`: `InformationSchemaChangedUnderItsVersion`).
2. **A confirmed payment that differs from its instructions is named, never lost.** `check_confirmed_payment` holds
   a `confirmed` answer to its instructions and names how it differs: `PaidLate`, `PaidShort`, `PaidOver`,
   `AnotherAsset`, `AnotherEnd`, `OtherInstructions`, `OfAnotherReserve` or `AmountUnreadable`. Such an answer is never
   counted as confirmed; Core records what arrived and raises it to the operator. One unit below and one unit above
   the amount are refused as short and over.
3. **By hand is grade 4 inside the funding check itself.** `check_withdrawal_funding` counts each evidence piece of a
   confirmation checked by hand, or under instructions checked by hand, as grade 4 whatever grade it claims, so a
   by-hand confirmation claiming grade 1 against a floor of 1 is refused with no other check run first
   (`funded-withdrawal-against-a-hand-checked-pay-in-claiming-grade-1-against-a-floor-of-1`).
4. **Arrival and account funding are tied to their order.** `FundingContext` carries what Core holds funds the
   order (`funded_by`: a pay-in, the arrival that opened it, or the holder's account under its authorisation), and
   `check_withdrawal_funds_its_order`, which `check_withdrawal_funding` also runs, refuses a withdrawal naming another
   kind (`AnotherKindThanItsOrder`; an order paid in by instructions is never withdrawn under `account`,
   `funded-withdrawal-for-an-order-an-arrival-opened`), another arrival (`AnotherArrivalThanItsOrder`) or another
   authorisation (`AnotherAuthorisationThanItsOrder`). What the check can't see is Core's, one line each below.
5. **Refused names are matched inside longer names.** `password`, `passwd`, `passcode`, `passphrase`, `pincode`
   (and `pin` with `code`), `cardpin`, `cvv` and `secret` are refused anywhere in a property's name with its
   separators removed; ordinary names such as `shipping_address` and `postcode` pass.
6. **One information request id is one request** (`check_one_information_request`: `RestatedUnderOneId`), as for
   pauses and instructions.
7. **What is sent unasked is owed.** A pause, an information request and a confirmation the reserve sends unasked
   have no inbound path in this contract; the path is Core's, below, and until it lands Core asks.
8. **The conformance suite funds its live withdrawals.** Each names a fresh account funding per transaction, and the
   same one on a repeat; the outside-role probe names one too. The stand-in reserve refuses a live withdrawal
   naming none, finally and moving nothing, only when asked (`refusing_unfunded_withdrawals`): it is opt-in because
   Core's `components/core-orch/src/segments/sign.rs:64` signs withdrawals with none and the simulated fleet runs Core
   against that reserve. Core's first commit makes the refusal the default, with its red test (below). That strict
   reserve passes the whole suite, so the suite funds every live withdrawal it sends.
9. **Every rule has a test that fails without it.** The smaller items: plain text also refuses a bare host name,
   `//`, the `tel:`, `data:`, `sms:` and `file:` schemes, and every character of general category `Cf` or
   `Default_Ignorable_Code_Point` in Unicode 16.0.0 (a written-out table naming that version, each range tested with
   its first and last character), which can hide a host's name (`pay.e`, U+FE0F, `xample`); a host name's dot is
   `.` or the fullwidth full stop U+FF0E, its ending may be in any script, and only the abbreviations `EE.UU`, `p.ej`
   and `P.ej` are exempt as whole words; a numeric address followed by a path or a port is a host too, its groups
   joined by any of the dots a browser reads as `.`, wherever it starts after anything but an ASCII letter or digit,
   a fullwidth digit, or a dot after a digit. Its known limits are in the contract's README: a name after U+3002 or
   U+FF61, the full stops of Chinese and Japanese text (`pay。example` passes), a numeric address alone, an IPv6
   address in brackets, and the other shapes the README lists. A pattern refuses
   conditionals, recursion and subroutine calls (`(?(`, `(?R)`, `(?1)`, `(?&n)`, `(?P>n)`, `(?P=n)`) and `\g`, and
   the compile at publishing catches what the syntactic bar leaves out; a pause's `made_at` that counts is its first
   held statement's.

Further conditions:

- **Privacy.** The payer's personal data goes only to the provider. Rutent keeps a keyed digest of it, never the
  data (`REQ-CPL-11`).
- **Who answered.** The record of an information answer says who gave it, the holder or the operator acting for
  them (`REQ-AUZ-9`).
- **New operations.** The new kinds are operator's questions. No module may declare a call of them, or be called
  with them by another (`DeclaredCallOfAnOperatorsQuestion`; router-api's `call_kind`), so a module can't ask
  another for pay-in instructions, confirm another's pay-in, look at another's node or answer for a holder.

## Defaults, and why

| Cap or limit | Default | Why |
|---|---|---|
| Least time to pay | instructions hold at least 10 minutes from when they were made, and are shown only while 10 minutes are left | It covers a mobile or bank payment typed by hand. With less, late payments would be the common case, and a late payment funds nothing by itself. |
| Pay-in instructions' life | at most 24 hours after they were made | A pay-in is a same-day act. A longer life keeps an account and reference open that a payer may reuse after the order is gone. |
| A method's value | 1 to 1024 characters | It is as long as an account, a phone and reference, an address or a payment link. 1024 is the existing bound of a payer instruction (`PAYER_INSTRUCTION_VALUE_MAX`). |
| "Can a withdrawal be made" | a hint for at most 15 minutes | A reserve's balance and limits change. 15 minutes covers a payer's checkout without letting a stale yes decide anything. |
| Asking after a late confirmation | first at 60 seconds, doubling to a 15-minute cap, at most 16 asks, none later than 24 hours past the instructions' expiry; then the order is raised to the operator | This is bounded and backs off. A late confirmation is still found inside the instructions' life plus a day, and silence never decides. |
| Information schemas per advertisement | at most 8 | A provider needs a few forms. More is a sign of a free-form channel. |
| An information schema | at most 8192 bytes, three objects deep, 32 properties per object, string `maxLength` at most 1024, `pattern` at most 128 characters | These hold any real form, and they are small enough to review and to validate in bounded time. |
| Refused field names | 24 words and 17 phrases (`REFUSED_FIELD_WORDS`, `REFUSED_FIELD_PHRASES`): card data, passwords, one-time codes and keys, in English and Spanish | A closed list is checkable at publishing. It can't be complete, so the operator's acceptance of each schema id and version is the second line. |
| Schemas the operator accepted, per provider | at most 64 ids and versions | Eight declared schemas per advertisement, with room for older versions still answered. |
| An information answer | at most 16384 bytes | Twice the schema's bound. It is a form's answer, never a document upload. |
| An information request's life | at most 72 hours | That is time for a holder to answer over a weekend, and the request still ends. |
| A pause's expected end | at most 30 days ahead | It is informative only. Further ahead, it says nothing useful. |
| An observation | at most 3 fields from the closed list, and one reference; at most one per provider and node every 30 seconds, at most 120 an hour, with a 10-second timeout | Health and display need no more. The caps keep a provider's node from being polled into a load or a side channel. |
| The answer's digest key | 32 bytes, fresh per request | This is HMAC-SHA-256's own key size. Being per request, two answers of one document number never share a digest. |

## What the contract leaves to Core

The next pull request, Core's, carries:

- the log entries for instructions, confirmations, pauses, information answers (digest only) and observations;
- the pay-in's spent mark, taken atomically with the withdrawal;
- the bounded polling fallback and the observation's rate caps;
- the information answer's keyed digest and its key store, with erasure;
- the inbound path for a provider's pause and information request;
- the reader's check of a chain pay-in's transaction;
- the platform's own bar of the new kinds in the cross-module call rule
  (`components/prov/src/proxy/calls.rs`), beside the contract's, and naming the funding on every live withdrawal Core
  signs (`components/core-orch/src/segments/sign.rs:64`, which sends none today): conditions of Core's first commit,
  before any other part of it;
- the order Core holds for each withdrawal's transaction, whether the reserve's node is public, and the tuple's floor,
  which `check_withdrawal_funding` takes (`FundingContext`), and the reader's sight of the movement before the
  withdrawal;
- holding each pay-in confirmation against every one it holds (`check_one_pay_in`), and each pause against every
  pause and lift of that provider (`check_pause_arrival`);
- one credit, one order, across kinds (`REQ-ORD-23`): a credit confirmed as a pay-in never opens an order as an
  arrival, and a credit that opened an order as an arrival is never confirmed as a pay-in of another;
- raising a rejected pay-in to the operator with its amount, and showing instructions only while
  `instructions_may_be_shown`;
- compiling every declared pattern, at publishing, in the linear-time matcher that checks answers, and the operator's
  setting of the schemas it accepts per provider;
- the keyed digest as the only digest of an information answer's operation, in the log, the transport and receipts,
  and a retry after a restart that asks the holder again;
- the digest of every information schema id and version a provider ever declared, dropped ones included, kept for
  good, across the provider's leaving and admission again too, and held against each new advertisement (`check_information_schemas_against_history`), and the operator's
  acceptance bound to that digest (`SchemaDigest`);
- holding each information request against every one it holds of that provider (`check_one_information_request`);
- recording what arrived, and raising it, for a `confirmed` answer that differs from its instructions
  (`check_confirmed_payment`);
- what `check_withdrawal_funds_its_order` can't see, one line each: that the `funded_by` it gives is the funding the
  order was opened or paid in under, read from Core's own record and never from the withdrawal; that the arrival it
  names opened that order and no other; that the account authorisation it names was granted by that order's holder,
  for that order, and is still in force; and that an order paid in by instructions has a confirmed pay-in before any
  withdrawal for it is signed.

Core's change carries a test per line above that fails without it.

## Sources

The second round asked that each new row's sources be checked against `PRODUCT.md`, fixed where a better one exists,
and marked unverified where none does yet.

| Row | Sources | Status |
|---|---|---|
| `REQ-CAT-24` | `PS-125`, `PS-86` | Fixed: the first round cited `PS-82`, which is about joining the catalogue. `PS-125` (a provider marked ineligible while temporarily unavailable) and `PS-86` (a provider that stops advertising is routed around) fit. The pause as the provider's own signed statement is the owner's ruling of 2026-12-24, which has no `PS-*` row yet: unverified. |
| `REQ-CAT-25` | `PS-30`, `THR-113` | Verified for the privacy part: privacy is each provider's own (`PS-30`), and no one keeps a payer's details who needn't (`THR-113`). The ask itself is the ruling: unverified. |
| `REQ-CAT-26` | `PS-138`, `PS-148` | Fixed: `THR-126` is replaced by `PS-148` (the operator's list of public nodes, read before use). `PS-138` holds "never evidence". The observation itself is the ruling: unverified. |
| `REQ-ORD-44` | `PS-137`, `PS-114` | `PS-137` is the rule this narrows ("anything before a reserve withdrawing is not our matter"), and `PS-114` the operator or reserve filling an order's details. The pay-in instructions themselves are the ruling: unverified. |
| `REQ-ORD-45` | `PS-138`, `PS-147`, `THR-126` | Fixed: `PS-137` is replaced by `PS-147` (best evidence, graded, a floor per tuple). Verified. |
| `REQ-ORD-46` | `PS-19`, `THR-3`, `PS-137` | Verified: a transaction is uniquely identified (`PS-19`), a late result is no second request (`THR-3`), and the route starts at a proven withdrawal (`PS-137`). |

## Before

> | `REQ-ORD-40` | The first segment is the withdrawal. A route MUST start when the reserve proves that withdrawal completed, and that proof settles the first segment. Before that, no value has moved: if the withdrawal fails, the reserve cancels it, the order is cancelled and notified under `REQ-ORD-20`, with no effect on further providers beyond a failed commitment. What happens before a reserve withdraws, and what the reserve then bears, are outside rutent. For a route handed on under `REQ-ORD-43`, the holding account's own record proves the withdrawal; at a private node, that's its publisher's word, labelled as such. | `PS-137`, `PS-167`, `PS-168` | Test: a failed withdrawal cancels the order and calls no later provider. |

`REQ-CAT-24`, `REQ-CAT-25`, `REQ-CAT-26`, `REQ-ORD-44`, `REQ-ORD-45` and `REQ-ORD-46` are new.

## After

> | `REQ-ORD-40` | The first segment is the withdrawal. A route MUST start when the reserve proves that withdrawal completed, and that proof settles the first segment. Before that, no value has moved: if the withdrawal fails, the reserve cancels it, the order is cancelled and notified under `REQ-ORD-20`, with no effect on further providers beyond a failed commitment. What happens before a reserve withdraws, and what the reserve then bears, are outside rutent, except a pay-in's instructions and its confirmation (`REQ-ORD-44`, `REQ-ORD-45`). For a route handed on under `REQ-ORD-43`, the holding account's own record proves the withdrawal; at a private node, that's its publisher's word, labelled as such. Where the order is paid in at that reserve (`REQ-ORD-44`), the withdrawal spends its confirmed pay-in (`REQ-ORD-46`), and a pay-in reversed before the withdrawal is as a failed withdrawal: nothing is withdrawn and the order is cancelled. | `PS-137`, `PS-167`, `PS-168` | Test: a failed withdrawal cancels the order and calls no later provider; so does a pay-in reversed before its withdrawal. |

> | `REQ-CAT-24` | A provider MAY report a pause: it stops taking new work, names its reason by class only, and MAY give an expected end, which is informative only and at most 30 days ahead. Only the provider MAY report its own pause, and only its own signed lift of that pause lifts it; an operator's restriction (`REQ-CAT-1`) is separate, and only the operator lifts it. Core MUST NOT send new work to a paused provider. A pause MUST NOT move value or cancel anything, and neither does its lift: work already accepted, a withdrawal included, runs to its outcome. After a lift, Core MUST check the provider again before it sends new work. A lifted pause's identifier MUST NOT pause the provider again, even where that pause arrives after its lift. One identifier is one pause: the same pause repeated whole is a repeat, and other content under its identifier MUST be refused. | `PS-125`, `PS-86` | Test: a paused provider gets no new work and its accepted work still settles; a lift by anyone else is refused; a lifted pause arriving late pauses nothing; a pause restated under its identifier is refused. |

> | `REQ-CAT-25` | A provider MAY ask for more information about an order or a holder, only with a JSON Schema its advertisement declares, by identifier and version, about orders or about holders, and only once the operator has accepted that identifier and version for that provider, bound to a digest of the schema's content that Core computes over a defined canonical form, never one the provider gives: until then, and whenever the schema no longer matches that digest, no request with it is shown to anyone. A declared schema is untrusted: it MUST be in a closed subset of JSON Schema, with no reference of any kind and no recursion, and with bounded depth, size, string lengths and pattern lengths. Every pattern MUST compile, at publishing, in the linear-time matcher that checks answers, and MUST use nothing that matcher can't run. `required` MUST name only properties the schema has. Its title, descriptions and options MUST be shown as plain text only, and MUST hold no link and no markup. A schema MUST NOT ask for card data, a password, a one-time code or a key: a closed list of refused field names and phrases, matched inside longer names too, holds this, and the operator's acceptance catches the rest. One identifier and version is one schema for good: Core keeps the digest of every one a provider ever declared, dropped ones included, for good: a provider that leaves and is admitted again starts from that history, never a clean slate. Core refuses one declared again with other content. One request identifier is one request. The request fixes the schema's version, expires within a bounded time (72 hours by default), and carries no document of its own. The answer MUST validate against that schema at that version and is bounded in size. It travels to the provider alone, inside the operator's signed operation. rutent MUST hold no stored copy of it, and no plain digest of it or of that operation, in its log, its transport or its receipts: the only digest ever kept of that operation is keyed for that request, with its key held outside the log and destroyed on erasure. A retry after a restart MUST ask the holder again, never read a saved copy. The record MUST say who answered (`REQ-AUZ-9`). An answer, a payer's word that they paid included, is never value (`REQ-ORD-45`). | `PS-30`, `THR-113` | Test: a schema outside the subset, with a link or markup in its title, a description or an option, asking a refused field, with a pattern the matcher can't run, or requiring an unknown property is refused at publishing; a refused phrase inside a longer name is refused and an ordinary name passes; a request under a schema the operator hasn't accepted, or under a schema dropped and declared again with other content, is shown to no one; other content under one request identifier is refused; an answer that fails its schema is refused; scan the log, transport and receipts for the answer and for any plain digest of it. |

> | `REQ-CAT-26` | The operator MAY observe the state of an outer node that its provider exposes, through a closed list of fields (its height, how fresh the provider's sight of it is, and the status of one known reference), never through a free-form query. An observation MUST carry no address, credential or amount, and MUST be capped in rate, size and time (by default one per provider and node every 30 seconds, at most 120 an hour, with a 10-second timeout). What it says is its provider's word, for display and health: it MUST NOT enter any decision, and it is never evidence of value. | `PS-138`, `PS-148` | Test: a free-form or unbounded observation is refused; inspection: no decision reads an observation. |

> | `REQ-ORD-44` | Where a payer pays an order in at a reserve, the reserve MUST first give its signed instructions for that pay-in: the order, the outer and inner nodes, the asset, the exact amount, the method, how the reserve checks it, and an expiry within a bounded time (24 hours by default) and no sooner than the least time to pay (10 minutes by default). The method MUST name only the receiving side, never the payer's own details (`REQ-CPL-11`). Instructions are bound to their identifier and to the key that signed them: a change after they are shown to the payer MUST be new instructions under a new identifier, never an edit. Core MUST NOT show a payer instructions with less than the least time to pay left, and asks the reserve for new ones instead. Instructions move nothing and are no evidence that anyone paid. | `PS-137`, `PS-114` | Test: two instructions of one identifier that differ are refused; instructions holding less than the least time to pay are refused, and none are shown with less than it left; instructions past their expiry fund nothing. |

> | `REQ-ORD-45` | Only the reserve's own signed confirmation that a pay-in arrived, tied to its instructions, MAY count as the pay-in's value. A payer's or the operator's word that someone paid is a claim, recorded as one, and never value. A confirmation MUST state the same method and check as its instructions, and MUST be graded and recorded under `REQ-ORD-39`; it counts only at or above the tuple's floor. The reserve is an interested party, so where independent evidence exists its statement alone MUST NOT count. Whether it exists follows from the reserve's outer node, not from the method the confirmation states: on a public network (`REQ-CAT-22`; a node no list declares private counts as public), the confirmation MUST name its movement's transaction and its position in it, counts only once a reader has seen that movement, and MUST NOT count where it was checked by hand. Elsewhere, a confirmation checked by hand is the reserve's bare word, grade 4 whatever grade it claims, and counts only where the tuple's floor admits grade 4. One payment backs one pay-in: one set of instructions has one pay-in at most, one pay-in identifier is one confirmation for good, and one public movement, by its transaction and position, backs one pay-in at most. A payment that arrives after the instructions expired, or of another amount, short or over, MUST be rejected as such, naming the amount that arrived, and raised to the operator: it funds nothing by itself, and MUST NOT be reported as not confirmed. A confirmation of a payment that arrived late, short or over, or of another asset or between other ends, MUST NOT be accepted as confirmed and MUST NOT be lost: Core records what arrived, names how it differs, and raises it to the operator. Instructions that expired with nothing paid are rejected as expired, naming no amount. Silence MUST NOT confirm or reject a pay-in: where Core asks after a late confirmation, it asks a bounded number of times, with backoff, and then raises the order to the operator. A pay-in reversed after its confirmation and before a withdrawal spent it funds nothing, and the order is cancelled (`REQ-ORD-40`); once a withdrawal spent it, `REQ-ORD-30` holds. | `PS-138`, `PS-147`, `THR-126` | Test: a payer's claim settles nothing; a confirmation that changes its instructions' method or check is refused; a pay-in on a public network no reader has seen, or checked by hand, settles nothing; one checked by hand counts only under a floor of grade 4; a second pay-in of one payment is refused; a late, short or over payment reaches the operator with its amount and funds nothing; a confirmation of a late, short (one unit below) or over (one unit above) payment, or of another asset or end, is never counted as confirmed and is named by how it differs; one checked by hand claiming grade 1 is refused under a floor of 1; asking stops at its bound and raises the operator. |

> | `REQ-ORD-46` | A live withdrawal MUST name exactly one funding it rests on, by kind: the confirmed pay-in it spends, for a paid-in order (`REQ-ORD-44`); the arrival that opened its order (`REQ-ORD-13`); or the authorisation of the holder's own account at the reserve (`REQ-AUZ-3`). A withdrawal naming none, or two, MUST be refused. A pay-in's identifier is the reserve's per-credit reference (`REQ-ORD-23`), the same one an arrival notice of that credit carries as its transaction, so one credit is one funding whether a withdrawal names it as a pay-in or as an arrival; an account authorisation is no credit, and stands apart. Each funding funds one withdrawal at most, and the reserve MUST take it atomically with the withdrawal, whether a retry or another order asks again. A pay-in a withdrawal spends MUST be of the same reserve, asset and amount, under instructions for the order Core holds for the withdrawal's transaction; a pay-in of another order MUST be refused. A withdrawal MUST name only the funding of its order, as Core records how the order was opened or paid in: an order paid in under instructions only a pay-in, never the holder's account; an order an arrival opened only that arrival; a withdrawal from the holder's account only the authorisation that holder granted for it. Whether a withdrawal can be made is only a hint, with an expiry (15 minutes by default); only the withdrawal decides, and it checks everything again. A withdrawal request carries a stable transaction (`INV-8`): a lost answer MUST lead to a status question by that transaction (`REQ-ORD-1`), never to a second request. | `PS-19`, `THR-3`, `PS-137` | Test: a withdrawal naming no funding, two, an unconfirmed pay-in or another order's pay-in is refused; two withdrawals of one funding, of any kind, move value once, and so do two of one credit named once as a pay-in and once as an arrival; a withdrawal naming another kind of funding than its order's, another arrival or another authorisation is refused; the conformance suite names a fresh funding on each live withdrawal and the same on a repeat, so a reserve that refuses an unfunded one passes it, and such a reserve refuses an unfunded one. |

## Why

The owner ruled the five needs above. This amendment states them as requirements, with the conditions that keep each
one from becoming a way to move or claim value:

- the reserve's word as the only confirmation, bounded by evidence;
- one pay-in spent once;
- a pause that moves nothing;
- a schema that is untrusted and closed;
- an observation that decides nothing.

It narrows one sentence of `REQ-ORD-40`: a pay-in's instructions and confirmation are now inside rutent. How the
reserve receives the money stays outside.

## How it was applied

The owner ruled the design, and the security review of the contract that states it passed at `0cf22759`. The rows
went into `SPEC.md` beside that contract, so the review read them with the types, fixtures and tests that cite them.
PR #733 merged both into `m4` as `b5b70fc0`. The status moved to applied in the pull request after it, not in #733
itself as first planned, with point 9 brought up to the rules the review passed.
