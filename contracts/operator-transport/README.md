# The operator transport contract

Every call of the core host's authenticated transport that is not an order's (`T-030-20`, the milestone reviewer's
addition of 2026-12-07): the operator's, a regulator's or a checker's, and the provider's own two (`grant` and
`advertise` by the operator's login). Each is a JSON body sent as `POST /v1/<call>` (`T-030-03`). The contract is the
ninth, versioned under `DEC-4` from 1.0.0 on its own. The six order calls are `intake`'s and are only named in the
catalogue.

Rust: `contracts/src/operator_transport/` (`rutent_contracts::operator_transport`): the catalogue, parsed.

## The artefacts

| Artefact | What it holds |
|---|---|
| `schemas/requests.schema.json` (`urn:rutent:operator-transport:requests`) | The body of each call, one definition in `$defs` for each shape of body. |
| `schemas/answer.schema.json` (`urn:rutent:operator-transport:answer`) | What a call answers: `done`, `not_done`, `withheld` or `refused`. |
| `catalogue.json` | Each call: its request definition, the permission Core's policy checks for it, the Core entry point that carries it out, what its `done` answer holds, and notes. |
| `fixtures/valid/<call>.json`, `fixtures/invalid/*.json` | `{"call": ..., "body": ...}`: a body each call takes, and bodies it refuses, each by one change. |

## What every call shares

A body names the `role` its caller acts in and the call's own fields, and never names the caller: the transport takes
the caller from its certificate. Every body refuses an unknown field. Before any entry point, in order:

- **400**: the body is not a JSON object, names no role the caller acts in, or is not the call's (an unknown or missing
  field); or the request's head is malformed.
- **403**: the login is revoked, or the register of actors does not list it in the role the body names. `admit_release`
  and `advertise` add their own, below.
- **404**: no such call.
- **405**: the request is not a POST: every call is a POST.
- **411**: the request has no content length.
- **413**: the body is larger than the transport reads: 1 MiB, and for `admit_release` a larger cap of its own.
- **431**: the request's head is larger than the transport reads.
- **503**: the host stopped, the revocation list can't be read or recorded, a refusal can't be recorded, or a read
  (`read_trail`, `read_advertised_versions`) can't be recorded. `admit_release` adds its own.

Two calls have a gate of their own, held before a byte of the body is read:

- **`admit_release`**: **403** where the login is not one the register lists for `change:admit_release`, and **503**
  where another admission is in flight (one at a time).
- **`advertise`**: **403** unless the caller acts in the operator's role and the register lists its login for
  `change:grant`; **429** past ten calls in a minute from one login. Each call keeps up to a mebibyte in the evidence
  store and appends a permanent entry before the advertisement is checked, so it is neither open to any registered login
  nor unbounded (`C-M2`).

Then Core's own entry point asks policy for every action. A call is answered **200** with `{"done": ...}` where the
entry point carried it out and `{"not_done": why}` where it did not, policy's refusal among the reasons; a read not
handed to its reader is `{"withheld": {}}`, the same whatever the reason. Beside those two gates, the transport itself
checks no permission: who may do what is policy's, and the permission column below is what policy asks.

## The calls

| Call | Request | Permission | Entry point |
|---|---|---|---|
| `set_setting` | `set_setting` | Setting(<kind of the setting>) | `Settings::set` |
| `promote` | `of_version` | Change(Promote) | `Segments::promote` |
| `roll_back` | `of_version` | Change(RollBack) | `Segments::roll_back` |
| `change_release` | `change_release` | Change(<AcceptModule | WithdrawRelease | RevokeRelease | DeclareExploited | MarkStale | ConfirmReleases>) | `Segments::change_release` |
| `decide_stuck` | `decide_stuck` | DecideStuck | `stuck::decide_stuck` |
| `move_stuck` | `move_stuck` | MoveStuck | `stuck::move_stuck` |
| `report_stuck_outcome` | `report_stuck_outcome` | MoveStuck (the move's own mover) | `stuck::report_stuck_outcome` |
| `confirm_stuck_outcome` | `settle_stuck_outcome` | ConfirmOutcome | `stuck::confirm_stuck_outcome` |
| `confirm_segment_outcome` | `confirm_segment_outcome` | ConfirmOutcome | `schedule::confirm_reported_outcome` |
| `decline_segment_outcome` | `decline_segment_outcome` | DeclineOutcome | `schedule::decline_reported_outcome` |
| `decline_stuck_outcome` | `settle_stuck_outcome` | DeclineOutcome | `stuck::decline_stuck_outcome` |
| `erase_statement` | `erase_statement` | EraseStatement (and EraseOverridingCitations where a later entry cites the statement) | `erasure::erase_statement` |
| `release_held` | `release_held` | ReleaseHeld | `restored::release_held` |
| `takeover` | `takeover` | Takeover | `takeover::take_over` |
| `grant_permission` | `permission_change` | GrantRead | `policy's grant_permission` |
| `revoke_permission` | `permission_change` | RevokeRead | `policy's revoke_permission` |
| `read_trail` | `read_trail` | the read permission named, or none | `trail::hand_trail` |
| `read_advertised_versions` | `read_advertised_versions` | ReadAdvertisedVersions | `policy's check_read, then the catalogue` |
| `list_public_network` | `change_network` | Change(ListPublicNetwork) | `closing::readers::listing::change_public_network` |
| `delist_public_network` | `change_network` | Change(DelistPublicNetwork) | `closing::readers::listing::change_public_network` |
| `admit_release` | `admit_release` | Change(AdmitRelease) | `the core host's release admission` |
| `grant` | `grant` | Change(Grant) | `settings::grant::grant` |
| `advertise` | `advertise` | Change(Grant), and the operator's role | `settings::listing::advertise` |

`catalogue.json` holds the rest: what each asks beside its permission, what its `done` answer holds, and notes. Two
`done` answers are debug text of the entry point's result, not a shape (`change_release`, `move_stuck`); the three
stuck-outcome calls answer the shape `catalogue.json` gives, and a caller reads nothing from the debug text but that it
was `done`. They change under a version of this contract that gives them a shape.

## Rules, and where each is enforced

| Rule | Schema | Test |
|---|---|---|
| A body names its role and refuses an unknown field, so it never names its caller | `requests.schema.json` (`required`, `additionalProperties`) | `contracts/tests/operator-transport.rs`; the core host answers 400 to a body that names a caller (`components/core-host/tests/operator_transport.rs`) |
| A report states done or failed, never unknown | `requests.schema.json#/$defs/report_stuck_outcome` | both |
| A statement travels as standard base64 | `requests.schema.json` (`pattern`) | both |
| A release change is exactly one of its six kinds | `requests.schema.json#/$defs/change_release` | both |
| Every call the core host dispatches is in the catalogue and every call in the catalogue is dispatched; each valid fixture is taken by its call and each invalid one refused as malformed | `catalogue.json` | `components/core-host/tests/operator_transport.rs` |

## Changing it

A call added to, removed from or changed in `components/core-host/src/calls.rs` changes this contract in the same pull
request: the core host's test fails otherwise, and the contract guard holds every later change to a version and a
changelog bullet. A new call is a minor version; a call removed, or a body or permission changed, is a major.
