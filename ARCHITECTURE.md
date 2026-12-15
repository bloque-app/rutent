---
name: rutent architecture
status: accepted by the owner on 2026-11-06 (decision-form item accept-sad), ending STEP-2. Digests SPEC.md v0.4.1 (accepted 2026-11-05); SPEC.md v0.4.2 (2026-11-23) adds no identifier. Produced under Narthex STEP-2 (REQ-CHN-8 to REQ-CHN-10, REQ-CHN-12); every ADR it links to is accepted.
date: 2026-11-06
updated: 2026-12-15 (§5.1: what `M4` built for production, checked against the code at `m4` `2af2f52f`: the core host and its tick, carrying out a permitted effect, the operator transport and the operator's CA, the deployment topology, the reader host and the Kreivo reader, the stuck-order calls, holding accounts and balance checks; §7 allocates `REQ-MOD-5`; §10 lists ADR-0015 to ADR-0020 and the amendments of 2026-12-15; §11, known tensions; after the compliance review of 14 Dec 2026, finding D6); 2026-11-26 (§2, §3 and §5: each public network's reader is a reader service, a separate process reached over mTLS and listed by a decided catalogue change, ADR-0007 as amended on the owner's finding of 2026-11-25 and his form answers of 2026-11-26); 2026-11-23 (§6's threat-model revisit, as re-checked by F-025's T-025-04, on the owner's item recheck-amendments of 2026-11-18)
---

# rutent — Software Architecture Document

This SAD covers the five areas `REQ-CHN-8` requires (components; interfaces and contracts; data model; deployment
view; security architecture), allocates every requirement to a component, names each component's build mode
(`REQ-CHN-10`), and revisits the threat model against this design (`REQ-CHN-7`). Every architecture decision it
assumes is an ADR in `adr/`, each linked to its decision-form item (`REQ-CHN-9`); where Pablo has not yet ruled, the
ADR is "Proposed" and this SAD is provisional wherever that ADR is load-bearing.

`SPEC.md` decides; this document proposes how to build what it requires, and is itself subject to Pablo's
acceptance before `STEP-3` construction starts on anything it describes.

## 0. What this SAD does not re-decide

`SPEC.md`'s settled architecture is a given, not a choice: three standalone libraries (router, state machine,
provider system) bound by a core (`REQ-MOD-1`); four provider roles (reserve, exchange, ramp, verifier); the
router's `(node, asset)` multigraph with amount-dependent, path-order-dependent edge cost (`REQ-QTE-12`); no
rollback, only recalculation and provider-side reversal; a holding account at every node where value rests between
segments; a notice on every state change; dry-runs that change nothing at a provider; scheduling left to the
integrator. This document builds components, interfaces, data and deployment around those givens.

## 1. Context and external actors

```mermaid
flowchart LR
  authn["AuthN provider<br/>(identity only)"]
  integ["Integrator"]
  oper["Operator"]
  pub["Publisher"]
  rutent["rutent"]
  subgraph grant["Under the operator's grant"]
    res["Reserves"]
    exr["Exchanges and ramps"]
    ver["Verifiers"]
  end
  checker["Checker<br/>(appointed by the operator)"]
  reg["Regulator<br/>(with permission)"]

  authn -- "who is calling" --> rutent
  integ -- "orders, destinations" --> rutent
  rutent -- "a notice per state change" --> integ
  oper -- "grants, policy, stuck-order rulings" --> rutent
  pub -- "signed modules" --> rutent
  rutent -- "segment calls" --> res
  rutent -- "segment calls" --> exr
  rutent -- "judgement requests" --> ver
  checker -- "checks history is unchanged" --> rutent
  reg -- "reads the audit trail" --> rutent

  classDef system fill:#1f3a5f,stroke:#1f3a5f,color:#ffffff
  class rutent system
```

| Actor | Relationship with rutent | Spec |
|---|---|---|
| AuthN provider | Says who is calling; rutent's own policy still decides each action | `REQ-OPS-4`, `REQ-AUZ-1`, `AC-25` |
| Integrator | Files orders, registers destinations before quoting, consumes notices instead of polling | `REQ-ORD-20`, `INTEGRATORS.md` |
| Operator | Grants entry, sets policy and ceilings, posts routes, resolves and bears stuck orders | `REQ-AUZ-2`, `REQ-CAT-2`, `REQ-ORD-8` |
| Publisher | Publishes a provider's module with a signed assertion; Bloque's own team until `DEF-4` | `REQ-MDL-1`, `REQ-MDL-15` |
| Reserves, exchanges and ramps | Providers in the catalogue, under the operator's grant; each segment call is policy-gated | `REQ-CAT-2`, `REQ-AUZ-1` |
| Verifiers | Providers that answer judgements about a person and a class; move no value | `REQ-CPL-1`, `REQ-CPL-10` |
| Checker | Appointed by the operator, outside it; checks that history hasn't changed | `OBL-4`, `REQ-AUZ-7`, `INV-6` |
| Regulator | Reads the audit trail through an identified, recorded permission | `REQ-AUD-12`, `REQ-AUZ-7` |

rutent authenticates nobody itself beyond what an external authN provider establishes (`REQ-AUZ-1`); it never
holds customer value (`INV-5`); it is deployed and operated standalone, decoupled from any integrating platform
(`REQ-OPS-4`). The integrator owns destination registration before quoting, all scheduling/mandates, and reacting
to notices rather than polling (`INTEGRATORS.md`). The appointed checker and any permitted regulator are read-only
external actors, not components of rutent.

## 2. Components

Three outer libraries, each usable standalone with no dependency on the others or on Core (`REQ-MOD-1`), each
fully documenting its public contract (`REQ-MOD-2`, `NFR-7`), and a core that reaches each only through that
contract (`REQ-MOD-3`). No component depends on a specific provider (`REQ-MOD-4`).

