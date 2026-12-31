# F-031 notes

Readings taken where `SPEC.md` or `PLAN.md` is silent or ambiguous, recorded per Narthex `REQ-SKL-24`.

## T-031-02, Kreivo's reader: what this PR builds, and what waits

The row's light chain spec is its trust root. Under the owner's ruling `light-client-egress`, it comes from the KSM
Operator, never from a public node, and it is as ruling `act-kreivo-chainspec`. Until it arrives, the engineer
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
  - The images' labels (built in `T-031-02`'s labels row, below).
  - The CI job for the reader's workspace.
  - The licence lines for the reader's own lock, which come first, in a records PR of their own citing `smoldot-licence`
    (2026-11-26).

The row's named tests that belong to the built parts are in this PR:
- `light client reader streams over its dialled connections within its protocol and port rule`;
- `light client's background traffic is held to its own budget and never stops a question at its cap`;
- `kreivo listing that sets confirmations is refused at start up`.

The rest name the Kreivo reader itself, and come with it.

## T-031-02, the stop frame

On a clean shutdown the reader host sends `ToReader::Stop` and keeps the wire open, so a reader can save its state
(sealed through the host) before it exits.

- **Who gets it.** A reader that is ready or on a question and has been held to its jail. One still starting, or one the
  host never held to its jail, is killed as before: the first has nothing to save, and the second is served nothing.
- **What the host does meanwhile.** It answers the waiting askers `host_stopping`, serves the reader's calls (its seal
  and check-seal, its relayed connections) and ignores an answer or a check it was still busy with. It stops waiting when
  the reader exits, when its output ends, or after `stop_within_ms`, then kills the process as it always did.
- **The bound.** `ReaderLimits::stop_within_ms`, default 10 s, above zero like every bound. A reader that doesn't know
  the frame, or ignores it, costs the whole bound at shutdown and is killed. It does not fail the shutdown.
- **The wire is the reader host's own,** not one of `contracts/`'s versioned contracts (`ToReader` lives in
  `components/reader-host/src/wire.rs`), so no version moves. An older reader that rejects the frame as unknown exits or
  is killed at the bound.
- **Readers in this repository.** The EVM reader exits on it (it keeps nothing). The stand-in reader has two modes for
  the tests, `stop-seal` and `ignore-stop`. The Kreivo reader accepts the frame and does nothing yet, so it is waited
  for and killed at the bound; saving its state on the frame is its own next step.
- **Left to the deployment:** a host shutdown that must finish within a supervisor's own time limit has to set
  `stop_within_ms` below it.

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
- **Waiting** (done in `T-031-09`, below). Part 3, matching. `movement_of` is unreadable (`holding_address_unknown`) until `T-031-09`, the plan row
  the milestone reviewer asked for, on which the launch providers' rows depend. There the question carries the holding
  account's address, the asset, the expected amount and the provider's reported transaction, the catalogue holds each
  account's address per network (`F-016`'s gap), and the reader ties the reported transfer first.

## T-031-09, matching a movement to a segment on a shared holding wallet

What the rulings of the milestone reviewer of 2026-12-02 and 2026-12-03 set, and how this PR builds it.

- **The contracts.**
  - `provider-role` 5.0.0: a succeeded movement, conversion or reversal names its `public_transaction`, a hash in one
    canonical spelling (`0x` and 64 lowercase hex) with an optional log position.
  - `reader` 2.0.0: `movement_of` carries the asset, the amount, the addresses at the segment's public end Core knows
    (`to`, `from`) and the reported transaction. It names a reported transaction, or both addresses. An answer may be
    `ambiguous`, naming at most eight candidates and whether there are more.
  - `core-internal` 3.0.0: a raise may name an `ambiguous_movement`.
  - The contract guard forces a major on every contract that references a moved one, so `module-interface` 6.0.0,
    `router-api` 5.0.0, `state-machine` 4.0.0 and `host` 4.0.0 move too, though no shape of theirs changed. The launch
    modules (`T-031-04` to `T-031-07`) declare `module-interface` 6.0.0.
