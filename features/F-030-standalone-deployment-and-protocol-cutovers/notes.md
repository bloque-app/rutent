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
  Now published to the publication point by `T-030-05` (below).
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
resolved by name (done: four keys, below; the key store's token file takes the mode check).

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
identity is `deployment.name` (`T-030-09` defines what it must be). The timer (`T-030-04`) fires every second
(`tick.period_ms`, 1000), a tick past 10 periods raises a signal (`tick.late_after_periods`), and so do failures past
3 in a row (`tick.failures_in_a_row`): the row's values, not measured ones.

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

## T-030-05: the log, the checkpoints and the evidence store on the deployment's storage

### What is built

- **(1) Storage, and the stop on a failed sync (R-FSYNC).** Each store's path is the settings' (`log.store`,
  `evidence.dir`, `checkpoints.store`); that each is a volume of its own, encrypted at rest, is `T-030-12`'s. In
  `core-audit`'s `log/store.rs` (a `DEC-20` path), a `FileStore` whose write or sync fails sets its `Failed` mark and
  refuses every later call, a read back included: after a failed `fsync` a later one may succeed with the data gone,
  so nothing that store answers afterwards is trusted. The evidence store's shelf does the same in the host
  (`stores::CopiedShelf`). The host reads the marks after each call. Once one is set, `CoreHost::stopped` says why, the
  host answers nothing more, and the binary exits for its supervisor to start it again, which reads every record back
  from the disk. `FileStore` now syncs data and metadata (`sync_all`) on each append, where it synced data alone.
- **(2) Keys.** Four keys, each resolved by name from the key store under the deployment's name, through `T-014-01`'s
  resolver over a vault bucket's keys (`rutent_prov::keys::StatementKeys`), as the reader host resolves a reader's.
  They are the operator's, the log's (which signs parties' receipts), the checkpointer's (a key of its own, as R-KEY
  allows a deployment to give it) and the notices'. A key's value is its Ed25519 seed in unpadded base64url, and only
  the canonical text is taken. Any two the same, by name or by value, refuses the start (`KEY_ACROSS_PURPOSES`). The key
  store's token file takes the owner-only mode check. The receipts' issuer (`Issuer`) is now wired on the log's key;
  `CoreHost::issue_receipt` is a seam for `T-030-03`.
- **(3) Publication.** A tick stores each due checkpoint, then writes each one the checkpointer hands out to the
  publication point (`checkpoints.publication`), in tick order: the opening to `openings/<tick>.json` first, then the
  checkpoint to `checkpoints/<tick>.json`, each whole, synced and renamed into place. All of them are acknowledged once
  all are there. Where one isn't written, none is acknowledged, and every one is handed out again on the next tick
  (at least once). A file already at a tick's place with the same bytes is a no-op; one with other bytes is refused,
  never overwritten.
- **(4) Copies and the restore.** The log and the checkpoint store are `Copied` stores (`core-audit`): each record goes
  to the store, then to its copy (`log.copy`, `checkpoints.copy`). The evidence store's shelf sends each statement and
  each erasure to its copy (`evidence.copy`), so the copy never keeps what the store erased (`REQ-AUD-13`). A copy that
  can't take a write never stops the store: it falls behind and catches up in order. A log copy whose write failed is
  read back first, since its `Err` says nothing either way. `CoreHost::copies_behind` is the lag, which `T-033-02`
  makes a signal. `rutent-core-host restore SETTINGS` (`stores::restore`) writes the three stores back from their
  copies onto a volume that lost them, and refuses a store that holds anything. The host is then started as on any
  other day: the log's own checks run as it opens, then the checkpointer's over the log, before Core reopens or takes a
  call.

### Readings (reversible)

- **The openings sit apart from the checkpoints at the publication point.** The row says the checkpoints and their
  openings are written there. `F-022`'s notes keep the salt unpublished (`THR-130`: with a salt, anyone holding a root
  can test a checkpoint against it and learn whether the log moved). So the openings go in a directory of their own,
  and `T-030-12` gives the appointed checker alone the reach to it.
- **A copy must open when the host starts.** A host that can't open a copy refuses to start, since the operator is
  watching then. Once it runs, a copy that fails only falls behind.
- **A copy holding what its store doesn't refuses the start** (`StoreError::Diverged`, `COPY_DIVERGED`). Either the
  copy isn't the store's, or the store lost what it answered. Nothing chooses between them: the operator restores or
  discards. An empty volume beside a full copy is refused, not started empty.
- **Keys are resolved once, when the host starts.** A key rotated in the store is used from the next start. The
  reader host resolves at each answer, but the checkpointer and the issuer hold their keys for their life.
- **The key store's own settings** (`KeyStoreSettings`) may leave out their CA file and namespace, the one exception
  to "no setting has a default". An HTTPS store is refused without its CA file.
- **`CoreHost::start_syncing`** takes the log's and the checkpoints' sync: the operating system's in production
  (`start`), a failing one in the drill's test. It is a public constructor, not a test-only feature, so the boundary
  rule holds.

### What isn't here, and where it goes

- **The drill against the deployment.** The row's done-when asks for it, but the deployment is `T-030-02`, which waits
  on this row. Raised to the engineer (`ALERTS.md`), with the default that `T-030-02` runs the drill against the
  deployment and records its run id here, and this row stays open (partial) until then. Its tests pass in CI against
  the core host. Ran against the deployment in `T-030-02`'s first part: `deployment.yml` run 47201799661 (`T-030-02`'s
  section below).
- **The publication point hosted in the production account, the copies kept off the core host's host, and every
  volume encrypted at rest:** `T-030-12`'s (`m4-deploy-account`).
- **The copies' lag as a signal:** `T-033-02`.
- **A record whose sync failed.** Its append was never answered, but its write may have reached the file. The
  restarted host reads back what the disk holds, so it may hold that record (the fsync test shows that it does). That
  is the store's existing contract (an `Err` says nothing either way), not a new gap.
- **The binary exits on a stop only between calls.** Until `T-030-03`'s transport and `T-030-04`'s timer call the
  host, nothing does; each checks `CoreHost::stopped` after its call.

### Tests and rule-offs

The five named tests are in `components/core-host/tests/storage.rs`:
- `core_host_stops_on_a_failed_fsync_and_reopens_from_the_disk`;
- `checkpoints_and_receipts_are_signed_with_different_keys`;
- `every_checkpoint_and_its_opening_reach_the_publication_point_on_the_schedule`;
- `log_evidence_store_and_checkpoints_restored_from_their_copies_reopen_core_with_every_entry_the_copies_held`;
- `restored_log_that_fails_its_own_checks_is_refused_before_core_takes_a_call`.

Two more tests in that file hold the evidence store's copy and its stop:
`evidence_stores_copy_takes_every_statement_and_erasure_and_never_keeps_what_was_erased` and
`core_host_stops_when_the_evidence_stores_write_fails`. `components/core-audit/tests/store.rs` holds the store's own
rules (3 tests). The core host's earlier tests now use a stand-in key store on loopback, and the schedule test checks
publication.

**Rule-offs.** Each rule was switched off alone, the tests named in the table run, and the rule restored. The first
run's results were wrong from the sixth rule on: the restored file kept its old modification time, so cargo built
from the switched-off source. The script now touches each file it restores, and the table is from the rerun.

| Rule switched off | Tests that went red |
|---|---|
| a failed write or sync sets the store's mark | `a_failed_sync_refuses_everything_after_and_a_new_store_reads_the_disk_back`, `core_host_stops_on_a_failed_fsync_and_reopens_from_the_disk` |
| a failed store refuses every later call | `a_failed_sync_refuses_everything_after_and_a_new_store_reads_the_disk_back` |
| a log copy is read back after a failed write to it | `a_copy_holds_what_its_store_answered_in_order_and_catches_up` |
| a copy holding what its store doesn't is refused | `a_copy_holding_what_its_store_does_not_is_refused`, the restore drill |
| every record is sent to the copy | the copy's order, the fsync test, the restore drill, the refused restore |
| the host stops on a store's mark | `core_host_stops_on_a_failed_fsync_and_reopens_from_the_disk`, `core_host_stops_when_the_evidence_stores_write_fails` |
| four keys, none another | `core_host_refuses_one_key_for_two_purposes` |
| the checkpointer signs with its own key | `checkpoints_and_receipts_are_signed_with_different_keys` |
| acknowledged only once all are published | `every_checkpoint_and_its_opening_reach_the_publication_point_on_the_schedule` |
| an opening written before its checkpoint | the same |
| another word at a tick's place never overwritten | the same |
| a restore never writes over a store's file | the restore drill |
| a restore never writes over an evidence store | the restore drill |
| an erasure reaches the evidence store's copy | `evidence_stores_copy_takes_every_statement_and_erasure_and_never_keeps_what_was_erased` |
| an evidence copy keeping what the store doesn't is refused | the same |
| a failed write to the evidence shelf sets the mark | `core_host_stops_when_the_evidence_stores_write_fails` |

