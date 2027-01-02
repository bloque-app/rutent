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

780 scenarios in 71 files: the three above, run here partly, and 777 that don't run through the transport alone
today. Of those 777, 25 need an order run end to end, 507 need simulated providers, readers, faults or a clock set up
from outside, and 245 read or tamper with Core's internals (`assembly_policy.rs`'s other 15 among them). The table
gives each file's scenarios by what they need, one row per need, so `assembly_policy.rs`'s 18 include the three run
here, and its "Needs" totals come to 780. The suite's named test holds the table to the files: every file listed, its
rows together holding as many scenarios as it does, and each internal one of a file that also has another row named
below. `T-032-05` makes the simulated ones runnable from outside; the order ones run once `T-030-16`'s later parts and
`T-030-02`'s end-to-end order land; the internal ones stay in-process, where `M3` runs them.

| File | Scenarios | Needs | Why not run yet |
|---|---|---|---|
| `acceptance.rs` | 4 | order | an order quoted and run end to end (`T-030-16`'s later parts, then `T-030-02`'s end-to-end order) |
| `assembly.rs` | 5 | internal | Core's internals read or tampered with directly (the log, the disk, the registers or the engine): no transport equivalent; covered in-process |
| `assembly_arrivals.rs` | 2 | sim | simulated providers, readers or faults, or a simulated clock, set up from outside (`T-032-05`) |
| `assembly_arrivals.rs` | 6 | internal | the 6 named below: Core's internals read or tampered with directly (the log, the disk, the registers or the engine): no transport equivalent; covered in-process |
| `assembly_hand_on.rs` | 2 | internal | Core's internals read or tampered with directly (the log, the disk, the registers or the engine): no transport equivalent; covered in-process |
| `assembly_intake.rs` | 8 | order | an order quoted and run end to end (`T-030-16`'s later parts, then `T-030-02`'s end-to-end order); its three intake refusals need a customer login the deployment's registers don't list |
| `assembly_policy.rs` | 18 | internal | 15 start from an accepted order and call policy beside the engine; 3 run here partly (above) |
| `assembly_real_wallet.rs` | 40 | sim | simulated providers, readers or faults, or a simulated clock, set up from outside (`T-032-05`) |
| `assembly_real_wallet.rs` | 13 | internal | the 13 named below: Core's internals read or tampered with directly (the log, the disk, the registers or the engine): no transport equivalent; covered in-process |
| `assembly_stuck.rs` | 4 | sim | simulated providers, readers or faults, or a simulated clock, set up from outside (`T-032-05`) |
| `assembly_stuck_parties.rs` | 2 | sim | simulated providers, readers or faults, or a simulated clock, set up from outside (`T-032-05`) |
| `assembly_wiring.rs` | 11 | internal | Core's internals read or tampered with directly (the log, the disk, the registers or the engine): no transport equivalent; covered in-process |
| `audit_scenarios.rs` | 7 | internal | Core's internals read or tampered with directly (the log, the disk, the registers or the engine): no transport equivalent; covered in-process; its erasure refusals need a cited statement, so an order, first |
| `authz_scenarios.rs` | 4 | internal | Core's internals read or tampered with directly (the log, the disk, the registers or the engine): no transport equivalent; covered in-process |
| `bulk_measures.rs` | 2 | sim | simulated providers, readers or faults, or a simulated clock, set up from outside (`T-032-05`) |
| `charge_check.rs` | 14 | sim | simulated providers, readers or faults, or a simulated clock, set up from outside (`T-032-05`) |
| `charge_check.rs` | 4 | internal | the 4 named below: Core's internals read or tampered with directly (the log, the disk, the registers or the engine): no transport equivalent; covered in-process |
| `closing.rs` | 10 | internal | drives `Closing` and the catalogue directly, as components, not through Core: no transport equivalent; covered in-process |
| `deposit_destination.rs` | 5 | sim | simulated providers, readers or faults, or a simulated clock, set up from outside (`T-032-05`) |
| `deposit_waits.rs` | 4 | sim | simulated providers, readers or faults, or a simulated clock, set up from outside (`T-032-05`) |
| `destination_confirm.rs` | 14 | sim | simulated providers, readers or faults, or a simulated clock, set up from outside (`T-032-05`) |
| `destination_confirm_filed.rs` | 1 | sim | simulated providers, readers or faults, or a simulated clock, set up from outside (`T-032-05`) |
| `ending.rs` | 4 | sim | simulated providers, readers or faults, or a simulated clock, set up from outside (`T-032-05`) |
| `ending.rs` | 1 | internal | the one named below: Core's internals read or tampered with directly (the log, the disk, the registers or the engine): no transport equivalent; covered in-process |
| `execution.rs` | 6 | sim | simulated providers, readers or faults, or a simulated clock, set up from outside (`T-032-05`) |
| `execution_routes.rs` | 6 | sim | simulated providers, readers or faults, or a simulated clock, set up from outside (`T-032-05`) |
| `execution_routes.rs` | 1 | internal | the one named below: Core's internals read or tampered with directly (the log, the disk, the registers or the engine): no transport equivalent; covered in-process |
| `failure.rs` | 9 | sim | simulated providers, readers or faults, or a simulated clock, set up from outside (`T-032-05`) |
| `gross_charged.rs` | 8 | sim | simulated providers, readers or faults, or a simulated clock, set up from outside (`T-032-05`) |
| `guard_refusal.rs` | 9 | sim | simulated providers, readers or faults, or a simulated clock, set up from outside (`T-032-05`) |
| `hand_on.rs` | 29 | sim | simulated providers, readers or faults, or a simulated clock, set up from outside (`T-032-05`) |
| `hand_on.rs` | 1 | internal | the one named below: Core's internals read or tampered with directly (the log, the disk, the registers or the engine): no transport equivalent; covered in-process |
| `hand_on_record.rs` | 7 | internal | Core's internals read or tampered with directly (the log, the disk, the registers or the engine): no transport equivalent; covered in-process |
| `held_release.rs` | 3 | sim | simulated providers, readers or faults, or a simulated clock, set up from outside (`T-032-05`) |
| `held_release_stuck.rs` | 2 | sim | simulated providers, readers or faults, or a simulated clock, set up from outside (`T-032-05`) |
| `holds.rs` | 7 | sim | simulated providers, readers or faults, or a simulated clock, set up from outside (`T-032-05`) |
| `invariants.rs` | 18 | sim | simulated providers, readers or faults, or a simulated clock, set up from outside (`T-032-05`) |
| `invariants.rs` | 1 | internal | the one named below: Core's internals read or tampered with directly (the log, the disk, the registers or the engine): no transport equivalent; covered in-process |
| `landing.rs` | 4 | sim | simulated providers, readers or faults, or a simulated clock, set up from outside (`T-032-05`) |
| `landing.rs` | 1 | internal | the one named below: Core's internals read or tampered with directly (the log, the disk, the registers or the engine): no transport equivalent; covered in-process |
| `log-handles.rs` | 2 | internal | Core's internals read or tampered with directly (the log, the disk, the registers or the engine): no transport equivalent; covered in-process |
| `log_oracle_property.rs` | 2 | internal | Core's internals read or tampered with directly (the log, the disk, the registers or the engine): no transport equivalent; covered in-process |
| `measures_called.rs` | 5 | sim | simulated providers, readers or faults, or a simulated clock, set up from outside (`T-032-05`) |
| `module_scenarios.rs` | 8 | sim | simulated providers, readers or faults, or a simulated clock, set up from outside (`T-032-05`); `promote`, `roll_back` and `change_release` need provider releases and orders |
| `module_scenarios.rs` | 1 | internal | the one named below: Core's internals read or tampered with directly (the log, the disk, the registers or the engine): no transport equivalent; covered in-process |
| `notices.rs` | 1 | order | an order quoted and run end to end (`T-030-16`'s later parts, then `T-030-02`'s end-to-end order) |
| `order_run.rs` | 6 | order | an order quoted and run end to end (`T-030-16`'s later parts, then `T-030-02`'s end-to-end order) |
| `payer_instruction.rs` | 23 | internal | Core's internals read or tampered with directly (the log, the disk, the registers or the engine): no transport equivalent; covered in-process |
| `person_records.rs` | 2 | sim | simulated providers, readers or faults, or a simulated clock, set up from outside (`T-032-05`) |
| `person_records.rs` | 2 | internal | the 2 named below: Core's internals read or tampered with directly (the log, the disk, the registers or the engine): no transport equivalent; covered in-process |
| `presence.rs` | 3 | sim | simulated providers, readers or faults, or a simulated clock, set up from outside (`T-032-05`) |
| `private_nodes.rs` | 19 | sim | simulated providers, readers or faults, or a simulated clock, set up from outside (`T-032-05`) |
| `private_nodes.rs` | 1 | internal | the one named below: Core's internals read or tampered with directly (the log, the disk, the registers or the engine): no transport equivalent; covered in-process |
| `protocol_cutover.rs` | 5 | sim | simulated providers, readers or faults, or a simulated clock, set up from outside (`T-032-05`) |
| `publishers_binding.rs` | 5 | sim | simulated providers, readers or faults, or a simulated clock, set up from outside (`T-032-05`) |
| `publishers_record.rs` | 19 | sim | simulated providers, readers or faults, or a simulated clock, set up from outside (`T-032-05`) |
| `publishers_record.rs` | 3 | internal | the 3 named below: Core's internals read or tampered with directly (the log, the disk, the registers or the engine): no transport equivalent; covered in-process |
| `publishers_record_retry.rs` | 1 | internal | injects its own grading into the segments' kit and reads the kit's log: no transport equivalent; covered in-process |
| `quoting.rs` | 2 | order | an order quoted and run end to end (`T-030-16`'s later parts, then `T-030-02`'s end-to-end order) |
| `reader_adapter.rs` | 23 | sim | simulated providers, readers or faults, or a simulated clock, set up from outside (`T-032-05`); the reader host runs no reader |
| `reader_adapter.rs` | 4 | internal | the 4 named below: Core's internals read or tampered with directly (the log, the disk, the registers or the engine): no transport equivalent; covered in-process |
| `recalc.rs` | 25 | internal | drives `core_orch::recalc` with hand-built ports, and forges entries for the log's admission: no transport equivalent; covered in-process |
| `recorded_ends.rs` | 5 | internal | Core's internals read or tampered with directly (the log, the disk, the registers or the engine): no transport equivalent; covered in-process |
| `reliance.rs` | 6 | internal | Core's internals read or tampered with directly (the log, the disk, the registers or the engine): no transport equivalent; covered in-process |
| `reopened.rs` | 7 | sim | simulated providers, readers or faults, or a simulated clock, set up from outside (`T-032-05`) |
| `reopened.rs` | 5 | internal | the 5 named below: Core's internals read or tampered with directly (the log, the disk, the registers or the engine): no transport equivalent; covered in-process |
| `repeat_joined.rs` | 1 | sim | simulated providers, readers or faults, or a simulated clock, set up from outside (`T-032-05`) |
| `report_pairs.rs` | 3 | sim | simulated providers, readers or faults, or a simulated clock, set up from outside (`T-032-05`) |
| `report_pairs.rs` | 4 | internal | the 4 named below: Core's internals read or tampered with directly (the log, the disk, the registers or the engine): no transport equivalent; covered in-process |
| `reversing.rs` | 5 | sim | simulated providers, readers or faults, or a simulated clock, set up from outside (`T-032-05`) |
| `reversing.rs` | 2 | internal | the 2 named below: Core's internals read or tampered with directly (the log, the disk, the registers or the engine): no transport equivalent; covered in-process |
| `settled_route.rs` | 2 | sim | simulated providers, readers or faults, or a simulated clock, set up from outside (`T-032-05`) |
| `routing.rs` | 4 | order | an order quoted and run end to end (`T-030-16`'s later parts, then `T-030-02`'s end-to-end order) |
| `secrets_scan.rs` | 17 | internal | Core's internals read or tampered with directly (the log, the disk, the registers or the engine): no transport equivalent; covered in-process |
| `segments.rs` | 33 | internal | Core's internals read or tampered with directly (the log, the disk, the registers or the engine): no transport equivalent; covered in-process |
| `shape_a.rs` | 25 | internal | Core's internals read or tampered with directly (the log, the disk, the registers or the engine): no transport equivalent; covered in-process |
| `sim_chain.rs` | 5 | sim | simulated providers, readers or faults, or a simulated clock, set up from outside (`T-032-05`) |
| `sim_chain_reader.rs` | 1 | sim | simulated providers, readers or faults, or a simulated clock, set up from outside (`T-032-05`) |
| `sim_providers.rs` | 16 | sim | simulated providers, readers or faults, or a simulated clock, set up from outside (`T-032-05`) |
| `sim_readers.rs` | 12 | sim | simulated providers, readers or faults, or a simulated clock, set up from outside (`T-032-05`) |
| `simulated_faults.rs` | 100 | sim | simulated providers, readers or faults, or a simulated clock, set up from outside (`T-032-05`) |
| `simulated_faults.rs` | 37 | internal | the 37 named below: Core's internals read or tampered with directly (the log, the disk, the registers or the engine): no transport equivalent; covered in-process |
| `stuck.rs` | 65 | sim | simulated providers, readers or faults, or a simulated clock, set up from outside (`T-032-05`) |
| `stuck.rs` | 14 | internal | the 14 named below: Core's internals read or tampered with directly (the log, the disk, the registers or the engine): no transport equivalent; covered in-process |
| `stuck_clock_restart.rs` | 3 | sim | simulated providers, readers or faults, or a simulated clock, set up from outside (`T-032-05`) |
| `stuck_hand_on.rs` | 41 | sim | simulated providers, readers or faults, or a simulated clock, set up from outside (`T-032-05`) |
| `stuck_hand_on.rs` | 3 | internal | the 3 named below: Core's internals read or tampered with directly (the log, the disk, the registers or the engine): no transport equivalent; covered in-process |
| `stuck_mover.rs` | 23 | sim | simulated providers, readers or faults, or a simulated clock, set up from outside (`T-032-05`); `decide_stuck` and `move_stuck` need a stuck part first |
| `stuck_mover.rs` | 5 | internal | the 5 named below: Core's internals read or tampered with directly (the log, the disk, the registers or the engine): no transport equivalent; covered in-process |
| `stuck_unread_segment.rs` | 3 | sim | simulated providers, readers or faults, or a simulated clock, set up from outside (`T-032-05`) |
| `tick_cost.rs` | 6 | internal | Core's schedule ticked in-process on its simulated clock and timed against the log's length (and the history-sized copies a tick makes counted at two lengths, and the history views taken under a live view counted): no transport equivalent; covered in-process |
| `verifier.rs` | 8 | sim | simulated providers, readers or faults, or a simulated clock, set up from outside (`T-032-05`) |

