---
status: Accepted, records built behaviour (2026-12-15). Written after the fact, from the code at `m4` `2af2f52f`; the decisions it records are the owner's ruling `m4-operator-ca` (form, 2026-12-01) and the task rows `T-030-03`, `T-030-12` and `T-030-15`, with the contract `operator-transport` (`T-030-20`).
decision_item: m4-operator-ca
supersedes: none
---

# ADR-0018: The operator transport and the operator's CA

## Context

`REQ-OPS-5` requires humans and agents to use one contract, and `AC-25` requires every action to reach Core through
it with policy deciding. Before `M4`, operator commands were calls into Core's library in the scenario assembly. A
production deployment needs them over a network, authenticated, with no path around policy (`REQ-AUZ-1`). The
reader link (ADR-0007 as amended) already used mTLS "under the operator's CA" without an ADR saying what that CA is.
`M4` built both (`T-030-03`, `PLAN.md:1049`; `T-030-12`, `PLAN.md:1058`; `T-030-15`, `PLAN.md:1061`), and the owner
ruled the CA's shape (`m4-operator-ca`, `PLAN.md:98`).

## Options considered

The plan rows record the choice, not alternatives. The owner chose the CA's shape on the form from an offline root
with an online intermediate; the transport follows the reader link's choice of `rustls` with client certificates,
so one TLS setup serves both.

## Decision (as built)

1. **One contract.** `operator-transport` (`contracts/operator-transport/`; 1.2.0 at
   `contracts/src/operator_transport/mod.rs:19`) lists every operator call. A call is `POST /v1/<call>` with a JSON
   body. A test holds the core host's dispatch to the contract's list
   (`components/core-host/tests/operator_transport.rs:74`). The integrator's `intake` calls go over the same
   transport, in the customer's role (`components/core-host/src/calls.rs:395-399`).
2. **Client certificates name a login, and nothing more.** The handshake requires a client certificate that chains to
   the operator's root through an accepted intermediate, and that names exactly one login as the URI
   `urn:rutent:login:<login>` (`components/core-host/src/transport/tls.rs:4-11`). The core host maps the login to an
   actor through its register, refuses a revoked login, and hands the call to Core, whose policy decides it
   (ADR-0015). The transport authorises nothing (`components/core-host/src/transport/mod.rs:3-9`).
3. **Authenticate first.** Nothing is read from a connection whose handshake failed, so an unauthenticated call never
   reaches an entry point and can't grow the log.
4. **Revocation.** A revocation list is read on every call; a list that can't be read refuses every call
   (`calls.rs:456`). The first refused call per login is recorded in the log, and later ones are counted.
5. **The CA.** An offline root the owner holds, and intermediates whose keys are in the key store, which issue leaf
   certificates online (`m4-operator-ca`). The core host's settings name the root and the accepted intermediates by
   the SHA-256 digest of each certificate (`components/core-host/src/settings.rs:594-605`). A chain through an
   intermediate not on the list fails, even one the root signed, and so does a leaf the root signed directly.
   Withdrawing an intermediate is removing it from the list, in force at the next start.
6. **One CA for both links.** The same root and list anchor the reader link in both directions: the reader host holds
   Core's client certificate to them (`components/reader-host/src/link.rs:1-30`), and Core holds the reader host's
   certificate to them and to its listed name, never a pinned leaf
   (`components/core-orch/src/closing/readers/tls.rs:1-8`).
7. **No CA key in this repository.** The standalone deployment makes a CA for its run and never writes its keys
   (`deployment/standalone/src/ca.rs:1-9`). Production issuance is in the operator's own infrastructure code
   (`T-030-12`), and the key ceremony and rotation drill are runbooks (`T-033-01`, `PLAN.md:1124`).

## Consequences

- Losing the root's key means re-issuing every certificate; that is why the root is offline and the online key is an
  intermediate that can be withdrawn.
- Withdrawing an intermediate takes effect only at the core host's next start. Revoking one login takes effect on its
  next call.
- The transport and reader ports sit behind a TCP pass-through, so TLS ends only at rutent's own processes
  (`T-030-12`).
- A 60 s wait for Core's answer can end with a 503 whose call may still run. A caller must read the result back
  before retrying (`transport/mod.rs:40-50`).
