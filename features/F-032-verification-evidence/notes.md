# F-032: Verification evidence: notes

## T-032-02: BDD against the deployment (partial)

Built by builder A on `m4` after `T-030-02`'s first part (#389), `T-031-03` (#374) and `T-031-10` (#383). The engineer's
ruling of 2026-12-04: build against what the deployment offers now; the order path waits on `T-030-16`'s later parts,
as `T-030-02`'s row does, and the live EVM run waits on `act-evm-test-endpoints`. The row stays partly met.

### What runs on the deployment now

The tests are in `deployment/bdd/tests/`, run by the deployment's workflow against the standalone deployment
through its transport alone (`rutent-core-call`), its processes controlled through `rutent-standalone`. They passed in
the deployment's run 47378527216, on this branch's push at `544ea897` on `m4` `23a3d78f` (the state machine on VOS),
every test of the deployment's workspace with them; before the rebases they passed in runs 47374182091 (`2c729eed`),
47352674235 (`d9833a40`), 47338293361 (`3d2ce6e7`) and 47323464599 (`795961a2`).

- `authenticated_caller_on_the_deployment_is_still_refused_where_policy_denies` (`AC-25`, `REQ-AUZ-1`), in
  `policy.rs`: the regulator's examiner setting the operator's fee in the regulator's role, and the operator's login
  setting a public node's listing it holds no permission for, are each answered by Core, refused by policy, carried out
  by neither, and recorded refused naming the caller, with no effect after.
- `scenario_suite_runs_against_the_deployment_through_its_transport` (`DEC-18`), in `scenarios.rs`: reads the table
  below; each scenario listed as run has its test in `deployment/bdd/tests/` with the `verifies:` tags of the `M3`
  scenario it stands for, and each one not run names its reason. It needs a deployment up, so it runs with the suite.
- `M3`'s scenarios run here, each in `scenarios.rs` and keeping its tags:

| `M3` scenario | File | Test on the deployment | What isn't run yet |
|---|---|---|---|
| `regulator_holding_the_read_permission_is_handed_the_trail_and_the_read_is_recorded` | `assembly_policy.rs` | `regulator_holding_the_read_permission_is_handed_the_trail_and_the_read_is_recorded_on_the_deployment` | the trail's statements by commitment alone: the deployment has no statement before an order |
| `caller_without_the_read_permission_is_handed_nothing_of_the_trail` | `assembly_policy.rs` | `caller_without_the_read_permission_is_handed_nothing_of_the_trail_on_the_deployment` | another regulator's login, the customer's, and the deployment's policy refusing: the registers list no such login, and the refusing policy is the assembly's hook |
| `read_grant_revoked_and_granted_again_before_core_reopens_is_held_through_the_assembly` | `assembly_policy.rs` | `read_grant_revoked_and_granted_again_before_core_reopens_is_held_on_the_deployment` | nothing: the reopen is the core host killed and started again |

The `M3` originals each start from an accepted order; on the deployment they start from its empty log.

### `M3`'s scenarios not run yet, by file

625 scenarios in 58 files: the three above, run here partly, and 622 that don't run through the transport alone
today. Of those 622, 25 need an order run end to end, 481 need simulated providers, readers, faults or a clock set up
from outside, and 116 read or tamper with Core's internals (`assembly_policy.rs`'s other 15 among them). The table
gives each file's whole count, so `assembly_policy.rs`'s 18 include the three run here, and its "Needs" totals come to
625. The suite's named test holds the table to the files: every file listed, each with as many scenarios as it holds. `T-032-05` makes the simulated ones runnable from outside; the order ones run once `T-030-16`'s
later parts and `T-030-02`'s end-to-end order land; the internal ones stay in-process, where `M3` runs them.