| Component | What it does | Standalone? |
|---|---|---|
| `CMP-ROUTER` | Reads the catalogue's advertised tuples, finds routes and splits for a customer's objective, under a hop limit, evaluated at the actual amount and direction (`REQ-QTE-11/12`) | Yes — pure function of (request, catalogue snapshot) |
| `CMP-STM` | One current state per order and segment; changes only on a recorded input; replay-deterministic (`REQ-STM-1/3`) | Yes — host-agnostic transition library (ADR-0002) |
| `CMP-PROV` | The provider catalogue, module admission/runtime/sandbox, the credential proxy (ADR-0004: shared while every provider is the operator's own, per-provider before an outside one joins), and the holding-account modules at public nodes (`REQ-CAT-23`) | Yes |
| `CMP-CORE-ORCH` | Binds the three: order/segment orchestration, decision-record capture (`REQ-AUD-4`), notice emission (`REQ-ORD-20`) | No — this is Core's binding logic |
| `CMP-CORE-AUTHZ` | The policy and authorization engine: every value-moving/route-posting/catalogue-changing action passes it (`REQ-AUZ-1`); judgements are a policy input, never the decision (`REQ-CPL-3`) | No |
| `CMP-CORE-AUDIT` | The authenticated log, checkpoints (ADR-0005), and the `REQ-AUD-15` holding-account balance check (reading `CMP-PROV`'s holding-account data) | No |
| `CMP-EVIDENCE` | A read-only, per-public-node checker, deliberately apart from any provider's module: grades/validates segment evidence (ADR-0007) and replays a private node's recorded inner segments against its public exit (ADR-0005/0007). It reads each public network through that network's reader service: a separate process of the operator's own, run by its standalone reader host (one process, deployable as one ECS task, each reader its own child process behind the host's egress allow-list), reached over mTLS under the operator's CA, and never linked into Core (ADR-0007 as amended) | Yes, as a standalone checking service; not one of the three `REQ-MOD-1` libraries, since it is neither reused-elsewhere-shaped nor bound into Core's order logic |

`CMP-CORE-ORCH`, `CMP-CORE-AUTHZ` and `CMP-CORE-AUDIT` are Core's own internal decomposition (ADR-0001) — `SPEC.md`
requires Core to bind the three outer libraries but says nothing about Core's own shape. Naming these three now is
what makes allocating `REQ-AUD-*`, `REQ-AUZ-*` and the cross-cutting slice of `REQ-ORD-*` to *a* component
(`REQ-CHN-8`) meaningful rather than a single catch-all "Core" bucket.

## 3. Interfaces and contracts

- **Provider role contract** (`REQ-CAT-8/9/21`): one common interface, four roles. Reserve: withdrawals, deposits,
  balance verification. Exchange: conversions, detailed quotes. Ramp: transfers, fees. Verifier: judgements only.
  A module may take internal steps but can't change the route or step outside its advertised role.
- **Module interface split** (`REQ-MDL-15/16`, ADR-0003): a sandboxed part and an outside part. The sandboxed part
  never sees secret plaintext (`REQ-MDL-6`); the outside part reaches only declared destinations (`REQ-MDL-7`) and
  performs only interface-declared operations for an identified transaction (`REQ-MDL-8`). The interface is fixed
  across module versions (`REQ-MDL-19`).
- **Router API**: `route(request, catalogueSnapshot, policyBounds) → {candidates, chosen, decisionRecord}`, a pure
  function (ADR-0006); the decision record alone must let a changed objective re-derive the choice, no provider
  call needed (`AC-2`, `REQ-AUD-4`).
  **Core may call `CMP-ROUTER` more than once per order** — at acceptance and at every recalculation (`REQ-ORD-4`,
  `REQ-ORD-22`) — each call producing its own decision record, chained to the order's history.
- **State machine API**: `transition(state, recordedInput) → newState`, replay-deterministic (`REQ-STM-3`, `NFR-4`);
  a chosen route enters only as a recorded input, never computed inside the state machine (`R26`).
- **`CMP-EVIDENCE`'s interface**: read-only per-network checks (finality, reorg handling, movement-to-segment
  matching) and a replay call (recorded inner segments vs. a public exit). Called by `CMP-CORE-ORCH`/`CMP-CORE-AUDIT`,
  never by a provider module checking itself (ADR-0007).
  Core reads each public network through `PublicRecords`, its own seam. An adapter serves it over mTLS, asking that
  network's reader service three questions (`network_rules`, `movement_status`, `movement_of`, the `reader` contract).
  Each answer is signed with the reader's key. Before it reads the answer, Core checks the host's certificate against
  the operator's CA and the host's listed name (never a pinned leaf certificate), the signature against the reader's
  listed key, the random request id it drew, and the deadline on its own clock. Only Core asks, and a reader's answer
  enters the state machine only through the `evidence` entry Core records, so the link needs no sequencer. A public network is listed by a catalogue change that policy decides, naming
  the network's identity, the reader's endpoint, identity and version, and the trust rule: a light client for a
  Substrate network, at least two agreeing answers from a preset RPC pool for an EVM network. At start-up Core checks
  each listed reader, and a network whose reader is unreachable or fails the check doesn't start and isn't listed.
  Each question is asked once per pass, and the answer is never cached past the pass. An answer Core couldn't get or
  check is "unreadable": the segment waits, and Core neither confirms it nor grades it down. Each `evidence` entry
  names the reader and the version that read it (ADR-0007 as amended, `REQ-AUD-4`).
- **Notice contract** (`REQ-ORD-20`): authenticated, safe to receive twice or out of order, current state always
  pullable on demand. Integrators are told to act on notices, not poll (`INTEGRATORS.md`).
- **Credential/destination contract** (ADR-0004): a narrow resolve-by-name-at-call-time interface; destination
  allow-lists checked by name and connected address, re-checked on redirect.

## 4. Data model

Primary records, each with its owning component:

| Record | Holds | Owner |
|---|---|---|
| Order / segment state | Current state, history pointer (`REQ-STM-1/2`) | `CMP-CORE-ORCH` (via `CMP-STM`) |
| Route decision record | Request, every candidate + drop reason, each input's age/origin, objective, policy+module versions (`REQ-AUD-4`) | `CMP-CORE-ORCH`, produced by `CMP-ROUTER` |
| Holding account | Balance, the sum held for orders at that node (`REQ-CAT-23`, `INV-1`, `AUD-15`) | `CMP-PROV` (public nodes: a registered module; private nodes: the publisher's record, reached through its outside part) |
| Catalogue entry / grant | Provider identity, role(s), tuples, bands, declared evidence/retry behaviour, expiry (`REQ-CAT-2/11/13`) | `CMP-PROV` |
| Module admission record | Admitted binary + platform build version, signature, capability declaration, version history (`REQ-MDL-1/2/3`) | `CMP-PROV` |
| Credential-proxy declaration | Resolver binding and destination allow-list, keyed by provider even while one proxy serves them all (ADR-0004) | `CMP-PROV` |
| Authenticated log entry | Who, what, when, outcome; party-stated vs. rutent-verified distinguished (`REQ-AUD-1/2`) | `CMP-CORE-AUDIT` |
| Checkpoint | A signed, salted, size-hiding commitment to the log's root, on a fixed schedule (`REQ-AUD-14`, ADR-0005) | `CMP-CORE-AUDIT` |
| Judgement | Maker, subject reference, class, time, validity (`REQ-CPL-1`) | `CMP-CORE-AUTHZ`, presented by the holder, consumed as a policy input |
| Fee record | Per-settled-segment fee captured, attributed to provider or operator, no running balance (`REQ-AUD-11`) | `CMP-CORE-ORCH` |

This table is the data-model skeleton; the full field-level schema for each record is construction detail
(`STEP-3`), not a STEP-2 commitment.

## 5. Deployment view

```mermaid
flowchart LR
  subgraph dep["Operator's deployment, standalone"]
    rutent["rutent<br/>core, router, state machine"]
    store[("Durable store<br/>host contract")]
    log[("Authenticated log<br/>and checkpoints")]
    evid["Evidence checker"]
    compiler["Admitting compiler<br/>isolated"]
    prov["Provider process<br/>one per provider"]
    proxy["Credential proxy<br/>shared in v0"]
    vault[("Secret store<br/>buckets by role")]
  end
  endpoints["Provider endpoints"]
  public["Public records"]

  rutent -- "transitions" --> store
  rutent -- "entries" --> log
  rutent -- "segment calls" --> prov
  compiler -- "machine code" --> prov
  prov -- "resolve by name" --> proxy
  proxy --> vault
  prov -- "declared destinations" --> endpoints
  evid -- "reads" --> public
  evid -- "graded evidence" --> rutent

  classDef system fill:#1f3a5f,stroke:#1f3a5f,color:#ffffff
  class rutent system
```

Read with the bullets below: the durable store's runtime is VOS, as the whole runtime on three replicas (ADR-0002 as
amended by `EXP-1`); the module format is Wasm components on Wasmtime (ADR-0003 as amended by `EXP-2`); the shared proxy is v0's, per-provider proxies come before v1 (ADR-0004); the log is kept
apart from the execution store (ADR-0005); the evidence checker is operator-run, apart from provider modules
(ADR-0007).

- **Standalone operation** (`REQ-OPS-4`): one deployment, no higher-order platform; humans and agents share one
  contract (`REQ-OPS-5`).
- **Process boundary** (ADR-0003, firm regardless of module format): one OS process per provider. A module's
  outside part and sandboxed part are split within that process; the compiler that admits a module's binary runs
  in its own isolation, since it parses hostile input.
- **Durable-store / host contract** (ADR-0002): `CMP-STM` is written against a host-agnostic contract — an
  interface for durable transition storage and recorded-input delivery — so the execution environment can be
  replaced without losing in-flight orders (`REQ-OPS-3`). Which concrete runtime implements that contract was
  left to a milestone-1 experiment (Pablo, 2026-11-06, decision form item `runtime-host-seam`). `EXP-1` chose
  VOS: `CMP-STM` runs as a VOS program on three replicas, at a pinned and mirrored `vos-core` commit, with the
  purpose-built store as the ruled fallback (Pablo, 2026-11-08, `exp1-adopt-runtime`; ADR-0002 as amended). Its
  costs were measured on one host only; `F-033` measures them again over a network (`G-42`).
- **`CMP-EVIDENCE`'s placement**: operator-run, apart from provider modules. Requiring an *outside* party to run it
  would conflict with `REQ-OPS-4`'s independent-operation requirement, so it is explicitly operator-run — weaker
  than third-party verification, and stated as such in §6. Its reader for each public network is the operator's own
  reader service, deployed apart from the core host: readers may share one ECS task, each its own child process of the
  reader host, reaching only the RPC endpoints or peers it declares through the host's egress. A reader is not a VOS
  host extension: the pinned VOS line has none, and the older line's run inside the daemon and reach only `Local` roots,
  not `CMP-STM`'s Raft space (ADR-0007 as amended).
- **Module lifecycle**: adding, upgrading or removing one provider's module must not reload the service or
  interrupt others (`REQ-MDL-13`, `NFR-2/3`); upgrades are staged and observable with rollback (`REQ-MDL-4`,
  ADR-0014).

### 5.1 What `M4` built for production (checked against the code at `m4` `2af2f52f`)

The design above was accepted before `M4`. `M4` takes it to a production deployment (`F-030`, `F-031`), and the
owner's `m4-*` rulings in `PLAN.md` §1 decide its shape. This section records what is built, each part with its plan
rows and its code. Where the code and a plan row differ, it says what the code does.

#### The core host: one process for Core

- **What it is.** `rutent-core-host` (`components/core-host/`) is Core in production, one binary, one process. It
  holds `CMP-CORE-ORCH`, `CMP-CORE-AUTHZ` and `CMP-CORE-AUDIT` and wires their ports to the deployment: the
  platform with its jail and credential proxy, the state machine's VOS client, the log and checkpoint stores, the
  evidence store, the reader adapter, the notices channel, the clock and the policy engine (`T-030-01`,
  `PLAN.md:1047`). It is the only crate that joins the three core crates (§2's "binds the three", enforced by the
  boundary check, ADR-0001's amendment).
- **One thread holds Core.** Operator calls and the schedule's ticks run one at a time, on that thread, in the order
  they came (`components/core-host/src/transport/mod.rs:9-11`, `components/core-host/src/timer.rs:4-16`).
- **The tick** (`T-030-04`, `PLAN.md:1050`). The core host is the one caller of Core's schedule. A timer fires every
  period, the setting `tick.period_ms` (`components/core-host/src/settings.rs:683-695`, 1 s in the example). A
  period of 0, or one longer than the shortest job's cadence, is refused at start-up
  (`components/core-host/src/timer.rs:85-100`). Ticks never overlap; a late tick runs once, with no burst.
- **The tick's job order** is `Job::ALL` (`components/core-orch/src/schedule/mod.rs:130-149`), seventeen jobs in
  this order: take late answers; land what settled at a public node in its holding account; write the measure
  records; compare adjacent reports; close completed orders; check holding accounts; read the publishers' records of
  their private nodes; ask again about each segment still unknown; watch each followed part and declare one stuck when
  its time is over; report what a provider's kept answer says of a stuck move; end waits past their lifetime; surface
  pairs a restart dropped; send the notices the log's changes call for; issue the checkpoints due; refresh the prices
  (`PriceRefresh`); ask again of each network whose reader failed its start-up check (`ReaderRecheck`); and **last,
  Core's order run** (`Run`): hand-ons, each started order's parts, begun segments carried on, failed parts
  recalculated. The price refresh comes before the run because recalculation quotes from the prices, and the reader
  re-check because the run routes only through networks that are listed (`schedule/mod.rs:144-147`). Each job's
  cadence is an operator setting; the holding check, the publishers' records and the price refresh default to an
  hour, every other job to every tick (`schedule/mod.rs:180-189`). The module's own summary at
  `schedule/mod.rs:1-40` groups these into nine steps and does not name the price refresh or the reader re-check;
  `Job::ALL` is the order that runs.
- **Journal lines.** The core host writes these lines to its standard error, which its supervisor keeps; the host
  keeps no copy of its own, and what it remembers to avoid repeating a line is in memory, so a restart may write a
  line again:
  - a job's error in a tick: `rutent-core-host: tick N: <job>: <why>` (`timer.rs:530-532`);
  - a segment's grading, written only when new or changed: `rutent-core-host: grading order=… segment=… network=…
    asset=… by=<status|evidence|reversal> outcome=… reason=…` (`timer.rs:133`, `:175-196`, `:536-540`);
  - a reversal a stuck resolution closed unpaid, once per segment (`timer.rs:208`, `:549-559`);
  - signals: a tick past its bound, a hung tick, and failed ticks in a row (`timer.rs:464-466`, `:576-579`,
    `:592-596`), also held for the metrics exporter (`T-033-02`);
  - the reader re-check's notes (`components/core-host/src/ports.rs:403`, `:412`, `:923-935`);
  - an alert when Core asked the platform to carry out an operation its effect does not permit, and nothing was sent
    (`components/core-host/src/platform.rs:556-577`; see "Carrying out a permitted effect" below).
  None of these is the authenticated log: the log (`CMP-CORE-AUDIT`) is the record, and these lines are for the
  operator's monitoring.

#### Carrying out a permitted effect

Core records an effect in the log before anything is sent (`INV-7`), and then asks the platform to hand the
operation to the provider's module. Since `cbe3fe24` (merged in `#670`), the platform checks the operation against
the effect before it asks the module: `carry_out` goes through `carry_out_permitted`, which refuses with "not
permitted, nothing moved" where the effect does not permit the operation, and never reaches the module
(`components/core-orch/src/segments/ports.rs:372-394`, `:419-425`). What is checked (`not_permitted`, `permits`,
`ports.rs:257-370`):

- the effect is one that carries an operation out: a segment's move (withdrawal, deposit, transfer or conversion), a
  reversal, or a stuck order's delivery (a deposit);
- the provider called is the effect's provider, and so is the provider the operation's statement names;
- the operation's kind is one the effect permits;
- for a stuck order's delivery, the transaction is the one the decide step named.

What is not checked yet: the amount, the asset and the destination, and, for a segment's move or a reversal, that the
operation's statement is the one the permit was decided on. Safety on those still rests on `INV-7`: the effect entry
is logged before anything is sent, so what was permitted is on record. Hardening in progress (Engineer): binding the permit to the operation's statement is open work, not merged
at this commit. A hand-on's own moves do not pass through `carry_out` (`ports.rs:257-260`).

#### Operator calls: the operator transport

- **One contract, over HTTPS with client certificates** (`T-030-03`, `PLAN.md:1049`; `REQ-OPS-5`, `AC-25`). Every
  operator call to the core host goes through the `operator-transport` contract, the ninth contract
  (`contracts/CONTRACTS:10`, `contracts/CHANGELOG.md:101-104`, `T-030-20`), version 1.2.0
  (`contracts/src/operator_transport/mod.rs:19`). A call is `POST /v1/<call>` with a JSON body
  (`contracts/operator-transport/README.md`). A test holds the host's dispatch to the contract's list of calls
  (`components/core-host/tests/operator_transport.rs:74`).
- **The calls** (`components/core-host/src/calls.rs:412-443`): settings and release changes (`set_setting`,
  `promote`, `roll_back`, `change_release`, `admit_release`); the catalogue (`grant`, `advertise`,
  `list_public_network`, `delist_public_network`); stuck orders and unknown outcomes (`decide_stuck`,
  `move_stuck`, `report_stuck_outcome`, `confirm_stuck_outcome`, `decline_stuck_outcome`, `confirm_segment_outcome`);
  orders held since a restore (`release_held`); taking over the providers' state journal (`takeover`); erasure (`erase_statement`); the trail (`grant_permission`, `revoke_permission`,
  `read_trail`); and `read_advertised_versions` for protocol cutovers. The integrator's own calls (`open_session`,
  `open`, `quote`, `accept`, `told`, `accept_linked`) belong to the `intake` contract and go over the same transport,
  in the customer's role (`calls.rs:390-399`, `T-030-15`, `PLAN.md:1061`).
- **Who calls.** The handshake requires a client certificate under the operator's CA (below). The certificate names
  exactly one login, as the URI `urn:rutent:login:<login>` (`components/core-host/src/transport/tls.rs:9-11`). The
  core host maps the login to an actor through its register (`calls.rs:536`), refuses a revoked login, and hands the
  call to Core. The transport authorises nothing: Core's policy decides every call (`REQ-AUZ-1`,
  `transport/mod.rs:3-9`). The revocation list is read on every call, and one that can't be read refuses every call
  (`calls.rs:456`).
