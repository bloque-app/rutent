# AMD-025: pauses, information requests, observation of outer nodes, and pay-ins a withdrawal spends once

| Field | Value |
|---|---|
| id | `AMD-025` |
| date | 2026-12-24 |
| changes | new `REQ-CAT-24`, `REQ-CAT-25`, `REQ-CAT-26`, `REQ-ORD-44`, `REQ-ORD-45`, `REQ-ORD-46`; changed `REQ-ORD-40` |
| status | applied |
| source | The owner's ruling of 2026-12-24 on the provider contract: a pause for every provider, optional information requests validated against a schema the provider declares, four separate and atomic reserve actions (pay-in instructions, the confirmation of a pay-in, whether a withdrawal can be made, and the withdrawal), a withdrawal only against a confirmed pay-in, and a bounded view of outer nodes. The contract is provider-role 7.0.0 (`contracts/provider-role/CHANGELOG.md`, `contracts/src/provider_role/pay_in.rs`, `pause.rs`, `information.rs`, `observation.rs`), at this pull request's head, on `origin/m4` `21142335` |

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
   4. **The withdrawal.** It names the confirmed pay-in it spends, and the reserve takes that pay-in atomically.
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
an invalid fixture that is refused.

1. **A confirmed pay-in is spent once.**
   - The withdrawal names the pay-in's own id, and the reserve takes it atomically (`REQ-ORD-46`).
   - Two withdrawals can never use one pay-in. A second request under a new transaction is refused, whether it is a
     retry or a second order (`withdrawals-against-one-pay-in-under-two-transactions`). Matching reserve, asset and
     amount isn't enough (`funded-withdrawal-naming-another-pay-in`).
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
   - The answer is never logged. Core's digest of it is HMAC-SHA-256, keyed per request (`REQ-CAT-25`).
8. **Outer-node observation is a closed list of fields,** with no addresses, credentials or amounts
   (`result-observation-carrying-an-amount`, `-naming-an-address`, `-naming-a-credential`).
   - A free-form query is refused (`operation-observation-with-a-free-form-query`), and so is an unbounded field list
     (`operation-observation-asking-every-field-and-more`).
   - What an observation says never enters a decision (`REQ-CAT-26`).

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
| Pay-in instructions' life | at most 24 hours after they were made | A pay-in is a same-day act. A longer life keeps an account and reference open that a payer may reuse after the order is gone. |
| A method's value | 1 to 1024 characters | It is as long as an account, a phone and reference, an address or a payment link. 1024 is the existing bound of a payer instruction (`PAYER_INSTRUCTION_VALUE_MAX`). |
| "Can a withdrawal be made" | a hint for at most 15 minutes | A reserve's balance and limits change. 15 minutes covers a payer's checkout without letting a stale yes decide anything. |
| Asking after a late confirmation | first at 60 seconds, doubling to a 15-minute cap, at most 16 asks, none later than 24 hours past the instructions' expiry; then the order is raised to the operator | This is bounded and backs off. A late confirmation is still found inside the instructions' life plus a day, and silence never decides. |
| Information schemas per advertisement | at most 8 | A provider needs a few forms. More is a sign of a free-form channel. |
| An information schema | at most 8192 bytes, three objects deep, 32 properties per object, string `maxLength` at most 1024, `pattern` at most 128 characters | These hold any real form, and they are small enough to review and to validate in bounded time. |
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
  (`components/prov/src/proxy/calls.rs`), beside the contract's.

## Before

> | `REQ-ORD-40` | The first segment is the withdrawal. A route MUST start when the reserve proves that withdrawal completed, and that proof settles the first segment. Before that, no value has moved: if the withdrawal fails, the reserve cancels it, the order is cancelled and notified under `REQ-ORD-20`, with no effect on further providers beyond a failed commitment. What happens before a reserve withdraws, and what the reserve then bears, are outside rutent. For a route handed on under `REQ-ORD-43`, the holding account's own record proves the withdrawal; at a private node, that's its publisher's word, labelled as such. | `PS-137`, `PS-167`, `PS-168` | Test: a failed withdrawal cancels the order and calls no later provider. |

`REQ-CAT-24`, `REQ-CAT-25`, `REQ-CAT-26`, `REQ-ORD-44`, `REQ-ORD-45` and `REQ-ORD-46` are new.

## After

> | `REQ-ORD-40` | The first segment is the withdrawal. A route MUST start when the reserve proves that withdrawal completed, and that proof settles the first segment. Before that, no value has moved: if the withdrawal fails, the reserve cancels it, the order is cancelled and notified under `REQ-ORD-20`, with no effect on further providers beyond a failed commitment. What happens before a reserve withdraws, and what the reserve then bears, are outside rutent, except a pay-in's instructions and its confirmation (`REQ-ORD-44`, `REQ-ORD-45`). For a route handed on under `REQ-ORD-43`, the holding account's own record proves the withdrawal; at a private node, that's its publisher's word, labelled as such. Where the order is paid in at that reserve (`REQ-ORD-44`), the withdrawal spends its confirmed pay-in (`REQ-ORD-46`), and a pay-in reversed before the withdrawal is as a failed withdrawal: nothing is withdrawn and the order is cancelled. | `PS-137`, `PS-167`, `PS-168` | Test: a failed withdrawal cancels the order and calls no later provider; so does a pay-in reversed before its withdrawal. |