- **What Core names.** At the segment's public end:
  - a part's final deposit: `to` is the route's destination;
  - a segment that leaves value at a public node: `to` is the holding account's registered address;
  - a segment that takes value from a public node: `from` is the holding account's address. Only an inner node has
    a holding account: value from an outside node, though it may share its network's name with a public node, leaves
    a customer's account, and Core names no address for it (the row review of #379, M1);
  - always: the asset, the amount it holds the movement to, and the provider's reported transaction.
  Core names every address it knows. A question with no reported transaction and not both addresses isn't asked, and
  the segment has no public match.
- **Residual: a withdrawal with neither address known rests on the reported transaction alone; closes when the reserve
  registers its receiving address per network (future row).** A withdrawal from a customer's account on a public network
  is from the customer's address to the reserve's own, and Core knows neither. With no address named, a provider could
  cite an unrelated public transfer of that asset of at least the amount, and it is accepted. That is no weaker than
  before this row, when the network's own matching gave the destination, and the hash and "one movement, one segment"
  make it stronger.
- **Certification.** A provider whose success moves value on a public network names the transaction there, in its
  canonical spelling, or it fails certification (`Check::PublicTransactionNamed`): a deposit to its destination, a
  transfer to a node, a withdrawal from its origin, and a reversal back to its origin, unless the advertisement declares
  that node private. A provider's omission or casing slip is caught before admission, not at a live segment.
- **The catalogue.** A public holding account names its address on its node's network. One without it is refused, and
  so is one naming an address another public node's account holds. The catalogue doesn't record a network's chain, so
  an address is held once across the public list: a reversible default, to loosen to (chain, address) once the catalogue
  records chain ids. A private node's account has no address. An EVM address, `0x` and 40 hexadecimal characters, is
  held in lower case, as a reader answers it, whatever casing its checksum gave it, so one address in two casings is
  held once and Core's comparisons with a reader's answer hold (the row review of #379, L1). Any other address is held
  as given for now: a Substrate address spells the same key differently under each network's SS58 prefix, so its one
  spelling is network-aware, and `T-031-02` part 8 checks it by the SS58 prefix of the node's network (the milestone
  reviewer, 2026-12-03). That is a gap until then, not a rule.
  - **The core host.** The production core host (`T-030-01`, merged after this row was written) registers each public
    account from the deployment's register of holding accounts, which now names its address. The host refuses to start
    on a holding account whose address is missing or not in its canonical form: blank, with whitespace around it, or
    an EVM address in anything but `0x` and 40 lower-case hexadecimal characters (the milestone reviewer, 2026-12-03).
- **Ambiguity.** An `ambiguous` answer leaves only its own segment waiting, settling nothing and graded nothing down, as
  an unreadable one. Core raises `AmbiguousMovement` once per segment, citing the segment's result. A restart that lost
  Core's record finds the raise in the log and doesn't raise it again.
