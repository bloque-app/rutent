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
  the core host.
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
