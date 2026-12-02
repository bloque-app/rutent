# F-031 notes

Readings taken where `SPEC.md` or `PLAN.md` is silent or ambiguous, recorded per Narthex `REQ-SKL-24`.

## T-031-02, Kreivo's reader: what this PR builds, and what waits

The row's light chain spec is its trust root. Under the owner's ruling `light-client-egress`, it comes from the KSM
Operator, never from a public node, and it is on the form as `act-kreivo-chainspec`. Until it arrives, the engineer
asked for the parts that don't need it (2026-12-01):

- **Built.**
  - Part 6: the streaming relay.
  - Part 7: background traffic.
  - Part 4, the host's half: sealing the saved state.
  - Part 5: the jail role.
  - Part 8, Core's half: `confirmations` refused on a light client's network.
- **Waiting on `act-kreivo-chainspec`.**
  - Part 1: the Kreivo reader's crate, its trust anchor and its checks.
  - Parts 3 and 4: the reader's half, its saved state.
  - Part 8: finality and matching.
  - The age check on the pinned checkpoint.
  - The images' labels.
  - The CI job for the reader's workspace.
  - The licence lines for the reader's own lock, which come first, in a records PR of their own citing `smoldot-licence`
    (2026-11-26).

The row's named tests that belong to the built parts are in this PR:
- `light client reader streams over its dialled connections within its protocol and port rule`;
- `light client's background traffic is held to its own budget and never stops a question at its cap`;
- `kreivo listing that sets confirmations is refused at start up`.

The rest name the Kreivo reader itself, and come with it.

## Readings

- **What counts as background traffic (part 7).** The row says a light client's traffic between questions accrues against
  a question's cap, and that a question's cap should count only that question's calls. The host can't tell which of a
  light client's sends serve the question it is on: its gossip goes on during a question too. So every connection and
  send of a light client counts against its background budget (`background_calls_per_window` over
  `background_window_ms`, 12,000 a minute by default), whatever the phase. A question's cap (`calls_per_question`) counts
  RPC requests alone. A light client asks no RPC, so its questions are its own client's, answered from its finalised
  state. A seal and a seal's check count as background too: they are the reader's own calls to the store.
- **The seal (part 4).**
  - The host seals a state by its SHA-256 digest, which the reader computes. A reader's content is the operator's to
    trust (`DEC-28`), as its program is. What the seal guards against is a state changed on disk by anything but that
    reader.
  - The seal is an Ed25519 signature, not a MAC, so no new dependency enters the root lock. It is made with a key of its
    own (`state_seal_key`), refused if it is the statement key.
  - It is made over `rutent-reader-saved-state-v1`, the reader, its network and the digest. A state saved by one version
    resumes under the next, since the light client verifies the state's finality from the pinned checkpoint anyway.
- **The jail role (part 5).**
  - The row allows a socket. The role grants none, since the light client's transport is the host's relay (part 6):
    fewer than the row allows, so within it.
  - Threads are bounded by `RLIMIT_NPROC` 16 in the reader's own user namespace. `clone` is allowed only with
    `CLONE_THREAD`. `clone3` fails with `ENOSYS`, so the C library falls back to `clone`.
  - The state directory is bound into the empty root at `/state` before the `tmpfs` is made read-only, so `..` from it is
    the empty root, not the machine's. Landlock is required for this role, and grants rights beneath `/state` alone.
  - The host's check accepts the root plus `/state`, `nosuid`, `nodev` and `noexec`, and nothing else.
  - The state directory is the operator's: a directory, not a link, the host user's, mode 0700. The host never removes it.
- **`confirmations` on a light client's network (part 8).** Refused on both paths in.
  - **Set live.** The setting's target refuses it before anything changes (`SettingRefused::NotTaken`), so its result is
    `failed`, and the network runs on. This holds only where the caller hands the settings Core's readers
    (`Targets::readers`). `Targets::default()` leaves it out, and the rule is then off without a word. Today only the
    scenarios' assembly applies live settings with the readers. Both of `reopen`'s calls pass none: step 6 on purpose,
    since step 2 hands the adapter the confirmations. The production core host (`T-030-01`) doesn't apply live settings
    yet. **A seam:** the row that wires the core host's live settings (`T-030-03`, or whichever does) must pass
    `readers`. Until it does, the next reopening's start-up check still refuses the network, so the rule fails closed.
  - **Already in the log** (decided before this check existed, or completed by a reopening). Core's start-up check
    refuses the network before asking its reader anything, and raises it as `ListingBreaksItsRules`, so the
    core-internal contract is unchanged.