- **One spelling of a movement** (the review agent's review of `T-031-03`, M1). The EVM reader answers any other
  spelling of a movement's id `unknown`, never the movement it spells. Core, on a network listed by chain id, takes no
  evidence from a movement tied by a non-canonical id (`Unreadable::NotCanonical`), whatever the reader holds. Kreivo
  isn't listed by chain id, so `T-031-02` writes its own canonical spelling and its reader holds it: a Kreivo
  movement's id is `<block number>-<extrinsic index>-<event index>`, in decimal, joined by dashes, the block being a
  finalised one and the event index counted among all the block's events (`readers/kreivo/src/movement.rs`,
  `movement_id`). Addresses are SS58 with Kreivo's prefix 2 and nothing else (`address.rs`); a transaction hash is `0x`
  and 64 lower-case hex characters. A `log_position` counts every event of the extrinsic, transfers or not. The wiring row, which
  reads and decodes the transfers, refuses a question or a report in any other spelling (unreadable, never "no
  movement") before it asks the matching rules.
- **The Kreivo reader's saved state** (`T-031-02` part 4). It keeps the relay chain's database, with its finalised
  chain information, and Kreivo's peers and runtime hint only, sealed by the host, in its working directory. A start
  uses the saved relay root only if the state records the same compiled checkpoint as the reader's (genesis, block
  number and hash, generated time), its block is under seven days old (and at least the checkpoint's, and no higher than
  the slots since can have made), and the checkpoint is under 28 days old. A saved root lives at most until the next
  release's checkpoint, and at most 28 days. The record is the sealing reader's own word. Otherwise it starts from the
  compiled checkpoint, under the seven-day rule.
  smoldot-light drops a database it can't read with no error, so the reader takes it that the saved root was used
  only on the client's whole start line saying so (`platform.rs`). A missing, changed or unrecognised line means it was
  not, and the compiled checkpoint's age decides; the tests with the real client hold the pinned revision to that line.
  A save (both exports and the host's seal, 3 s together) that gets no answer in time keeps the state saved before. It saves every hour while it serves
  (`serve::SAVE_EVERY`). It does **not** save on a clean shutdown: the host's end of the wire is closed by then and only
  the host can seal, so that needs a stop frame from the host that leaves the wire open until the reader exits. Until
  the host has one, a restart loses at most the last hour.
- **The Kreivo reader's movement answers** (`T-031-02` part 8). It reads only **finalised** blocks, back from the light
  client's finalised head by parent hashes, and keeps the decoded transfers of the last 200 (`read::WINDOW`, under the 256 blocks of
  state a default full node keeps) by block hash, so a finalised block is decoded once. A question reads at most 50
  (`read::BUDGET`) new blocks, so a window not yet full is filled over several questions; a block the client can't give
  ends the walk and what was read above it is kept (never a hole), and until the window is full a fallback search
  that finds nothing is `window_filling` (unreadable), not "no movement". A pinned metadata that can't be built into a
  layout is a start-up refusal (`layout_failed`). A light client can't give a block it no longer tracks, so what is older
  than the window is not readable and the reader says so: `movement_status` of a block before the window is
  `outside_window` and of one ahead of the finalised head `block_not_final` (it says neither "pending" nor "unknown" of
  a block it has not read); `movement_of` with a reported transaction that no transfer in the window carries is
  `report_not_in_window`, never "no movement", because a report called false only because the reader's memory is short
  would grade a provider down for nothing. With no report, "no movement" is the fallback's own contract (a bounded
  window). A spelling that is not canonical (an asset that isn't a plain decimal, an address not in SS58 prefix 2's
  canonical form, a hash that isn't `0x` and 64 lower-case hex digits, a movement id other than
  `<block>-<extrinsic>-<event>`) is `non_canonical_spelling`, refused before matching. The events are decoded with the
  layout built from the live metadata bytes that passed the pin, and from no other: each block's runtime `spec_version`
  (`state_getRuntimeVersion` at its hash) must be the pinned one, so a runtime upgrade while the reader runs ends the walk
  at or just before the first block of the new runtime (`state_getRuntimeVersion` reports the code after the block ran, so the check may stop one block early, never late) (the window keeps the pinned runtime's blocks, and a node of the new runtime
  answers nothing it can't decode) until the reader is released against the new metadata. A head that runs more than 50
  blocks ahead between two questions restarts the window from the new head, which then fills again a budget at a time
  (`window_filling` meanwhile). A refresh is bounded in time as well as in blocks: `read::READ_TIME` (4 s, under the host's 10 s
  hang limit) for one a question starts, with every call the node makes capped to what is left of it
  (`Node::bound`), and `IDLE_READ_TIME` (1 s) for the one the reader runs every 8 s (`Settings::refresh_every`) while no
  question is asked, so a long pause never leaves the window more than a refresh's reach behind. What is not read in
  time is read by the next refresh. Until the window is full and reaches the head, a no-report search that finds
  nothing, **or finds one transfer**, is `window_filling`: a unique match among the blocks read could hide an identical
  second one in the part not yet read. (A reported transaction needs no full window: it lies in one block, and is found
  or not in what is held.) The blocks read while the head runs ahead of a refresh form a run of their own beside the old
  window, extended down until it meets it and then joined, so none read is thrown away. **Cold-start arithmetic to
  check live:** a block costs three round trips (version, block, events); at about 1 s a call, a 4 s question reads
  about one block, so a cold window of 200 would take on the order of 200 questions, or an hour of idle refreshes, to
  fill before the first "no movement". The **measured time per block** against the chain's one block every 6 s decides
  `REFRESH_EVERY` and `IDLE_READ_TIME`: the reader must read faster than the head moves with room to spare, or the window
  never catches it, and then the fix is fewer round trips (one `chainHead` follow), not a longer bound. `LightNode`'s cap
  on calls (`Node::bound`) has no test beyond the fake that records it; the live run exercises it. The question's own
  deadline is not read, since the fixed bound is the tighter; and the binding of a block's header to its body and events rests on smoldot; both are to be checked in the
  live measurement, with `state_getRuntimeVersion` at old hashes, how far 50 blocks per question reaches against the
  200-block window, and the three round trips a block now costs (version, block, events). The hourly save waits at
  most 3 s for the client's database (a question that arrives meanwhile waits for it, then reads for up to 4 s, so 7 s
  at worst against the host's 10 s hang limit) (`client::DATABASE_TIMEOUT`, to be set from the save's measured latency); the wait for the host's seal is the host's own
  deadline. **Not yet exercised against the
  live network:** `LightNode::block` uses `chain_getBlock` and `state_getStorage` at the block's hash; whether
  `smoldot-light` serves those for the whole window is to be measured on the test network (owed with the resume-time
  measurement).