#### Moved to internal by `T-032-05`

`T-032-05`'s triage (the engineer's ruling of 2026-12-04) found 80 of the scenarios listed as simulated reading or
tampering with Core's internals, or none of Core at all: all of `closing.rs`, `recalc.rs` and
`publishers_record_retry.rs`, and in the other files these, each keeping its `verifies:` tags in place:

- `assembly_arrivals.rs`: `the_operators_login_files_a_differing_arrival_anew_on_the_real_log`
- `assembly_real_wallet.rs`: `confirmation_rebuilt_as_zero_leaves_a_part_the_stuck_check_names`, `accept_linked_takes_its_views_of_the_history_one_at_a_time`, `accept_linked_call_ends_its_view_of_the_history_before_accept_linked_takes_its_own`, `a_hand_on_tick_asks_for_no_second_view_under_the_one_it_holds`, `accept_linked_call_copies_none_of_the_history`, `the_counter_sees_a_copy_of_the_history`, `a_hand_on_tick_copies_none_of_the_history`
- `charge_check.rs`: `terms_whose_kept_statement_does_not_match_the_entrys_commitment_are_not_kept`, `each_segments_charge_is_checked_once_also_after_a_restart`, `the_assembly_no_longer_checks_charges_itself`, `terms_whose_kept_statement_names_another_commitment_are_not_kept`
- `execution_routes.rs`: `module_with_internal_steps_leaves_the_routes_segments_unchanged`
- `hand_on.rs`: `operators_hand_on_needs_a_resolution_of_the_whole_value`
- `invariants.rs`: `history_rewritten_with_operator_access_is_detected`
- `landing.rs`: `reversed_segments_landing_is_not_restored_after_core_reopens`
- `module_scenarios.rs`: `stale_mark_taken_unrecorded_is_taken_again_when_a_release_is_published_while_its_provider_waits`
- `person_records.rs`: `records_after_a_third_party_payment_hold_a_reference_at_most`, `record_names_whose_judgement_was_relied_on_and_by_whom`
- `publishers_record.rs`: `closing_books_drop_an_orders_records_once_its_segments_have_settled`, `production_platform_answers_the_question_of_a_private_nodes_record`, `production_platform_refuses_each_call_that_is_not_the_one_its_effect_permits`
- `reader_adapter.rs`: `reader_request_ids_are_drawn_from_cores_random_source_and_never_repeat`, `one_grading_reads_each_movement_once_from_its_reader`, `public_records_stay_cores_seam_and_the_deployment_hands_core_no_reader_of_its_own`, `leaf_handed_as_the_ca_or_listed_by_its_digest_fails_closed`
- `reopened.rs`: `in_flight_segment_whose_decision_record_is_unreadable_is_held_at_its_stated_value`, `stuck_parts_kept_decision_and_move_are_rebuilt_from_the_log`, `done_move_is_counted_as_moved_after_a_restart`, `transactions_the_log_names_are_held_as_used_after_a_restart`, `order_whose_inputs_statement_names_another_order_is_held_on_reopening`
- `report_pairs.rs`: `reports_differing_by_less_than_one_increment_on_the_running_platform_raise_nothing`, `reports_differing_by_one_increment_or_more_on_the_running_platform_raise_the_difference`, `pair_that_cant_be_built_leaves_the_segment_settled_and_the_part_running_to_its_end`, `pairs_a_restart_dropped_are_surfaced_unbuilt_after_core_reopens`
- `reversing.rs`: `core_reopened_through_its_own_entry_point_holds_what_the_core_that_ran_held`, `reversal_state_dropped_from_memory_is_rebuilt_by_cores_reopen_and_nothing_is_asked_again`
- `stuck.rs`: `resolution_ends_come_from_cores_records`, `restart_keeps_a_stuck_part_from_moving`, `ends_followed_at_take_up_survive_a_recalculation`, `real_logs_receipt_passes_the_receipt_rule`, `a_parts_new_destination_replaces_its_ends_and_keeps_the_others`, `decision_made_before_its_parts_ends_were_replaced_moves_nothing`, `stalled_move_taken_on_after_its_parts_ends_were_replaced_moves_nothing`, `stuck_decision_needs_one_digest_naming_a_verified_statement_by_a_party_to_the_order`, `second_world_with_other_ends_is_refused_while_the_first_lives`, `worlds_of_the_same_ends_live_together_and_others_follow_once_dropped`, `answer_graded_below_the_floor_is_graded_again_and_settles_once_it_grades_at_it`, `segment_graded_on_one_statement_settles_on_another_graded_anew`, `done_on_its_own_statement_on_another_segments_movement_is_ungraded`, `done_on_its_own_public_record_on_a_movement_another_segment_took_is_ungraded_through_closings_grading`
- `stuck_hand_on.rs`: `a_mover_without_the_hand_on_ports_fails_a_hand_on`, `the_counter_sees_a_copy_of_the_history`, `a_hand_ons_first_resolution_with_the_reserve_lent_copies_none_of_the_history`
- `stuck_mover.rs`: `stalled_move_before_any_hand_over_is_dropped_when_the_customer_replaced_the_destination`, `stuck_delivery_of_an_input_resting_on_a_judgement_leaves_a_reliance_before_the_send`, `stuck_delivery_whose_reliance_the_log_refuses_sends_nothing`, `stuck_resolved_cites_an_evidence_entry_the_log_holds`

