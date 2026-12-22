# The intake contract

Core's order intake on the core host's transport (`T-030-15`): the surface an integrator's SDK pins to. An integrator
opens a session, files an order under its own key and follows it through five calls, and hands a stuck order's value on
through a sixth (`accept_linked`, #635), each a JSON body sent as
`POST /v1/<call>` on the core host's authenticated transport (`T-030-03`). The contract is the eighth, versioned under
`DEC-4` from 1.0.0 on its own: it names none of Core's internal types or URNs, so Core's internal contract changes
without moving an integrator. It names provider-role's, router-api's and module-interface's shapes.

Rust: `contracts/src/intake/` (`rutent_contracts::intake`).

## The shapes

| Shape | Schema | Rust |
|---|---|---|
| An `open_session` call | `urn:rutent:intake:open-session-request` | `OpenSessionRequest` |
| What `open_session` is told | `urn:rutent:intake:session-told` | `SessionTold`, `SessionRefusal` |
| An `open` call | `urn:rutent:intake:open-request` | `OpenRequest` |
| A `quote` call | `urn:rutent:intake:quote-request` | `QuoteRequest` |
| An `accept` call | `urn:rutent:intake:accept-request` | `AcceptRequest` |
| A `told` call | `urn:rutent:intake:told-request` | `ToldRequest` |
| What an order call is told | `urn:rutent:intake:told` | `Told`, `Status`, `Wait` |
| Why nothing is told | `urn:rutent:intake:not-told` | `NotTold` |
| An `accept_linked` call | `urn:rutent:intake:accept-linked-request` | `AcceptLinkedRequest`, `LinkedRouteAsked` |
| What `accept_linked` is told | `urn:rutent:intake:linked-told` | `LinkedTold`, `LinkedRefusal`, `LogReceipt` |
| The shared atoms, the quote and its price | `urn:rutent:intake:common` | `Parties`, `Destination`, `RouteAsked`, `Need`, `RefusalClass`, `ShownAs`, `Quote`, `Price`, `SegmentPrice`, `HeldTo`, `ReportedWithin`, `OperatorFee`, `SlowSegment` |

## The calls

No body names its caller. The transport takes the caller from its certificate, as `T-030-03` maps it, and holds every
key under the party the caller acts for: one caller's keys say nothing of another's.

- `open_session` opens, through policy, the session an order names: the caller's id for it, the account, the
  account's holder where it isn't the caller's party (a delegate opens on its holder's account), and the latest it may
  end. It is told `opened`, with when it ends by Core's clock, or `refused`, with policy's class.
- `open` files an order under the caller's own key: its parties, origin reserve, session, destination, the route asked
  for (router-api's endpoints, amount, objective and floor; Core sets the route's request id and round itself), and
  any inputs and needs. The key is required. The same body again under the same key opens nothing and is told the
  first order and its status; another body under it is told `conflicting`, with nothing recorded (`REQ-ORD-19`).
- `quote` shows a quote for the order `open` gave. A repeat may route again and show a new quote; it opens no order.
- `accept` accepts the quote shown, by the digest it was told with, naming the destination's new owner where the order
  waits on its confirmation, and a reserve's hold where the acceptance redeems one (`REQ-QTE-15`). A repeat after a
  lost answer records nothing more and starts the order once.