- **The reader's refusal loop is not reached through the host.** A reader whose start-up checks fail refuses by
  answering every question unreadable with the failed check's label, but the host hands it no question before
  `Checked` and answers `checks_not_passed` itself, so the label shows in the reader's log only. The loop is covered by
  tests over pipes; the wiring row's test runs the real host against a failing reader.
- **The EVM reader's matching.** By the reported transaction's receipt: the transfers of the asset among its own logs,
  to and from the addresses the question names, of at least the amount, or the one at the reported log position.
  Otherwise, the fallback, by `eth_getLogs` over the last 10,000 blocks, filtered by the token's contract and both
  addresses' topics: the transfers of exactly the amount, each named by its transaction's own log index.
- **Reversals back into a held public node** (`T-020-60` (6)). The return is matched by the holding account's address
  and the transaction the failed provider reported for its reversal. The reading Core hands the plain wallet names the
  account the return reached, by the account's own name, which is what the wallet confirms on; Core checked the
  movement reached the account's address on the network.
- **The simulated world.** A public node's holding address is the node's own name. A movement's id is
  `<hash>:<position>`, its hash the simulated hash of the operation's transaction, which each succeeded result names as
  its public transaction. The simulated reader matches as the EVM reader does. The world records no sender, so `from`
  narrows nothing there.
- **The pool's agreement.** When `T-031-09` merged, the host still compared whole JSON answers, so endpoints on different
  clients never agreed on a receipt. `T-031-10` makes it agree on the fields the reader reads (below), and `T-032-02`
  waits on it.

## T-031-10, a pool agrees on what its reader reads

- **The defect.** The host compared each endpoint's whole JSON answer. Nodes on different clients add different fields
  to a receipt (gas figures, a type, a chain's own fee fields) and leave out others (a receipt log's `removed`, its
  `logIndex`), so a pool of independent operators never agreed, and every movement read through it was unreadable. The
  review agent's review of `T-031-03` (L1) found it. The milestone reviewer ruled it a host defect, not a configuration
  rule. So the old note's advice to run one client in a pool goes.