> | `REQ-CAT-24` | A provider MAY report a pause: it stops taking new work, names its reason by class only, and MAY give an expected end, which is informative only and at most 30 days ahead. Only the provider MAY report its own pause, and only its own signed lift of that pause lifts it; an operator's restriction (`REQ-CAT-1`) is separate, and only the operator lifts it. Core MUST NOT send new work to a paused provider. A pause MUST NOT move value or cancel anything, and neither does its lift: work already accepted, a withdrawal included, runs to its outcome. After a lift, Core MUST check the provider again before it sends new work. | `PS-82`, `PS-86` | Test: a paused provider gets no new work and its accepted work still settles; a lift by anyone else is refused. |

> | `REQ-CAT-25` | A provider MAY ask for more information about an order or a holder, only with a JSON Schema its advertisement declares, by identifier and version, about orders or about holders. A declared schema is untrusted: it MUST be in a closed subset of JSON Schema, with no reference of any kind and no recursion, and with bounded depth, size, string lengths and pattern lengths. One identifier and version is one schema for good. The request fixes the schema's version, expires within a bounded time (72 hours by default), and carries no document of its own. The answer MUST validate against that schema at that version and is bounded in size. It goes to the provider alone: rutent's records MUST NOT hold it, only a digest keyed for that request, whose key is held outside the log and destroyed on erasure. The record MUST say who answered (`REQ-AUZ-9`). An answer, a payer's word that they paid included, is never value (`REQ-ORD-45`). | `PS-30`, `THR-113` | Test: a schema outside the subset is refused at publishing; an answer that fails its schema is refused; scan the records for the answer. |

> | `REQ-CAT-26` | The operator MAY observe the state of an outer node that its provider exposes, through a closed list of fields (its height, how fresh the provider's sight of it is, and the status of one known reference), never through a free-form query. An observation MUST carry no address, credential or amount, and MUST be capped in rate, size and time (by default one per provider and node every 30 seconds, at most 120 an hour, with a 10-second timeout). What it says is its provider's word, for display and health: it MUST NOT enter any decision, and it is never evidence of value. | `PS-138`, `THR-126` | Test: a free-form or unbounded observation is refused; inspection: no decision reads an observation. |

> | `REQ-ORD-44` | Where a payer pays an order in at a reserve, the reserve MUST first give its signed instructions for that pay-in: the order, the outer and inner nodes, the asset, the exact amount, the method, and an expiry within a bounded time (24 hours by default). The method MUST name only the receiving side, never the payer's own details (`REQ-CPL-11`). Instructions are bound to their identifier and to the key that signed them: a change after they are shown to the payer MUST be new instructions under a new identifier, never an edit. Instructions move nothing and are no evidence that anyone paid. | `PS-114`, `PS-137` | Test: two instructions of one identifier that differ are refused; instructions past their expiry fund nothing. |

> | `REQ-ORD-45` | Only the reserve's own signed confirmation that a pay-in arrived, tied to its instructions, MAY count as the pay-in's value. A payer's or the operator's word that someone paid is a claim, recorded as one, and never value. A confirmation MUST be graded and recorded under `REQ-ORD-39`, and counts only at or above the tuple's floor. The reserve is an interested party, so where independent evidence exists its statement alone MUST NOT count: a pay-in on a public network counts only once a reader has seen the transaction the confirmation names. A confirmation checked by hand is the reserve's bare word, graded so. Silence MUST NOT confirm or reject a pay-in: where Core asks after a late confirmation, it asks a bounded number of times, with backoff, and then raises the order to the operator. A pay-in reversed after its confirmation and before a withdrawal spent it funds nothing, and the order is cancelled (`REQ-ORD-40`); once a withdrawal spent it, `REQ-ORD-30` holds. | `PS-138`, `THR-126`, `PS-137` | Test: a payer's claim settles nothing; a chain pay-in no reader has seen settles nothing; asking stops at its bound and raises the operator. |

> | `REQ-ORD-46` | A withdrawal for a paid-in order MUST name the confirmed pay-in it spends, of the same reserve, asset and amount, and the reserve MUST take that pay-in atomically with the withdrawal: one confirmed pay-in funds one withdrawal at most, whether a retry or another order asks again. Whether a withdrawal can be made is only a hint, with an expiry (15 minutes by default); only the withdrawal decides, and it checks everything again. A withdrawal request carries a stable transaction (`INV-8`): a lost answer MUST lead to a status question by that transaction (`REQ-ORD-1`), never to a second request. | `PS-19`, `THR-3`, `PS-137` | Test: a withdrawal naming an unconfirmed pay-in is refused; two withdrawals of one pay-in move value once. |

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