| File | Scenarios | Needs | Why not run yet |
|---|---|---|---|
| `acceptance.rs` | 4 | order | an order quoted and run end to end (`T-030-16`'s later parts, then `T-030-02`'s end-to-end order) |
| `assembly.rs` | 5 | internal | Core's internals read or tampered with directly (the log, the disk, the registers or the engine): no transport equivalent; covered in-process |
| `assembly_arrivals.rs` | 3 | sim | simulated providers, readers or faults, or a simulated clock, set up from outside (`T-032-05`) |
| `assembly_hand_on.rs` | 2 | internal | Core's internals read or tampered with directly (the log, the disk, the registers or the engine): no transport equivalent; covered in-process |
| `assembly_intake.rs` | 8 | order | an order quoted and run end to end (`T-030-16`'s later parts, then `T-030-02`'s end-to-end order); its three intake refusals need a customer login the deployment's registers don't list |
| `assembly_policy.rs` | 18 | internal | 15 start from an accepted order and call policy beside the engine; 3 run here partly (above) |
| `assembly_real_wallet.rs` | 38 | sim | simulated providers, readers or faults, or a simulated clock, set up from outside (`T-032-05`) |
| `assembly_stuck.rs` | 2 | sim | simulated providers, readers or faults, or a simulated clock, set up from outside (`T-032-05`) |
| `assembly_wiring.rs` | 11 | internal | Core's internals read or tampered with directly (the log, the disk, the registers or the engine): no transport equivalent; covered in-process |
| `audit_scenarios.rs` | 7 | internal | Core's internals read or tampered with directly (the log, the disk, the registers or the engine): no transport equivalent; covered in-process; its erasure refusals need a cited statement, so an order, first |
| `authz_scenarios.rs` | 4 | internal | Core's internals read or tampered with directly (the log, the disk, the registers or the engine): no transport equivalent; covered in-process |
| `bulk_measures.rs` | 2 | sim | simulated providers, readers or faults, or a simulated clock, set up from outside (`T-032-05`) |
| `charge_check.rs` | 18 | sim | simulated providers, readers or faults, or a simulated clock, set up from outside (`T-032-05`) |
| `closing.rs` | 9 | sim | simulated providers, readers or faults, or a simulated clock, set up from outside (`T-032-05`) |
| `deposit_destination.rs` | 5 | sim | simulated providers, readers or faults, or a simulated clock, set up from outside (`T-032-05`) |
| `deposit_waits.rs` | 4 | sim | simulated providers, readers or faults, or a simulated clock, set up from outside (`T-032-05`) |
| `ending.rs` | 4 | sim | simulated providers, readers or faults, or a simulated clock, set up from outside (`T-032-05`) |
| `execution.rs` | 6 | sim | simulated providers, readers or faults, or a simulated clock, set up from outside (`T-032-05`) |
| `execution_routes.rs` | 7 | sim | simulated providers, readers or faults, or a simulated clock, set up from outside (`T-032-05`) |
| `failure.rs` | 9 | sim | simulated providers, readers or faults, or a simulated clock, set up from outside (`T-032-05`) |
| `gross_charged.rs` | 8 | sim | simulated providers, readers or faults, or a simulated clock, set up from outside (`T-032-05`) |
| `hand_on.rs` | 30 | sim | simulated providers, readers or faults, or a simulated clock, set up from outside (`T-032-05`) |
| `hand_on_record.rs` | 7 | internal | Core's internals read or tampered with directly (the log, the disk, the registers or the engine): no transport equivalent; covered in-process |
| `holds.rs` | 7 | sim | simulated providers, readers or faults, or a simulated clock, set up from outside (`T-032-05`) |
| `invariants.rs` | 19 | sim | simulated providers, readers or faults, or a simulated clock, set up from outside (`T-032-05`) |
| `landing.rs` | 5 | sim | simulated providers, readers or faults, or a simulated clock, set up from outside (`T-032-05`) |
| `log-handles.rs` | 2 | internal | Core's internals read or tampered with directly (the log, the disk, the registers or the engine): no transport equivalent; covered in-process |
| `log_oracle_property.rs` | 2 | internal | Core's internals read or tampered with directly (the log, the disk, the registers or the engine): no transport equivalent; covered in-process |
| `measures_called.rs` | 5 | sim | simulated providers, readers or faults, or a simulated clock, set up from outside (`T-032-05`) |
| `module_scenarios.rs` | 9 | sim | simulated providers, readers or faults, or a simulated clock, set up from outside (`T-032-05`); `promote`, `roll_back` and `change_release` need provider releases and orders |
| `notices.rs` | 1 | order | an order quoted and run end to end (`T-030-16`'s later parts, then `T-030-02`'s end-to-end order) |
| `order_run.rs` | 6 | order | an order quoted and run end to end (`T-030-16`'s later parts, then `T-030-02`'s end-to-end order) |
| `person_records.rs` | 4 | sim | simulated providers, readers or faults, or a simulated clock, set up from outside (`T-032-05`) |
| `presence.rs` | 3 | sim | simulated providers, readers or faults, or a simulated clock, set up from outside (`T-032-05`) |
| `private_nodes.rs` | 18 | sim | simulated providers, readers or faults, or a simulated clock, set up from outside (`T-032-05`) |
| `protocol_cutover.rs` | 5 | sim | simulated providers, readers or faults, or a simulated clock, set up from outside (`T-032-05`) |
| `publishers_binding.rs` | 5 | sim | simulated providers, readers or faults, or a simulated clock, set up from outside (`T-032-05`) |
| `publishers_record.rs` | 21 | sim | simulated providers, readers or faults, or a simulated clock, set up from outside (`T-032-05`) |
| `publishers_record_retry.rs` | 1 | sim | simulated providers, readers or faults, or a simulated clock, set up from outside (`T-032-05`) |
| `quoting.rs` | 2 | order | an order quoted and run end to end (`T-030-16`'s later parts, then `T-030-02`'s end-to-end order) |
| `reader_adapter.rs` | 20 | sim | simulated providers, readers or faults, or a simulated clock, set up from outside (`T-032-05`); the reader host runs no reader |
| `recalc.rs` | 25 | sim | simulated providers, readers or faults, or a simulated clock, set up from outside (`T-032-05`) |
| `recorded_ends.rs` | 5 | internal | Core's internals read or tampered with directly (the log, the disk, the registers or the engine): no transport equivalent; covered in-process |
| `reliance.rs` | 6 | internal | Core's internals read or tampered with directly (the log, the disk, the registers or the engine): no transport equivalent; covered in-process |
| `reopened.rs` | 12 | sim | simulated providers, readers or faults, or a simulated clock, set up from outside (`T-032-05`) |
| `repeat_joined.rs` | 1 | sim | simulated providers, readers or faults, or a simulated clock, set up from outside (`T-032-05`) |
| `report_pairs.rs` | 7 | sim | simulated providers, readers or faults, or a simulated clock, set up from outside (`T-032-05`) |
| `reversing.rs` | 7 | sim | simulated providers, readers or faults, or a simulated clock, set up from outside (`T-032-05`) |
| `routing.rs` | 4 | order | an order quoted and run end to end (`T-030-16`'s later parts, then `T-030-02`'s end-to-end order) |
| `secrets_scan.rs` | 17 | internal | Core's internals read or tampered with directly (the log, the disk, the registers or the engine): no transport equivalent; covered in-process |
| `segments.rs` | 33 | internal | Core's internals read or tampered with directly (the log, the disk, the registers or the engine): no transport equivalent; covered in-process |
| `sim_providers.rs` | 15 | sim | simulated providers, readers or faults, or a simulated clock, set up from outside (`T-032-05`) |
| `sim_readers.rs` | 12 | sim | simulated providers, readers or faults, or a simulated clock, set up from outside (`T-032-05`) |
| `simulated_faults.rs` | 28 | sim | simulated providers, readers or faults, or a simulated clock, set up from outside (`T-032-05`) |
| `stuck.rs` | 50 | sim | simulated providers, readers or faults, or a simulated clock, set up from outside (`T-032-05`) |
| `stuck_hand_on.rs` | 22 | sim | simulated providers, readers or faults, or a simulated clock, set up from outside (`T-032-05`) |
| `stuck_mover.rs` | 27 | sim | simulated providers, readers or faults, or a simulated clock, set up from outside (`T-032-05`); `decide_stuck` and `move_stuck` need a stuck part first |
| `verifier.rs` | 8 | sim | simulated providers, readers or faults, or a simulated clock, set up from outside (`T-032-05`) |