- **What the pool compares** (`components/reader-host/src/agreement.rs`), per method of the EVM reader's calls:
  - `eth_chainId` and `eth_blockNumber`: the quantity;
  - `eth_getBlockTransactionCountByNumber`: the quantity, or `null`;
  - `eth_getTransactionReceipt`: `null`, or the status, the block's number and hash, and each log's address, topics and
    data, the logs in their order (the order is each log's position among its transaction's own, which the movement id
    names);
  - `eth_getLogs`: each log's address, topics, data, transaction hash and `removed`, in their order;
  - an error: that there is one. The reader reads nothing more from it, and an error is unreadable either way.
  - Any other method is compared whole, as before, so a reader asking something the host doesn't know agrees no more
    easily than it did.
- **Canonical forms.** A quantity is `0x` and lowercase hex digits with no leading zeros. A hash, an address or data is `0x`
  and lowercase hex digits of the field's length. Hex case and a quantity's leading zeros are spellings of one value,
  so endpoints that differ only there agree.
- **Omitted or malformed fields.** A field the reader reads that an endpoint leaves out, or gives in no form of that
  field's (a hash of the wrong length, a number as a JSON number), makes that answer agree with no other. That holds
  even against another endpoint that leaves the field out too: leaving a field out is never agreement.
- **What the reader gets.** The host hands the reader the agreed fields alone, in the JSON-RPC answer's shape: `jsonrpc`,
  the request's `id`, and `result` or `error`. So a reader reads nothing that an endpoint said and the quorum didn't
  agree on. The EVM reader reads only those fields already. A receipt log's `removed`, which it checks where the host
  gives one, is absent, and absent reads as not removed: a receipt is of the chain the node holds, and a log removed by
  a reorg is no longer in it.
- **Unchanged.** The quorum, the trust rule, `too_few_rpc_answers` and `rpc_answers_disagree`, and the host's own
  chain-id check, which now reads the agreed quantity.
