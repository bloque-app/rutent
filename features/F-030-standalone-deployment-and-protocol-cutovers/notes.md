# F-030 notes

Readings taken where `SPEC.md` or `PLAN.md` is silent or ambiguous, recorded per Narthex `REQ-SKL-24`. Each is
reversible; the owner's form overrules any of them.

## T-030-01: the production assembly

### What is wired

`rutent-core-host`, at `components/core-host/`, with one binary, `rutent-core-host <settings file>`. The table in
`src/lib.rs` lists every port and what the host gives it. In short:

- **The log and the checkpoint store** are files. The log's file is locked for as long as the host runs, so a second
  core host on the same log is refused before it opens anything else (`INV-8`). The checkpoints are a file of their own
  (ADR-0005). The evidence store is a directory, bound to the log.
- **The platform** is opened on its file record (`Platform::open`, `T-013-10`), with the production credential proxy
  and egress layer (`ProductionWorld`, `T-014-05`) and the settings' staging and deadline. A record that didn't end
  cleanly holds every provider's releases until the operator confirms them (`T-013-11`): the host reports them
  (`CoreHost::platform_opened`) and never confirms them itself.
- **The proxy's records of use** are lent to the segments and the stuck mover as `ProxyUses`, over the production
  proxy's `take_uses`, never `NoProxy`. Core drains them into the log with the segment's operation or the move they
  came with (`REQ-MDL-8`). Core's rounds, reversals and landings take no records of use (their ports have no `Uses`),
  so a use made in one of their calls waits in the proxy's buffer until the next segment's or mover's drain. Each use
  names its transaction, so nothing is lost, but it isn't drained with its own operation. That is Core's ports, not
  the host's: a fix row of `F-020` if the owner wants every call's uses drained with it.
- **The state machine's host** is the served VOS host (`T-010-05`) or, as ADR-0002's fallback, the purpose-built store.
  It is fed every input the log takes, after each call; the log is the durable record either way. A host that refuses
  an input stalls the feed there: the host keeps why (`CoreHost::feed_stalled`) and writes it to the standard error
  when it starts, so replicas falling behind the log are seen. `T-033-02` makes it a signal.
- **The reader link** is Core's adapter (`T-020-60`) on the settings' CA, chain, key and reader hosts.
- **The notices** go to an outbox file, signed with the notices' own key.
- **The clock** is the system's, one for Core, policy and the log.
- **Policy** is `CMP-CORE-AUTHZ`'s engine, holding the log's one policy handle, over Core's own sources and the
  deployment's registers, which come from the settings.
