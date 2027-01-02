# operator-transport changelog

## 3.0.0
- Additive: the call `decline_segment_outcome` (the body of `confirm_segment_outcome`: `{role, order, segment, report, statement}`), the decline of the outcome reported for a stuck segment's move, which no call carried: a report that should not be confirmed stood for good. Core decides it under the existing `DeclineOutcome` permission, by another actor than the mover and than the segment's provider, naming the report's exact version and receipt; it settles and frees nothing, and a new report of the move is admitted. Its request def and fixtures (one valid, refused for no segment and for a move step) join the catalogue, and the core host's drift test holds `calls.rs` to it. Ignorable: yes. (DEC-4, REQ-AUZ-1, REQ-AUZ-4, AC-6)
- Breaking, forced by provider-role 7.0.0 (its schemas name `urn:rutent:provider-role:common`) (`AMD-025`; the contract guard's major rule): this contract names provider-role's URNs or uses a contract that does, so its shapes changed with that major. No shape, type or rule of its own changed. Stacked after the open provider-role 6.0.0 (#521), which claims this contract's next major too, so this is the major after it (`AMD-025`'s design note). `VERSION` is `3.0.0`. (DEC-4, DEC-20, AMD-025)
  Its major is 3.0.0, not 2.0.0, so that #521, which doesn't bump this contract today, can take 2.0.0 when it moves onto this base. Ignorable: no.

## 1.2.0
- Additive: the call `confirm_segment_outcome` (`{role, order, segment, report, statement}`, `report` as in
  `confirm_stuck_outcome`'s), another actor's confirmation of the outcome a stuck segment's mover reported (`AC-6`),
  which no call carried: the schedule's report to the mover could never be settled over the transport. Core decides it
  under the `ConfirmOutcome` permission for the confirmer's own login; the confirmer is another actor than the mover
  and than the segment's provider; the report's exact version and receipt are named; done settles only through the
  grading of the provider's kept settled answer; a report is confirmed once. Its answer is `not_done` with the reason
  where it is refused (the other calls' response lists do not name it). Its request def and fixtures (one for a failed
  report, one for a done one, and bodies refused for no segment, a move step and an unknown outcome) join the catalogue, and the core host's drift test holds `calls.rs` to it. Ignorable: yes. (DEC-4, REQ-AUZ-4, AC-6)

## 1.1.0
- The catalogue's `intake` list names `accept_linked`, the sixth order call (#635), which is `intake`'s: no operator
  call is added or changed, and its `intake_note` says the call is the original order's requester's alone, held by
  Core to the authenticated caller. Ignorable: yes. (DEC-4, REQ-ORD-43, #635)
- Additive (`T-031-11` piece 3; the engineer's ruling of 2026-12-07): the call `takeover` (`{role, copy}`), the manual
  operator action that takes the providers' state journal over on this host's copy by raising its term. Core's policy
  decides it under the `takeover` permission, the deployment operator's login alone, one login for each takeover, no
  other grant implying it; the answer is `{decision, effect, result, term}`. Its request def and a valid fixture
  (`takeover.json`) join the catalogue, and the core host's drift test holds `calls.rs` to it. Ignorable: yes.
  (DEC-4, DEC-20, REQ-AUZ-1, T-031-11)

## 1.0.0
- The ninth contract, every operator call of the core host's transport that is not an order's (`T-030-20`, the milestone
  reviewer's addition of 2026-12-07): each call's request body, its answer, why it can be refused and the permission
  Core's policy checks for it, with a test of the core host that fails when `components/core-host/src/calls.rs` and the
  catalogue drift apart. It is versioned on its own and refers to `core-internal`'s shapes for the bodies that carry
  them. It covers the calls the transport has today (`set_setting`, `promote`, `roll_back`, `change_release`,
  `decide_stuck`, `move_stuck`, `report_stuck_outcome`, `confirm_stuck_outcome`, `decline_stuck_outcome`,
  `erase_statement`, `release_held`, `grant_permission`, `revoke_permission`, `read_trail`,
  `read_advertised_versions`, `list_public_network`, `delist_public_network`, `admit_release`, `grant`, `advertise`);
  `T-030-19`'s halt calls join it in the pull request that adds them.
  - **Corrected before anyone relied on it** (the review of #514, M1 to M3, and `C-M2` of the security review's pass 1;
    unreleased, so absorbed here and no version moves): the catalogue says what the transport does of its own (the
    `admit_release` gate, 403 and 503; the head's 405, 411, 413 and 431; the reads' 503), `advertise` is the operator's
    role behind `Change(Grant)` and ten calls a minute for each login (403 and 429; the host holds it, which it did not),
    and `grant_permission` and `revoke_permission` answer the policy `Decision`, not an entry.
  (DEC-4, DEC-20, T-030-20)