**Local checks** (on `m4` 6ce831aa): fmt; clippy over the workspace's every target, `-D warnings`; `rutent-core-host`
and `rutent-core-audit` tests (16 test binaries, all passing); `rutent-boundary-check`; licence-check; `cargo doc` with
`-D warnings`; plan-check and tag-check, strict, 0 findings; plan-names strict through wave 48, 0, and in report mode
over every row, 0 (T-030-05's five names found).

## T-030-03: Core's one contract over an authenticated transport

Built by builder B (taken over from builder A, the engineer, 2026-12-03). The first of wave 51's three rows to edit
`components/core-host/` in turn, as `PLAN.md` asks: `T-030-04` and `T-030-05` follow it there (`T-030-05` landed
first, #381, while this row waited; the order changed nothing either edits).

### What is built

- **The transport** (`components/core-host/src/transport/`): `core-internal`'s commands and reads as JSON over HTTPS
  with client certificates, on `rustls` with its `ring` provider as the reader link is, TLS 1.2 or 1.3, no session
  resumption and no early data. Each connection runs on its own thread until its request. Its handshake and request
  share one deadline from the accept (`transport::HANDSHAKE`, 10 s), the socket's timeouts set to what is left before
  each read and write, so a peer that trickles its bytes holds its slot no longer than that (M1 of #382's review: a
  per-read timeout let 64 such peers lock every caller out). At most 64 connections at once. Core answers each call, one
  at a time and in arrival order, on the thread that holds it (`transport::serve`). The binary serves this way, and
  exits when the host stops (R-FSYNC).
- **Authenticate first.** The caller's certificate is required. It must chain to the operator's root through one of
  the accepted intermediates the settings list by fingerprint (`operator_ca.intermediates`, the SHA-256 of each
  intermediate's DER). Presented intermediates the list doesn't name are dropped before the chain is built. A leaf the
  root signed itself is refused, whatever is presented beside it. The certificate must name exactly one login, in a
  URI subject alternative name `urn:rutent:login:<login>`. A connection that fails any of this fails its handshake,
  and nothing is read from it, so no call of it reaches an entry point. An anonymous trail read appends nothing, and
  can't grow the log.
- **Before any entry point** (`components/core-host/src/calls.rs`):
  1. A stopped host answers 503.
  2. A login on the revocation list answers 403, and a list that can't be read answers 503 to every call.
  3. The login is mapped to the one actor the deployment's register of actors lists under it (its party and kind).
     The role is the one the body names, and the register must list it for that login, or the call is answered 403.
  4. The `core` role is refused there too: Core's own parts act in-process, never over the transport.
  
  The body never names the caller. The transport authorises nothing; Core's entry point asks policy for every action.
- **The calls**, each Core's own entry point. The table in `calls.rs` lists them:
  - `set_setting` (`T-020-49` (1));
  - `promote`, `roll_back` and `change_release` (accept, withdraw, revoke, declare exploited, mark stale, confirm:
    `T-020-49` (2) and (5));
  - `decide_stuck` and `move_stuck` (`T-020-61`);
  - `erase_statement`;
  - `grant_permission` and `revoke_permission` (`T-021-14`);
  - `read_trail` (`T-020-55`), which answers `{"withheld": {}}` alike to every reader not handed the trail.

  Each answer is 200: `{"done": ...}` where Core carried the call out, `{"not_done": why}` where it didn't. Status
  403, 404 or 400 means the call was refused before any entry point.
- **One contract for humans and agents** (`REQ-OPS-5`). An agent sends plain HTTPS. The staff's command line,
  `rutent-core-call` (`src/bin/rutent-core-call.rs`), sends the same requests through `transport::client`.
- **Core's reader link holds to the same list** (`DEC-28`). `ReaderTls::through` (`core-orch`'s
  `closing/readers/tls.rs`) holds the reader host's certificate to the root through a listed intermediate, by the
  same rule as the transport's. The core host builds its link that way. `ReaderTls::new` is unchanged for the
  scenarios, whose CA issues directly.
- **Settings.**
  - `operator_ca { root, intermediates }` replaces `readers.ca`: one root for the transport and the reader link.
  - `transport { listen, chain, key, revoked }`. The host's transport key is held to the secrets' mode check.

### Readings (reversible)

1. **"That login's session".** The session register (`T-021-02`) holds the account sessions policy opened
   (`open_session`): one account, bounded in time. No login has a session there to map to. The reading: the
   transport maps the login to the actor the deployment's register of actors lists, which policy's `acts_in` reads
   too. An account's session stays what a call names, where it needs one (intake's, `T-030-15`).
2. **"Revoked in the session register".** Nothing in the register revokes a login (a revoked read permission is
   `T-021-14`'s, not a login's). The engineer's default, accepted with additions by the milestone reviewer's ruling
   of 2026-12-03 (`agents/builder-b/RULING-T-030-03-revocation.md`):
   - **The list.** A revocation list, a JSON array of logins in a file the settings name (`transport.revoked`), read
     again for every call, so a revocation is in force from the next call with no restart. A list that can't be read,
     or names a login that isn't an identifier, refuses every call, failing closed. **The file changes only through
     the deployment's own reviewed path (`F-030`'s deploy), never by hand on a host.**
   - **The trace in the log.** When the host starts and whenever the file's digest changes, before the call that saw
     it is answered, Core records a `revocations` entry: the digest, the entry of the list it follows, and the logins
     added and removed against that list, so an un-revoke reads from the log alone. A revoked login's first refused call
     under each list in force is recorded as a `revoked_call` under a fresh id, naming the login and the call and
     citing that list's `revocations` entry; its later refusals under the same list are counted in memory
     (`CoreHost::revoked_calls_unrecorded`, for `T-033-02`'s signals) and not recorded, so a revoked login whose
     certificate is still valid can't grow the log (M1 of the review agent's report on #382, the engineer's ruling of
     2026-12-03). A list change records the next refusal again; a restart doesn't, since the (login, list) pairs
     already recorded are rebuilt from the log. Neither is ever the same entry as another: the log answers an identical entry with
     the first one's receipt and records nothing, which the first build hit (a list put back as it was at the first
     start, in the same second, recorded nothing); `follows` and the fresh id close it. Both are new
     verified entries of `core-internal`, a shape change inside its unreleased 3.0.0 with no new version (the
     engineer's and the milestone reviewer's acceptance, 2026-12-03; #379, `T-031-09`, landed first and took 3.0.0,
     and this change joins it). A host started again rebuilds the list in force from the
     log, so an unchanged file records nothing new and a file changed while the host was down is recorded at start.
   - **The residual:** who revoked is not attributed in the log; closes with a decided revoke_login (core-internal +
     T-021 rule), queued after release. `PLAN.md` carries it to `M5` (§3's `M5` and the carry-over table).
3. **The login in the certificate** is a URI subject alternative name under `urn:rutent:login:`, exactly one, so a
   certificate can't speak for two logins.
4. **The role** is named in the body and held to the register, since one login may act in several roles
   (`REQ-AUD-8` records each apart).
5. **HTTP** is HTTP/1.1, one `POST /v1/<call>` per connection with its `Content-Length` (at most 1 MiB), and nothing
   else of HTTP: no chunked body and no keep-alive. It is written here, with no new dependency.
6. **Withdrawing an intermediate** is a change to `operator_ca.intermediates`, in force from the core host's next
   start, as the row says. `T-033-01`'s runbook restarts it at once.

### What isn't here, and where it goes

- **The certificates' lifetime** waits on `m4-operator-ca` (QUEUE.md: this row is partial on it). Under that item,
  the intermediate in the key store issues callers' certificates online, so they are short-lived. The lifetime, its
  setting and its reason are written here once the item names it, and the transport then refuses a certificate whose
  lifetime exceeds the setting. Until then, a certificate is refused only by its own validity, its chain, the list of
  intermediates and the revocation list. **The row stays open for this.**
- **Order intake on the transport:** `T-030-15`.
- **The port reachable only from the networks the settings list, behind a TCP pass-through:** `T-030-12`.
- **A release's admission over the transport.** The platform's `admit` is no `core-internal` command, and the host
  keeps no release store yet (`T-030-01`'s notes: a fix row of `F-030`).
- **The timer** (`T-030-04`) calls `CoreHost::tick` from the same serving loop.
- **A 503 after `transport::ANSWER` (60 s)** says nothing either way: the call is still in Core's queue and may be
  carried out. Decided commands carry their own ids, and policy and the log refuse a replay where it matters; the
  command line tells the staff to read the trail before sending the call again.
- **The regulator's grant runbook and its drill:** `T-033-07`, over these calls.

### Tests and rule-offs

The eight named tests are in `components/core-host/tests/transport.rs`. Each runs the core host as shipped, its
transport on loopback under an operator's CA made for the test: an offline root, the accepted intermediate, one the
root signed that the settings don't list, and a stranger's root and intermediate. Callers run on threads of their
own.
- `caller_without_a_certificate_from_the_operators_ca_reaches_no_entry_point` (no certificate; a stranger's alone and
  beside the accepted intermediate; the root's own leaf alone and beside it);
- `caller_whose_certificate_chains_to_the_root_through_the_intermediate_is_authenticated`;
- `certificate_under_a_withdrawn_intermediate_reaches_no_entry_point` (accepted while listed; refused once off the
  list and restarted, also beside the accepted intermediate);
- `unauthenticated_trail_read_appends_nothing_to_the_log`;
- `caller_the_transport_authenticates_is_still_refused_where_policy_denies`;
- `operators_command_over_the_transport_takes_effect_only_on_a_permitted_decision` (a role the register doesn't list,
  and Core's own login, reach nothing);
- `staff_through_the_command_line_and_an_agent_through_the_api_reach_the_same_contract` (the `rutent-core-call`
  binary beside plain HTTPS);
- `certificate_of_a_revoked_login_reaches_nothing` (and an unreadable list refuses every call).

Four more: `peers_trickling_their_handshake_hold_no_slot_past_its_deadline` (the review's case: every slot taken by
peers sending a byte every 300 ms, closed at the deadline, and an authenticated caller then answered),
`every_change_of_the_revocation_list_names_the_logins_it_adds_and_removes` (the un-revoke, while the host
runs and while it is down, and nothing new on an unchanged list), `a_certificate_names_one_login_or_none`
(`transport/tls.rs`) and
`reader_hosts_certificate_chains_to_the_root_through_a_listed_intermediate_or_is_refused` (`core-orch`'s
`closing/readers/tls.rs`). The revoked-login test also checks the log: the revocation's `revocations` entry, and one
`revoked_call` for the login under it, its second refusal counted. `revoked_login_is_recorded_once_per_list_however_often_it_calls`
holds the bound: twenty refusals are one entry; a restart records none; a list change records one more, citing the new
list. `contracts/tests/core-internal.rs` holds the two entries' fixtures:
three valid, and two invalid (a login both added and removed, a Rust rule; a refused call citing no list, a schema
rule). The core host's earlier tests now count the start's `revocations` entry in the log.

**Rule-offs.** Each rule was switched off alone, the tests run, and the rule restored, with the restored file
touched so cargo rebuilds it. A last run on the restored tree was all green. The second run, over the revocation
trace, found the first build's merged entries (the clean run red, one time in three) and one rule its test couldn't
tell from its absence; both were fixed and the rules run again.

| Rule switched off | Tests that went red |
|---|---|
| presented intermediates are filtered by the list | `certificate_under_a_withdrawn_intermediate_reaches_no_entry_point` |
| a leaf the root signed itself is refused | `caller_without_a_certificate_from_the_operators_ca_reaches_no_entry_point` |
| the chain verifies through a listed intermediate | the same, and `certificate_under_a_withdrawn_intermediate_reaches_no_entry_point` |
| a certificate is required (the handshake's and the connection's, together) | `caller_without_a_certificate_from_the_operators_ca_reaches_no_entry_point`, `unauthenticated_trail_read_appends_nothing_to_the_log` |
| one login per certificate | `a_certificate_names_one_login_or_none` |
| a revoked login reaches nothing | `certificate_of_a_revoked_login_reaches_nothing` |
| an unreadable revocation list refuses every call | the same |
| the `core` role is refused over the transport | `operators_command_over_the_transport_takes_effect_only_on_a_permitted_decision` |
| the role is one the register lists for the login | the same |
| the actor's kind is the register's | `staff_through_the_command_line_and_an_agent_through_the_api_reach_the_same_contract` |
| the actor is the certificate's login | `caller_whose_certificate_chains_to_the_root_through_the_intermediate_is_authenticated`, the permitted-decision test, the one-contract test |
| policy decides for the caller, nothing substituted | `caller_the_transport_authenticates_is_still_refused_where_policy_denies`, the permitted-decision test |
| the command line sends the same requests | the one-contract test |
| the reader link holds to the list | `reader_hosts_certificate_chains_to_the_root_through_a_listed_intermediate_or_is_refused` |
| a connection's handshake and request share one deadline (moved out of reach) | `peers_trickling_their_handshake_hold_no_slot_past_its_deadline` |
| each change of the list's digest is recorded and taken | `certificate_of_a_revoked_login_reaches_nothing`, `every_change_of_the_revocation_list_names_the_logins_it_adds_and_removes` |
| added and removed are counted against the list before | `every_change_of_the_revocation_list_names_the_logins_it_adds_and_removes` (which keeps a login on the list across a change for it) |
| a refused call is recorded | `certificate_of_a_revoked_login_reaches_nothing`, the same |
| the list in force is rebuilt from the log at start | the same |
| a removal is replayed in that rebuild | the same |
| each change follows the list before it | the same |
| each refusal is under a fresh id | the same |
| a refusal already recorded under the list is counted, not recorded (the review agent's M1) | `revoked_login_is_recorded_once_per_list_however_often_it_calls`, the revoked-login and un-revoke tests |
| the (login, list) pairs recorded are rebuilt from the log at start | `revoked_login_is_recorded_once_per_list_however_often_it_calls` |
| a pair is a login and the list in force | the same |
| a change names each login once, added or removed (`core-internal`'s Rust rule) | `contracts/tests/core-internal.rs`' fixture tests |

**Local checks** (on `m4` dfe21d7b):
- fmt; clippy over the workspace's every target, `-D warnings`; `cargo doc` with `-D warnings` for both crates;
- the `rutent-core-host` tests (24 integration tests and 1 unit test) and `core-orch`'s reader link TLS tests, all
  passing;
- `rutent-boundary-check` and `rutent-records`' tests; licence-check;
- plan-check strict, 0 findings; tag-check, 0 findings; plan-names in report mode, 0 findings.

No dependency is new to the lock: `core-host` now names `rustls` and `rustls-webpki` (both already locked and
recorded), and `core-orch` names `rcgen` for its tests.

## T-030-04: `tick` on a timer

The core host is the one caller of Core's schedule in production (`src/timer.rs`).

- **Where it runs.** On the thread that holds Core, in the serving loop the binary runs (`timer::serve`): a call is
  answered, or a tick runs, one at a time. The loop waits for a call no longer than until the next tick is due (and
  never more than 50 ms, so it looks at the host's stop and its end as before). So two ticks never run at once, nor a
  tick and a call, with no lock: `CoreHost` is one thread's (its handles are `Rc`s). A long call delays a tick as a
  long tick delays a call; both are bounded by the transport's own answer bound and the tick's signal.
- **Cadence.** The period is `tick.period_ms`. A tick runs what is due by Core's clock and records; each job keeps
  its own cadence, the operator's. The period only bounds how late a due job starts.
- **The start-up check** (after Core reopens, so the operator's cadences are the ones the log holds): a period of zero,
  a late bound of zero periods, or a period longer than the shortest cadence above zero of Core's jobs is refused
  (`StartRefused::Tick`). Most jobs' cadence is zero, every tick, which no period is longer than; by default the
  shortest above zero is an hour (`holding_check`, `publishers_records`). The status job's per-provider cadences are
  each segment's, not a job's, and the holding check's five-minute retry of an unread account is its own; neither is
  held to the period. (The milestone reviewer confirmed both readings.)
- **A live cadence** (the milestone reviewer's ruling, 2026-12-03): a live setting must never keep the next restart
  from starting, so a job's cadence above zero and shorter than the running period is refused when it is set. Policy is
  asked first and the effect is recorded, then refused before anything changes, as `T-031-02` part 8 refuses a live
  `confirmations` (`SettingRefused::NotTaken`, the result `failed`). The host passes its period to the settings'
  targets (`Targets::tick_period_ms`); a caller that leaves it out (a reopening, the scenarios) refuses nothing.
- **No overlap, no burst.** The timer keeps one next time: a period after the last tick started, or at once if that
  tick ran past it. A tick that overran is followed by one tick, at once, never by one for each period it missed.
- **Missed ticks.** The first tick runs as the loop starts, after Core reopened. A restart forgets when each job last
  ran (`T-020-63`), so that tick runs each job once, however long the host was down.
- **A tick's errors** are what its jobs reported as why they stopped: a late answer not kept, the pairs' comparison,
  the notices or the checkpoints. Each is written to the standard error, and the next tick runs. A holding account not
  read is no error of the tick's: the check raises it to the operator itself. Nor is a job's outcome for one order or
  segment: a status question not put (`StatusTried::asked`), a part the watch couldn't time (`Watched::found`), a stuck
  move's report not taken (`Reported::taken`), an executed price unreported. Each is that order's, recorded and tried
  again by its own job, and the job itself ran (the row reviewer's note on #385).
- **A tick that hangs** (the row reviewer's L1 on #385). A tick's length is known only once it returns, so a tick
  stuck in a job would raise nothing by that alone. The running tick's start is kept in an atomic another thread
  reads (`Timer::running`, a `RunningTick`): the binary runs a watchdog thread (`timer::watch`, every period) that
  raises the late signal once for a tick still running past its bound, and `T-033-02`'s exporter reads the same.
- **Signals**, kept for `T-033-02` to export (`Timer::signals`, `Timer::last`: each tick's lag and length): a tick
  strictly longer than `late_after_periods` periods raises `late` until a tick runs within it; failures in a row more
  than `failures_in_a_row` raise `failing` until a tick succeeds. Each is written to the standard error once, when it
  is raised. Nothing stops the timer but the host's own stop.
- **Tests** (`components/core-host/tests/timer.rs`, against the core host started on its settings): the six named
  tests and the ruling's. The overrun and late tests hold a tick long through `timer::serve_with`, the serving loop
  the binary runs with another tick body; the failing test's body is the host's own tick, its round given an error.
  The timer's tests start the checkpoints ahead (`checkpoints.first` in 2099): the rig's first checkpoint is at the
  start of 2026, hourly, and the checkpointer catches up 64 checkpoints a tick (each tick about 2 s on this machine,
  more under load), so with it every tick would be long. A deployment whose `checkpoints.first` is far behind its
  start does the same until it has caught up; its ticks then raise the late signal, as they should.

## T-030-15: order intake on the transport, with its idempotency key

Built by builder B (from builder A, the engineer, 2026-12-03), after `T-030-03`. `PLAN.md` runs it after `T-030-14`,
since both edit `components/core-host/`; `T-030-14` (builder A's) hasn't started, and the engineer put this row first.
The two touch different parts of the host: this row adds the transport's intake calls and its own module.

### What is built

- **`intake` 1.0.0**, the eighth contract, the surface the SDK pins to (`contracts/intake/`, `contracts/src/intake/`,
  `contracts/tests/intake.rs`; `INTEGRATORS.md`'s section on filing an order under its key). It names no
  `core-internal` type or URN, so `core-internal`'s majors never move it. Its requests are `open` (the key, the
  parties, the origin reserve, the session, the destination, the route asked for, the inputs and the needs, its need
  shape its own), `quote`, `accept` (with the destination's new owner and the hold, where named) and `told` (by the
  key). Its answers are `told` (refused, or an order and its status, the quote shown among them) and `not_told` (why
  Core told nothing).
- **The transport's intake calls** (`components/core-host/src/intake.rs`): `POST /v1/open`, `/quote`, `/accept` and
  `/told`, their bodies the contract's, naming no role and no caller. The caller is the certificate's login, mapped to
  the actor the register lists for it in the customer's role (403 otherwise), and Core's own intake answers: 200 with
  `told` or `not_told`. A body that isn't the contract's (a key missing or outside the identifier grammar, a caller
  named, an unknown field) is 400, with nothing recorded and no key drawn.
- **The session an order is opened in** (`POST /v1/open_session`, the engineer's ruling of 2026-12-03). An order opens
  only in a session policy holds open for its requester (`T-021-02`), and no other row served one on the transport,
  so `intake` 1.0.0 carries it and the SDK files an order end to end from the contract's first release. It is policy's
  own entry point: the caller is the certificate's, the holder the caller's party unless the body names the account's
  holder (for a delegate), policy holds it to the holder or its delegate and bounds it in time, and its answer is
  recorded before it is given. The answer is `opened` with the session and when it ends, or `refused` with policy's
  class (`not_known` where policy couldn't decide).
- **The key** is the request identifier intake already keeps (`T-020-03`), held under the party the caller acts for, so
  a party's actors share it and another party's same key opens its own order. The route's request id is set from it
  and its round to a shortlist, Core's to set again for each round, so a repeated body is the same request.
- **The order's needs in its kept statement** (`core-internal`'s `order-inputs`, a shape change inside the unreleased
  3.0.0, no new version). The operator's statement of an order's inputs now holds its needs too, kept where the order
  carries an input or a need, never with both empty. A Core that reopens reads them back, holds a repeat to them, and
  quotes the order again with them. Before, `same_logged_request` dropped the needs, so a body differing only in its
  needs was told the first order after a reopen, and a reopened order was quoted without them.

### Readings (reversible)

1. **The caller's role** on intake's calls is the customer's, always: the contract's bodies name no role.
2. **`told` by a key** that names no request of the caller's party, or one whose status policy doesn't let the caller
   read, is `not_told: no_such_order`, as Core's intake tells nothing for either.
3. **Core's answer as the contract's** goes through JSON: the contract's shapes are written to match Core's, but for
   an absent field, which Core writes as `null` and the contract leaves out. An answer that doesn't fit is 503, never
   a guess; the tests read each status they reach.

### What isn't here, and where it goes

- **Two named tests need a quote shown**, and the core host quotes from no provider before `T-030-02` (`T-030-01`'s
  notes, gaps 2 and 4): `acceptance retried after a lost answer starts the order once` and `order reopened before its
  acceptance is quoted again with its needs`. By the engineer's ruling of 2026-12-03 they run at Core's intake level,
  in `components/core-orch/tests/intake.rs` with its stand-in providers and a stand-in verifier, through the same
  `Intake` the transport calls; `PLAN.md`'s `T-030-02` runs them against the deployment, its core host quoting.

### Tests and rule-offs

Against the core host, in `components/core-host/tests/intake.rs`, over the transport, each caller's certificate under the
accepted intermediate:
- `retry_after_a_timeout_gets_back_the_first_order_not_a_second` (the first open's connection closed unread);
- `retry_after_the_core_host_restarts_gets_back_the_first_order` (the answer lost, the host started again);
- `different_body_under_a_used_key_is_refused_with_nothing_recorded`;
- `body_differing_only_in_its_needs_is_refused_after_a_reopen`;
- `same_key_from_another_caller_opens_its_own_order` (and the party's agent repeating its person's request gets the
  first order);
- `open_without_a_key_is_refused_with_nothing_recorded`;
- `open_with_a_key_outside_the_identifier_grammar_is_refused_with_nothing_recorded`;
- `intakes_calls_over_the_transport_take_the_caller_from_its_certificate_never_the_body`;
- the session's three: `caller_opens_a_session_over_the_transport_and_files_an_order_in_it`,
  `session_policy_refuses_over_the_transport_opens_nothing` and
  `second_caller_cannot_file_an_order_in_the_first_callers_session`.

At Core's intake level, in `components/core-orch/tests/intake.rs` (the engineer's ruling, above):
`acceptance_retried_after_a_lost_answer_starts_the_order_once` and
`order_reopened_before_its_acceptance_is_quoted_again_with_its_needs` (a stand-in verifier the need names, asked again
after the reopen). The contract's own: `contracts/tests/intake.rs`, 12 tests over 30 valid and 44 invalid fixtures,
`each_intake_contract_invalid_fixture_breaks_only_the_rule_it_names` among them; `core-internal`'s `order-inputs`
gains a valid fixture with needs and no input, and an invalid one with neither.

**Rule-offs.** Each switched off alone, the tests above run, and restored; a last run on the restored tree was green.

| Rule switched off | Tests that went red |
|---|---|
| the route is asked under the caller's key, so a repeat is the same request | both retries, the needs test, the other-caller test |
| the caller is the certificate's login | `same_key_from_another_caller_opens_its_own_order` |
| a reopened request reads its needs back from the kept statement | `body_differing_only_in_its_needs_is_refused_after_a_reopen`, `order_reopened_before_its_acceptance_is_quoted_again_with_its_needs` |
| a repeat after a reopen is held to its needs | the same two |

A session is bounded to fifteen minutes by policy (`LONGEST_SESSION_SECS`); the tests open ten.

## T-030-02: the standalone deployment (partial)

Built by builder C. This first part is the deployment, its CI job, and the tests that need no order in flight.

### What is built

- **The supervisor**, `rutent-standalone` (`deployment/standalone/`, its `README.md`). `make RUN` writes a run: the CA
  made for it (a root, the intermediate the settings accept, and every leaf under it: the transport's, Core's on the
  reader link, the reader host's, and each caller's, naming its login in a `urn:rutent:login:` URI), the core host's
  settings, the reader host's configuration, the deployment's four key seeds and the key store's token (each secret
  owner-only), and `harness.json`. `up` starts the key store, the core host and the reader host, each ready before
  the next. `kill` (any signal, to the process group), `start`, `restart`, `status` and `processes` control them; the
  host actions `lose-volume`, `restore`, `tamper-copy` and `untamper-copy` are refused while the core host runs;
  `digest` gives the log's store and copy, and the evidence store and its copy, by SHA-256; `down` stops the run.
- **What runs.** The core host, on its settings, with the state machine on three VOS replicas served by
  `rutent-stm-vos-serve` as its child; the reader host; the key store. `RUN/copies` stands for the copies kept off the
  core host's host, and `RUN/publication` for the checkpoints' publication point. Each process runs in a process group
  of its own. Nothing that integrates with rutent is present.
- **The harness**, `rutent-deployment-bdd` (`deployment/bdd/`). It is handed `harness.json` and nothing else of the
  run, named by `RUTENT_STANDALONE`; every test fails without it. Calls go through the release `rutent-core-call`, or
  as an agent's plain HTTPS; processes are controlled through `rutent-standalone`'s command line.
- **The workspace.** `deployment/` is a workspace of its own, with its own lock, both members MIT and on no crate of
  rutent's (the engineer's ruling of 2026-12-03, (a)); `licences/RECORD` lists them.
- **The state machine's restart** (the milestone reviewer's ruling of 2026-12-03, in `PLAN.md`'s row). The host server
  refused an existing cluster directory: rutent's own code, `F-010`'s (`VosHarness::fresh`, which the server always
  called). Now `VosHarness::fresh` records the cluster's members (`members`: replicas and spares) and still refuses an
  existing directory, so an import still needs an empty one; `VosHarness::attach` hands back the store of an existing
  cluster, nothing removed, once its recorded members are the harness's. The server attaches a cluster already under
  its directory and opens it, its nodes started again on their own data; a member mismatch exits non-zero with the
  reason before any node starts; an import there is refused. The core host feeds it the whole log again
  (`machine.rs`), each input it holds answered with its first record. The supervisor never clears `RUN/stm`.
  `T-030-06` builds on this: its three replicas reattach to their cluster, never wiped, since a wipe there loses a
  replica's state.
- **The job**, `.github/workflows/deployment.yml`: builds VOS and the release binaries on the runner, writes the
  release manifest of their digests, checks the deployment's workspace's format, lint and documentation, brings the
  run up on three VOS replicas, runs the harness's tests one at a time, and uploads the processes' logs.
  `stm-vos.yml` now runs on this row's branches too, for the reattach test.

### Readings (reversible)

1. **The state machine reattaches.** A directory that holds a cluster's directory (`h1`) is attached, whether or not a
   node ever started in it: `fresh` writes the members' record before the first node starts, so a server that ended
   in between leaves a directory an open then starts afresh. A directory with no members' record is refused.
2. **The key store** is the development key-store container `ci.yml` pins by digest (the engineer's ruling, (c)),
   run through `docker` on a loopback port over plain HTTP, which `KeyStoreSettings` allows on loopback for
   development. Its storage is in memory, so each start writes the four keys again from the run's seeds. Its token is
   the run's, handed to the container through `docker`'s environment, never on a command line. It is no process of the
   supervisor's groups, and no release binary.
3. **The publication point is read as a public artefact.** `harness.json` names it beside the transport: the drill
   compares what it holds before and after.
4. **Losing the volume is a host action.** `lose-volume` moves `RUN/host` aside, under `RUN/lost`, for the logs, and
   puts an empty directory in its place; the copies, the publication point and the state machine's cluster are not on
   it. The copy's tampering is a host action too, and the stores' digests are read through the supervisor, never by
   the harness from the host's files.
5. **The purpose-built store is for local runs only.** VOS's nodes need Linux (6.7 or later, with userfaultfd
   write-protect); `--state-machine purpose-built` runs the core host's purpose-built store for a run on another host.
   CI runs VOS.
6. **The reader host is undumpable** (`jail::harden_host`), so its `/proc` entries are root's. The test of the release
   binaries reads its executable through `sudo -n`, which the runner allows; where `sudo` can't, the test fails.
7. **The reader host runs with no reader.** Its configuration admits an empty list, so it starts and listens; the
   readers come with `T-031-02`'s.
8. **No provider process runs.** The platform starts one for a release it admits; the host admits none yet.
9. **Checkpoints every 5 s from the run's start**, so a test sees one published within seconds; a schedule begun far
   before the start would be caught up 64 a tick, each tick long (`T-030-04` above).
10. **The callers.** The operator's login holds `grant_read` and `setting:operator_fee`; a regulator's examiner reads
    the trail by a permission the operator grants it over the transport.

### What waits, and on what

- **The end-to-end order** (`standalone deployment runs an order end to end with no higher order platform`),
  `T-030-01`'s two moved tests (`secret uses of the production proxy reach the log`,
  `core host reopened mid order carries the order on`): they wait on #386 (`T-030-15`'s intake on the transport) and on
  `T-030-16` (the prices Core quotes from, grant terms, and a release store with admission and re-admission; builder B,
  the engineer's ruling of 2026-12-03). No placeholder is built for them. **The row stays open for them.**
- **Readers on a network:** `T-031-02` part 2's reader (builder E).
- **`T-030-05`'s drill against the deployment** is here (`deployment/bdd/tests/restore.rs`); its run id below closes
  what `T-030-05`'s notes left open.

### Tests

In `deployment/bdd/tests/`, against the deployment:
- `deployments_processes_start_from_the_release_binaries_alone` (`REQ-OPS-4`; Linux only);
- `harness_reaches_the_deployment_only_through_its_transport` (`REQ-OPS-5`);
- `core_host_restarted_rebuilds_its_state_from_the_log_and_leaves_the_log_and_its_copies_unchanged` (`NFR-6`,
  `REQ-OPS-4`; the engineer's ruling);
- `log_and_checkpoints_restored_on_the_deployment_from_their_copies_keep_every_receipt_and_the_publication_point` and
  `tampered_copy_of_the_log_restores_but_the_core_host_refuses_to_start_and_its_transport_never_listens`
  (`T-030-05`'s drill).
- `core_host_refused_after_its_state_machine_started_leaves_nothing_running_and_the_next_start_comes_up_and_answers`
  (`NFR-6`, `REQ-OPS-4`; the row reviewer's M1 on #389).

In `components/core-host/tests/machine.rs`: `dropped_served_state_machine_stops_its_server_and_leaves_nothing_it_started`
(`NFR-6`). A dropped served state machine closes its server's input, so the server stops its nodes before it ends,
and is killed only past `SERVER_STOPS_WITHIN` (10 s); it was killed at once, which left the nodes holding their stores
(run 47197287197: `vos: Store(Locked)` at the next start). The supervisor now also kills a process's whole group when
it ends before it is ready, and what an ended leader left in its group before a start.

In `components/stm/vos-program/client/tests/vos_node.rs`, on Linux in `stm-vos.yml`:
`three_vos_nodes_reattached_to_their_directory_keep_every_record_and_a_restarted_replica_catches_up` (three replicas
take an order and stop whole; an import and a one-replica harness are refused on their directory; a new harness
reattaches them; they take a second order while one replica is down; that replica catches up).

**CI runs**, at `bf1043f5`: `deployment.yml` (job `standalone`, three replicas on VOS), run 47201799661, every test above passed, `T-030-05`'s two drill tests among them; `stm-vos.yml`, run 47201799573, the reattach test among them.

**Local checks** (macOS, on `db2eb87f`): the deployment's workspace's fmt, clippy (`-D warnings`) and `cargo doc`
(`-D warnings`); the VOS client and host server's clippy and the client's `cargo doc` (`--features vos`; compiled, not
run: VOS's nodes need Linux); plan-check and tag-check, strict, 0 findings; plan-names, report mode, 0; licence-check;
`rutent-records`' and `rutent-boundary-check`'s tests; the contract guard against `origin/m4`. The deployment made and
brought up here with `--state-machine purpose-built` and the key-store container: four of the five deployment tests
pass against it (the restart, both drills, and the transport test); the release binaries' test fails here, as it
must off Linux, since it reads `/proc`.

## T-030-16: the core host's prices, grant terms and release store

Built by builder B in four PRs, each partial until the last (the engineer's rulings, `agents/builder-b/RULING-T-030-16.md`):
(1) admission and the release store; (2) the grant's terms; (3) prices; (4) an order end to end on the core host.

### Part 1: admission and the release store

- **`admit_release`**, a decided command on the transport (`src/releases.rs`). Its body carries the provider's signed
  release assertion and the two binaries it states, in base64. In order:
  1. Policy decides it, as `CatalogueChange::AdmitRelease` under the permission `change:admit_release`, apart from
     the lifecycle actions, `promote` and `roll_back`. The decision records the attempt, permitted or refused.
  2. Each binary's digest is held to the assertion's.
  3. The release is kept in the store and its copy, each file synced and written once.
  4. The effect is appended.
  5. The platform admits it (`Platform::admit`, which judges the provider's signed assertion), and the result is
     appended: `done`, or `failed_for`, a new outcome a result alone may carry (`refused_by_the_platform`; or
     `digest_mismatch`, the platform never called and nothing kept).

  Admission accepts nothing beyond the platform's own automatic acceptance: a release that needs the operator's
  acceptance waits for `change_release`'s `accept` (`REQ-MDL-3`). The order (the decision first, then the digests) is
  the engineer's later ruling of 2026-12-03, item 3 of the ruling file: a refusal before any decision would leave
  nothing in the log.
- **The transport's early refusal** (item 2). The admission is the one call whose body may be over 1 MiB, up to
  `releases.max_admission_bytes` (32 MiB in the example). Before a byte of the body is read, the caller's login is held
  to the register policy reads (the logins listed for `change:admit_release`); a login not on it is refused at the
  header (403). This is an early refusal alone, never a second policy: Core's policy still decides, and refuses a login
  the transport let through, such as another party's (the milestone reviewer's L3; the refused-admission test). The
  body is read under its cap, failing at the cap (413), within its own read deadline
  (`releases.admission_read_seconds`, counted from when its head has been read), one admission at a time (503 for a
  second). The logins are read from the settings once, as the host starts (the row review of #392, L3): a login granted
  `change:admit_release` later by `grant_permission` is refused at the header until the host starts again, which fails
  closed, and one revoked later is let through and refused by policy once its body is read.
- **Re-admission at start**, after Core reopens and before it takes a call (`CoreHost::readmit`). Each release settles on
  its last admission that took place or may have (the row review of #392, L1): one ended `done` admits it again, from
  the store and in the log's order of those admissions; one whose effect has no result (a crash between them) holds it;
  one that failed leaves it as it was. A release the log holds withdrawn, revoked or declared exploited stays in the
  store as evidence and is never compiled again (`THR-85`), and as Core counts such a change taken once its effect is
  recorded, an effect with no result ends the release too: only a result that says it failed leaves it in force (M1).
  A release held, missing from the store, whose binaries are no longer the ones its assertion states, or that the
  platform no longer takes (L2), is held (`CoreHost::releases_held`), never retried: it needs a new permitted
  admission. A changed release is another version, under a new admission: the store refuses other bytes under a version
  it keeps, and writes each file whole under a temporary name, synced, then renamed into place with its directory synced
  (L4), so a crash never leaves a short file that would refuse every later admission of that version.
- **Core's catalogue rebuild skips a release's admission** (`components/core-orch/src/settings/listing.rs`, `skipped`;
  the row review of #392, H1): the platform holds it, and the core host admits it again from its store. Before, a log
  holding a `done` admission refused to reopen, as a catalogue change the rebuild doesn't replay
  (`log_holding_a_done_admission_relists`, in that file).
- **Settings:** `releases { store, copy, max_admission_bytes, admission_read_seconds }`.
- **`core-internal`**, folded into its unreleased 3.0.0: `CatalogueChange::AdmitRelease` and
  `Outcome::FailedFor { why }` (`digest_mismatch`, `refused_by_the_platform`). It is a variant rather than a field,
  since a field on `What::Result` or `Outcome::Failed` would touch the 52 and 65 files that build them.
  `core-authz` decides the change through its generic `change:<change>` permission; only its tests' lists and counts
  change.

**What part 1 doesn't test yet, and why.** A release the platform admits needs its provider granted in the catalogue,
since the judge reads its accepted advertisement, and a release fixture the platform verifies. The first comes with
part 2 (the grant), the second with part 4 (a fixture loaded by path, never a dependency on `rutent-prov`'s stand-ins:
the engineer's ruling). So these named tests land with those parts:
- `restarted core host admits again every accepted release in the order accepted`;
- `a withdrawn release is not readmitted after a restart`;
- `release declared exploited is not admitted again at start`;
- `older accepted version re-admitted at start is not in force`;
- `admission takes effect only on a permitted decision`;
- `admission alone starts no release that needs an acceptance`;
- `changed release is admitted only through a new permitted admission`;
- `stored release whose bytes changed is held at start`.

The selection rule behind the start-up ones is tested now on the log's entries, in `src/releases.rs`:
`admission_whose_effect_has_no_result_is_held_at_start`, `release_ended_by_an_effect_with_no_result_is_not_admitted_again`
and `release_settles_on_its_last_admission`.

**Part 1's tests** (`tests/releases.rs`):
- `refused_admission_admits_nothing_and_is_recorded` (the transport and policy disagree; policy wins);
- `caller_without_the_permission_to_admit_is_refused_before_any_byte_is_read` (a head announcing a gigabyte, answered
  at once);
- `admission_body_over_its_cap_is_refused_at_the_cap`;
- `admission_whose_binaries_are_not_the_assertions_admits_nothing_and_records_why` (decision, effect, `failed_for`,
  nothing kept, nothing admitted again at the next start);
- `each_admission_reaches_the_log_before_the_platform_admits`;
- `admission_whose_effect_has_no_result_is_held_at_start`, `release_ended_by_an_effect_with_no_result_is_not_admitted_again`
  and `release_settles_on_its_last_admission` (the unit tests above);
- `log_holding_a_done_admission_relists` (core-orch, `src/settings/listing.rs`).

The contracts' fixtures: a decision request to admit a release, a result `failed_for` a digest mismatch, and an effect
`failed_for` one, invalid: an entry's outcome is one its call can have.

**Rule-offs.** Each rule was switched off alone and the tests run; the restored tree was green.

| Rule switched off | Test that went red |
|---|---|
| the caller held to the register before any byte is read | `caller_without_the_permission_to_admit_is_refused_before_any_byte_is_read` |
| the admission body read under its cap | `admission_body_over_its_cap_is_refused_at_the_cap` |
| the binaries held to the signed assertion | `admission_whose_binaries_are_not_the_assertions_admits_nothing_and_records_why` |
| a withdrawn, revoked or exploited release not admitted again | `admission_whose_effect_has_no_result_is_held_at_start` |
| an effect with no result held | the same |
| an admission skipped by Core's catalogue rebuild | `log_holding_a_done_admission_relists` |
| a withdrawal, revocation or exploit with no result ending the release | `release_ended_by_an_effect_with_no_result_is_not_admitted_again` |
| each release settled on its last admission | `release_settles_on_its_last_admission` |

### A reserve's withdrawal priced at the quote (#393)

Built by builder B under the engineer's rulings of 2026-12-04, items 7 and 8 (`agents/builder-b/RULING-T-030-16.md`),
apart from the row's four parts since it doesn't wait on them. The core host's price refresh (part 3) asks only the dry
runs that take no session: a deposit, a transfer, a conversion. A withdrawal's dry run carries the holder's session
(`REQ-CAT-3`, `REQ-CAT-4`; provider-role's README), so a reserve's withdrawal tuple holds no standing price. The router
cuts an operation with no price as `no_price` in every round, whatever answers there are (`router/src/search.rs`;
router-api 3.0.0, `REQ-AUD-4`), so no route starting with a reserve withdrawal was ever shortlisted, and its dry run in
the order's session was never asked.

- **Priced before the shortlist** (`components/core-orch/src/rounds/mod.rs`, `Run::price_withdrawals`; `T-020-06`'s
  module, edited here under item 8, which the PLAN hunk names). For a holder's own order, once it has opened, Core forms a
  snapshot and asks its origin reserve the dry run of each withdrawal tuple the request starts from (from the request's
  `from`, not excluded, with no standing price), at the request's amount and in the order's session. The questions are
  charged first as fanned-out work, and each is asked as every withdrawal is: a fresh transaction, a balance check the
  catalogue lets out, signed and logged about the order and its transaction before it is sent. A sufficient answer (the
  catalogue's yes) that its maker's key binds (`bind_statement`), made by the tuple's own provider and still valid,
  prices the tuple for this routing alone. Its fee formula is the one its signed terms state, else its fee at the amount
  asked, flat; there is no rate. A refused or insufficient answer leaves the tuple unpriced, and the router cuts it as
  before. Nothing becomes a standing price, and no answer serves another order or holder. A routing with no user present
  (a part recalculated) asks nothing here.
- **A reading, from router-api's rule.** The pre-shortlist answer prices the step but doesn't confirm it: a choice round
  counts only statements made from its shortlist's snapshot on (`is_usable`, `refines.taken_at`). So the shortlisted
  withdrawal is asked again after the shortlist, as every shortlisted tuple is, and that answer confirms the route and
  is the reserve's yes. A routing asks its origin reserve's withdrawal twice, each a balance check of its own, counted
  against the catalogue's check bound (the engineer's item 9). The pricing answer is marked and left out of the
  offer's search for the reserve's yes, so the acceptance cites the confirming answer (the row review of #393, M1).

**Tests** (`components/core-orch/tests/intake_withdrawal_price.rs`, through intake's quote, on a deployment whose
standing prices hold none for the withdrawal):
- `route_starting_with_a_reserve_withdrawal_survives_and_is_quoted` (asked twice in the order's session, under two
  transactions);
- `insufficient_withdrawal_answer_drops_the_route`;
- `second_order_in_another_session_asks_again_and_reuses_nothing` (four asks, sessions in order, four transactions, no
  standing price added).
- `acceptance_cites_the_withdrawal_asked_after_the_shortlist` (the acceptance's yes is about the second ask's
  transaction).

**Rule-off.** With the pricing answers left in the offer's search, `acceptance_cites_the_withdrawal_asked_after_the_shortlist`
went red. With the pricing pass switched off, all three others went red; the restored tree was green, and so was the rest of
`core-orch`'s suite, whose deployments hold a standing price for the withdrawal and so ask nothing more.

### Part 2: a provider's grant and advertisement, and the grant's terms kept

- **`grant`**, by the operator's login (`src/grants.rs`). Its body carries the provider's signed advertisement and
  the grant's terms. Core's own command grants the provider tuple by tuple (`settings::grant::grant`): policy decides
  each grant as a catalogue change, the effect comes before the catalogue takes it, and its result after. It trusts the
  advertisement's key and grants the tuples the advertisement offers, or a verifier's classes. Only once policy
  permitted it and its effects are in the log are the terms kept, as the operator's statement of `core-internal`'s new
  shape `grant-terms` (the ruling's item 6), appended as a stated entry about nothing: a caller policy refuses signs and
  keeps nothing (the row review of #395, H1). The terms name the grant they are for: the receipts of its effects
  (`effects`, the review of part 2, M1). Terms that can't be kept after a permitted grant are answered as such, and on
  a restart that grant, like one a crash left before its terms were kept, has no terms of its own and comes back
  ungranted, failing closed, until the operator grants it again: never under a later grant's terms. The commands add no
  new action (item 5).
- **`advertise`**: a provider's signed advertisement, handed to Core's own entry point (`settings::listing::advertise`),
  kept, stated as its maker's claim, and listed where the log's key register accepts it. It is the provider's word,
  attributed by its signature whoever relays it, and no decision.
- **On reopen**, the catalogue's rebuild is handed each grant's own terms (`CoreHost::reopen_core`; M1): a `grant-terms`
  statement the log verified as the operator's, held to the log's commitment, is the terms of the `done` grant effects
  of its provider it names, and of no other, keyed by the provider and the grant effect's time, the `at` the rebuild
  hands over (the review of part 2, M1, which replaced "every grant of its provider since its last terms": a grant
  whose terms were lost took a later grant's party, expiry, categories and capacity). A provider granted twice reopens with each grant under its own terms. Before this part the rebuild was handed none,
  and it skips a grant it has no terms for (`listing::relist`; `T-030-01`'s notes said such a log refused to reopen,
  which is no longer what relist does): the provider came back ungranted. Terms that are altered or missing don't let
  the host start: the evidence store refuses altered bytes as it opens, and the log refuses itself where a verified
  statement isn't kept. Were either to pass, the rebuild would skip the grant, and nothing would route through the
  provider, failing closed.
- **A reading, from the log's rules.** A grant's effect is dated at the next whole second, while the log stamps an
  advertisement's receipt to the nanosecond, and a provider's first advertisement is accepted only while its grant is in
  force at its receipt and made after the grant's effect. So the advertisement follows its grant by at least that
  second; one sent within it is stated but not accepted, and is sent again.

- **A reading, from the rebuild's key.** A grant effect's time is a whole second, so two grants of one provider whose
  effects fall in the same second share a key. Under the same terms that changes nothing; under different terms the
  rebuild can't tell them apart, and both get none, failing closed, until the operator grants again. The operator's
  grants are decided one by one on the transport, each with its own advertisement and terms; the tests space them a
  second apart.

**Part 2's tests** (`tests/grants.rs`): `log_holding_a_grant_reopens_on_the_grants_kept_terms`,
`grant_whose_kept_terms_are_missing_or_altered_refuses_the_reopen`, `refused_grant_changes_nothing_a_restart_reads`
(H1), `each_grant_reopens_on_its_own_terms` (M1) and
`grant_whose_terms_were_lost_reopens_ungranted_even_after_a_later_grant_of_its_provider` (the review of part 2, M1: the
evidence store made read-only stops the host between the grant's effects and its terms, as a crash would). The provider's advertisement is the contract's
reserve fixture, made for the test deployment and signed in the test, with no dependency on the conformance suites. The
contract's own: a valid `grant-terms` fixture, and three invalid ones (a ceiling above its bond, a Rust rule; no
category; no effect).

**Part 2's rule-offs.** Each rule was switched off alone and the tests run; the restored tree was green. The first run
found that the reopen test passed with the terms withheld: the rebuild skips a grant it has no terms for, so the test now
holds the provider granted again after the restart, under the kept terms' party.

| Rule switched off | Tests that went red |
|---|---|
| the kept terms handed back to the rebuild on reopen | `log_holding_a_grant_reopens_on_the_grants_kept_terms` |
| the terms kept as the operator's statement after the permitted grant (kept before policy decides instead) | `refused_grant_changes_nothing_a_restart_reads`, `log_holding_a_grant_reopens_on_the_grants_kept_terms`, `each_grant_reopens_on_its_own_terms` |
| each grant's terms keyed by its provider and effect time (the provider's latest instead) | `each_grant_reopens_on_its_own_terms` |
| a grant's reversal ceiling never above its bond (`core-internal`) | the contract's fixture tests |
| terms handed only to the grant effects they name (every grant of the provider since its last terms instead) | `grant_whose_terms_were_lost_reopens_ungranted_even_after_a_later_grant_of_its_provider` |

### An answer about no order, admitted to its own transaction's question

The engineer's ruling of 2026-12-04, item 12, ahead of part 3. Part 3's price refresh asks each tuple's dry run about
its own transaction and no order (the ruling's (b)), and part 4a's rig found the log refused every such answer:
`core-internal`'s `answer-follows-its-question` required the question to name an order. The row now reads the question's
`about` (`contracts/src/core_internal/relations.rs`, a `DEC-20` path):
- a question about an order is answered about that order or none, as before;
- an `operation` about its transaction alone is answered only by a result about none. An answer about an order is
  refused (`order`), one under another transaction finds no question (`missing`), and an order-free arrival answer to
  an order-free arrival question is refused (`order`): an arrival question names its order, always (the row review of
  #397, Low).

Fixtures (`contracts/core-internal/fixtures/admission/`):
- `answer-follows-its-question--an-order-free-answer-after-its-order-free-question` (admitted);
- `--an-order-free-answer-under-another-transaction` (refused, `missing`);
- `--an-answer-about-an-order-to-an-order-free-question` (refused, `order`).

The README's row and the 3.0.0 changelog say the same. **Rule-off:** with an order-free question answered by nothing,
the admitted fixture went red (`every_relation_of_the_citation_table_holds_and_breaks_as_its_cases_say`).

### Part 3: the prices Core quotes from

The engineer's rulings: 2026-12-03 (b), and 2026-12-04 items 7 to 9 and 12(2) (`agents/builder-b/RULING-T-030-16.md`).

- **`price_refresh`**, a new job on Core's schedule (`Job::PriceRefresh`; default cadence an hour, the operator's
  `cadence` setting as for any other job). It runs before the order run, whose recalculations quote from the prices. It
  counts as run whatever its answers came to: a tuple that wasn't refreshed keeps its last price until it lapses, and is
  asked again at the next cadence, never every tick, so each tuple appends at most one answer a cadence.
- **The refresh is Core's** (`components/core-orch/src/rounds/prices.rs`, `refresh`; `T-020-06`'s module, which the
  PLAN hunk names). It asks each tuple the snapshot advertises whose dry run needs neither a session nor an input: a
  reserve's deposit, a ramp's transfer, an exchange's conversion, whose terms require no input. A withdrawal's dry run
  carries the holder's session, and a tuple whose terms require inputs needs an order's own: both are priced at the
  quote instead (items 8 and 12(2), below). Each question:
  - is its own transaction, drawn fresh and never one Core asked under;
  - is asked at the tuple's smallest band;
  - is signed with the operator key and appended about that transaction alone, with no order (the ruling's (b));
  - has its answer appended about the same transaction, before Core quotes from it.

  An answer prices its tuple only where it is the answer to Core's own question, its maker's key binds it now
  (`bind_statement`: a key of the provider's accepted advertisement, under a grant in force), its maker is the tuple's
  own provider, it is an accepted dry run, and it is still valid. Every other answer is kept as the log records it and
  prices nothing. The price is the answer's fee formula from its signed terms (else its fee at the amount asked, flat),
  its rate where it is an exchange's, and its declared settlement time.
- **`PriceBook`** (same file) holds each tuple's last such price until the earlier of its answer's `valid_until` and its
  `made_at` plus `prices.validity_seconds`, then quotes from nothing for it. The core host holds one
  (`CoreHost::prices`) and hands intake and the recalculations the prices in force now (`current_prices`); none, where
  Core's clock can't be read. No price comes from the settings or a constant.
- **The cadence floor.** A live `price_refresh` cadence below `prices.validity_seconds` is refused, as a `failed`
  result (core-orch's cadence setting, `Targets::price_validity_seconds`, which the host passes), and so is a start whose
  cadence, the log's or the default, is below it (`StartRefused::PriceRefresh`).

  The floor allows a cadence equal to the window, the default (an hour each). There a price lapses at the window just
  as the next refresh is due, and a tick runs that refresh only once its job is due and the tick comes round. So for a
  few seconds each cycle, from the lapse to the next tick that refreshes, the tuple is quoted from nothing and the
  router cuts it. That is the trade of item 7: a price never outlives the window. No setting closes the gap under that
  floor: closing it would need a cadence shorter than the window, which the floor refuses, live and at start (the row
  review of #431, a remark; the wording corrected by its second L1).
- **Settings:** `prices { validity_seconds }`. It's optional and defaults to an hour, the job's default cadence, so
  settings that name no window still start. `rutent-standalone make` writes it, an hour (the engineer's rule of
  2026-12-04: a part that adds a core-host setting updates `deployment/standalone/src/make.rs` in the same change; an
  edit outside the row's `Edits`, in `T-030-02`'s code), and CI's `deployment-settings` job checks what it writes.
- **A tuple whose terms require inputs, priced at the quote** (item 12(2), item 8 generalised;
  `components/core-orch/src/rounds/mod.rs`, `Run::price_at_quote`, which #393's `Run::price_withdrawals` became). A
  standing dry run carries no order's inputs, so the refresh asks no such tuple. In the same pass as the origin reserve's
  withdrawal, before the shortlist, the order asks each such tuple the snapshot advertises, where it holds every input
  the tuple's terms require, its dry run with the order's own inputs, at the tuple's smallest band, under item 8's
  conditions:
  - only once the order has opened, past intake's checks;
  - charged first as fanned-out work, together with the withdrawal's, within the caller's bound;
  - each its own fresh transaction, signed and logged about the order before it is sent;
  - priced from an answer as the refresh prices (`prices::price_of`, which #393's `withdrawal_price` folded into: a
    withdrawal is priced only from the catalogue's yes, as before), for this routing alone, never kept or reused.

  The answer prices the step and doesn't confirm it: a shortlisted tuple is asked again after the shortlist, as every
  shortlisted tuple is. A tuple whose required inputs the order doesn't hold isn't asked and stays unpriced, and the
  router cuts it as before. A routing with no user present (a part recalculated) asks no withdrawal here, as before,
  but does ask a tuple needing its order's inputs: the inputs are the order's, not the session's.

**Readings (reversible).**
- **Which tuples are asked at the quote:** every tuple of the snapshot needing inputs the order holds, not only those
  the route could use: Core doesn't know the route before the shortlist. The fan-out charge bounds them. Intake sets the
  beneficiary's address from the destination (`DESTINATION_INPUT`), so a tuple requiring only that is asked for every
  order.
- **Asked at the tuple's smallest band**, as the refresh asks, and not at the order's amount: the amount entering a
  step past the first isn't known before the route is. A price is a fee formula, the same at any amount within the
  bands.
- The book isn't rebuilt from the log on reopen. The first tick after a start refreshes; until then, the tuples are
  quoted from nothing. A restart within a window can add one answer to that window.
- A failed refresh is the operator's to see in the round (`Round::prices`, each tuple's `Refreshed`). Raising it as a
  signal after a bound is `T-033-02`'s.

**What part 3 doesn't test on the core host yet, and why.** A provider's module answers a dry run only once a release
of it is admitted, and the catalogue leaves out of the snapshot a tuple whose provider has none. So the core host's own
run of a refresh that prices waits for part 4's stand-in release, as part 1's success-path tests do. Core's refresh is
tested now on Core's simulated providers.

**Part 3's tests.**
- `components/core-orch/tests/prices.rs`:
  - `granted_tuple_is_priced_from_its_providers_signed_dry_run` (no withdrawal asked; question and answer about their
    own transaction, no order);
  - `tuple_with_no_valid_dry_run_answer_is_quoted_from_nothing`;
  - `dry_run_answer_the_log_cant_attribute_to_its_provider_is_not_quoted_from` (kept all the same);
  - `dry_run_answer_signed_by_another_granted_provider_is_not_quoted_from` (signed with a key the log binds to that
    other provider; its own tuple still priced);
  - `dry_run_answer_about_another_transaction_of_its_provider_is_not_quoted_from` (its provider's answer about the
    transaction it was asked before; the earlier price stands);
  - `tuple_whose_dry_run_fails_is_quoted_from_its_last_valid_answer_and_then_from_nothing`;
  - `price_lapses_at_the_validity_window_before_its_answers_validity`;
  - `tuple_whose_terms_require_inputs_isnt_refreshed` (item 12(2); the other five run on the reserve fixture with its
    deposit's required input cleared).
- `components/core-orch/tests/intake_input_price.rs` (item 12(2), through intake's quote, on a deployment whose deposit
  also requires a `memo` and with no standing price):
  - `tuple_needing_the_orders_inputs_is_priced_with_them_and_the_route_quoted` (asked with the order's memo, then
    again after the shortlist; a second order asked again under its own transactions; no price kept);
  - `tuple_whose_inputs_the_order_lacks_stays_unpriced` (never asked; the order isn't quoted).
  - #393's four tests in `intake_withdrawal_price.rs` still pass on the shared pass.
- `components/core-host/tests/prices.rs`: `price_refresh_cadence_shorter_than_an_answers_validity_is_refused` (live, a
  restart, at start on the log's cadence and on the default).
- `components/core-host/tests/grants.rs`: `granted_tuple_whose_module_answers_nothing_is_quoted_from_nothing` (the
  tick runs the refresh; nothing priced).

**Part 3's rule-offs.** Each rule was switched off alone and the tests run; the restored tree was green.

| Rule switched off | Tests that went red |
|---|---|
| a live cadence below the window refused | `price_refresh_cadence_shorter_than_an_answers_validity_is_refused` |
| a start on a cadence below the window refused | the same |
| an answer priced only where its maker's key binds it | `dry_run_answer_the_log_cant_attribute_to_its_provider_is_not_quoted_from` |
| an answer priced only where its maker is the tuple's provider | `dry_run_answer_signed_by_another_granted_provider_is_not_quoted_from` |
| an answer priced only where it answers the transaction asked | `dry_run_answer_about_another_transaction_of_its_provider_is_not_quoted_from` |
| a price lapsing at the window | `price_lapses_at_the_validity_window_before_its_answers_validity` |
| only the dry runs that take no session asked | all five of core-orch's price tests |
| the refresh skips a tuple needing inputs | `tuple_whose_terms_require_inputs_isnt_refreshed` |
| a tuple needing inputs priced at the quote | `tuple_needing_the_orders_inputs_is_priced_with_them_and_the_route_quoted` |
| only where the order holds every input the tuple requires | `tuple_whose_inputs_the_order_lacks_stays_unpriced` |

### Part 4a: a provider's module joined on the core host

The engineer's rulings of 2026-12-04, items 10 and 11 (`agents/builder-b/RULING-T-030-16.md`), on the gaps
`agents/builder-b/FINDINGS-T-030-16-part4.md` mapped.

**What is built.**
- **B. The platform's world receives each advertisement Core lists** (`src/grants.rs`, `hand_to_world`), on
  `advertise` and on the reopening. The credential proxy finds a provider's statement keys there; before, it found
  none, retired the provider, and no operation reached a module. A refusal is kept by its maker
  (`CoreHost::advertisements_refused`) and answered as `platform_refused`.
- **C. The catalogue names each provider's module version in force** (`src/releases.rs`, `module_in_force`,
  `release_accepted`): the platform's `active_version`, after an admission done, a re-admission at start, an
  acceptance, a promotion, a roll-back and every other lifecycle change. Each accepted release is recorded in Core's
  `Releases`. An acceptance through `change_release` keeps the artefact the platform hands back, through a core-host
  wrapper over core-orch's `Judged` (`releases::Accepting`). A release still waiting is recorded by neither.
- **D. A private node's account is registered as its publisher's advertisement is listed** (`grants::hold_private_nodes`),
  live and on the reopening, from the register's `publisher_accounts`. The catalogue takes a private node's account
  only once an advertisement of its publisher declares the node, and the host registered them only before the
  catalogue was rebuilt, when no advertisement was listed yet: every tuple on a private node was left out of every
  snapshot for want of a holding account.
- **E. The reopening lists again the advertisements the log accepted** (`host.rs`, `reopen_core`). Core's rebuild
  joins only the advertisements the deployment hands it as installed, and the core host handed none: after any
  restart, every provider came back granted but unlisted. It now hands, for each provider, the advertisement the log's
  key register accepted last, read from the evidence store and held to the log's commitment.
- **F. The platform's output limit** (`settings.platform.output_limit_bytes`, one mebibyte where the settings name
  none; `settings.example.json`). The core host never set it, and the platform's own default passes nothing: every
  answer was refused as oversized.
- **G. Core's catalogue rebuild skips a release ended** (`components/core-orch/src/settings/listing.rs`, `skipped`):
  withdrawn while it waited, revoked or declared exploited. The platform's record holds it ended and the host never
  admits it again; refusing the reopening, as before, left the core host unable to start on any log that ever ended a
  release. A promotion or a roll-back refused it too, which the review of #454 (M1) found: the first promotion followed by
  any restart left the core host down. The rebuild now skips them where the deployment says its platform holds which
  release stands in force (`Relisting::lifecycle_held`, set by the core host, whose re-admission at start restores it and
  names it in the catalogue); the reference Core's assembly leaves it unset, so
  `reopened_core_refuses_a_catalogue_change_it_does_not_replay` stands. The core host's `joined.rs` runs both: a
  deployment staging upgrades with no window and no minimum of answers stages 1.1.0, promotes it (or rolls it back)
  through the host's calls and restarts (`promoted_release_stays_in_force_across_a_restart`,
  `rolled_back_release_leaves_the_one_in_force_across_a_restart`); with `lifecycle_held` false both fail on
  `NotReplayed`.
- **H. A session opened over the transport is handed to the catalogue** (`src/intake.rs`, `open_session`), found by
  11a. The start hands the catalogue's register every session policy's register holds, but a session the transport
  opened live reached policy alone. The catalogue begins a reserve's balance check only in a session it holds, so the
  withdrawal dry run an order's quote asks in the order's session was refused before it was sent (`NoSession`), and the
  router cut every route that starts with a withdrawal for want of a price. The session is now handed to the catalogue
  as policy opens it.
- **A. The simulated providers take their deployment from the operation's envelope** where world state names none
  (`components/prov/module-guests/sim/src/lib.rs`, `provider`): a production world holds no such state. The platform's
  signer still refuses what a module nests for another deployment than the platform's.
- **Item 11. The simulated reserve's sessions on a production world** (`conformance/src/sim/mod.rs`,
  `Simulated::answer_in`; the guest calls it). Where the world names no session, a withdrawal's own session is taken
  as the holder's for that operation alone: the stand-in is told of it, answers, and forgets it
  (`RoleHarness::close_session`, a hook with a default of `false`, which the reserve stand-in implements). A
  withdrawal that names no session is refused as before, and where the world names sessions a foreign one is too. The
  world's sessions are now told to the stand-in after any rebuild of its books from the journal, which starts a fresh
  stand-in and used to forget them.
- **A dry run's validity runs from its question** (`conformance/src/sim/mod.rs`, `valid_from_the_question`): the
  stand-ins state a fixed `valid_until` (2026-11-13), which a question asked on a deployment's own clock finds already
  passed. Where it ends before the question was made, it ends an hour after it; a scenario's question, made before it,
  keeps the stand-in's own.
- **The scenarios' fleet names its reserves' holder session** (`conformance/scenarios/src/sim/fleet.rs`, `install`): the
  suite's own session, seeded as the world's sessions beside its deployment. With item 11 in, a world naming no session
  let the role suite's "another session" probe through the platform be answered
  (`each_simulated_provider_passes_its_role_suite_through_the_platform` went red); the ruling's second line holds only
  where the world names sessions, so the fleet now names them, as the assembly does once a session opens.
- **`SimWorld::forget_state`** (`conformance/scenarios/src/sim/world.rs`): a scenario's world that names no deployment,
  as a production one names none.

**The rig** (`components/core-host/tests/rig/mod.rs`). The simulated reserve `sim-reserve` joins a test deployment of the
core host through the host's own calls: granted and advertised over the transport, its release admitted
(`admit_release`) and accepted (`change_release`), each tuple's evidence floor set (`set_setting`). Its ledger and its
bank rail are both declared private by its publisher, so no tuple needs a public network or a reader host. The core host
takes no dependency on the stand-ins or the conformance suites:
- the simulated providers' components are found by `RUTENT_SIM_GUESTS`, else built by `sim/build.sh` into the build
  directory, in a directory named by a hash of their sources, under a lock, as the scenarios' `disk.rs` builds them (the
  two share a build);
- `rutent-prov`'s two executables are found by `RUTENT_PROV_EXECUTABLES`, else in the test's profile directory, built
  there by `cargo build -p rutent-prov --bins` where either is missing;
- the advertisement, the declaration and the release assertion are made in the test from the contracts' types and
  signed with the test's own Ed25519 keys; the proxy's settings name a role for the reserve over the deployment's
  loopback key store, which holds the statement key's seed where the proxy reads it.

**Readings (reversible).**
- An advertisement's statements key is held by the deployment's key store for the role the proxy's settings give the
  provider: the test deployment's store is the one it holds its own keys in, under another path.
- The release assertion is made after the advertisement it is verified against (`NoAdvertisementThen` otherwise): the
  rig makes it four seconds ahead, within the log's skew.
- "In force", in the tests, is the module version the catalogue's snapshot names in each of the reserve's figures.

**Test (c) and the private-rail order (11a), no longer blocked.** Three things kept the reserve's dry runs from
pricing anything on the core host:
1. **The log refused a refresh's answer.** `core-internal`'s `answer-follows-its-question` held a provider's answer
   under a transaction to a question about an order, and a refresh's question is about none. The engineer's item 12(1)
   admits an order-free answer to its own transaction's order-free question, and still refuses one under another
   transaction. It is a `DEC-20` change in a PR of its own (#409), which merges into `m4` apart from this part; this
   part's tests ran on a tree that holds it.
2. **A standing dry run carries no order's inputs.** Each of the reserve's two tuples requires one
   (`payer.bank_account` for the withdrawal, `beneficiary.bank_account` for the deposit), so the refresh asks neither,
   and both are priced at the quote, the withdrawal in the order's session (items 8 and 12(2), part 3 and #393).
3. The stand-ins' fixed validity, fixed above.

So test (c) folds into 11a (the engineer's item 13, option 1): the snapshot test checks that the refresh asks none of
the reserve's tuples, and the price comes from the quote. Item 13's option 2, a refresh answer about no order admitted
on the core host's real log end to end, comes from the simulated exchange (below).

**11a: an order on a private rail, through intake on the core host.** The rig's customer opens its session on its account
at the reserve, opens an order from the reserve's bank network back to it through its ledger, has it quoted and accepts
it, each through intake's calls on the transport. No price stands for either tuple: Core prices the withdrawal from the
module's signed dry run in the order's session, and the deposit from its dry run with the order's inputs, both before
the shortlist, and asks each again after it. The log admits each entry as it is appended, and the core host reopens on it
and tells the order accepted. It needs no operator wallet: no stand-in beyond the simulated reserve.

**The simulated exchange in the rig** (the engineer's item 13, option 2). `sim-join-exchange` joins as the reserve does:
granted, advertised, its release admitted and accepted through the host's calls, its evidence floor set. It converts COP
to USD at the private node `sim-join-ledger`, which its publisher declares and the register names its account at, as the
simulated providers shape it by its name (`conformance/src/sim/mod.rs`, `shape_of`). Its conversion's terms require no
input (`conformance/src/role/stand_in.rs`, `Exchange::named`: `required_inputs` empty) and a conversion needs no session,
so the core host's own refresh asks it. Its answer, about the refresh's own transaction and no order, is admitted by the
core host's log and prices the tuple.

**`platform.output_limit_bytes` in `make`** (`deployment/standalone/src/make.rs`). Fix F's setting is written in the
`platform` section the deployment's settings carry, at one mebibyte, under the engineer's rule that `make` writes every
core-host setting a row adds in the same PR. It is an edit in `T-030-02`'s code outside the letter of the row's Edits,
which name `make.rs` for each settings section the row adds: this is a setting in a section that already exists.

**Readings (reversible), for 11a.**
- The payer's account the withdrawal takes from (`payer.bank_account`) is the customer's own account at the reserve:
  policy holds an acceptance's origin account, which intake takes from that input, to the payer's accounts in the
  register, and refuses the acceptance otherwise.
- The rig's deployment names the exchange's node account for every test; where the exchange isn't joined, the holding
  read for it is refused and raised, as the reserve's already is.

**Part 4a's tests.**
- `components/core-host/tests/joined.rs`:
  - `accepted_release_puts_its_providers_tuples_in_the_snapshot` (C, D: admitted, out for want of a module; accepted,
    both tuples in under 1.0.0; the refresh asks neither);
  - `listed_advertisement_reaches_the_platforms_world_and_an_operation_reaches_the_module` (B, E, F: nothing refused;
    an order's quote asks the module's dry runs, which come back answered and quote the order, and again after a
    restart);
  - `private_rail_order_is_quoted_and_accepted_through_intake_on_the_core_host` (11a, and H);
  - `refresh_prices_a_tuple_from_an_admitted_release_on_the_core_hosts_log` (item 13's option 2: the exchange's
    conversion refreshed, its answer about no order admitted by the log and pricing the tuple, the log reopened on it);
  - part 1's deferred tests, each by its name: `restarted_core_host_admits_again_every_accepted_release_in_the_order_accepted`,
    `a_withdrawn_release_is_not_readmitted_after_a_restart`, `release_declared_exploited_is_not_admitted_again_at_start`,
    `older_accepted_version_re_admitted_at_start_is_not_in_force`, `admission_takes_effect_only_on_a_permitted_decision`,
    `admission_alone_starts_no_release_that_needs_an_acceptance`,
    `changed_release_is_admitted_only_through_a_new_permitted_admission`,
    `stored_release_whose_bytes_changed_is_held_at_start`.
- `components/core-orch/src/settings/listing.rs`: `log_holding_an_ended_release_relists` (G).
- `conformance/tests/sim.rs`:
  - `reserve_takes_a_withdrawals_session_for_that_operation_alone_where_the_world_names_none` (item 11);
  - `withdrawal_naming_no_session_is_still_refused` (item 11's first line);
  - `foreign_session_is_still_refused_where_the_world_names_sessions` (its second);
  - `dry_run_asked_after_the_stand_ins_fixed_validity_is_valid_from_its_question`.
- `conformance/scenarios/tests/sim_providers.rs`:
  `nested_statement_for_another_deployment_than_the_platforms_is_refused_where_the_world_names_none` (item 10's second
  line: a verifier whose world names no deployment, asked under another one, gets nothing signed; under the platform's
  own, its judgement is signed).

**Part 4a's rule-offs.** Each rule was switched off alone and the tests named run; the restored tree was green. B to F
and H were run again against the reshaped tests and 11a, each over all of `joined.rs`, on a tree holding #409.

| Rule switched off | Tests that went red |
|---|---|
| B: a listed advertisement handed to the platform's world, live | `listed_advertisement_reaches_the_platforms_world_and_an_operation_reaches_the_module`, `private_rail_order_is_quoted_and_accepted_through_intake_on_the_core_host`, `refresh_prices_a_tuple_from_an_admitted_release_on_the_core_hosts_log` |
| B: the same, on the reopening | `listed_advertisement_reaches_the_platforms_world_and_an_operation_reaches_the_module` (its order after the restart) |
| C: the catalogue naming the platform's module version in force (`module_in_force` sets nothing) | every test in `joined.rs` but `stored_release_whose_bytes_changed_is_held_at_start`, which asserts no version in force: `accepted_release_puts_its_providers_tuples_in_the_snapshot` among them |
| D: a private node's account registered as its advertisement is listed | the same eleven: no tuple of the reserve's or the exchange's enters a snapshot |
| E: the accepted advertisements handed to the rebuild as installed | `listed_advertisement_reaches_the_platforms_world_and_an_operation_reaches_the_module`, `restarted_core_host_admits_again_every_accepted_release_in_the_order_accepted`, `older_accepted_version_re_admitted_at_start_is_not_in_force`, `a_withdrawn_release_is_not_readmitted_after_a_restart`, `release_declared_exploited_is_not_admitted_again_at_start` |
| F: the platform's output limit set | `listed_advertisement_reaches_the_platforms_world_and_an_operation_reaches_the_module`, `private_rail_order_is_quoted_and_accepted_through_intake_on_the_core_host`, `refresh_prices_a_tuple_from_an_admitted_release_on_the_core_hosts_log` |
| H: a session opened over the transport handed to the catalogue | `listed_advertisement_reaches_the_platforms_world_and_an_operation_reaches_the_module`, `private_rail_order_is_quoted_and_accepted_through_intake_on_the_core_host` (the withdrawal never asked: no route) |
| G: an ended release skipped by the rebuild | `a_withdrawn_release_is_not_readmitted_after_a_restart`, `release_declared_exploited_is_not_admitted_again_at_start` (the host doesn't start) |
| A: the guest's deployment from the operation's envelope | `nested_statement_for_another_deployment_than_the_platforms_is_refused_where_the_world_names_none` (the judgement is made in the platform's deployment and signed) |
| item 11: the withdrawal's session taken where the world names none | `reserve_takes_a_withdrawals_session_for_that_operation_alone_where_the_world_names_none` |
| item 11: the session forgotten after the operation | the same |
| item 11: nothing taken where the world names sessions | `foreign_session_is_still_refused_where_the_world_names_sessions`, and the first |
| the fleet naming its reserves' holder session | `each_simulated_provider_passes_its_role_suite_through_the_platform` (found red before the seeding) |
| a dry run's validity from its question | `dry_run_asked_after_the_stand_ins_fixed_validity_is_valid_from_its_question` |
| part 1: releases admitted again in the log's order (reversed) | `restarted_core_host_admits_again_every_accepted_release_in_the_order_accepted`, `older_accepted_version_re_admitted_at_start_is_not_in_force` |
| part 1: a withdrawn release not admitted again | `a_withdrawn_release_is_not_readmitted_after_a_restart` |
| part 1: the store refusing other bytes under a version | `changed_release_is_admitted_only_through_a_new_permitted_admission` |
| part 1: a waiting release recorded by neither, the version named from the platform | `admission_alone_starts_no_release_that_needs_an_acceptance` |

Three stayed green, each because another layer holds the same line, and are recorded as such:
- part 1's "a release declared exploited not admitted again": switched off, the host hands the release to the platform
  again, whose own record holds it exploited and keeps it out of force; nothing outside the host tells the two apart.
- part 1's "stored bytes held to the assertion at start": switched off, the platform's own digest check refuses the
  changed bytes, and the release is held all the same.
- part 1's "an admission on a permitted decision only": the decision's permit is what the effect is recorded under, so
  the rule can't be switched off alone; `admission_takes_effect_only_on_a_permitted_decision` stays green under the
  other rule-offs.

`withdrawal_naming_no_session_is_still_refused` holds the stand-in's own rule, which part 4a doesn't add: it stays
green under each of item 11's rule-offs.

## T-030-14: the deployment's live calls and settings

Built by builder A, after `T-030-15` (#386) and `T-030-04` (#385), which also edit `components/core-host/`.

### What is built

- **(2) The operator's settings the deployment starts with.** A new settings section, `first_start`, names a login
  (`by`), each exchange tuple's slippage limit (`slippage_limits`, `REQ-QTE-9`) and each public node's settings
  (`public_nodes`: listed or not, and its confirmations where the operator sets them). These are the values the scenario
  assembly held for the scenarios (`F-024`'s notes). At start-up, after Core reopens, its releases are admitted again
  and the revocation list is read, the host sends each one the log holds no setting for, for its tuple or node, as a
  `set_setting` call by that login through the transport's own entry point (`CoreHost::answer`, `T-030-03`). So the
  revocation list, the register's roles and policy's decision all apply as for a call from outside, and the log holds
  the decision, the effect and its result (`T-020-49`). After the first start Core's reopen rebuilds them from the log,
  and a later change is the operator's own `set_setting` over the transport. A refusal stops the start
  (`StartRefused::FirstStart`), so the deployment never runs on settings its operator wrote but policy didn't permit.
- **(1) Reapply and the record retry** were already Core's when this row started. `T-020-61`'s round 3 moved
  `reapply_catalogue_settings` into `settings::listing`'s join, and `sync_record_retry` into Core's settings
  (`Targets::segments`). Core's reopen lists the host's holding accounts first, the deployment's own catalogue edit,
  and applies the settings it rebuilds from the log after them (steps 1 and 2). A setting set live reaches the
  catalogue, the segments' record retry and the rest through the whole `Targets` the host's `set_setting` hands Core.
  This row's reapply test checks the first against the core host. The host makes no other catalogue edit today.
- **Read access for tests and the signals to come:** `CoreHost::operator_settings`, `CoreHost::bounds` (the bounds Core
  routes and quotes under) and `CoreHost::catalogue`.
- **One edit outside the row's `Edits`:** `deployment/standalone/src/make.rs`, `T-030-02`'s code. `first_start` is a
  required settings section, so the settings `rutent-standalone make` writes would otherwise be refused by the core
  host (`missing field first_start`). It now writes the section with nothing to set, by the operator's login, so the
  first start sends no call. The row's `Edits` name only `components/core-host/`, since `T-030-02`'s deployment
  merged after the row was planned.
- **And `T-030-16`'s `releases` section there too** (the engineer, 2026-12-04): `m4`'s deployment run failed on it
  from #392's merge (run 47292675005, `missing field releases`), so `make` writes it as the core host's test
  deployment does. A guard that reads what `make` writes on every change, so the next required section fails its own
  change, follows in a change of its own: through the core host's binary, since nothing of ours depends on the core
  host's crate (`T-030-01`).

### Readings (reversible)

- **"At its first start" is per setting:** each one is set at the first start that finds the log holding none for its
  tuple or node. A start that stopped halfway through sets the rest the next time, and a tuple added to the file
  later is set at the next start. A value in the file that differs from the log's is named on the standard error and
  left to the log: the operator changed it since, through policy, and the file doesn't overrule a decided change.
- **The login is the settings':** `first_start.by` must be listed in the operator's role and hold
  `setting:slippage_limit` and `setting:public_node` where those lists aren't empty. Core itself can't set them: the
  register lists Core in the `core` role alone, which the transport refuses, and a rule-off that asks as Core turns
  every test red.
- **The example file sets none, nor do the settings `rutent-standalone make` writes** (`T-030-02`'s deployment, by
  the operator's login). The launch values (each network's confirmations under `DEC-13`, each exchange
  tuple's limit) belong to the first corridor's providers (`T-031-04` to `T-031-07`).

### What isn't here, and where it goes

- **A node listed by the deployment after Core's reopen.** The host's only edit that lists a node is the
  holding-account register's, inside Core's reopen. `T-030-16`'s releases, admitted live or again at start-up (step
  9), change the catalogue's advertisements and list no node, so no operator listing needs putting back after them. A
  wallet a release installs, listing its node, isn't built yet; whatever builds it must call
  `Settings::apply_listings` after it.
- **A route quoted under the limit.** The test checks the bounds Core hands the router. A quote bounded by the limit
  needs a priced exchange in the core host, and the first one is `T-030-02`'s deployment with the corridor's providers.

### Tests and rule-offs

The three named tests are in `components/core-host/tests/live_settings.rs`:
- `slippage_limit_from_the_deployments_settings_is_set_through_a_permitted_decision_and_bounds_the_router` (refused
  without the permission, then set, then rebuilt after a restart and not set again);
- `public_node_settings_from_the_deployments_settings_survive_a_restart` (set, rebuilt, and an operator's change over
  the transport standing over the file's after the next start);
- `catalogue_edit_by_the_deployment_is_followed_by_cores_reapply` (a node the register lists stays off the public list
  the operator took it off, at the first start and after a restart).

**Rule-offs.** Each rule switched off alone, the three tests run, the file restored and touched
(`builder-a/ruleoffs/run-030-14.py` in the agents' folder, outside the repository).

| Rule switched off | Tests that went red |
|---|---|
| the first start's settings are set | all three |
| a slippage limit the log holds isn't sent again | the slippage test |
| a public node the log holds isn't sent again (and the log's value stands) | the public-node test, the reapply test |
| a refusal stops the start | the slippage test |
| the register's edit made inside Core's reopen, before its settings | the reapply test |
| the setting asked by the settings' login, not by Core | all three |

**Local checks** (on `m4` `d44fd4e6`): fmt; clippy `-D warnings` over
`rutent-core-host` and `rutent-boundary-check`, every target, and over `deployment/`'s workspace; `rutent-standalone
make`'s settings read by `rutent-core-host restore` (refused without `first_start`); every `rutent-core-host` test binary;
`rutent-boundary-check`; licence-check; `cargo doc -p rutent-core-host` with `-D warnings`; plan-check and tag-check,
strict, 0 findings; plan-names in report mode, 0 findings.

## The deployment's settings, checked on every change (the engineer, 2026-12-04)

`m4`'s deployment run failed from #392's merge (run 47292675005) until #399's (`61c40972`), whose run on `m4`,
47322771962, passed: `T-030-16` made the core host's settings require a `releases` section that
`rutent-standalone make` didn't write, and the deployment's workflow runs only on pushes, so no pull request saw it. The engineer ruled a guard through the core host's binary, since nothing of ours links the
core host's crate (`T-030-01`, the row review of #396).

- **`rutent-core-host check SETTINGS`** reads the settings and holds them to what the host holds them to before it
  touches anything (`Settings::check`): their form (every section required, none unknown) and the registers they give
  (each permission and scope one the register knows). It opens no store, key or socket, writes nothing, and exits 0 or
  1, saying why.
- **`ci.yml`'s `deployment-settings` job**, on every change: it builds the core host and `rutent-standalone`, runs
  `make` for a run on VOS (stand-in paths) and one on the purpose-built store, and runs `check` on each run's settings.
  A section the core host comes to require now fails the change that adds it.
- **The test**, `check_refuses_settings_missing_a_required_section_and_writes_nothing` in
  `components/core-host/tests/check.rs`: the test deployment's settings pass; without `releases`, or with a permission
  the register doesn't know, `check` exits 1 naming it; the directory holds the same paths after each. With
  `Settings::check` not building the registers, the test is red.

## T-030-06: the three-replica state machine, its backup and restore (partial: part 1)

Built by builder C, in three parts (the engineer's split of 2026-12-04, as `T-031-04`'s): (1) the replicas, their spare
and their hosts' check; (2) the backup and the restore, with the orders held for the operator; (3) the cold store.
The milestone reviewer's rulings of 2026-12-04 are in the row. The backup window is fixed at 15 minutes
(`m4-backup-window`, answered 2026-12-01); the row is partial on `vos-storage-bound` alone.

### What part 1 builds

- **A spare, and a recorded replacement** (`F-010`'s `cluster.rs`). The deployment's cluster is three replicas and one
  spare (`--spares 1`): the spare is in the space, with its key, but not started. `Cluster::replace` brings it in at
  the leader, and records the agent's replicas (`replicas` in the cluster's directory), so a reattach starts those
  nodes, never the lost one. The replacement is recorded pending (`replicas.pending`, synced) before it is asked, and
  its outcome once VOS committed it, the pending record removed only then (the row reviewer's L1 on #394): a start cut
  off between the two starts the nodes of both sets, the host server asks the replacement again, which completes it,
  and while it stays unconfirmed the replica-health signal says so. VOS's replica status doesn't carry the agent's
  replicas, so they can't be read from the quorum here. The host server takes `Replace` and `Replicas` on its wire.
- **Each node's host is checked before the node starts** (`EXP-1`'s `G-37`). `ClusterConfig::host_check` names a
  program run with `RUTENT_STM_NODE` before each node's process; a node whose check fails is not spawned, and the
  error says which and why. The deployment's check is `rutent-stm-vos-host-check`, beside the host server: Linux
  x86_64, kernel 6.7 or later, and userfaultfd write-protect (`Facts::assert_jit`).
- **A degraded start is never silent** (the milestone reviewer's addition, 2026-12-04). A reattach starts the replicas
  whose hosts pass if they are a majority; for each replica not running, the server writes
  `rutent-stm-vos-serve: signal: replica health: N of 3 replicas run; ...` to its standard error, which is the core
  host's log, for `T-033-02` to export. Fewer than a majority is refused, and nothing is left running.
- **The supervisor** makes the run with `--stm-host-check`, and gains the harness's fault `fail-host RUN NODE` and its
  undoing `heal-host RUN` (the settings' host check becomes `failing-host` in front of the real one, which every other
  node still runs); `processes` now gives each process's command line.

### Readings (reversible)

1. **No online snapshot at the pinned VOS.** VOS at `5c789758` has no backup or snapshot command, and its operations
   guide counts a restored copy of a node's store as a compromised node key. Part 2's backups are the halted export,
   imported onto fresh nodes (row (2)'s "otherwise").
2. **The perf map is not checked before a node starts.** `host-check.sh`'s third check needs a node that has run the
   program; CI runs it on the build host, and each test's end holds every node it started to it (`backend_proof`).
3. **A fresh cluster with a failing host is refused**, since that node's key can't be made; only a reattach runs on
   a majority.
4. **A removed node is not added back.** Provisioning a new spare (a new key in the space) is a runbook step for
   `T-033-01`; each replica's own host in production is the cluster's address configuration, `T-030-12`'s (the
   milestone reviewer, 2026-12-04).

### Tests (part 1)

- In `deployment/bdd/tests/replicas.rs`, against the deployment: `replica_host_that_fails_the_host_check_starts_no_node`
  (`REQ-OPS-3`): node 2's host fails, the core host comes up on replicas 1 and 3 and answers, node 2's process never
  starts, the replica-health signal names it; healed, all three run, and the spare never does.
- In `components/stm/vos-program/client/tests/vos_node.rs`, in `stm-vos.yml`:
  `replica_lost_is_replaced_by_the_spare_and_the_cluster_reattached_runs_on_the_new_replicas`,
  `node_whose_host_fails_its_check_is_not_started_and_a_reattach_runs_on_the_majority` (with a lost replica's
  directory, which is not counted toward the majority: the row reviewer's L2 on #394), and
  `replacement_cut_off_before_its_outcome_is_recorded_starts_both_sets_and_completes_when_asked_again` (L1).

### Where each of the row's named tests lands (the row reviewer's L3 on #394)

| Test | Part | Against the deployment |
|---|---|---|
| `replica host that fails the host check starts no node` | 1 (#394) | here |
| `replica replaced mid order loses no order in flight` | 1 builds the replacement; the F-010 test replaces a lost replica under submits | needs an order in flight: after `T-030-16`, in the row's last PR with `T-030-02`'s order paths |
| `backup runs at least every fifteen minutes and a late one raises a signal` | 2 | `core-host`'s `tests/backup.rs`; the deployment backs up every 30 s and its drill reads the halt |
| `store restored from an export reopens core with every record acknowledged before it` | 2 | needs acknowledged orders: after `T-030-16` |
| `core reopened on a restored store moves no value twice` | 2 | needs value moved: after `T-030-16` |
| `order acknowledged inside the backup window is found from the log's copy after a restore and held for the operator` | 2 (holds and `release_held`) | needs an order in flight: after `T-030-16` |
| `held order released by the operator is fed and carries on` | 2 | needs an order in flight: after `T-030-16` |
| `archived order replays from the cold store` | 3 (`journal_bounded.rs`, three VOS nodes) | needs an ended order: after `T-030-16` |

### Part 2: the backup, the restore, and the orders held for the operator

- **The backup** (`rutent_core_host::backup`). The core host takes a halted export of the state machine every period of
  its settings' `backup` (at most 15 minutes, `WINDOW`, fixed: refused at start-up otherwise), on the thread that holds
  Core, between calls, so no submit meets the halt. Each is written synced to `backup.dir` as `stm-<ms>.json` and its
  halt measured on the core host's log (`... the state machine halted for N ms`). No backup completed within 15 minutes
  of the last raises a signal, from a thread of its own (`BackupClock`, `watch`), until one completes. The deployment
  backs up every 30 s; none is deleted (keeping them is `T-033-01`'s, off the replicas' hosts `T-030-12`'s).
- **The restore** (`rutent-core-host restore-stm SETTINGS [BACKUP]`; the supervisor's `restore-stm RUN [BACKUP]`). With
  the core host down, a marker beside the machine's directory (`stm.restore`) first says the restore is importing;
  the directory is moved aside, never removed; the backup (the latest by default) is imported onto an empty one (fresh
  VOS nodes, new keys) and resumed; and only then does the marker say it imported. Each write is synced. The core host
  refuses to start on a marker that says importing, so a restore cut off anywhere is run again, never started on half
  made, and never loses its holds (the row review of #405, L2).
- **Backups are required** in the core host's settings, and `rutent-core-host check` refuses settings without them: a
  deployment that took none would lose every order to a restore, and raise no signal (the row review of #405, M2).
- **A backup whose resume fails** may leave the state machine halted, taking no submit: the core host stops, and its
  process exits for the supervisor to start it again (the row review of #405, L3).
- **The holds** (the milestone reviewer's ruling of 2026-12-04, (1)). The core host's next start, before Core's run
  resumes or anything is fed, compares the orders whose inputs the log holds with the restored store's `orders()`, and
  holds each the store lacks: an `order_held {order, restore}` entry (core-internal, folded into 3.0.0), one fresh
  restore id per start; an order held already isn't held twice; the marker is cleared only once every hold is
  recorded. Intake holds them as it holds orders whose inputs it can't read back (`T-020-46`), but builds what they
  run on. The feed passes over their inputs; orders the store has are fed from the log as on any start, inputs newer
  than the backup included (exactly-once).
- **The release** (`release_held`, body `order`): a decided action, `Action::ReleaseHeld {order, hold}`, permitted only
  to the deployment operator's login the register lists for `release_held`; on the permit Core records the effect and
  its `done` result, intake lets the order run, and its inputs are fed from the first.

### Readings (part 2, reversible)

5. **The log's orders are the orders its inputs name.** An order opened with no input yet has no record in any store,
   so a restore loses nothing of it, and it isn't held.
6. **A release cut off between its effect and its result** leaves the order held; the operator asks again, and a new
   decision, effect and result are recorded.
7. **No digest on a backup file.** The snapshot stream carries its own counts, and the import checks the whole stream
   (`StreamCheck`) before the host takes a call.

### What waits (part 2)

- `order acknowledged inside the backup window is found from the log's copy after a restore and held for the
  operator`, `core reopened on a restored store moves no value twice`, `held order released by the operator is fed and
  carries on`, `store restored from an export reopens core with every record acknowledged before it` and `replica
  replaced mid order loses no order in flight` need an order in flight on the deployment: with `T-030-16`, as
  `T-030-02`'s order paths. Each piece is tested below them: the holds and the release in `core-orch`'s
  `tests/restored.rs`, the restore and the feed in `core-host`'s `tests/backup.rs`, the export and import of every
  acknowledged record in `vos_node.rs`'s drill, and the replacement under submits in part 1's test.
- **Part 3, the cold store**, its own PR.

### Tests (part 2)

- `core-host`'s `tests/backup.rs`: `backup_runs_at_least_every_fifteen_minutes_and_a_late_one_raises_a_signal` (the
  row's), `state_machine_restored_from_a_backup_holds_what_the_backup_held_and_the_next_start_clears_its_marker`,
  `feed_passes_over_a_held_orders_inputs_and_feeds_them_from_the_first_once_it_is_released`.
- `core-orch`'s `tests/restored.rs`: `order_held_since_a_restore_is_released_only_on_a_permitted_decision`,
  `holds_since_a_restore_are_read_from_the_log_alone`.
- `core-authz`: `deployment_operator_with_the_release_permission_is_permitted_to_release_a_held_order`,
  `release_of_a_held_order_is_refused_to_all_but_the_deployment_operators_login_holding_it`.
- `deployment/bdd/tests/backup.rs`:
  `state_machine_backed_up_on_the_deployment_is_restored_onto_fresh_nodes_and_the_core_host_comes_up_on_it`.

### Part 3: the cold store

The milestone reviewer's rulings of 2026-12-04 on part 3, in the row: format 3 with the input digests; every row of an
ended order goes cold, the actor keeping only the latest state, the index and the digests; 80% by `statvfs` as the
volume signal's default.

- **The program, format 3** (`F-010`'s `components/stm/vos-program/src/`). Three new tables: each record's input
  digest (by record id), each order's latest state (by place), and each cold row's digest. A repeat is checked against
  the input digest, never the row: an equal input in a cold row answers `AlreadyCold`, and the client reads the record.
  The next transition reads `latest`. A record written to an ended order whose last row is cold opens a new row. A read
  that reaches a cold row stops before it and answers `Refused::Cold {order, place, chunk, first, digest, seq, index}`.
  `droppable_from` lists an ended order's rows still held; `drop_archived(order, chunk, digest)` drops one only where
  its BLAKE2b-256 digest is the one named, keeping the digest, and refuses while the host is halted or importing.
- **The client** (`client/src/cold.rs`, `host.rs`). `ColdStore` keeps each row at `<order in hex>/<chunk>.rsa1`.
  `VosHost::sweep_cold` reads each droppable row, writes it, syncs the file and its directory, reads it back and
  compares, and only then asks the drop. `journal`, the halted export and a repeat's record read a cold row from the
  store and check it against the program's digest before using it.
- **The host server and the core host.** `rutent-stm-vos-serve --cold DIR --cold-share PERCENT` takes `SweepCold`,
  and writes `rutent-stm-vos-serve: signal: cold store volume: N% in use, past its 80%` past the share. The core host
  sends it every `cold_sweep.period_ms` (the deployment: 30 s, to `RUN/cold`), a setting the core host requires, as it
  does `backup` (the row review of #406, L3).
- **A sweep moves a page.** Each moves at most 64 rows (`COLD_PAGE`), on Core's thread, and the VOS client keeps a
  cursor between sweeps: the next starts from the first row the last didn't move, or from one that failed, and one
  that finds nothing past its cursor looks again from the first place, in the same sweep, for rows behind it (an order
  ended since, or a late row of one swept). After a restore every ended order is
  pending, and no sweep holds Core's thread for all of them (the row review of #406, L1). Test
  `cold_sweep_moves_one_page_at_a_time_and_carries_on_from_its_cursor` (`journal_bounded.rs`).

### Readings (part 3, reversible)

8. **BLAKE2b-256, not SHA-256**, for the digests: it is in the program's lock already (through `vos-sdk`), and SHA-256
   would add a crate to the no_std program. The locks gain only the edge. The ruling named SHA-256; the milestone
   reviewer kept BLAKE2b-256 on 2026-12-04 (the same strength, already in the lock, internal only:
   `agents/builder-c/T-030-06-RULING.md`, "Digest function"; the row review of #406, L2).
9. **A halted host drops nothing**, so an export reads a stable set of rows.
10. **The deployment's cold-store test waits on `T-030-16`**: an archived order needs an order that ends. The row's
    `archived order replays from the cold store` and the ruling's `archive row is dropped only after the cold store
    holds it` run in `journal_bounded.rs` on three VOS nodes.

## T-030-07: the reader host's deployment shape (partial: part 1)

Built by builder C, split by the engineer on 2026-12-04: (1) now, the reader host as its own process, its isolation
and its key store token's policy; Kreivo's reader, and with it the memory check over the listed readers (3), after
`T-031-02`'s part 2 (builder E); the link (2) and the certificate's rotation (4) follow.

### What part 1 builds

- **Its own process, apart from the core host.** The supervisor already ran the reader host as a process of its own
  (`T-030-02`). Its command line names its own configuration, its link's certificate and key, and its own key store's
  settings (`reader-key-store.json`, whose keys are the readers' path), and none of the core host's volume, the
  stores' copies, the state machine, the core host's settings or the key store's root token.
- **Its own key store token** (R-READER-HOST, `F-015`'s notes: the facade names no secrets path, so the token's policy
  is the bound). `make` mints `secrets/reader-host.token`. Each start of the key store writes the policy
  `rutent-reader-host`, which reads `secret/data/rutent/readers/keys/*` and nothing else, and makes the token under that
  id with that policy alone (`no_default_policy`), so it survives the key store's restart as the root token does. The
  supervisor hands the reader host that token, never the root one.
- **The harness's probe:** `rutent-standalone key-store-as-reader-host RUN METHOD PATH` prints the status the key store
  answers with the reader host's token, never the body.
- **One edit outside the row's `Edits`:** `deployment/standalone/` and `deployment/bdd/`, `T-030-02`'s code, which the
  row's tests run against; the row's `Edits` name only `components/reader-host/`, for part 3's memory check.

Checked locally against the pinned key store image (`hashicorp/vault` 2.0.3 by digest): the readers' path answers the
reader host's token 404 for a key no reader holds and 200 for one written there, every other path 403 (a core key
that exists among them), every write 403, and the token reads again after the key store's restart.
CI pulls that image from `public.ecr.aws/hashicorp/vault` instead of Docker Hub (its anonymous pull limit failed runs): the registry changed and the digest did not.

### Tests (part 1)

In `deployment/bdd/tests/reader_host.rs`: `reader_hosts_key_store_token_reads_the_readers_keys_and_nothing_else` (the
row's) and `reader_host_runs_apart_from_the_core_host_and_names_none_of_its_stores`.

### What follows

`reader host's port answers core's network and refuses any other` and `reader host sees core's own address through the
deployment's path` (2), `every listed reader at its memory bound fits the task and the kernel stops a reader before the
host` and `reader whose memory bound does not fit the task is refused at start up` (3, with Kreivo's reader), and
`reader host's certificate rotates with no listing change` (4).

## T-030-09: the test and production deployments held apart (partial)

Built by builder C. The milestone reviewer's rulings of 2026-12-04 are in the row's PR and in
`agents/builder-c/T-030-09-RULING.md`.

### What is built

- **Held apart at start-up.** The core host's settings name the deployments it is held apart from
  (`deployment.apart_from`): each one's name and the public halves of its keys, never a key's value. The core host
  refuses to start (`StartRefused::AnotherDeployment`) under one of their names, before any key is read, since the key
  store's bucket is under the name; or with one of their keys, once its own resolve. **The test and production settings
  must each list the other**: an empty `apart_from` is for a development run alone, and an empty one in either
  deployment's settings is a finding (`T-030-12` writes them; `T-030-13` re-runs these tests on production).
- **A statement of another deployment, refused under its own reason.** A provider's release assertion made for one
  deployment, brought to the other's `admit_release`, is refused by the platform for its context, and the result
  records `failed_for of_another_deployment`, a typed reason in core-internal, never a free-form one.
- **Two deployments side by side** in the deployment job: `rutent-test` (the run every other test uses) and
  `rutent-production` on ports of its own, each with its own seeds, key store, CA and three replicas, each holding the
  other apart (`identity`, `hold-apart`). The harness takes the second as `RUTENT_STANDALONE_OTHER`.

### Partial, and what it waits on

The control of the two void-elsewhere tests, the same assertion brought to its own deployment, is refused for want
of a granted provider (`refused_by_the_platform`; at the platform, exactly `Signature(NoAdvertisementThen)`). The row
stays partial until that control is an admitted release. **Follow-up: the control as an admitted release**, once
`T-030-16`'s parts 2 (the grant's terms) and 4 (a release fixture the platform verifies) merge.

### Every inbound site that checks a statement's deployment, and the test that refuses another's

| Site | Refusing test |
|---|---|
| The envelope, `Statement::check_context` (`contracts/src/provider_role/envelope.rs`) | `contracts/tests/provider-role.rs`: a statement replayed from another deployment or protocol version is refused (`REQ-PRT-1`) |
| A reader's answer, `check_reader_answer` (`contracts/src/reader/check.rs`) | `contracts/tests/reader.rs`: `ReaderMismatch::OfAnotherDeployment` |
| The catalogue's advertisements and statements (`rutent_prov::catalogue`) | `prov/tests/catalogue_advertisements.rs`: `advertisement_of_another_deployment_or_protocol_version_is_refused`, `statement_of_another_deployment_or_protocol_version_does_not_verify`, `statements_key_of_another_deployment_is_never_accepted_for_advertising` |
| The log's advertisement join (`core-audit/src/log/keys.rs`) | `core-audit/tests/log.rs`: `a_dropped_or_crossed_key_never_signs_again` |
| The entries' audit (`core-audit/src/statements`) | `core-audit/tests/statements.rs`: the "another deployment" case |
| A release's admission (`prov/src/module/admission.rs`'s `read`) | `prov/tests/module_admission_signed.rs`: `release_with_an_unverified_assertion_is_refused`; `core-host/tests/releases.rs`: `release_assertion_made_for_another_deployment_is_refused_for_its_context`; the deployment's two tests |
| The proxy's signing (`prov/src/proxy/signing.rs`) | `nested_statement_of_another_version_or_deployment_is_not_signed` |
| The proxy's advertisements (`prov/src/proxy/shared.rs`, `world`) | `proxy/tests/shared.rs`: `advertisement_of_another_deployment_is_not_admitted`; `proxy/tests/world.rs` |
| The core host's proxy (`core-host/src/platform.rs`'s `world`) | `core_host_refuses_a_proxy_set_up_for_another_deployment` (added by this row) |
| Providers' statements in the snapshot (`core-orch/src/snapshot/statements.rs`) | `core-orch/tests/snapshot_statements.rs`: `statement_of_another_deployment_is_refused_before_the_record` |
| Notices (`core-orch/src/notice/inbox.rs`) | `core-orch/tests/notice.rs`: `NotTaken::OtherDeployment` |
| A private node's answer (`core-orch/src/closing/publishers.rs`) | `core-orch/tests/closing.rs`: `answer_to_another_question_is_not_taken_as_a_private_node_record`, its case made for another deployment (added by this row) |
| The core host's start (`deployment.apart_from`) | `core-host/tests/core_host.rs` and the deployment: `core_host_refuses_another_deployments_identity_or_keys` |

### Tests

- On the deployment (`deployment/bdd/tests/apart.rs`): `statement_made_at_the_test_deployment_is_void_at_the_production_deployment`,
  `statement_made_at_the_production_deployment_is_void_at_the_test_deployment`,
  `core_host_refuses_another_deployments_identity_or_keys`.
- In `core-host`: `core_host_refuses_another_deployments_identity_or_keys`,
  `core_host_refuses_a_proxy_set_up_for_another_deployment`,
  `release_assertion_made_for_another_deployment_is_refused_for_its_context`.

### Parts 2 and 4: the link and the certificate's rotation (the engineer's (b′), 2026-12-04)

Core opens its link to the reader host only for a listed network, and the standalone deployment listed none. A
loopback RPC stand-in can't be reached: the reader host's egress refuses every special-purpose address after
resolution (`SPECIAL_PURPOSE`: loopback, private and every documentation range), and loosening that rule is out. So
a CI run lists `T-031-03`'s EVM reader at a pool under RFC 2606's `.invalid`, which never resolves. The reader starts,
its start-up checks fail at the pool, and it is started again a second later. Core's questions get the reader host's
own refusal (`checks_not_passed`), signed under the reader's statement key: the host's answer, never one a reader made.
That exercises Core's link end to end. Until the fix below (part 3), the reader didn't even start on Linux, so every
answer the link tests saw there was already the host's.

- **The transport lists and delists a public network** (`list_public_network`, `delist_public_network`): Core's own
  `change_public_network`, under the permissions it already checks, with no new action, permission or shape (the
  engineer's ruling). Tests in `core-host`'s `tests/networks.rs`: an operator lists and delists; a caller without the
  permission is refused; a listing survives a restart.
- **`make --listed-reader invalid-evm-pool`**, passed by `deployment.yml` alone. It writes:
  - the reader in `reader-host.json`;
  - its statement key's seed, which the key store holds at `secret/data/rutent/readers/keys/<reader>/<public key>`;
  - the listing in `harness.json`.
  A run made without it names no `.invalid` endpoint (`make_without_the_ci_switch_writes_no_invalid_endpoint`, the
  engineer's condition). `rutent-evm-reader` joins the release manifest. The reader host's certificate also names
  `reader-host.rutent.internal`, since a listing's subject name has two labels. `T-031-03`'s reader configuration is
  written here; its code is unchanged.
- **Both sides record each link.** The reader host records each link from Core with the address and port it came
  from (`F-015`'s `link.rs`), when started with `--log-links`: the standalone deployment's supervisor passes it, and
  a host a test starts does not (its lines landed inside libtest's result lines, the review agent's M1 on #445). The core host records the local address and port each of its links left from (Core's
  `Readers::take_link_sources`). The test matches the two socket for socket, since every process of the standalone
  deployment shares one address (the row review of #426, L1).
- **The supervisor:**
  - `reader-host-cert RUN first|next|other-ca`: the leaves issued at `make`, since nothing is issued once a run is
    made;
  - `reader-link-handshake RUN none|stranger|operator|core`: a TLS handshake from outside Core, with Core's own
    certificate as the control.

Checked locally against a reader host on a run:
- the handshake is refused for none, stranger and operator, and accepted for core;
- with the next leaf it is accepted, with the other-CA leaf refused, and with the first put back accepted again.

Tests in `deployment/bdd/tests/reader_host.rs`:
- `reader_hosts_port_answers_cores_network_and_refuses_any_other`
- `reader_host_sees_cores_own_address_through_the_deployments_path`
- `reader_hosts_certificate_rotates_with_no_listing_change`

The network rule in front of the port and the TCP pass-through are `T-030-12`'s by name.

### Part 3: the task's memory (the milestone reviewer's rulings of 2026-12-04)

- **The reader host's configuration names the task's memory**: a required
  `memory: {task_bytes, host_bytes}` (`TaskMemory`).
- **Each listed reader's bound is `READER_BOUND`**, the address space the jail bounds it at, a provider's process's
  (4 GiB).
- **Readers that fit are started; the rest are refused.** The readers that fit in what the host's own share leaves
  are started, in the configuration's order. Every bound is the same, so the order decides only which readers.
- **A refused reader is never started**:
  - its refusal is written once, naming it, its bound and the room left;
  - each question to it is answered unreadable and signed (`memory_bound_does_not_fit_the_task`), so Core raises
    its network as not started.
- **A host whose own share leaves the task no room is refused outright**, with both figures.
- **The kernel stops a reader before the host**: each reader keeps `oom_score_adj` 1000 (`T-015-05`'s jail).
- **On the deployment:** `make` writes room for each listed reader and a 512 MiB share for the host. `T-030-12`'s
  task definition sets the task's own limit.
- **Tests:**
  - `reader_whose_memory_bound_does_not_fit_the_task_is_refused_at_start_up` (`reader-host`'s `tests/memory.rs`).
    It goes red with the fit check switched off.
  - `every_listed_reader_at_its_memory_bound_fits_the_task_and_the_kernel_stops_a_reader_before_the_host`
    (`deployment/bdd/tests/reader_host.rs`). It checks that no reader is refused at start-up, that the EVM reader was
    started (its start-up requests are in the reader host's records), and on Linux that the reader host is not set to
    be killed first. That run's reader lives only for its failed checks, a few milliseconds a second, so `reader-host`'s
    jail probe (`memory_bounded_by_the_host`) holds a reader that stays up to `oom_score_adj` 1000 and its 4 GiB
    address space.

**Found on the deployment: no reader started under the release binary on Linux.** Every Linux run of the deployment
test failed: the EVM reader never ran and made no request. A scratch run (47427626438, a branch never merged) traced the
reader host:
- The launcher's child aborted a few milliseconds after each fork, before it executed anything.
- Its `pre_exec` step that raises `oom_score_adj` to 1000 (`T-015-05`, in m4 since 2026-11-27) was refused `EACCES`.
  The release binary makes the host undumpable at start (`harden_host`). A forked child inherits that until `exec`, and
  an undumpable process's `/proc/self` files belong to root. The standard library's report of the failed step then hit
  the descriptor the jail had already closed, and the child aborted.
- The reader host's tests never saw it, because their host is a dumpable test process.

The fix: the child is made dumpable for the open alone and undumpable again before it writes; its `exec` of the
launcher, a moment later, makes it dumpable in any case. `memory_bounded_by_the_host` now hardens its host first, as the
release binary does, so it holds the launcher to the deployment's conditions.

While the child is dumpable, the forked copy holds the host's memory, including any resolved keys, and a process of the
same user could in principle attach to it. The window is the few instructions between `fork` and `exec` (the open, one
`prctl`), and the write stays on the reader's own pre-exec path alone. This is the cost of the open, stated here; no
other path made the host dumpable.

On the deployment the EVM reader's pool never resolves, so `every listed reader at its memory bound fits the task and
the kernel stops a reader before the host` can check there only the memory figures and the host's `oom_score_adj`, not
a reader killed first. The in-process jail test (`memory_bounded_by_the_host`) holds the kill. The row stays partial
on that until a reader that stays up runs on the deployment.

**A restart writes while a listed network's reader is not started** (found by #445's review, where `restart.rs`
failed on the log's digest). Core raises `reader-not-started` at each start for a listed network whose reader is not
started, which is a write to the log. That is intended. The reader-host tests that list the run's reader now take it
off the listing when they end (`Deployment::listing_the_reader`), so the restart test, which holds the log and its
copies byte for byte, runs on a run with nothing listed. `listing_survives_the_core_hosts_restart` holds that the
restart's one write is that raise.

## T-030-08: running REQ-PRT-2's and REQ-PRT-4's cutovers in production (partial)

Built by builder C. The milestone reviewer's rulings of 2026-12-04 are in `agents/builder-c/T-030-08-RULING.md`.

### What is built

- **One setting, one copy** (`F-020`'s R2-3). `Platform::admit` judged a release assertion by the platform's own copy
  of the cutovers, so a caller that wired the operator's setting to the catalogue alone had the two differ. The
  platform keeps none now. `ReleaseJudge` (sealed, the catalogue alone) gives `older_versions()`, and `admit` judges by
  its envelope's current version and those. `Platform::set_cutover`, the `Cutovers` trait, `Targets.platform`,
  `relist`'s `platform` argument and the reopening platform's `cutovers()` are gone.
- **The runner, `rutent-cutover`** (`deployment/cutover/`, a member of the deployment's workspace):
  - `check CHANGELOG VERSION` holds the version's entry to the rule that each change says `Ignorable: yes` or
    `Ignorable: no`, and none that adds a protection says yes. It is the contract guard's own rule
    (`check_ignorable`, with `bullets` splitting the entry), made public for it: the guard's diff is those two
    visibility changes alone (Q3).
  - `set CHANGELOG --to NEW --from OLD --cutover DATE` checks `NEW`'s entry first, and only then sets `OLD`'s cutover
    through the operator's `set_setting`, over the transport (`rutent-core-call`).
  - `report --to NEW` reads the advertised versions and writes every provider not yet at `NEW`, with the older
    versions in force. It is one run (Q5): the deployment's scheduler runs it daily until the date and once after it
    (`T-030-12` writes the timer, `T-033-01`'s runbook names it).
- **The advertised versions' read** (Q2). core-internal's `Reads::AdvertisedVersions {}`, folded into the unreleased
  3.0.0 (the guard took it), which an operator's permitted read without a permission may be of; the register's
  `read_advertised_versions` permission (`Permission::ReadAdvertisedVersions`); and the core host's
  `read_advertised_versions` call, which policy decides and records before the catalogue is looked at.
- **A missed day is a signal** (Q5). The core host watches the reports (`cutover::ReportWatch`): for each older version
  in force whose date no report has passed, a day and an hour since the last report (or since the cutover was set)
  raises `rutent-core-host: signal: cutover report missed: ...`, written once and kept for `T-033-02`
  (`CoreHost::cutover_reports_missed`), until the next report. The last report is read back from the log at start.
- **On the deployment:** `make` gives the operator's login `setting:cutover` and `read_advertised_versions`, and the
  harness runs the runner (`harness.json`'s `cutover`).

### Partial, and what it waits on

`holdout's statement is void after the cutover date on the deployment` and `segment begun under the old version on the
deployment resolves by it after the cutover` need a provider whose advertisement the deployment accepts, a stand-in
signing under the old version (R2-1), and the second an order in flight. **Follow-up:** they wait on `T-030-16`'s
part 4 (a release the platform verifies, after part 2's grants, #404) and an order in flight, as `T-030-02`'s order
paths do (Q4). Until then the deployment's report names no provider, and each piece is tested at its own seam.

### Tests

- `platform_and_catalogue_take_their_versions_in_force_from_one_setting` (`prov`'s `module_admission_signed.rs`): one
  cutover set on the catalogue flips the catalogue's own check and the platform's admission at the same instant, and
  again when moved.
- `cutover_runner_refuses_a_change_whose_entry_does_not_say_whether_it_may_be_ignored` and
  `cutover_runner_reports_every_provider_not_yet_at_the_new_version` (`deployment/cutover/src/lib.rs`).
- `operators_read_of_the_advertised_versions_rests_on_its_permission_and_names_the_cutovers` and
  `missed_daily_cutover_report_raises_a_signal_until_the_next_report` (`core-host`'s `tests/cutover.rs`).
- On the deployment, `cutover_runner_sets_the_cutover_and_reports_on_the_deployment` (`deployment/bdd/tests/cutover.rs`).

**Rule-off.** With the platform reading no older version, the one-setting test and `T-020-54`'s
`platform_admits_a_release_assertion_under_an_older_version_only_before_its_cutover` went red.

## T-030-10: the production host's hardening (partial)

Built by builder C, next after T-030-06 (the engineer, 2026-12-04). Its plan and the milestone reviewer's rulings are
in `agents/builder-c/T-030-10-plan.md`.

### R-FUZZ: accepted for v0 (`m4-fuzz`)

`F-025`'s fuzzing verdict (R-FUZZ) asked for a coverage-guided fuzzer of the admitting compiler, run with `F-030`'s
hardening. The owner accepted its absence for v0 on the form on 2026-12-01 (`m4-fuzz`). The nightly fuzzing of the
admitting compiler is written as an `F-013` row with `M5`'s tables. This is the record of that acceptance for the
release record (`T-034-02`): v0 ships with the admitting compiler fuzzed by `F-025`'s corpus runs and the
property-based suites, not by a guided fuzzer.

### (1) The cgroup per provider process

- `rutent-prov`'s `module::cgroup` opens a cgroup v2 subtree delegated to the host. The host moves itself into a leaf
  of its own, `host`, and turns the memory, cpu and pids controllers on for the root's children.
- Each provider's process gets a child cgroup with `memory.max`, `memory.oom.group`, `cpu.max` and `pids.max`. It
  joins that cgroup between `fork` and `exec`, so its program never runs outside it, and the cgroup is removed once
  the process has ended. A process whose cgroup can't be made or joined isn't started.
- The core host's settings require `platform.cgroup`: either `"none"` or `{root, memory_bytes, cpu_quota_us,
  cpu_period_us, pids}`. The bounds default to 1 GiB, 50 ms in each 100 ms, and 64 tasks (the milestone reviewer's
  ruling, Q2); `T-033-01`'s runbook names them. A host never runs its providers unbounded by omission: a missing
  field is refused on every platform, so on Linux the host doesn't start without a subtree unless the settings say
  `"none"` (ruling Q1).
- **`"none"` in a test or production deployment's settings is a finding**, as with `apart_from` (ruling Q1). The core
  host's test support says `"none"`: its providers' cgroups are tested in `rutent-prov` under a delegated subtree.
  The standalone deployment's `make` writes `"none"` too unless given `--cgroup DIR`; the deployment workflow gives
  each deployment a subtree of its own (below), so no deployment it runs has `"none"`.
- The row's two tests are in `components/prov/tests/module_cgroup.rs`. They run on Linux under a subtree that a
  `ci.yml` step delegates to the runner's user, with the step's shell in a leaf of its own under it. The memory test
  lowers the provider's `memory.max` to 4 MiB above what it holds once started, and its stand-in writes 12 MiB
  (`touch`, the Rust stand-in's new step). The kernel's kill shows in the subtree's `memory.events`, and the other
  provider answers before and after. The CPU test spins a provider at the default quota on a clock that stands still:
  the kernel counts its periods throttled, its share of a CPU stays within the quota, and the other provider's next
  operation is throttled in none. Children get no swap (`memory.swap.max` 0), so a runner with swap stops the process
  at its bound instead of paging it out. Off Linux, and without `RUTENT_TEST_CGROUP`, the tests say they didn't run;
  CI's `RUTENT_TEST_CGROUP_REQUIRED` fails them instead.

### (2) AppArmor (`DEC-27`)

The production host's profiles are in `deployment/apparmor/rutent`, installed as `/etc/apparmor.d/rutent`. They
keep Ubuntu's restriction on unprivileged user namespaces on, and lift it only for the hosts' jails.

- **What the runner showed.** A scratch run (47416768853, a branch never merged) tried both forms on ubuntu-24.04
  with `kernel.apparmor_restrict_unprivileged_userns=1`. A host profile with `flags=(unconfined)` ignores the `Cx`
  transition, so its `unshare` is refused too. An enforcing host profile without `userns` is refused an in-process
  `unshare(CLONE_NEWUSER)`, while its `unshare`, under a child profile with `userns`, makes the full jail. The child
  can't execute a program outside its list.
- **The profiles.**
  - Each host's own profile is enforcing and has no `userns` rule. It may read and write files, use the network,
    signal its children and read their `/proc`, and execute only the release's binaries (`@{rutent_bin}/**`).
  - `unshare` runs only under the child profile `jail` (`Cx`). That child holds `userns` and what the jail does
    inside its namespaces: its capabilities there, mounts, and the pivot to an empty root.
  - `jail` executes only the jailed programs. For the core host those are the compiler and the provider; for the
    reader host, its readers.
  - The milestone reviewer's conditions on Q3 hold: `userns` is in the child profile alone, the child allows only the
    jail's exec, and a probe shows the host itself can't make a user namespace.
- **CI** (`jail-probes.yml`, job `under-profile`):
  - The sysctl stays at 1. The job loads a copy generated from the shipped file, in which only `@{rutent_bin}` (the
    build's directory) and the core host's jailed programs (plus the probe binary) change.
  - The step fails if the substitution changes any other line, so the two can't drift (the milestone reviewer's
    condition).
  - Two tests then run under `aa-exec -p rutent-core-host`:
    - `jail_probes_pass_on_the_production_host_image_under_its_profile` runs every probe whose act can run in the
      jail as shipped (all layers). Each act is refused or reaches nothing of the host's: network, IPC, hostname,
      signal, capability, filesystem, system call, and address space. The provider's own `--probe` reports no
      descriptor and its address space bounded.
    - `core_host_itself_cannot_create_a_user_namespace_under_its_profile` has a forked child of the host call
      `unshare(CLONE_NEWUSER)`, which is refused.
  - Both fail outside an enforcing profile, or with the restriction off.
- **What stays in the unprofiled job.** The layer-by-layer controls stay in the existing jobs (`--skip
  under_its_profile`). Some of them execute programs the child profile refuses by design, such as `sudo`.
  `host-users`, `root` and `privilege` aren't run in the whole jail: their acts need files the empty root doesn't
  hold.
- **Not yet probed.** The reader host's profile isn't probed under the profile yet. Its readers' path is a release
  layout (`@{rutent_bin}/readers/*`) that CI's build doesn't have. The record goes to `T-033-05`.

### (1b) `make --cgroup` and the deployment's delegated subtree

- `rutent-standalone make RUN ... --cgroup DIR` writes `platform.cgroup` as `{"root": DIR}`, at the platform's default
  bounds; without it, `"none"`. The path is kept in the run's plan.
- `deployment.yml` delegates `/sys/fs/cgroup/rutent-deployments` to the runner's user (memory, cpu and pids on), with a
  leaf `ci` for the steps' shells and a directory each for the test and the production deployment. A step that starts
  or restarts a process enters `ci` first, so each core host can move itself into `<dir>/host`: the common ancestor is
  the delegated root.
- Tests: `make_names_the_delegated_cgroup_in_the_core_hosts_settings` (the settings) and, against the running
  deployment, `core_host_runs_in_a_cgroup_under_the_delegated_subtree` (the core host in `host`, the controllers on).
  **Not reached:** a provider's own cgroup in the deployment. The platform admits no release yet, so the deployment
  runs no provider; that half waits for one. `rutent-prov`'s `module_cgroup` tests cover the providers' cgroups
  meanwhile.
- Green runs' ids: to be added when the row closes.

### (3) The scan of the deployment's stores (R-SCAN)

`deployment/bdd/tests/stores_scan.rs`, `deployments_stores_after_a_full_run_hold_no_credential_or_key`, runs last
(its file sorts after the others) so the other tests have driven the deployment first.

- **What it seeks:** each secret `make` wrote under `secrets/` (the leaves' private keys, both tokens, the key seeds
  and the readers' seeds) and each caller's private key, as written, decoded from base64 or PEM, in hex and in both
  base64 alphabets, padded or not.
- **Where it looks:** every other file of the run: the core host's volume (log, evidence store, checkpoints), the
  copies, the publication point, the state machine's cluster and each process's standard output and error. `secrets/`
  and `callers/` are where the keys live, so they aren't searched.
- **It can see:** it finds each form of a value planted in a scratch file, finds nothing in a clean one, and refuses a
  run whose `host`, `copies`, `stm` or `logs` holds nothing.
- **Not reached:** a value encoded another way, and balances (`T-024-20`'s). The proxy's use records are the processes'
  logs here: the proxy keeps no store of its own yet. Green run id: to be added when the row closes.

### Still to build

Nothing of T-030-10's parts: all are merged (#440, #460, #465, #468). The green runs' ids go here when the row closes.

## T-030-02's remainder, step 1: the simulated providers can join the test deployment

`make --sim-guests DIR` (the deployment job's test deployment, not production's) makes a run the simulated reserve and
exchange can join. The plan is `agents/builder-c/T-030-02-end-to-end-plan.md`; this is its step 1.

- **The proxy** holds a role `providers` over the key store (`rutent/providers/keys`, `.../secrets`) and names both
  simulated providers as its providers; `platform.tokens` names the role's token (`secrets/providers.token`).
- **The key store**, each start: each provider's statement key under `rutent/providers/keys/<provider>/<public>`, and
  the role's token under the policy `rutent-providers`, which reads that path and nothing else.
- **The settings** give the operator `accept_module`, `withdraw_release`, `revoke_release`,
  `declare_exploited` and the evidence floor. Each publisher's account at its ledger node, which the core host's rig
  has from the start, comes with `rutent-standalone register-sim-providers RUN` and the next start of the core host:
  a register that holds the accounts from the first start has the host read their balances at every tick, which
  appended to its log while it started, before any provider was admitted, and failed `restart.rs`'s check that a
  restart leaves the log as it was (run 47652827512, the row review's High).
- **The harness** is handed the binaries' directory, the file of the providers' seeds (under `secrets/`, so the
  stores scan seeks them) and each statement key's public half; no seed is in `harness.json`.
- **CI** builds the guests (`components/prov/module-guests/sim/build.sh`) before the release binaries. They are
  components the platform loads, not processes, so the release manifest does not list them.
- Not yet: the customer, the advertisement, the grant and the admission (steps 2 and 3).

### Step 2: the simulated reserve joins over the transport

`deployment/bdd/src/sim.rs` is the harness's counterpart of `core-host`'s rig: it makes the reserve's advertisement and
release assertion and signs them with the reserve's own advertising key (the seeds' file under `secrets/`; the
canonical form of these statements is `serde_json`'s compact text, whose members are in name order). The operator's
calls then run over the transport: `grant`, `advertise`, the evidence floor on each tuple, `admit_release` and
`change_release` (accept). The operator holds `change:grant` for it.

`bdd/tests/sim_join.rs` (it sorts after `scenarios`, before `stores_scan`, which then searches the state it leaves):
registers the publishers' accounts with `register-sim-providers` and restarts the core host, joins the reserve, admits
and accepts its first release, and restarts the core host again on that log, which re-admits the accepted release at
start (`T-030-16`). **Not reached yet:** an order through the reserve (step 3), which also makes a provider process run
and shows it in its cgroup. Green run id: to be added when the row closes.

## T-030-02's remainder, steps 3 and 5a: a customer's order on the deployment (#485, #486, #494, #504)

- **The customer** (`customer-login`, party `customer-party`) is a caller of every run; the register's `accounts`
  (`acct-1`, `dest-acct`) come with `register-sim-providers`, as the publishers' accounts do.
- **Orders through the transport** (`sim_order`, `sim_reopen`, `sim_retry`): quoted, accepted, told after a core-host
  kill and restart; the order reopened and quoted again; an acceptance repeated twice records nothing more about the
  order but the trail's own reads (`check_read`, `decide`). `T-030-15`'s "two quote-dependent tests" are
  `T-030-01`'s two, which `sim_retry` and `sim_reopen` are; the half of the reopen test that carries a need a verifier
  answers stays in `core-orch`'s `intake.rs`, as the deployment has no verifier.
- **After a kill the platform holds a provider's releases until the operator confirms them** (`T-013-11`):
  `change_release` `confirm`, permission `change:confirm_releases`. Nothing of a provider runs till then, and an
  order is quoted `no_route_right_now` meanwhile. `Sim::ready` confirms; any test that kills the core host must.
- **The credential** the reserve's module resolves (`api-key`) is seeded in the key store and is among `stores_scan`'s
  secrets. **`secret uses of the production proxy reach the log` (`REQ-MDL-8`) is not shown on the deployment**: an
  accepted order stays `accepted` and nothing in the trail (no handover, no proxy use) shows an operation that resolves
  the credential, so the test (tried in #504, with its run's kinds) was withdrawn rather than loosened. It waits on an
  order that reaches the reserve's withdrawal (the same the public-rail end-to-end order needs), which the customer's
  five intake calls don't drive; the in-process proof of the drain stays in `prov` and `core-orch`.
  **Why it doesn't run (read 2026-12-07, by ticking the core host in process on `joined.rs`'s accepted private-rail
  order):** Core's run does pick the accepted order up on the host's ticks, and the route guard refuses it every tick,
  `NoPublicRecord(1)`, class `no_route_right_now`, at the order's final deposit (`segments/mod.rs`'s `closable`:
  `Evidenced::can_close` is false, because the deposit's destination is the sim reserve's outer node, which is no private
  rail with a public source (its inner ledger is private), and its network has no reader rules on the host). Nothing is
  handed to the reserve, so no withdrawal and no proxy use. The order that reaches the reserve's withdrawal on the
  deployment is a **public-rail** one: a destination network with a started reader. It is not blocked by `T-030-21`'s
  pull (which matters once a withdrawal is handed over and the reserve answers with no result). The ruled design
  (the engineer, 2026-12-07): one sim chain service (`sim_chain`, #530: the chain alone keeps the network's record; a
  provider's movement is reported at its ingest endpoint, a reader reads it at its peer endpoint), a sim reader the
  reader host starts for the network, the provider host's egress name override and one named trusted CA (test profile
  only; the production start check refuses either, with a test), then `sim_run.rs`. Parts: the chain (merged), the egress
  half (builder B), the standalone wiring and `sim_run.rs` (this row).
  The credential's scan is only as strong as that test: until a run shows the module resolving `api-key` and the use
  recorded, `stores_scan` shows the value is in no file, not that anything ever held it in a path a record could leak.

## Green runs on the deployment (recorded 2026-12-07)

The `standalone` job's run 47761960031 (job 146438250568, #504's head `afe90f7f`, on `m4` as of #494) is green with every
test file of `deployment/bdd/tests/`. The ids the rows asked for:

- **`T-030-05`'s restore drill against the deployment** (`restore.rs`):
  `log_and_checkpoints_restored_on_the_deployment_from_their_copies_keep_every_receipt_and_the_publication_point`,
  `tampered_copy_of_the_log_restores_but_the_core_host_refuses_to_start_and_its_transport_never_listens` and
  `core_host_refused_after_its_state_machine_started_leaves_nothing_running_and_the_next_start_comes_up_and_answers`,
  all `ok` in that run. `T-030-05` can close on it.
- **`T-030-10`** (the stores' scan, the jail and the cgroups): `stores_scan.rs` in the same run, with the reserve's
  credential among the secrets it seeks (#504); `core_host_runs_in_a_cgroup_under_the_delegated_subtree`
  (`deployment.rs`); the jail's AppArmor profiles run in `jail-probes`' `under-profile` job on `m4`.
- **`T-030-02`'s order tests**: `sim_join`, `sim_order`, `sim_reopen`, `sim_retry` in the same run.

## T-030-11: the network list on the deployment, and `--listed-reader` retired

`deployment/networks/` holds the lists (`test.json`, and `production.json`, a template: `TBD` where a value is
`rutent-internal`'s, which `--networks-overlay` fills and `up` insists on). `make --networks FILE` configures the reader
host's readers and writes one listing per network (`networks.json`); `up` lists each once at a run's first start by the
operator's `list_public_network` and records what Core told (`networks.listed`). The one-off `--listed-reader
invalid-evm-pool` is retired: the EVM reader at a pool that never resolves is the test list's `evm-test` entry, and the
three reader-host tests that listed it by hand (`reader_host.rs`) run on the **listed run** (`RUTENT_STANDALONE_LISTED`, a
third deployment beside the test one and production's, ports 18480, the purpose-built state machine). The test
deployment is made with no list on purpose: a listed network whose reader never starts writes `reader-not-started` to
the log at each start, and the restart test holds the log and its copies byte for byte.

**Listing happens only at a run's first start.** The deployment gives an operator no way to list or delist a network on a
running deployment: `up` lists the file's networks once, and a restart lists nothing. The tests do not claim otherwise; a
listing on a running deployment is the operator's own `list_public_network` through Core's operator interface, which Core's
tests cover (`T-020-49`). The reader host's own-address check and its port probe are one test (`reader_host.rs`), so no
order among the file's tests matters: the check reads the log's first link, Core's own, made at the run's first start; a test
that probes the host with Core's certificate (rotation, the port test) logs a later link Core never opened.

## The simulated network's reader on the deployment (`T-030-02`, the sim reader PR, 2026-12-07)

A stand-in, named as one: the reader host of a **test** run (`make --sim-guests DIR --sim-reader PROGRAM --sim-chain
ADDR:PORT`) runs `rutent-scenarios`' `sim_reader` example in light-client mode for the simulated reserve's network
(`sim-reserve-a-bank`), which reads that network only through the host's light-client rule, at the sim chain service's
peer endpoint (`sim_chain`, #530), and never from a provider host's records: a movement is confirmed only where the chain
recorded it at its ingest endpoint. The egress layer holds a light client's peer to a public address, so the network's
peer is named by a TEST-NET-3 address (`203.0.113.7:30333`, which routes nowhere) that the reader host's test-profile
dialer maps, exactly, to the chain's own. That mapping is the reader host's one test-only power, `sim_dial`, and it is
checked with every other such power by one setting, `profile` (`rutent_prov::profile`: production unless the
configuration says `test`): a production-profile host refuses `sim_dial` at start naming the address
(`HostConfig::check`, `components/reader-host/tests/profile.rs`), and a test one prints a `SIM` line naming each mapped
address. `make` writes no profile and no mapping on a run made without the flags (`deployment/standalone/tests/make.rs`).
The reader's key is seeded like the EVM reader's. The test `sim_chain_reader.rs` shows, through a real reader host and
Core's own adapter, that the reader passes its start-up checks against the chain, that a movement the chain never
recorded is unknown whatever a provider says, and that one the chain recorded is final.