### The row's named tests that wait

- `core killed mid order on the deployment carries the order on after its restart` and `provider process killed mid
  segment on the deployment leaves no effect without its record`: an order, and a provider process, which starts with a
  release the platform admits (`T-030-16`). The supervisor ends either alone, the core host running on: a VOS
  replica by `kill-replica`, and a provider's process by `kill-provider`, each a child in the core host's process
  group (the engineer's go-ahead of 2026-12-04). `kills.rs` kills replica 3 on the deployment and finds the core host
  on the other two taking a call; `kill-provider` refuses there, since no provider's process runs until the platform
  admits a release.
- `reader host killed mid question leaves the segment unread and grades nothing down`: a segment in flight and a reader
  the reader host runs (`T-030-07`, `T-031-02`); the reader host runs none.
- `evm reader answers final at its depth against a live evm test network through the deployments reader host`: the
  pool's endpoints as CI secrets (`act-evm-test-endpoints`), and the reader host's deployment with the EVM reader.

### Readings (reversible)

- **The suite's named test checks the listing.** "The scenario suite runs against the deployment" is read as each
  scenario taken up being its own test on the deployment, keeping its tags, with the named test holding this table to
  them; a single test running every scenario would hide which one failed.
- **Each scenario's test keeps its name**, ending `_on_the_deployment` in place of `_through_the_assembly`, or added.

### Found in the deployment while building

- **The operator couldn't revoke a regulator's read.** The deployment's registers gave the operator's login
  `grant_read` but not `revoke_read`; `rutent-standalone make` now gives it both (its own commit; the engineer accepted
  it on 2026-12-04: revoking only narrows access).
- **The deployment didn't start on `m4` from #392's merge**: `make` didn't write `T-030-16`'s `releases` section. #399
  fixed it (`m4`'s run 47322771962 passed), and #400's `deployment-settings` job checks what `make` writes on every
  change.