Of the requirements these 80 verify, no test run against the deployment verifies `AC-12`, `AC-30`, `REQ-AUD-2`, `REQ-AUD-6`, `REQ-AUD-11`, `REQ-AUZ-3`, `REQ-AUZ-4`, `REQ-CAT-11`, `REQ-CPL-11`, `REQ-CPL-12`, `REQ-MDL-4`, `REQ-MOD-3`, `REQ-ORD-2`, `REQ-ORD-3`, `REQ-ORD-4`, `REQ-ORD-8`, `REQ-ORD-9`, `REQ-ORD-22`, `REQ-ORD-23`, `REQ-ORD-27`, `REQ-ORD-28`, `REQ-ORD-33`, `REQ-ORD-39`, `REQ-ORD-41`, `REQ-ORD-43`, `REQ-QTE-5`, `REQ-QTE-6` yet: `T-032-01`'s table keeps them short of the deployment's evidence until another test does.

#### Internal from the start (#635)

The customer's `accept_linked` call (#635) added six scenarios to `assembly_real_wallet.rs` that read Core's log and its
register of linked routes directly, or reopen Core in-process: no transport equivalent yet, covered in-process. The
call's transport is tested on the core host (`components/core-host/tests/accept_linked.rs`).

- `assembly_real_wallet.rs`: `customers_accept_linked_call_hands_a_stuck_part_on_and_the_linked_order_completes`, `second_accept_linked_call_for_the_same_stuck_part_opens_no_second_linked_order`, `accept_linked_call_from_another_customer_is_refused`, `accept_linked_call_is_refused_off_a_stuck_part_at_its_holder`, `accept_linked_call_then_a_reopen_then_the_hand_on_carries_out_once`, `accept_linked_call_policy_refuses_records_nothing_and_an_authorised_retry_links_once`