- **Bounds.** At most 64 connections, a 10 s handshake deadline, a 60 s wait for Core's answer, and a 1 MiB body
  (`transport/mod.rs:40-50`, `calls.rs:365-390`). Staff use the `rutent-core-call` client
  (`components/core-host/src/transport/client.rs`).
- Decided in ADR-0018.

#### The operator's CA

- **Ruling** `m4-operator-ca` (`PLAN.md:98`): an offline root that the owner holds, and an intermediate whose key is
  in the key store, which issues leaf certificates online.
- **Built.** The core host's settings name the root's certificate and the accepted intermediates, each by the SHA-256
  digest of its certificate (`components/core-host/src/settings.rs:594-605`). A chain through any other intermediate
  fails the handshake, even one the root signed, and so does a leaf the root signed directly
  (`transport/tls.rs:4-8`). Withdrawing an intermediate is taking it off the list, in force at the core host's next
  start. The same CA anchors both directions of the reader link: the reader host holds Core's client certificate to
  it (`components/reader-host/src/link.rs:1-30`, `components/reader-host/src/config.rs:30-33`), and Core holds the
  reader host's certificate to it and to the host's listed name, never a pinned leaf
  (`components/core-orch/src/closing/readers/tls.rs:1-8`).
- **Where the keys live.** No CA key is in this repository. The standalone deployment makes a CA for its run and
  never writes its keys (`deployment/standalone/src/ca.rs:1-9`). Production issuance is in the operator's own
  infrastructure code, and the key ceremony and rotation drill are runbook work (`T-030-12`, `PLAN.md:1058`;
  `T-033-01`, `PLAN.md:1124`; `T-034-03`, `PLAN.md:1144`).
