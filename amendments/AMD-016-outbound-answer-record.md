# AMD-016: an outbound call's record names what the destination answered

| Field | Value |
|---|---|
| id | `AMD-016` |
| date | 2026-12-14 |
| changes | `REQ-MDL-8`, `REQ-MDL-11` |
| status | applied |
| source | `T-031-11` (the module's outside part handed what a destination answered, and given state of its own); `contracts/module-interface/CHANGELOG.md:10-24`; `components/prov/src/egress/layer.rs:305-313`; `components/prov/src/module/platform.rs:2152`, `:2187` |

## Before

> | `REQ-MDL-8` | The outside part MUST perform only operations the provider's interface declares, for an identified transaction. Every outbound call MUST be recorded with destination, version and transaction. | … |

> | `REQ-MDL-11` | CPU, memory, outbound calls, state and pending work MUST be limited per module and per provider, and a limit being hit MUST leave the transaction in a known state. | … |

## After

> | `REQ-MDL-8` | The outside part MUST perform only operations the provider's interface declares, for an identified transaction. Every outbound call MUST be recorded with destination, version and transaction, and with what the destination answered, recorded so that it can later be matched to the answer received, but holding no part of the answer's body. Each write to a module's own state MUST be recorded the same way, with whether it landed, holding no part of its key or its value. | … |

> | `REQ-MDL-11` | CPU, memory, outbound calls, state and pending work MUST be limited per module and per provider, and a limit being hit MUST leave the transaction in a known state. A module MUST declare the largest answer it takes from each destination and the most state it keeps; an answer past its bound MUST be refused, and recorded as refused after it reached the destination. | … |

Verification columns unchanged.

## Why

Since module-interface 7.0.0 a module's outside part is handed what a destination answered and keeps state of its own.
Each destination declares `response_cap_bytes` (no default), the part declares its state bound, and the outbound call
record carries `response` (status, size, digest) and `state_writes` (key digest, size, version, outcome). The bodies
and values never enter the record, so `REQ-AUD-6` holds. Which fields carry the answer (status, size, a digest)
are the contract's, not the requirement's: `SPEC.md` states what, never how. This adds to what is recorded and bounded and weakens
nothing, so it is applied.