#### Internal from the start (a refused repeat)

The scenarios of a refused repeat added twenty-two to `simulated_faults.rs` that read Core's segments, reversals or log directly, or
drive its platform in-process: no transport equivalent, covered in-process.

- `simulated_faults.rs`: `a_late_answer_not_yet_kept_is_not_replaced`, `no_repeat_is_written_while_a_late_answer_is_not_kept`, `a_refusal_lifting_far_off_is_asked_again_after_a_day`, `a_kept_result_that_cannot_be_read_back_still_stands_against_a_failed`, `a_success_a_confirmation_named_stands_against_the_next_confirmation`, `a_success_a_confirmation_named_stands_against_the_next_one_after_a_restart`, `a_result_the_log_could_not_take_is_written_once_by_the_next_round`, `a_statement_handed_in_that_is_no_result_is_refused_and_not_kept`, `a_result_handed_in_that_names_no_transaction_is_refused_and_not_kept`, `a_badly_signed_copy_arriving_after_the_result_adds_no_entry`, `ten_copies_of_a_result_signed_again_add_one_entry`, `ten_badly_signed_copies_of_one_body_add_one_entry`, `a_success_written_late_holds_a_failed`, `a_success_core_verified_holds_a_failed_though_the_log_took_it_after_its_key_was_retired`, `copies_that_dont_verify_block_no_result`, `a_copy_arriving_after_the_attempt_is_spent_is_kept_beside_and_holds_a_failed`, `no_report_rests_on_an_entry_the_log_took_unverified`, `another_makers_statement_under_another_shape_is_not_read_back`, `an_unreadable_statement_of_the_provider_under_another_shape_holds_a_failed`, `a_copy_arriving_as_an_entry_is_stated_again_is_kept_beside_it`, `a_copy_arriving_while_the_first_is_unwritten_is_kept_beside_it`, `copies_signed_again_add_one_entry_beside_the_first`