- Decided in ADR-0018.

#### Deployment topology

- **Production, as `T-030-12` specifies it** (`PLAN.md:1058`; ruling `m4-deploy-account`, `PLAN.md:97`). Its
  infrastructure code lives in the operator's private repository, not here, so this paragraph is the plan's, not
  checked against code: EC2 in the existing
  production account, `us-east-2`, keys in Vault. One host for the core host, one host per VOS replica (three), and the
  reader host as a task of its own (`T-030-07`, `PLAN.md:1053`), each from the hardened host image (`T-030-10`,
  `PLAN.md:1056`). The test deployment is the same code in the test account. The reader port is reachable only from
  the core host's network, and the reader port and the transport port both sit behind a TCP pass-through, so TLS is
  never ended in front of rutent. Staff reach hosts through the cloud's session manager, with no open shell port. This
  repository holds what it deploys.
- **The state machine** (`T-030-06`, `PLAN.md:1052`; `DEC-26`): a three-replica Raft space on VOS, at the pinned
  `vos-core` commit. The core host runs the VOS server as its child (`rutent-stm-vos-serve`). Each replica's host
  passes the host check before its node starts. A backup runs at least every 15 minutes (`m4-backup-window`), and ended
  orders' archive rows move to a cold store.
- **The stores** (`T-030-05`, `PLAN.md:1051`): the log, the checkpoints and the evidence store each on a volume of its
  own, encrypted at rest by the hosts' infrastructure. A failed `fsync` stops the core host, so every record is read
  back from disk on reopen.
- **Provider processes**: one per provider, started by the platform for each admitted release, each in the jail of
  ADR-0003 and a cgroup of its own; the host's AppArmor profile lets only the jail's `unshare` make user namespaces
  (`deployment/apparmor/rutent`, `T-030-10`).
- **This repository's deployment code** (`deployment/`, its own Cargo workspace):
  - `standalone/`: `rutent-standalone` starts the release binaries as separate processes on one Linux host (the core
    host with three replicas and a spare, the reader host, a key store, and directories for the checkpoints'
    publication point and off-host copies). This is `REQ-OPS-4`'s demonstration (`T-030-02`, `PLAN.md:1048`;
    `deployment/standalone/README.md:1-25`).
  - `bdd/`: the black-box harness. It drives the deployment only through the operator transport, and can kill and
    restart any process (`deployment/bdd/src/lib.rs:1-10`).
  - `cutover/`: the protocol cutover runner (`T-030-08`, `PLAN.md:1054`; ADR-0019).
  - `networks/`: the public networks each deployment lists (`T-030-11`, `PLAN.md:1057`).
  - `apparmor/`: the host profile above.

