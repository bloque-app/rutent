# AMD-018: the shared credential proxy in v0

| Field | Value |
|---|---|
| id | `AMD-018` |
| date | 2026-12-14 |
| changes | the "Accepted under earlier rulings" table (a new row, limit of `THR-79`) and its introduction; `THR-79` (its ending). `REQ-MDL-6` and `REQ-MDL-9` keep their text. |
| status | awaiting a ruling |
| source | The project's review of 14 Dec 2026, which found the specification never recorded the shared proxy that ADR-0004 adopted, and the decision taken on it: write the v0 limit down, and keep the MUSTs; reserved items `credential-proxy-model` and `credential-proxy-scope` (6 Nov 2026); ADR-0004:44-54, :79; `DEC-9`, `DEC-10` (`PLAN.md:140-141`); the proxy answers a lookup only for the calling process's own provider: `components/prov/src/proxy/shared.rs:133-150` (`judge`: `RequestOfAnotherProvider`, `ReleaseOfAnotherProvider`), described at `components/prov/src/proxy/mod.rs:19-21` |

## Before

> | `REQ-MDL-6` | The sandboxed part MUST NOT see secret plaintext. A provider's secrets MUST be unsealable only by its own outside part. Their use MUST be attributable per transaction, and rotating one MUST take no new release. | `PS-85`, `THR-78` | … |

> | `REQ-MDL-9` | The reach of a compromised module, in either part, MUST be bounded and stated. It MUST NOT be able to read or use another provider's state or secrets. | `PS-20`, `PS-85` | … |

`THR-79`, ending: "Mitigated (bounds): `REQ-MDL-9`, `REQ-MDL-7`"

The accepted-limits table has no row for the shared proxy. Its introduction reads: "Each was ruled on its own item, and
the lead confirmed them together under R119. The last row was accepted by the owner on the decision form on
2026-11-18."

## After (proposed)

`REQ-MDL-6` and `REQ-MDL-9`: unchanged. Their MUSTs stay, and bind in full before any provider the operator doesn't
run is admitted (`DEC-10`).

`THR-79`, ending: "Mitigated (bounds): `REQ-MDL-9`, `REQ-MDL-7`. In v0 one shared credential proxy unseals every
provider's secrets, so a compromise of the proxy itself reaches all of them (accepted for v0 while every provider is
the operator's own, `credential-proxy-scope`; per-provider proxies before any other provider is admitted)."

A new row in "Accepted under earlier rulings":

> | Limit of `THR-79` | `credential-proxy-scope` | In v0 one credential proxy, shared by every provider's outside part, unseals every provider's secrets. It answers each lookup only for the calling process's own provider, so a compromised module still can't read another provider's secrets; a compromise of the proxy itself reaches all of them, against `REQ-MDL-6`'s "only by its own outside part". Bounded to providers the operator runs itself: per-provider proxies replace it, and `REQ-MDL-6` and `REQ-MDL-9` bind in full, before any other provider is admitted (`DEC-10`) |

Introduction: "Each was ruled on its own item, and the lead confirmed them together under R119. The row for `THR-47`
was accepted by the owner on the decision form on 2026-11-18, and the row for `THR-79` on 2026-11-06."

## Why

ADR-0004 chose one shared credential proxy for v0, and the owner accepted that on 6 Nov, while every provider is
Bloque's own (`credential-proxy-scope`); the switch to one proxy per provider is a precondition of admitting the
first provider Bloque doesn't operate (`DEC-10`, `M5`). `SPEC.md` never followed: `REQ-MDL-6` still says a secret is
unsealable only by its provider's own outside part, `THR-79` still claims "Mitigated (bounds)", and the accepted
limits have no row. So the specification overstated what v0 gives. This doesn't weaken the requirements silently: it states the v0 limit where accepted limits live and keeps the MUST for the moment it matters.

It waits awaiting a ruling because it records an accepted risk against a MUST, which the owner and lead should see in
`SPEC.md`'s own words before it is applied.

## Recommendation

Apply both parts as written: (a) the accepted-limits row and `THR-79`'s ending now, and (b) `REQ-MDL-6` and
`REQ-MDL-9` unchanged, binding before any outside provider through `DEC-10`'s gate. Plan the tasks of `F-051`, the
per-provider credential proxies (`PLAN.md`; no `T-051-*` task exists yet), so the gate has work behind it.
