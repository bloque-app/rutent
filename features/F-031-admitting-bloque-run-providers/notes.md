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

## T-031-03, the first EVM network's reader: what this PR builds, and what waits

- **Built.**
  - The reader, `rutent-evm-reader`, a binary of the reader host's crate (`components/reader-host/src/bin/`). It names
    no network and no endpoint: its chain id and pool come from the host's `Start` frame, its depth from its one
    argument, `--confirmations`.
  - Part 1: a pool that names a `wss` endpoint fails the reader's start-up check.
  - Part 2: the reader declares its depth as `Finality::Confirmations`, and Core's start-up check holds it to the
    public node's `confirmations` (`NotStarted::OtherDepth`, raised as `ListingBreaksItsRules`). This edit to Core's
    reader adapter was ruled by the milestone reviewer on 2026-12-02 and added to the row's Edits.
  - The four named tests, and Core's, run against stand-in JSON-RPC nodes the test controls, through the real host and
    the real reader (the milestone reviewer, 2026-12-02). The run against a live test network is `T-032-02`'s. Its endpoints go
    into CI secrets only when the owner puts them there, never into the repository.
- **Waiting.** Part 3, matching. `movement_of` is unreadable (`holding_address_unknown`) until `T-031-09`, the plan row
  the milestone reviewer asked for, on which the launch providers' rows depend. There the question carries the holding
  account's address, the asset, the expected amount and the provider's reported transaction, the catalogue holds each
  account's address per network (`F-016`'s gap), and the reader ties the reported transfer first.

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
- **This EVM network's rules (`T-031-03`, `DEC-13`).** Written for any EVM network the reader is listed for; `T-031-08`
  adds a rule only where the second network's finality isn't this one.
  - **A movement** is one ERC-20 `Transfer` log of a successful transaction, named `<transaction hash>:<log index>`: the
    hash in lowercase hex, and the log's index among its own transaction's logs, in decimal. Not the block-wide
    `logIndex`: a short reorg that re-includes the transaction in another block changes that, so the old id would find
    nothing (the segment stalls) or another of the transaction's transfers (a figure mismatch). The transaction's own
    order of logs survives re-inclusion. `T-031-09` spells the id the same way, read as this index. Its destination is the recipient and its asset
    the token's contract, both lowercase `0x` addresses; its amount is the value in the token's base unit, in decimal.
    A failed transaction, another kind of log, or a native-coin transfer is unknown to this reader.
  - **Finality.** Final once its block is `n` blocks deep counting its own, `n` being the node's `confirmations`. The
    pool must agree that a block exists at height `b + n - 1`, by `eth_getBlockTransactionCountByNumber`, and then agree
    again on the same receipt. Pending before that. A depth the pool doesn't agree on is unreadable, not pending: the
    host refuses any other answer to a question whose calls the pool didn't agree on, so one lagging endpoint in a pool
    of two holds the answer back until it catches up.
  - **Reorgs.** `ReorgRule::DepthBound` at the same depth. A movement this run of the reader saw and the pool then no
    longer has is `reorged_out`. A restarted reader has seen nothing, so it answers such a movement `unknown`. Core
    keeps what it was told before.
  - **What the pool compares.** The host compares whole JSON answers. Nodes running different clients can add
    different fields to a receipt, and then never agree. That fails closed (unreadable), so a pool should run one
    client, or clients that answer receipts alike.
  - **`confirmations` left unset** on the node: Core has nothing to hold the reader's depth to, and the reader's own
    depth stands.
  - **Set live.** As `T-031-02` part 8 refuses one on a light client's network, a live `confirmations` on a started
    network that differs from the depth its reader declared is refused before anything changes (`SettingRefused::NotTaken`).
    Taken, the reader would answer final at its own depth, perhaps a shallower one, until the next start-up check,
    which would then hold the network off every route. Core holds the declared depth from the reader's last passed
    start-up check. The reader's own depth is taken, and so is any count on a network that hasn't started, which the
    next start-up check holds to it.
  - **Changing the depth.** The depth is the reader's `--confirmations`, in the reader host's configuration. Change that
    and restart the reader. Core's next start-up check (when Core reopens, or the host moves) then refuses the network (`OtherDepth`, raised), which stops it
    answering final at the old depth. Set `confirmations` to the new depth (taken, since the network hasn't started);
    the check after that starts it.
  - **Already in the log.** A `confirmations` the log holds already, decided before Core stopped, is held to the
    reader's depth by Core's start-up check (`OtherDepth`). As with part 8, the live refusal runs only where the caller
    passes the readers in `Targets`.