```mermaid
flowchart LR
  staff["Operator's staff and agents"]
  integ["Integrator"]
  subgraph prod["Operator's deployment"]
    subgraph corehost["Core host (one process)"]
      core["Core: orchestration, policy, audit"]
      plat["Platform"]
    end
    prov["Provider processes<br/>one per provider, jailed"]
    stm["State machine<br/>three VOS replicas"]
    stores[("Log, checkpoints,<br/>evidence store")]
    rh["Reader host<br/>one child per reader"]
    keys[("Key store")]
  end
  nets["Public networks"]
  endpoints["Provider endpoints"]

  staff -- "operator transport<br/>mTLS, operator's CA" --> core
  integ -- "intake calls<br/>same transport" --> core
  core --> plat
  plat --> prov
  prov -- "declared destinations" --> endpoints
  core -- "transitions" --> stm
  core -- "entries" --> stores
  core -- "reader link<br/>mTLS, signed answers" --> rh
  rh -- "egress allow-list" --> nets
  plat -- "resolve by name" --> keys
  rh -- "statement keys" --> keys

  classDef system fill:#1f3a5f,stroke:#1f3a5f,color:#ffffff
  class core system
```

#### Readers as separate services

- **The reader host** (`components/reader-host/`, `T-030-07`, `PLAN.md:1053`; `DEC-28`, `PLAN.md:150`) is one process,
  deployable as one ECS task, with each reader its own child process (`components/reader-host/src/lib.rs:1-45`). It
  serves the `reader` contract (3.0.0, `contracts/src/reader/mod.rs:43`) to Core over mTLS. It signs each answer with
  that reader's statement key, which it resolves by name and never hands to the reader process. Each reader runs in
  the same jail as a provider's module, has no network of its own, and talks to the host over its standard input and
  output. The host does the reader's network calls itself, through its egress allow-list
  (`components/reader-host/src/egress.rs:1-30`): an EVM network's reader asks a preset pool of RPC endpoints and needs
  a quorum agreeing on the fields it reads (`T-031-03`, `T-031-10`); a light client reaches peers by protocol and port,
  with a connection cap, on public addresses only. The reader host holds no log handle and no reach into Core's
  stores.
- **The Kreivo reader** (`readers/kreivo/`, `T-031-02`, `PLAN.md:1085`) is its own Cargo workspace with its own lock
  file, outside the root workspace, so the core crates never link it (`readers/kreivo/Cargo.toml:54`). It is a binary
  the reader host starts, it links the `smoldot-light` light client (ruling `smoldot-licence`, `PLAN.md:90`), and its
  only channel is the host's link (`readers/kreivo/src/link.rs:1-10`). It follows the chain's finalised head, from a
  pinned genesis and checkpoint (`readers/kreivo/src/client.rs:21`, `:190`; `readers/kreivo/specs/`); answering only
  once the relay chain has finalised a block is what `T-031-02` requires; its `RUNBOOK` covers runtime upgrades and the weekly
  checkpoint re-pin.
- **How Core reads** is §3's `CMP-EVIDENCE` bullet, unchanged: the three questions, signed answers, the host's
  certificate held to the operator's CA and its listed name, and an unreadable answer leaves the segment waiting. The
  `ReaderRecheck` job asks again of a network whose reader failed its start-up check (above).

#### Stuck orders: the calls

The decide and move steps of ADR-0011 are built, and two later rules sit on them: confirming a segment's outcome, and
handing an order on (`AMD-010`, `AMD-011`).

- **Decide** (`decide_stuck`, permission `DecideStuck`) names the outcome and the evidence relied on. The decider must
  not be, or reach, any party of the order, and the order must have an acceptance in the log
  (`components/core-authz/src/stuck/mod.rs:486`, `:509`). The decision names who moves the value: a holder the order
  involves, or the holding account's provider from the register of holding accounts.
- **Move** (`move_stuck`, permission `MoveStuck`) carries out the decision. The decider and the mover must state the
  operator's role and be the operator's by the register.
- **Report, then confirm or decline.** The mover reports what the provider answered (`report_stuck_outcome`; only the
  move's own mover may). A second actor confirms it (`confirm_stuck_outcome`, permission `ConfirmOutcome`) or declines
  it (`decline_stuck_outcome`, `DeclineOutcome`). The confirmer must cite a permitted report of the same move, order
  and outcome, must be a different actor from the reporter, must not be the customer, and must not be the holder's
  desk (`stuck/mod.rs:586`, `:603-650`). `confirm_segment_outcome` confirms an unknown outcome of a segment the same
  way (`REQ-AUZ-4`, `AMD-010`; `calls.rs:27`).
- **Two actors, compared by their chains.** `one_actor` (`components/core-authz/src/stuck/mod.rs:445-458`) counts
  two logins as one actor when they are one login or one party, when either's chain of accountable parties reaches
  the other's party, or when their chains meet anywhere below the operator's own party. Only actors whose chains meet
  at the operator's party itself are two (`OBL-2`, `AMD-005`). ADR-0011's amendment records this.
- **Hand-on** is not a call of its own. It is a resolution of the decide step, `Resolution::HandOn`
  (`contracts/src/core_internal/types.rs:1327-1356`): the value is handed on to a linked order that starts from the
  holding account where it sits, with the original customer as requester (`REQ-ORD-13`, `REQ-ORD-43`). The customer
  accepts the linked order through `accept_linked` (`AMD-011`), and Core's order run starts it (`Job::Run`).

#### Holding accounts

- **The register.** The core host's settings list the holding accounts, each with its node, provider and asset; an
  account at a public node is opened again from them as the host starts (`components/core-host/src/holding.rs:1-4`). At a public node the wallet is a provider module
  (`components/prov/src/holding/wallet.rs`); a hand-on's start is in `wallet/handed_on.rs`.
- **The check** (`REQ-AUD-15`, `INV-1`). The `HoldingCheck` job reads each balance as a decided, recorded effect
  (`components/core-orch/src/segments/balances.rs:53-155`) and compares it with what Core's segments rest there, and
  at a public node with the wallet's own record (`components/core-audit/src/compare/holding.rs:75-100`). A failed
  account is retried alone after 300 s. Only the direction of a difference (short or over) enters the log, never the
  amount; the balance itself is held in memory for the tick and is not logged (`REQ-AUD-6`,
  `compare/holding.rs:75-76`). The evidence store is the one place a reading is kept, outside the log, as
  `REQ-AUD-6` allows; the scenario suite's scan checks that it is there and nowhere else (ADR-0020).
- **Whose word.** A reading is labelled as checked, as the publisher's word, or as the reserve's word
  (`contracts/src/core_internal/types.rs:1888-1896`). A holding account a reserve owns and declares is held, pending
  the owner's ruling (`AMD-019`); the code for it is built (`compare/holding.rs:76-82`).

#### Balance checks

The per-account bound on balance checks (`REQ-CAT-3`) is built (`T-012-04`, `PLAN.md:466`), though ADR-0013 said
its allowance was not: `CheckBound` and the per-account count (`components/prov/src/catalogue/balance.rs:22-27`,
`:147-157`, `:339-350`), set from the core host's settings (`components/core-host/src/settings.rs:737-747`). Checks
for the holder's own order don't count. The count and the check log are kept in memory in the catalogue: a restart
resets them, and the log they form is the catalogue's own, not the authenticated log. Separately, each question Core
signs and sends to a provider in a routing round is appended to the authenticated log
(`components/core-orch/src/rounds/mod.rs:1189-1201`). ADR-0013's amendment records this.

## 6. Security architecture

- **AuthN external, authZ internal** (`REQ-AUZ-1`): external authentication says who is calling and nothing more;
  every value-moving, route-posting or catalogue-changing action passes `CMP-CORE-AUTHZ`'s own decision, with no
  bypass path (ADR-0015). In production, the operator transport's client certificate names a login and nothing more
  (ADR-0018).
- **Module sandboxing and secrets** (`REQ-MDL-6/7/8/9`, ADR-0003/0004): sandboxed part never sees secret plaintext;
  outside part reaches only declared destinations; a compromised module's reach is bounded and stated.
- **Data classification**: carried from `SPEC.md` §8's five-level table (Secret/Restricted/Confidential/
  Internal/Public) unchanged — this SAD adds no new data categories.