#### Internal from the start (keys and the log)

Keeping statements and their keys right added fourteen to `simulated_faults.rs` that read Core's log or reversals directly, make its
log refuse appends, or drive its catalogue in-process: no transport equivalent, covered in-process.

- `simulated_faults.rs`: `a_statement_a_confirmation_verified_holds_a_failed_after_its_key_is_retired`, `a_statement_arriving_again_for_a_move_that_waits_for_nothing_adds_no_entry`, `a_statement_arriving_again_while_a_reversal_is_open_is_stated_again`, `a_report_on_an_entry_the_log_took_unverified_is_refused_as_outside_the_order`, `a_done_is_not_confirmed_on_the_receipt_of_another_moves_statement`, `a_copy_arriving_after_the_log_takes_the_key_late_is_kept_beside_the_unverified`, `a_pending_statement_is_written_before_its_release_is_revoked`, `a_pending_statement_is_written_before_a_cutover`, `an_answer_of_the_advertisements_shape_is_unknown_and_reaches_no_log`, `a_handed_in_statement_of_the_advertisements_shape_is_refused_and_reaches_no_log`, `while_the_log_is_down_neither_the_pending_result_nor_the_advertisement_goes_in`, `a_pending_statement_the_log_refuses_for_good_does_not_stop_the_others_or_the_retirement`, `a_pending_statement_refused_for_good_no_longer_verifies_once_its_key_is_retired`, `pending_statements_are_written_in_the_order_they_were_received`

#### Internal from the start (statements waiting for the log)

Writing every held provider statement before a key change added nine scenarios that make Core's log refuse appends, read
it directly, or drive Core in-process: no transport equivalent, covered in-process.

- `assembly_arrivals.rs`: `a_waiting_arrival_notice_is_written_before_an_advertisement_retires_its_key`, `a_waiting_arrival_notice_is_written_before_its_release_is_revoked`, `a_waiting_arrival_notice_is_written_before_a_cutover`, `a_waiting_answer_about_an_arrival_is_written_before_an_advertisement_retires_its_key`, `a_waiting_answer_about_a_filed_deposit_is_written_before_an_advertisement_retires_its_key`
- `ending.rs`: `a_waiting_report_after_the_end_is_written_before_an_advertisement_retires_its_key`
- `private_nodes.rs`: `a_waiting_segment_record_is_written_before_an_advertisement_retires_its_key`
- `simulated_faults.rs`: `a_statement_being_stated_again_is_written_before_an_advertisement_retires_its_key`
- `stuck_mover.rs`: `a_moves_waiting_answer_is_among_the_statements_written_before_a_key_change`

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