- **Tests** (`components/reader-host/tests/evm.rs`, the real reader under the real host against stand-in nodes, as
  `T-031-03`'s run): `two endpoints with different clients agree on one receipt` covers one node dressed as another
  client's (fields added and left out, hex in upper case, quantities padded) agreeing with a plain node, then a third
  client's agreeing with it. `endpoints that differ on a field the reader reads disagree` covers status, block number,
  block hash, a log's address, topic, data and position, a status left out, and a block hash in no form of a hash, each
  `rpc_answers_disagree`; and two nodes that both leave the status out still disagree.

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
  - It is made over `rutent-reader-saved-state-v2`, the reader, its network and the digest. No seal of the earlier
    format holds, so a state saved under it is not used. A saved root is trusted as far as the load rule above goes, not
    because the light client verifies it: it does not.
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
  - **What the pool compares.** Since `T-031-10`, the fields the reader reads, each in its canonical form, not whole
    answers (see `T-031-10` below).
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

## T-031-07, the EVM deposit wallets: what the module offers, and a residual

The module lives outside this repository (`DEC-23`). What this repository records of it is its shape and what it leaves out.

- **Offers, in the contract's terms.** At each EVM network, one reserve tuple of the contract's `Withdrawal` kind: the
  network (its outer node) into the public node of that network, which sweeps a customer's deposit into the node.
  It has no tuple of the contract's `Deposit` kind, the movement from an inner node out to the network, and it never
  pays out of the holding account. "Deposit" in the plan's plain words (a customer depositing) is the contract's
  `Withdrawal`; take the contract's word when reading the module's advertisement.
- **Arrival notices.** One per credit, under a stable reference. Each names the customer's destination
  (`DepositDestination`) where a record was set for that holder and asset, and none otherwise, so the deposit goes to
  its holder. Where the records live is `T-031-01`'s design (below).
- **Residual: no payout path from the deposit wallets in v0.** Value cannot leave a public network through this
  provider. A payout at a public end goes through another provider's path. Closing it needs a provider that signs
  and sends transfers out of a holding account, which is a later row, not `M4`'s.

## T-031-01, the reserve names the deposit's destination: what the module does, and what waits

The module lives outside this repository (`DEC-23`); this repository records its design and what is left. Core's half is
`T-020-50`: the filing takes the destination an arrival notice names, in place of the holder rule.

- **The records live in the reserve.** One per customer and asset: the account the deposit goes to, who set it and for
  whom (`REQ-AUZ-9`). They are kept with the reserve's own books, so a restart forgets none. A backend that keeps
  nothing between runs leaves the reserve naming none after a restart, until each is set again; the deposit goes to its
  holder meanwhile (`T-020-50`'s filing rule; its test is tagged `REQ-ORD-24`, which is about resolving a destination at acceptance, not the fallback itself). The reserve gives no signal of that
  today: the module should report at start how many records it loaded, so an operator sees a backend that forgot them
  (a Low of the review of `T-031-01`, left to the module's next change).
- **Who may set one.** Only an identity the reserve was told is the integrator's or the operator's. The record's setter
  is that identity, never a name the caller gives, and a customer sets none for itself through the reserve. How the
  integrator or the operator reaches the reserve to set one (an operator call or an integrator's request, and which
  credential it carries) is the deployment's, and `T-030-02`'s run puts it in front of the module.
- **A reserve that never declared automatic deposits** sets none and names none: no deposit of it starts a route on an
  automatic deposit (`REQ-CAT-6`), so there is nothing for a destination to direct.
- **Left, by the row's own split.** The run of the three named scenarios against the deployment, on a test network
  first, waits on `T-030-02`: a *(partial)* follow-up. The module-side tests (set and recorded with who set it for
  whom, refused for another identity, refused where not declared, names none for another holder, kept across a restart)
  run in the module's own suites against the conformance stand-in.

## T-031-02, the images' labels

An image that links `smoldot-light` names this repository's source commit and the fork's commit (`smoldot-licence`,
`REQ-MOD-5`). This repository builds no image, so what it holds is the tool that makes the labels and refuses to make
wrong ones: `tools/image-labels`, run from the repository's root as `rutent-image-labels <source commit>`. It prints
`org.opencontainers.image.revision` (the source commit) and `org.rutent.smoldot-fork.revision` (the fork's), and exits 1
where:

- the source isn't a full 40-digit commit (a branch or a short hash names nothing fixed);
- the reader's lock holds `smoldot` or `smoldot-light` from anywhere but the fork, or at no pinned commit, or the two at
  different commits;
- the reader's manifest pins another commit than the lock holds.

A test holds the repository's own reader to it, so the pin can't drift from its lock unnoticed. The licence lines of the
reader's lock and the exception were in `licences/RECORD` already.

- **Left to the image build** (deployment material, outside this repository): passing the tool's output as the image's
  labels, and checking at build time that the fork's repository stays public with every pinned commit reachable and its
  `LICENSE` keeping the Classpath exception, which no offline check here can see.

## T-030-11, the launch networks, by role

`deployment/networks/` holds one list per deployment (`T-030-11`, `REQ-CAT-22`): the public networks the launch providers'
paths touch, each named by its public identity alone. rutent fixes no corridor (`DEC-8`, `m4-first-corridor`: a dollar
stablecoin between two EVM networks): the list names networks, and the router finds the paths the listed providers make.

| Network | Named in the list by | Behind it | Reader |
|---|---|---|---|
| Kreivo | its genesis hash (`production.json`) | the Bloque-run stablecoin provider's Kreivo leg; the first reader joins after `T-031-02` | the light client (`T-031-02`) |
| the first EVM network of the stablecoin's path | the role `evm-a`, its chain id and pool endpoints `TBD` | the Bloque-run stablecoin provider's first EVM leg | the EVM reader (`T-031-03`, `T-031-08`) |
| the second EVM network | the role `evm-b`, the same | the same provider's second EVM leg | the same reader |

The concrete chains, their pool endpoints and confirmations are a launch-provider fact that lives in `rutent-internal`
(`T-031-04`'s module declarations), so the public `production.json` is a template that holds `TBD` for them, and
`rutent-internal` carries the filled values as an overlay the loader reads at `make` (`--networks-overlay`). `up` refuses a
list that still holds a `TBD`, so a template is never listed from. A provider that joins after the release and touches a
network not on the list brings its reader row and its listing (`T-055-01` to `T-055-10`): the list grows with no release.