- **The registers** a production assembly implements (`F-020`'s notes): `DeploymentRegisters` from the settings,
  `LogEntries` and `KeptBytes` over the log and the evidence store, and `FiledOrders` forwarded to `OpenedOrders`. On
  reopen, each filing still waiting for its customer is handed to Core's sources again. The holding register carries
  each account's asset, and each account is opened again from its node, provider and asset.
- **Fresh identifiers** are 128 bits from the operating system's generator (`getrandom`), never a seeded source
  (`T-025-05`'s L1).
- **Core's schedule:** the host implements Core's `Ports` (`src/ports.rs`), so `CoreHost::tick` runs Core's own jobs
  over the host's ports. The timer that calls it is `T-030-04`'s.
- **Checkpoints are stored, not yet published.** The checkpointer stores each due checkpoint, but publishing them is
  `T-030-05`'s (the publication point). Until then the host acknowledges none: `run_due` hands every stored,
  unacknowledged checkpoint out again on each tick, so `T-030-05`'s first publication reaches every one made before it
  (`REQ-AUD-14`, at least once). The tick reports 0 published, and `CoreHost::checkpoints_pending` says how many wait.
- **Seams for `T-030-03`.** `CoreHost::keep_statement` and `CoreHost::state_kept` take a statement in two halves, and
  `CoreHost::fresh_id` draws an identifier from Core's source. Only tests reach them in this row. `state_kept` shapes
  the stated entry as the log's general handle takes one; `T-030-03` replaces it with the path Core's commands take a
  statement by, and the R-DIGEST test then runs over that path.

**R-HANDLES holds as `F-025` records it.** Core's three parts run in this one process. The engine holds the policy
handle, which only the host makes and which isn't `Clone`; orchestration holds the general handle alone. The form item
stands.

**R-DIGEST's condition is met.** `Source::Kept` is answered by Core's own sources (`CoreSources`) from the log's stated
entries. A commitment no stated entry holds gets no yes, even when its bytes are in the evidence store, so a stuck
decision naming it is refused, failing closed (`core_host_answers_source_kept_from_the_logs_stated_entries_and_a_digest_it_lacks_fails_closed`).

### Settings

One JSON file per deployment, read at start-up (`src/settings.rs`; `settings.example.json` is the shipped example and a
test reads it). Every struct refuses a field it doesn't read, at any depth. No setting has a default: a file that leaves
one out is refused, the staging among them. Keys are one file per purpose (operator, log, notices), each refused if
another purpose's key is the same or if the file is readable or writable by group or others. Each role's vault token
file is held to the same mode check (`keys::read_secret`). `T-030-05` moves them to the key store,
resolved by name.

**The staging that replaces `Lifecycle::default()`** (`platform.staging`). The setting is required, so every deployment
states its choice; it may also be `"at_once"`, which puts an accepted upgrade in force once it starts. The example file's values,
and the ones a first deployment takes:

| Setting | Value | Why |
|---|---|---|
| `share_percent` | 10 | ADR-0014's option 4 sends "a small share" of new segments to a new release. One in ten keeps a bad release's reach small and still gives it traffic to judge. It is also `F-013`'s platform default |
| `window_seconds` | 86 400 (one day) | A day covers one full daily traffic cycle, so a release that misbehaves only at some hours is seen before it is put in force |
| `minimum_operations` | 100 | ADR-0014's first consequence: a low-volume provider may see too little traffic in the window. A release is put in force only after it has run at least 100 operations, whatever the time |

The example's values are the platform's defaults on purpose: nothing has been measured yet to choose others. The tests
use other values (25 %, one hour, 20 operations), so they can tell the setting from the default.

The deployment's other settings, and their example values: an operation's deadline of 30 s (`platform.deadline_ms`);
a checkpoint every hour (`checkpoints.every_seconds`, published by `T-030-05`); routing at policy version `policy-1`,
at most 4 hops and 1 part; and the catalogue's check bound (10 checks a day, answered within 60 s). The deployment's
identity is `deployment.name` (`T-030-09` defines what it must be).

### Start-up

In order (`src/host.rs`): the keys; the log's store, locked first; the evidence store and the log; policy; the
platform and the holding accounts; the reader link, the state machine, the checkpointer and the outbox; then Core
reopens through its own entry point (`schedule::reopen`, `T-020-46`), which rebuilds every part from the log, and its
run resumes (`schedule::resume`). Only then is the state machine fed and a call taken.

### What is not here, and why

- **Re-admitting the releases a restarted platform holds.** Not done. `Platform::open` reads the record back but holds
  no process: each release must be admitted again (`Platform::admit`, with its received assertion and binaries) in the
  order it was accepted, before the record puts it back where it stood. The host has nothing to admit from: it keeps no
  store of each accepted release's assertion and binaries, and it admits no release in this row (the operator's
  admission and confirmation are decided commands, carried by `T-030-03`'s transport). What's missing is that release
  store, written when a release is admitted and read in accepted order at start-up. Per `T-033-01`'s text, this is a fix
  row of `F-030`; its drill (`restored platform re-admits releases in the order they were accepted`) tests it.
- **Two named tests moved to `T-030-02`:** `secret uses of the production proxy reach the log` (`REQ-MDL-8`) and
  `core host reopened mid order carries the order on` (`NFR-6`), by the engineer's ruling of 2026-12-02 on #365
  (`agents/builder-a/RULING-T-030-01-tests.md`); `PLAN.md` moves both names to `T-030-02`'s tests in one hunk. Both need
  an order in flight in the core host, and the host can't start one yet. Four pieces are missing, and `T-030-02`, the
  first row that runs an order end to end in the core host, picks them up:
  1. commands on an order reach Core only through intake's desk, which is crate-private; the public entry is
     `T-030-03`'s transport, and intake's calls on it are `T-030-15`'s;
  2. the host quotes from no advertised prices: where a corridor's prices come from is the first corridor's
     (`m4-first-corridor`, `F-031`), so no quote is made, failing closed;
  3. Core's catalogue rebuild is given no grant terms, so a log holding a grant refuses to reopen
     (`RelistRefused::NotReplayed`), failing closed, and a mid-order log always holds one;
  4. the host admits no release (above), so no module runs a segment and nothing calls the proxy.

  The lead's ruling for the provider modules was a test-support crate, held by the boundary check to
  dev-dependencies as the reader host is held in the scenarios. That gives the tests modules, but not 1 to 3. The
  wiring both tests would check is in place (`ProxyUses`; reopen and resume through Core's own path), and
  `core_host_started_again_reopens_core_from_its_log` covers a reopen with no order. Raised to the engineer, with a
  proposal to move both tests to `T-030-02`, whose deployment runs an order end to end; the engineer accepted it
  (2026-12-02). This row was taken over by builder B on 2026-12-03 to land it.
- **Core's closing reports no executed price** and **no module states terms** in production: `T-020-47` and `F-031`,
  as §4.4's table says.

### Boundary

`tools/boundary-check` (a `DEC-20` path) gains the production assembly's rule (`CORE_HOST`):

- it reaches Core's three crates and the four libraries, and nothing else of ours;
- it takes no test-only crate (`TEST_ONLY_CRATES`, or a name that reads as a scenario, stand-in or simulation) in any
  table, its dev-dependencies included;
- it turns on no test-only feature (`PRODUCTION_TEST_ONLY_FEATURES`) anywhere, and no crate its build reaches turns one
  on outside a dev-dependency;
- nothing of ours depends on it, the scenario assembly included.

Tests: `production_assembly_depends_on_no_test_only_crate_or_feature` (the fixture where the core host depends on
`rutent-scenarios` is refused), `nothing_of_ours_depends_on_the_production_assembly`, and
`core_hosts_build_as_cargo_resolves_it_holds_nothing_test_only` (over `cargo tree`).

### Tests and rule-offs

- **Red first.** The crate was written before its tests, in the paused work-in-progress commit. Red against nothing
  built is shown by the rule-offs below: each rule switched off alone, the tests run, the rule restored.
- **A wrong assertion, fixed.** The staging test checked the settings' staging against `Lifecycle::default()`, but the
  test deployment's values were the defaults. The test deployment now uses other values, so the check can fail.
- **Rule-offs**, each rule switched off alone, `rutent-core-host`'s tests run (`rutent-boundary-check`'s for the
  boundary), the rule restored:

  | Rule switched off | Tests that went red |
  |---|---|
  | keys: one key for two purposes refused | `core_host_refuses_one_key_for_two_purposes` |
  | settings: unknown fields refused (every struct) | `core_host_draws_question_identifiers_from_the_operating_system`, `core_host_refuses_a_settings_file_with_an_unknown_field` |
  | staging: the settings' staging replaces the default | `core_host_starts_on_a_fresh_deployment_with_the_settings_staging` |
  | fresh: 128 bits from the operating system | `core_host_draws_question_identifiers_from_the_operating_system` |
  | Source::Kept: read from the log's entries | `core_host_answers_source_kept_from_the_logs_stated_entries_and_a_digest_it_lacks_fails_closed`, `core_host_started_again_reopens_core_from_its_log` |
  | start-up: Core reopened from the log | none |
  | tick: the checkpointer stores due checkpoints (re-run in review round 1) | `core_host_runs_cores_schedule_over_its_ports`, `core_host_started_again_reopens_core_from_its_log` |
  | feed: the state machine fed the log's inputs | none |
  | proxy: the production proxy's uses drained | none |
  | boundary: no test-only crate for the core host, any table | `production_assembly_depends_on_no_test_only_crate_or_feature` |
  | checkpoints: none acknowledged until published (review round 1) | `core_host_runs_cores_schedule_over_its_ports`, `core_host_started_again_reopens_core_from_its_log` |
  | secrets: a key or token file others can read refused (review round 1) | `core_host_refuses_a_key_or_token_file_others_can_read` |

  The settings rule-off also turns the identifiers test red, since that test checks that a `seed` field is refused.

  **Three rules no test catches yet**, each tied to the two tests above, now `T-030-02`'s:
  - *Core reopened from the log.* A fresh deployment's log holds no order, decision or setting, so a Core that never
    reopens holds what a reopened one does. The evidence needs an order or a decided command in the log, and both come
    through `T-030-03`'s transport; `core host reopened mid order carries the order on` turns red on this rule.
  - *The state machine fed the log's inputs.* Only an order puts an input in the log.
  - *The production proxy's uses drained.* Only a module calling out does, inside a segment.
- **Review round 1** (row review of `a27e1574`). M2: checkpoints were acknowledged with no publication, so
  `T-030-05` would never have published those made before it; now none is acknowledged until something publishes.
  L1: a refused input stalled the feed silently; now it is kept and written to the standard error. L2: the
  test-only methods are documented as `T-030-03`'s seams. L3: the R-DIGEST test asserts the exact reply, `Given(No)`,
  for a digest kept but never stated and for one the log lacks; an unreachable source would have passed the old
  check. L4: token files get the key files' mode check. L5: the proxy's drain is described as it is (above). M1, the
  two tests, waits on the engineer's ruling.
