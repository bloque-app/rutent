# The reader host, and a reader that does not start

Owned by F-033 (`T-033-01`). For the operator when a public network's answers stop, or a listed network never comes up.
A network's reader runs in the reader host, a process apart from the core host; Core asks it over an mTLS link under
the operator's CA, and holds every answer to the listing (`DEC-28`).

## What Core does when a reader cannot be trusted or reached

- **A listed network whose reader fails Core's start-up check does not start** (`Standing::NotStarted`). It is off the
  catalogue's public list, nothing is routed to it (no quote is shown for it), and its segments read as unreadable, so
  none settles on it. Core's other networks run on. It moves nothing: a segment waiting on an unreadable network
  waits.
- **The operator is told once, in the log.** A raise (`ReaderNotStarted`) cites the network's listing and gives the
  reason. It is raised once in a spell of not starting, and again after a reader passes and later fails. A reopened
  Core raises every network still not started once more: being told again after a restart is intended.
- **The start-up check asks the reader `network_rules`** and holds the answer to the listing: the network's identity,
  its rules, the reader's version and its trust rule. A reader that cannot be read, or that answers another identity,
  another trust rule or (for an EVM network) another finality depth than the node's `confirmations`, does not start.
  A listing that sets `confirmations` on a light client's network is refused before the reader is asked anything.

## When the check runs

On the core host, at these two moments, and then on the schedule's tick for a network that failed:

1. When Core opens or reopens: **restart the core host** (`operations/runbooks/restart-and-reopen.md`).
2. When a listing or a delisting of that network is decided and carried out.
3. **On a tick, for a network whose reader failed its check for a reason waiting can cure** (the host unreachable, no
   answer, not yet checked). Core asks again after 5 seconds, then after twice as long each time, to at most 15
   minutes, one network per tick. The `rutent_reader_recheck_attempts_total{network}` counter and the host's standard
   error name each attempt. A network whose listing breaks its rules, whose setting contradicts it, that names a host
   with no address or another CA is not asked again: waiting changes none of them, so fix it and restart or decide the
   listing again.

The core host does not move the reader host's address live. A reader host that comes back at the address the setting
names starts its network on the next attempt, with no restart.

## A network that did not start

1. **Read the raise.** It names the network, the reason and the listing it cites. The reasons are the check's:
   unreachable (the host could not be reached, or the link's handshake failed), no answer, another identity, another
   trust rule, no host address (`no_host`: the host setting the listing names holds none), another CA than the
   operator's (`other_ca`), and the others the log's raise names. A reader that answers another finality depth than the
   operator's `confirmations` is raised as `listing_breaks_its_rules`, the same word as a listing that breaks the reader
   contract's rules: read the reader's answer to tell them apart.
2. **Unreachable or no answer:** look at the reader host first. Is it running? Does its certificate chain to the
   operator's CA, and carry the subject name the listing names? Does the address the host setting holds still reach
   it? A rotated leaf under the same CA and name needs no listing change; a leaf under another root is refused by Core
   (`reader_hosts_certificate_rotates_with_no_listing_change`).
3. **Another identity, trust rule or depth:** the reader or the listing is wrong. Do not change the listing to match
   whatever the reader says: the listing is the operator's statement of what the reader must be, so find out which of
   the two moved. A delisting of a network anything of Core's rests at is held (value resting there, a segment not yet
   final, a reversal owed, an open order whose route names it); it waits until none does.
4. **Once the reader passes** (the host back, or the reader fixed), wait for the next attempt (at most 15 minutes), or
   restart the core host, or decide the listing again. The check then passes, Core records in the log that the reader
   started (a raise citing the listing), the network is on the public list again, and its spell ends. If the log
   cannot take that record, the network stays off the list and the next attempt records it.

## When the reader host or one reader fails while Core runs

The reader host starts each reader in its jail and holds it to its jail before serving it anything. A reader that
fails is stopped and started again after `restart_after_ms`; each question it was on is answered unreadable, never
guessed:

| Why the host stopped it | Meaning |
|---|---|
| `checks_not_passed`, `checks_timed_out` | Its own start-up checks (the identity found through the host) did not pass, or did not finish within `start_within_ms`. |
| `reader_hung` | A question took longer than `hang_after_ms`. |
| `reader_crashed`, `reader_sent_malformed_frame` | It exited, or broke the wire. |
| `reader_hit_a_limit`, `reader_stopped_reading` | It went over a bound on frames, calls or background traffic, or stopped reading what the host writes. |
| `reader_not_confined`, `reader_memory_unbounded`, `reader_process_not_found` | The host's check of its jail failed (`REQ-MDL-7`): treat as a finding, not a crash. The reader is served nothing. |
| `host_stopping` | The reader host itself is shutting down. |

While a reader is down, its answers are unreadable and the segments it would settle wait. That is the intended
failure: Core never settles on a record it could not read. If a reader keeps being stopped for the same reason, the
reason, not the restart, is what to fix.

A reader host that is down while Core runs makes each answer from it unreadable (a failed link is `Unreadable`, in
Core's adapter): segments on its networks do not settle, and nothing is graded down on it. Core asks again on the next
pass. Start the reader host again; if a network's check failed meanwhile, see above. The same holds for a reader that
says it cannot stand behind a movement: nothing settles and nothing is graded down to a provider's word, and once it is
readable the order closes on the public record (`unreadable_reader_settles_nothing_and_grades_nothing_down`).

## Drills

| Drill | Where |
|---|---|
| A reader that comes up after Core checked it is listed on a tick with no restart, and the log says it started, citing the listing | `conformance/scenarios/tests/reader_adapter.rs`: `reader_that_comes_up_after_core_checked_it_is_listed_on_a_tick_without_a_restart` |
| A reader that never comes up is asked at most once in each growing wait and raised once | the same file: `reader_that_never_comes_up_is_asked_again_at_most_once_in_each_growing_wait_and_raised_once` |
| Where the log cannot take the started record, the network stays unlisted until it can, and is told once | the same file: `network_whose_started_raise_the_log_cannot_take_stays_unlisted_until_it_can` |
| A network whose reader is unreachable does not start, nothing is routed to it, and it starts when the host is back (there by moving the host setting; on the core host, by a restart) | `conformance/scenarios/tests/reader_adapter.rs`: `network_whose_reader_is_unreachable_does_not_start_and_cannot_be_listed` |
| It is raised once in its spell, citing its listing; a reader that passes ends the spell | the same file: `network_whose_reader_does_not_start_is_raised_once_in_its_spell_citing_its_listing` |
| A listing whose reader fails its check is done, its network held off and raised | the same file: `listing_whose_reader_fails_its_check_is_done_but_its_network_is_held_off_and_raised` |
| An unreadable reader settles nothing and grades nothing down | the same file: `unreadable_reader_settles_nothing_and_grades_nothing_down` |
| The reader host's certificate rotates with no listing change; a leaf under another root is refused | `deployment/bdd/tests/reader_host.rs`, on the deployment |
| The reader host runs apart from the core host, names none of its stores, and its key store token reaches only the readers' keys | the same file, on the deployment |

The not-started drills run in the scenarios' assembly, with the reader host and its mTLS link real; the deployment's own
run has one EVM reader whose pool never resolves, which fails its checks and is started again each second.

## Not covered here

Provisioning a reader's statement key, the reader host's certificate issue and rotation by the operator CA (a key
rotation runbook, `operations/runbooks/operator-ca-and-key-rotation.md`), and the Kreivo reader's saved state.