- **Operator obligations vs. rutent's own guarantees** (`oss-ledger-2`): `GUA-*` is what this design must make
  true in code; `OBL-*` is what the operator must additionally do (hold narrow credentials, appoint a checker,
  check providers' reversal capacity, set ceilings, honour local disclosure/erasure rules) and is **not** allocated
  to any `CMP-*` below — it binds the deploying operator, not this architecture.

### Threat-model revisit (`REQ-CHN-7`)

`SPEC.md` §8's threat model is written abstraction-agnostic to implementation; five areas become concrete only
once a component's design is chosen, and each is re-checked here against this SAD's proposed design rather than
left as a narrative mitigation. A sixth row, `THR-57`'s name-resolution part, was added at `F-025`'s re-check
(`T-025-04`, applied on the owner's item `recheck-amendments`, 2026-11-18):

| Threat area | Concrete design here | Status after this design |
|---|---|---|
| `THR-85` (sandbox escape), `THR-18` (build tampering) | ADR-0003 as amended by `EXP-2`: Wasm components on Wasmtime 48.0.9, an LTS release, are the one admitted format. Each provider's module runs in its own OS process. That process is the PID-1 child of `unshare`, in new user, network, IPC, UTS, mount and PID namespaces. Before it reads any input it sets `no_new_privs`, pivots into an empty read-only root, drops every capability, applies Landlock with no rule, and installs a seccomp allow-list for x86_64 only. Inherited descriptors are closed before `exec` and again in the jail. The admitting compiler is a fresh process per admission, in the same jail, with 8 GiB of address space and 60 CPU seconds. It refuses precompiled code, and a provider loads only machine code whose digest matches its artefact's | **Narrowed; the residual stays accepted (`R72`).** An escape from Wasmtime lands in one provider's jailed process, with no network, no file, no other process, no signal to one and no inherited descriptor. Each of the jail's layers is probed alone on Linux, against a control without it, and the release build holds no way to turn one off (`T-025-02`, `jail-probes` runs `44242098797` and `44243240737`). The runtime is pinned to 48.0.9, read against every advisory published to 2026-11-17: none names it, and the six that named 48.0.8 were not reachable with the engine's configuration (`T-025-01`, `T-025-06`). A provider's process that stops answering is killed at the operation's deadline, and the outside part's fuel is one budget per operation. Going further needs a second flaw, in the kernel, reached through the allowed calls. Not closed: unknown flaws and hardware side channels as a class. Spectre settings are Wasmtime's defaults (`G-09`), no fuzzer-made binary was admitted (`B-09`), the seccomp allow-list was written from reading and not pruned from a trace, and the UTS namespace stops nothing alone (depth only). On Ubuntu 24.04 the jail needs an operator setting, an operator obligation (`F-033`). `THR-18`: each part's machine code is digested at admission and checked before load (`B-10`); it was identical across two compiler processes and re-derived on an AMD EPYC 9V74 and an EPYC 7763 (`B-11`, `G-04`) and, at 48.0.9, on a GenuineIntel CPU against an AuthenticAMD reference (`T-025-06`, `rederive` job `134247456427`). Re-checked at `F-025` (`T-025-04`). |
| `THR-132`/`THR-130` (checkpoint integrity/traffic analysis) | ADR-0005: fixed-tick, salted, size-hiding commitment; no raw tree size published | **Narrowed, and built (`F-022`)**: a checkpoint is fixed-length, salted and holds no size, so `AC-37`'s bar is met by construction and shown by test, not by policy. `THR-132` stays detect-only. Residual: a party's receipt names the log's size when it was issued, so a party that asks twice learns how much the log grew between (accepted for v0, `F-022`); a checkpoint still only proves the log is self-consistent, never that recorded segments happened (`THR-131`, unchanged, accepted). |
| `THR-10`/`THR-135`/`THR-136` (route-computation tampering, split-gaming) | ADR-0006: router is a pure, replayable function of (request, snapshot); decision record is self-contained | **`THR-10` and `THR-136` detect-only, `THR-135` bounds, as `SPEC.md` states each; no new mitigation.** The record is replayable and ties break on the lowest candidate id; `v0` sends an order as one part; ceilings per provider and publisher drop a candidate over them. Bulk measures exist and orchestration calls them when a segment ends (`T-020-31`); the production assembly owns calling them (`F-030`), and a failure is not measured against the market's direction, since no part holds a market figure in `M3`. Accepted residual, not a gap this SAD closes. |
| `THR-79`/`THR-80`/`THR-86` (module egress, credential over-scope, cross-module calls) | ADR-0004: one OS process per provider with caller-scoped secret lookups, a shared credential proxy while every provider is the operator's own (per-provider before an outside one joins), deny-by-default destination allow-list, declared cross-module calls only when the route names them (`REQ-MDL-21`) | **Narrowed, with an accepted concentration risk**: a compromised module can't reach another provider's secrets (a lookup is scoped to the caller's declared operation, and a module reaches only a provider its route names, `REQ-MDL-21`), but one exploit of the shared proxy reaches all of them (`THR-79`'s unbounded case), accepted by `credential-proxy-scope` while the roster is the operator's own; Pablo's mitigation is vault buckets separated by process role. A scan of a full simulated run finds no planted credential, signing key or module state in the host's journal, Core's log, the evidence shelf or three VOS replicas' files, and finds each when one is let in (`T-025-03`, `stm-vos.yml` runs `44316784467` and `44308204207` at `3d9b6a45`). It does not scan production's proxy records (`F-030` re-runs it) or a value encoded another way; balances are `T-024-20`'s (`balance-scan-coverage`). `THR-80` is unchanged (`OBL-1`). Residual either way: misuse at an allowed host, or data leaving in a request to one. |
| `THR-2`/`THR-66`/`THR-67` (operator/role-overlap compromise) | None — `SPEC.md` already accepts these under `R119` | **Unchanged.** `SPEC.md` accepts these under `R119`; `M2` and `M3` add no control that narrows them (ADR-0011's separation of duties for stuck orders requires two actors where one rogue one sufficed, and a compromised operator account defeats it). |
| `THR-57` (resource abuse, work that never ends), the name-resolution part | `REQ-MDL-11`: every network step waits at most until the operation's deadline; the lookup through the system resolver runs on a thread of its own and is given up at the deadline (`T-014-05`), at most 4 per provider | **Bounded, with a residual**: `getaddrinfo` takes no timeout, so an abandoned lookup's thread lives until the resolver returns. One provider's hung resolver uses its own four; after them its lookups are refused until one ends. Accepted (`name-lookup-threads`, 2026-11-18). |

No threat in this pass turned up a *new*, previously-unlisted threat; where a concrete choice narrows a `SPEC.md`
threat's "detect-only" ending into an actual closed gap, that is noted above and should be reflected as an
amendment to `SPEC.md` §8's Coverage table once the owner rules on the relevant ADR — never as a direct edit to
`SPEC.md` itself. `EXP-2` closed with `DEC-27`, and `F-025` re-ran this table on 2026-11-18 (`T-025-04`);
no threat in the pass was new.

## 7. Requirement, invariant, NFR and guarantee allocation

Allocated by component. Every `REQ-*`, `INV-*`, `NFR-*` and `GUA-*` identifier in `SPEC.md` v0.4.2 (which adds none to v0.4.1) appears exactly
once below (`REQ-AUZ-10` and `REQ-MDL`'s family have no withdrawn numbers in the current text — `REQ-AUZ-10` is
the one withdrawal in the whole document, confirmed directly against `SPEC.md`, not taken from an earlier digest).
`OBL-*` is listed separately in §6 as operator-side, not allocated to a component.

**`CMP-ROUTER`**: `REQ-QTE-1` to `REQ-QTE-16` (all 16).

**`CMP-STM`**: `REQ-STM-1` to `REQ-STM-8` (all 8).

**`CMP-PROV`**: `REQ-CAT-1` to `REQ-CAT-23` (all 23); `REQ-MDL-1` to `REQ-MDL-21` (all 21); `REQ-MOD-4`.

**`CMP-CORE-ORCH`**: `REQ-MOD-1/2/3`; `REQ-ORD-1` to `REQ-ORD-43` as the default owner, **except** the following,
which are shared with the component named: `ORD-3`/`ORD-11`/`ORD-30` (reversal evidence, shared with `CMP-PROV`
and, for grading, `CMP-EVIDENCE`); `ORD-9` (cross-report comparison → `CMP-CORE-AUDIT`, ADR-0009); `ORD-16`/`ORD-40`/
`ORD-43` (route start/end, holding-account handoff, shared with `CMP-PROV`); `ORD-39`/`ORD-41` (evidence grading
and private-node replay → `CMP-EVIDENCE`, ADR-0007/0005); `ORD-6`/`ORD-7`/`ORD-28`/`ORD-29` (stuck-order detection,
shared with `CMP-CORE-AUTHZ` for resolution, ADR-0011); `ORD-8` (ceilings, shared with `CMP-CORE-AUTHZ`); `ORD-32`
(reserve's-yes gating, shared with `CMP-PROV`); `ORD-37`/`ORD-42` (route/split structure, shared with `CMP-ROUTER`).

**`CMP-CORE-AUTHZ`**: `REQ-AUZ-1` to `REQ-AUZ-9` (`REQ-AUZ-10` withdrawn, `R115`); `REQ-CPL-1` to `REQ-CPL-12` (all
12, except `CPL-7`'s "providers may vouch" half, shared with `CMP-PROV`).

**`CMP-CORE-AUDIT`**: `REQ-AUD-1` to `REQ-AUD-15` (all 15); `ORD-9` (see above).

**`CMP-EVIDENCE`**: `ORD-39`, `ORD-41` (see above) — otherwise not independently named in `SPEC.md`'s requirement
families; it exists to satisfy the evidence-grading intent behind `REQ-ORD-39` and the replay intent behind
`REQ-ORD-41` concretely (ADR-0007).

**Cross-cutting, no single owner** (deployment view and protocol, not component behaviour): `REQ-MOD-5` (the
licence, and each dependency's licence recorded in `licences/RECORD`, added 2026-12-15: it was the one identifier
this list missed); `REQ-OPS-1` to `REQ-OPS-5`; `REQ-PRT-1` to `REQ-PRT-5`; `REQ-EXT-1`/`REQ-EXT-2`; `NFR-1` to `NFR-8`.

**Invariants** (`CMP-CORE-ORCH` + `CMP-CORE-AUDIT` jointly, as the properties their combined design must preserve):
`INV-1` (conservation, `CMP-PROV`'s holding accounts + `CMP-CORE-AUDIT`'s `AUD-15` check); `INV-2` (failed segment
stays at origin, `CMP-PROV`); `INV-3` (per-segment atomicity, `CMP-STM`); `INV-4` (no double-move, `CMP-STM` +
`CMP-CORE-ORCH`); `INV-5` (no custody, `CMP-PROV` + `CMP-CORE-ORCH`); `INV-6` (tamper-evident history, `CMP-CORE-AUDIT`);
`INV-7` (no effect without record, `CMP-CORE-AUDIT`); `INV-8` (idempotent identifiers, `CMP-CORE-ORCH`); `INV-9`
(balance check reveals only sufficiency, `CMP-PROV`); `INV-10` (recalculation never changes destination/to-asset,
`CMP-CORE-ORCH` + `CMP-CORE-AUTHZ`'s `AUZ-3`).

**Guarantees** (`GUA-1` to `GUA-7`): mirror the invariants above one-to-one in component ownership and are not
re-listed separately.

## 8. Build mode per component

All seven components are **code** (`REQ-CHN-10`); no low-code or no-code element is proposed anywhere in this
design. Each component's public contract and spec is identical whatever builds it, per that requirement, even
though nothing here currently builds any of them another way.

## 9. First-milestone contracts and conformance suites (`REQ-CHN-12`, SHOULD)

- Freeze at milestone 1: the module interface split (`REQ-MDL-15/16`), the provider role contract (`REQ-CAT-8/9`),
  the router API, and the state-machine API — these four are what every later provider module and every later
  runtime choice is written against.
- Give a layer with several implementations a shared conformance suite (`ASM-16`): `CMP-PROV`'s module boundary
  (multiple languages, multiple sandbox technologies under evaluation) is exactly this case, and `AC-19/20/21`
  already describe the test shape such a suite should take.

**v0 and v1.** `SPEC.md` defines v1. v0 is a first build ahead of it (Pablo, 2026-11-06, `v0-before-v1`, answered
in chat). What this design already fixes about v0, for the plan to carry:

- No order splitting in v0; it ships in v1 (`R127`, `REQ-QTE-16`). The router's contract and decision record carry
  splits from v0 on, so v1 adds the rule without reshaping the router (ADR-0006).
- Every provider in v0 is operated by Bloque. Before v1, or before the first outside provider if one comes sooner:
  per-provider credential proxies (ADR-0004) and counsel's read on bond custody (ADR-0010).

The rest of v0's scope, and how it splits into milestones, belongs in `PLAN.md`, not here.

## 10. ADR index

| ADR | Decision | Status |
|---|---|---|
| `adr/0001-core-decomposition.md` | Core's internal shape: `CMP-CORE-ORCH`/`CMP-CORE-AUTHZ`/`CMP-CORE-AUDIT`; amended: the dependency rule CI enforces is the boundary check's allow-list | **Accepted** (Pablo, 2026-11-06, `core-decomposition`); amended 2026-12-15 (recorded) |
| `adr/0002-runtime-host-seam.md` | State-machine host contract; amended by `EXP-1`: VOS as the whole runtime, three replicas | **Accepted** (Pablo, 2026-11-06, `runtime-host-seam`); amended (Pablo, 2026-11-08, `exp1-adopt-runtime`) |
| `adr/0003-module-format-sandbox.md` | Process-per-provider boundary; amended by `EXP-2`: Wasm components on Wasmtime, pinned at 48.0.9 | **Accepted** (Pablo, 2026-11-06, `module-sandbox-boundary`); amended (Pablo, 2026-11-07, `exp2-adopt-format`); amended 2026-12-15 (the pin, recorded) |
| `adr/0004-outside-part-credential-proxy.md` | Shared credential proxy now, per-provider before outside providers; resolver interface | **Accepted** (Pablo, 2026-11-06, `credential-proxy-model` and `credential-proxy-scope`) |
| `adr/0005-authenticated-log-checkpoints.md` | Merkle log + salted, size-hiding checkpoints; amended: erasure is ADR-0016's | **Accepted** (Pablo, 2026-11-06, `log-checkpoints-mechanism`); amended 2026-12-15 (recorded) |
| `adr/0006-route-search-quoting.md` | Hop-limited search over a snapshot; simple threshold splitting, in v1 and not v0 | **Accepted** (Pablo, 2026-11-06, `route-search-algorithm` and `v0-before-v1`) |
| `adr/0007-transition-evidence-checker.md` | Four-grade evidence scale; `CMP-EVIDENCE`; amended: each public network's reader is a reader service, reached over mTLS and listed by a decided catalogue change | **Accepted** (Pablo, 2026-11-06, `evidence-grading-checker`); amended (Pablo, in chat, 2026-11-25, the demo's finding 7; form, 2026-11-26, `reader-registration-path` and `reader-answer-trust`) |
| `adr/0008-reversal-confirmation.md` | Origin reserve's own signed statement; amended: not the failed provider's publisher, and the origin reserve's own word counts, labelled | **Accepted** (Pablo, 2026-11-06, `reversal-confirmation-source`); amended 2026-12-15 (to `REQ-ORD-3` and the code) |
| `adr/0009-report-difference-detection.md` | Detection-only comparison, no state/value power | **Accepted** (Pablo, 2026-11-06, `report-difference-detection-scope`) |
| `adr/0010-reversal-backing.md` | Third-party-held bond sized to the per-provider ceiling | **Accepted** (Pablo, 2026-11-06, `reversal-bonding-model`), with a scope note: a reversal guarantee while every provider is Bloque's own (v0); counsel before v1 |
| `adr/0011-stuck-order-dual-approval.md` | Separate decide/move permissions; amended: actors compared by their chains (`OBL-2`) | **Accepted** (Pablo, 2026-11-06, `stuck-order-dual-approval`); amended 2026-12-15 (to `OBL-2` and the code) |
| `adr/0012-judgements-verifiers.md` | Per-provider subject reference; signed judgement token; amended: only the operator joins references, the operator bears a stuck order's loss; deferred to v1 (`DEC-16`) | **Accepted** (Pablo, 2026-11-06, `judgements-verifier-model`); amended 2026-12-15 (to `REQ-CPL-10`, `REQ-CPL-12`) |
| `adr/0013-balance-check-allowance.md` | Platform-kept allowance bucket (low priority, mostly moot post-`R96`), not built; amended: a simpler per-account bound is built (`T-012-04`) | **Accepted** (Pablo, 2026-11-06, `balance-check-allowance-priority`); amended 2026-12-15 (recorded) |
| `adr/0014-staged-rollout-rebuild.md` | Staged traffic share; independent machine-code re-derivation | **Accepted** (Pablo, 2026-11-06, `staged-rollout-rebuild`) |
| `adr/0015-policy-engine-accountable-parties.md` | One policy consultation per action, recorded first; accountable parties and their chains; limits at the party | **Accepted, records built behaviour** (2026-12-15; `F-021`) |
| `adr/0016-erasure.md` | Erasure as a decided action on kept statements; the log never changes | **Accepted, records built behaviour** (2026-12-15; `T-020-37`, `T-020-42`) |
| `adr/0017-notice-authentication.md` | Signed, addressed, sequenced notices; current state on request | **Accepted, records built behaviour** (2026-12-15; `F-023`) |
| `adr/0018-operator-transport-and-ca.md` | Operator calls over mTLS under the operator's CA; a certificate names a login | **Accepted, records built behaviour** (2026-12-15; `m4-operator-ca`, `T-030-03`) |
| `adr/0019-protocol-versions-and-cutovers.md` | Versions in force from one setting; statements judged at the segment's beginning | **Accepted, records built behaviour** (2026-12-15; `T-020-54`, `T-030-08`) |
| `adr/0020-balance-evidence-outside-the-log.md` | A holding account's reading kept only in the evidence store | **Accepted, records built behaviour** (2026-12-15; `holding-balance-evidence`, `T-024-20`) |

ADR-0015 to ADR-0020 were written after the fact: each records a mechanism the code already had at `m4` `2af2f52f`
and that no ADR decided (the compliance review of 14 Dec 2026, §2's gaps). None of them changes behaviour.

## 11. Known tensions

Places where an ADR or the built design and `SPEC.md` pull in different directions, without either being plainly
wrong. Each is **held**: it waits for a ruling, and nothing here changes until one is made. Each names the spec
identifier it touches.

- **ADR-0006's hop limit against `REQ-QTE-14`.** `REQ-QTE-14` (`SPEC.md:165`) requires a route between any two ends
  the catalogue can reach. The router searches under the operator's `max_hops` bound
  (`components/core-host/src/settings.rs:729`, `components/router/src/search.rs:467-468`), so a reachable route
  longer than the bound is never found. ADR-0006 names this risk. Held.
- **ADR-0010's bond against `REQ-CAT-7`.** `REQ-CAT-7` (`SPEC.md:179`) requires a grant to record that the provider
  can pay for its reversals. The grant records a bond and holds the ceiling under it
  (`components/prov/src/catalogue/reversal.rs:4-17`), but while the operator and every provider are one party the bond
  checks nothing (ADR-0010, Consequences), and nothing checks that a custodian holds it. Held.
- **ADR-0002's VOS licence against `REQ-MOD-5`.** `REQ-MOD-5` (`SPEC.md:117`) releases the platform under MIT and
  decides each dependency's licence case by case. The state-machine program links `vos-sdk`, AGPL-3.0-or-later
  (`licences/RECORD:446-447`, held by `components/stm/vos-program/Cargo.lock`, `:703-704`), permitted under `DEC-6`.
  It fits the case-by-case clause; whether the MIT sentence still describes the shipped state machine is held.
- **Threat endings stated differently.** ADR-0005 calls `THR-131` "unchanged and accepted" where `SPEC.md:601` says
  "Mitigated (detects only)" (ADR-0005's amendment says the SPEC's wording governs). ADR-0007 calls `THR-124`
  "unchanged, accepted" (`adr/0007-transition-evidence-checker.md:48-49`) where `SPEC.md:595` says "Mitigated
  (bounds)". Held.
- **The balance-check count resets on restart against `REQ-CAT-3`.** The per-account bound is built, but its count and
  check log are in memory (§5.1, "Balance checks"; ADR-0013's amendment). Held.
- **The permit does not yet bind the operation's statement** (`INV-7`, `REQ-AUZ-1`). §5.1, "Carrying out a
  permitted effect". Hardening in progress (Engineer).
- **The shared credential proxy against `REQ-MDL-6` and `REQ-MDL-9`.** ADR-0004 accepts one proxy for every provider
  while all are the operator's own; `AMD-018` proposes the spec's side. Held.
- **ADR-0008's node with several reserves.** Value returning to a different reserve than the one it left has no
  settlement path (ADR-0008, Consequences; `REQ-ORD-3`). No such node is admitted. Held.
- **`REQ-CAT-5`'s timing link** needs no ADR: `SPEC.md` accepts it as a limit for v0 (the limit of `THR-47`,
  `SPEC.md:746`), and no mechanism is built for it.