- `told` asks what became of the order filed under a key, for a caller that lost its answer.
- `accept_linked` (#635) hands the value of a stuck part of the caller's own order on to a linked order, from the
  holding account where the value rests: the original order (`from`), the holding account's provider (`holder`), the
  caller's open session, the linked route (`from`, where the value rests; `to`, the original order's destination node
  and to asset; `objective`), any inputs, and the caller's floor, which is required. Core holds it to its own records
  before anything is routed: the caller the transport authenticated is the original order's requester, in the
  customer's role; the session is one policy opened for that requester, still open; exactly one part of the order
  stands stuck with its value at that holder's account; the route starts there and ends at the original order's end.
  The body names no amount: the linked order's input is exactly the value resting there, from Core's records, and a
  body naming one is refused. Each stuck part has one linked order at most: a second call for the part is told
  `already_linked` with the order it has, before or after Core reopens. Nothing moves on the call: the linked order
  starts once the operators hand the value on to it (`decide_stuck` with a hand-on naming it, then `move_stuck`). It is
  told `accepted` (the linked order, the acceptance, the quote's digest and where the log holds the acceptance),
  `already_linked`, or `refused` with its reason. Where policy permits no authorisation for the linked order, it is
  refused `not_authorised` and Core records nothing of the linked order, so a later call for the part is asked again.
  Once the operators hand the value on, the original order is told `handed_on` naming its `linked_orders`, so a caller
  whose answer was lost still finds the order its value went to.

## The answers

An order call is told a `Told` or a `NotTold`, told apart by their tag. `Told` is `refused`, with no order and its
class, or `exists`, with the order and its status: `outcome_to_come`, `quoted` (the quote, its digest and, where
anything bounds it, until when it is valid), `waiting` (why), `cant_proceed` (its class), `accepted` (the
acceptance), `delivered` (the evidence the arrival rests on, and when the log recorded it) or `stuck` (its class
`over_time` or `dispute`, and, once the operators have settled it, the resolution: where the value went, the
evidence and when; and, where a part's value was handed on and the order is stuck still in another part or was settled
to its origin, the `linked_orders` it went to) or `handed_on` (the `linked_orders` its stuck value went on to, each
followed by its own `told`). An order is told `accepted` until it is delivered, stuck or handed on.

`quoted` and `accepted` may carry `payer_instructions` (provider-role 5.0.0): where a part's withdrawal has the payer
act, the payer instruction its reserve signed (in its yes, while quoted; in its withdrawal's result, once accepted), as
`{part, instruction}`, the instruction provider-role's `payer_instruction` as the reserve signed it. Core takes it from
the reserve's statement, checked, and hands it on unchanged; it never rebuilds it and never reads its value. It is no
part of the quote, so none of its digest. It carries only the per-order instruction the module created, never the
payer's or the payee's own key, name or account. Absent where none is, never present and empty. It is told only
while it holds: never once the part's withdrawal has ended (succeeded or failed), once the part is cancelled or
recalculated, or once its `valid_until` has passed on Core's own clock. Once the reserve says the withdrawal ended
(succeeded, failed, or refused, for good or until a known time), none is told for it again, whatever arrives after. That
holds even where Core doesn't settle on that word: after a success below the evidence floor the order stays `accepted`,
but the payer is told nothing more. A Core that restarts tells it again only from the reserve's kept signed statements,
verified again; where one of them can't be read back or verified, it tells none until the reserve's next answer, and a
word from the reserve after it saying the withdrawal ended still retires it. Of two the reserve signed for a part, the
one made later is told, whatever order they arrived in; of two made at the same time, the one valid until later;
otherwise the one told stays.

**An instruction told while the order is `quoted` is only a preview: the payer doesn't pay until the order is
`accepted`.** Nothing moves on a quote, and the instruction a quote shows may differ from the one the accepted order's
withdrawal hands on.

**A new output variant is breaking.** From release, a new `Status` or `NotTold` tag is a major change: intake holds its
clients to the closed lists, so a strict client rejects a tag it doesn't know, and the contract does not tell clients to
ignore unknown tags. `delivered`, `stuck` and `handed_on` are inside the unreleased 2.0.0 for that reason. `NotTold` says why nothing is told, and nothing after the failing step was recorded: `conflicting`,
`no_such_order`, `not_the_requester`, `read_refused`, `other_actor`, `refused` (its class), `not_the_quote_shown`,
`not_now`, `unofferable`, `hold_not_redeemed`, or `unavailable` (send the same call again).

A quote's digest is Core's. A caller sends it back unchanged in `accept` and never computes it from the JSON it read.

`RefusalClass` and `ShownAs` are intake's own copies of Core's lists, in the same order and spelling, and
`SessionRefusal` is policy's refusal classes copied, with `not_known` of intake's own: policy couldn't decide, so no
session opened. A class Core adds reaches an integrator only under a version of intake's own.

## Rules, and where each is enforced

| Rule | Schema | Rust |
|---|---|---|
| No body names its caller | `additionalProperties: false` | `deny_unknown_fields` |
| An `accept_linked` names no amount, and names its floor | `accept-linked-request`'s `linked_route` (`additionalProperties: false`) and `required` | `LinkedRouteAsked`, `AcceptLinkedRequest` |
| An open names its key, the caller's own | `open-request`'s `required` | `OpenRequest` |
| A key, an order, a party, a session, a need's subject and class are provider-role's identifiers: 1 to 128 of `A-Z a-z 0-9 . _ : -`, starting with a letter or digit. A need's subject and class take the grammar provider-role's judgement names them in | `identifier` | `Id` |
| An input is named by lower-case words joined by `.`, up to 128 characters, and carries 1 to 1024 characters, as provider-role's operations hold an input | `inputs`' `propertyNames` and `additionalProperties` | `OpenRequest::check` (`is_input_name`, `is_input_value`) |
| Inputs, needs and payer instructions are absent where there are none, never present and empty | `minProperties`, `minItems` | `PRESENT_AND_EMPTY` |
| An optional field is absent, never `null` | no `null` type | `some` |
| A destination is at an outer node | provider-role's `outer_node` | `OuterNode` |
| An accept names a digest: `sha-256` and 64 lower-case hexadecimal characters | module-interface's `digest` | `Digest` |
| A quoted status names its quote and its digest; an order told of names its status | `required` | `Status`, `Told` |
| A declared time is at most 2^53 - 1 seconds | provider-role's `safe_integer` | `Price::check` (`SECONDS_RULE`) |
| An index is a `u32`, a count of basis points a `u16` | `index`, `basis_points` | `u32`, `u16` |
| A quote is shown as its price is | none | `Quote::check` (`SHOWN_AS_ITS_PRICE`) |
| A quote delivers what its price says arrives | none | `Quote::check` (`DELIVERS_WHAT_ARRIVES`) |
| A quote told of an order is that order's | none | `Told::check` (`QUOTE_OF_THE_ORDER`) |
| A class, a label, a wait and each tag are from their closed lists | `enum`, `const` | the enums |

Deserialising an `OpenRequest`, a `Quote` or a `Told` runs its `check`. The checks the schema can't state go through
the contracts' rule switch, so a contract test sees each invalid fixture break its one rule alone.

## Fixtures

`fixtures/valid/<shape>-<case>.json` each validate and read back unchanged through Rust; `fixtures/invalid/` each is
one change from a valid fixture, and is refused by the schema and by Rust, save the three the test names that only
Rust refuses (`told-exists-quoted-shown-otherwise-than-its-price`,
`told-exists-quoted-delivering-other-than-its-price-says-arrives` and `told-exists-quoted-with-another-orders-quote`).
`tests/intake.rs` lists each invalid fixture with the valid one it is made from and the refusal that names its rule.
