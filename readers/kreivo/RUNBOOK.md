# Kreivo reader: runbook notes

## The reader refuses to start: "the network's metadata (…) is not the one relied on"

The reader checks, before it answers anything, that the metadata at Kreivo's finalised block hashes to the value
pinned in `specs/METADATA` (SHA-256 of the raw `state_getMetadata` bytes, magic and version byte included). A
mismatch is a refusal: the reader answers nothing until it is resolved. The message names what it found, what was
pinned (length, `spec_version`, `transaction_version`) and where it is read.

Most often this means **Kreivo's runtime was upgraded**. Do not edit the pin to make the reader start. In order:

1. Read the new `spec_version` and the metadata at a finalised block from a node you trust, and compute the SHA-256
   over the raw bytes the same way (`state_getMetadata`, hex-decoded).
2. Check what changed. The movement decoding reads the assets pallet's events and the account and asset identifiers;
   if the pallets, call and event indices or types it reads are unchanged, the decoding still holds.
3. If it holds, change `specs/METADATA` in a reviewed commit with the new hash, length and versions, the finalised
   block and who read it. If it doesn't, the decoding changes first, in the same commit.
4. Until then the reader stays refusing and answers nothing. Core treats the network's movements as unreadable, so
   orders wait; nothing is failed or refunded because of it.

**A Kreivo runtime upgrade, in order:**

- **Before it:** the new reader version, which pins the new runtime, is built and reviewed, but not installed: on the
  old runtime it refuses to start, since the metadata at the finalised block is not the one it pins.
- **During it:** the running reader has no layout of the new runtime and reads no block of it. Until the new version
  is in, answers that need newer blocks are unreadable, and orders wait.
- **After it:** read the metadata at a finalised block and compare it with the metadata prepared, and only then
  install the new version. Blocks it has not read that are more than 200 behind the finalised head by then come only
  from a history source (below): with none named, they are a gap.
  Kreivo makes a block about every 2 seconds, so 200 blocks is about 7 minutes.

The layout of the runtime being replaced is pinned as the previous one (`specs/METADATA.previous` and its bytes,
`specs/previous-metadata.scale`), so that the blocks it ran, the upgrade's own among them, are still decoded with it.
No new runtime is pinned on a reader version that decodes only one runtime: it would decode the upgrade's block with
the new layout.

A different genesis hash is not an upgrade: it is another chain, and the pin of `specs/PINS` is not changed for it.

## The relay root a start uses, and re-pinning the checkpoint

A start uses one of two roots, and the reader's log says which, with the age of the compiled checkpoint (the
anchor): `relay root: saved; anchor age N s` or `relay root: compiled; anchor age N s`, at the start and again with each
hourly save.

- **saved**: the relay state the reader itself saved, under the host's seal. It is used only if it was saved under the
  same compiled checkpoint as the reader that starts, its block is under seven days old, is at least the checkpoint's and
  no higher than the slots since can have made, and the checkpoint is under 28 days old. A reader that restarts within
  these needs no new checkpoint. A saved root lives at most until the next release's checkpoint, and at most 28 days, so
  the first start of a release with a new checkpoint is from that checkpoint.
- **compiled**: the checkpoint in `specs/kusama-light.json`, used only while under seven days old.

A saved root that isn't used is logged with why (`saved relay root not used: ...`, or `no saved state used: ...`).

Re-pin the checkpoint (from two independent public Kusama sources that agree on the block and its hash) before:

- a release of the reader: CI's `kreivo` job refuses a release into `main` whose checkpoint is seven days old;
- a first deployment, or a start with a lost state directory;
- a start after the reader has been stopped for seven days or more;
- the anchor reaches 28 days (re-pin and release by 21 days, to leave a week).

A running reader is not re-gated: only a (re)start applies these rules.

## After any suspicion about the reader

A seal shows that the host sealed what its reader sent, not that the reader was honest: a compromised reader could have
had a false root sealed. A saved root lives at most until the next release's checkpoint, and at most 28 days; until
then it survives restarts. The checkpoint a state records is the sealing reader's own word, so a reader that already knew
a checkpoint not yet deployed could name it. So after **any** suspicion about the
reader (its process, its binary or its host), **wipe its state directory before it starts again**. That start has no
saved root, so it needs a compiled checkpoint under seven days old.

To wipe is to move the whole directory aside and keep it, never to delete it: after a suspicion it is also the evidence.
The directory holds the log of blocks too (below), which is no more trusted than the saved root, so it goes aside with
it; the reader starts with an empty directory, and questions about older blocks are then not answered, and Core waits.
If `blocks.stopped` is in the directory, nothing in it is moved before the person's decision (below).

## Going back to the previous release

A saved state is used only by a reader compiled with the checkpoint it was saved under. Two releases with the same
checkpoint use each other's state, within the age bounds above. Where their checkpoints differ:

- **Once the new release has saved** (its first save is an hour after it starts), the previous release refuses that
  state, all of it (`no saved state used: state_of_another_checkpoint`). It starts only from its **own** compiled
  checkpoint, which must be under seven days old; otherwise it refuses to start (`pins_stale`).
- **Before the new release's first save**, the old state is still on disk and the previous release would use it, within
  the age bounds above.

Before going back, do step 0, then check the rest:

0. Stop the new reader before reading anything from its state directory, so that no hourly save lands between the check
   and the stop.
1. The age of the previous binary's checkpoint: the time on the `kusama-light.json` line of `specs/PINS` at the commit it
   was built from.
2. Which checkpoint the saved state records: `checkpoint.generated` in the state directory's `state.json`, in seconds
   since the Unix epoch.
3. Whether to wipe the state directory:
   - After any suspicion about either reader, wipe it (above): move it aside, with its log of blocks, and keep it;
     never delete it. Questions about older blocks are then not answered, and Core waits. If `blocks.stopped` is in
     it, nothing is moved before the person's decision (below). The previous binary's checkpoint must then be under
     seven days old.
   - If the state is the previous release's own (the new one has not saved), keep it: with a checkpoint seven days old
     or more, it is what can still let that binary start, within the age bounds above.
   - If the new release has saved, wiping changes nothing for the start: the previous binary does not use that state.

If the previous binary's checkpoint is seven days old or more and it has no usable state of its own, going back does not
work: release the previous code with a new checkpoint instead.

## The log of blocks

The reader keeps, in its state directory, the finalised blocks it read (`blocks-*.log`, 30 days of them), and answers
from them after they leave its window and after a restart. A block it never read is not held. A question that names a
block or a transaction and may concern one is answered as unreadable, never as 'no movement', and Core waits; the
reader's code (`src/read.rs`, `src/serve.rs`) gives the label and says when each one is given. Nobody touches its log
for such an answer. Past its time the part is declared stuck and the operator is warned, and it is handled by its
runbook (`operations/runbooks/stuck-order.md`); `ReaderUnreadable` fires too, but only if the reader's last three
answers were all unreadable.

- **`log_not_on_chain`, `log_conflict`.** A logged block is not on the chain, or two records of one block differ. The
  reader answers every question with that label, says so every ten minutes, and `ReaderUnreadable` fires. Nobody
  restarts it or deletes its log: it is escalated for a person's decision. The mark that keeps it stopped is
  `blocks.stopped`; after that decision, the person moves it and the `blocks-*` files out of the directory.
  Two differences are not a conflict. At a block that installed a runtime (another runtime ran the next block, or it
  says `CodeUpdated`), the `spec_version` a record names may differ. And a record made from a block's events alone
  doesn't hold a mandatory extrinsic of a version the reader doesn't know, which only the body shows: where it moved
  nothing, its absence is no difference.
- **`log_unavailable`.** The disk won't give the log: the reader doesn't start. The alert that fires is
  `ReaderUnreadable`; `ReaderNotStarted` is the entry in Core's log. Nothing is written over the sealed top. Restore the disk or the file it names, and restart it.
- **A block that can't be written** is not read: it is read again at the next refresh, and while it lasts the answers
  that need it are unreadable.
- **A file set aside.** A record that fails its check, other than a last one cut short, or a format this version
  doesn't know, moves its file to a name ending in `.set-aside`, whole. Its blocks are answered as unread, and
  `history_unavailable` is the honest answer. Once 30 days have passed since it was set aside, move it out of the
  directory and keep it; the reader notices at its next start.
- **The runtime that ran a block.** A block is decoded with the layout of the runtime in its parent's state. A block
  read from the network takes the light client's word for it; one from a history source takes its
  `System.LastRuntimeUpgrade`, proven with its events. Where the light client doesn't answer for the parent (the lowest
  of the 200 may be below what it holds), the block is decoded with the runtime of its own state and the reader says so
  in its log. That is another runtime only for a block that installed one: where its events say so (`CodeUpdated`), it is
  not kept, and is read again at the next refresh.
- **The top and the seal.** The log's top is written into `state.json` with the hourly seal and on the host's stop.
  After a restart, blocks written after the sealed one, or in files that no longer chain to it, are answered from only
  once the reader has read them from the network again: the 200 below the finalised head by itself, older ones only
  where a history source is named (below). Without one, what came after the last seal and is more than 200 blocks back
  is not answered.
- **`read_from_block`** (the host's `light_client` setting) names the block an empty log begins at; with a log that
  holds blocks it is not used. The blocks from it to the first read are a gap, filled only from a history source.
- **Filling from history sources.** A `light_client` trust rule may name `history`, archive endpoints of the network,
  `https` only. The reader asks them, through the host, for the blocks it lacks or has not re-read, and believes none
  of it until it has checked each header's hash, each body against its header and each block's events against its
  state root. An endpoint is no quorum. The light client rule's `history_in_flight` (1 where not given, at most 8)
  bounds the requests in flight, and the reader limit `history_calls_per_window` (3000 a minute) the calls; past it a
  call is refused, and the reader waits 30 s and goes on, holding that against no block and no source. After five slow
  answers in a row, errors and timeouts of over 1 s among them, it sends nothing for 30 s and then one request at a
  time, and fast good answers raise that again; a fast error raises nothing. What it had checked before a pause it
  keeps, and goes on from there. It waits from 60 s up to 10 minutes after every source has failed on a block. While
  the log lacks blocks it says `history gap open: blocks a..b, for T s` every ten minutes, and after an hour answers a
  question about them `history_gap_long`. Pass one of a gap keeps `gap-<top>.hashes` beside the log and removes it
  once filled; `gap.since` says since when a gap has been open. Both may be deleted with the reader stopped: they are
  only progress. After a restart a `gap-<top>.hashes` is used only as far as the host's seal in `state.json` covers it
  (one file, the one last worked on): the rest of it is cut off, and a file the seal does not cover, or whose first
  block is not the log's, is removed and read again from the sources. The network's listing and the host's settings
  name the same list, in the same order. Core holds the two to each other at its start-up check (when it opens or
  reopens, when the listing changes and when the host's address moves): where they differ it holds the reader off, and
  the routes over the network wait.
- **Alerting.** Core's `rutent_reader_last_unreadable_reason{network,reason}` carries the reason of the last unreadable
  answer. A host is not given a history source without an alert rule on `history_gap_long`.
- **Limits.** The host's egress layer takes no answer over 512 KiB, and a body comes in hex, so a block whose body is
  over about 256 KiB is not filled and stays unread: a question about it is answered `history_unavailable`, and the gap
  stays open. The block that carries a runtime upgrade's code will normally be over it, so if it falls in a gap, that
  gap stays open. The same goes for a block
  whose body is not the header's, or that the reader can't decode. The blocks around it are read, since its header
  proves its parent, and it is asked for again, later and later up to every 10 minutes. A state proof that is not given is
  another matter: it is a source not answering, not a bad block. The reading stops at that block, since the one below it
  needs the proof, and asks again with the usual wait between tries; if it lasts, the long-gap alert says so.
  With no `history` source named, a block the log lacks more than 200 blocks below the finalised head is not filled: a
  question that needs it is answered `history_unavailable`, and `history_gap_long` once the log has lacked blocks for an
  hour.
  A log file set aside (above) leaves its blocks a gap: the reader goes on without them, reads again those within 200
  blocks of the finalised head and takes older ones from history sources, save where the file held the log's oldest
  blocks and nothing had set where the log begins. While the file is in the directory the gap counts as open even once
  they are read again, and after an hour a report no held block has is answered `history_gap_long`.
- **Going back to an earlier reader version.** It starts from the same `state.json` and leaves the log files alone.
  Remove `read_from_block`, `history_in_flight`, `history_calls_per_window` and the trust rule's `history` from the
  host's settings first: an earlier version refuses a setting it doesn't know. Going back changes the listing too:
  `history` leaves both, or Core holds the reader off. Once the earlier version has saved, `state.json` holds no top
  for the log, so on coming forward again no logged block is taken on trust. The way out is the same as after any
  restart: what is not joined is answered again only once it has been read from the network, which for now reaches the
  200 blocks below the finalised head; until then a question about it is answered as unreadable, and Core waits.

## What a transaction did

A `transaction_read` is answered from the log: `final` for an extrinsic in a finalised block the log holds, with its
block's time (`block_time_ms`), outcome and its transfers; the native currency and assets with no spelling here are not
among them, so an empty list does not mean no value moved. While any block from the log's floor to the head is missing,
only one that succeeded is `final`: one that failed, and one the log doesn't hold, are answered `history_unavailable` or
`history_gap_long`. The same goes for a `movement_of` that reports a transaction: while a block is missing it ties a
movement or names candidates, and is never answered "none". Where `read_from_block` is above the finalised head, one the
log doesn't hold is `read_from_block_not_reached`: no block is in the range asked about yet. With no block missing, one
the log doesn't hold is `not_seen`. A hash is taken as unique within the reader's window: where two extrinsics the log
holds have it, the answer is `hash_not_unique`. A transaction with more than 256 transfers is `too_many_transfers`, and
stays so: there is nothing to wait for.

## What the reader does not read

- A block whose time it can't read: `Timestamp.Now` is read with the events, must be a `u64`, and must be what the one
  bare `Timestamp.set` of the body states. A block filled from history whose body is not fetched takes the proven time with no
  body to hold it to.
- Transfers recorded outside any extrinsic: in a block's initialization or finalization phases, or at the index just
  past its last extrinsic. An extrinsic outcome at that index, in a block whose body is not fetched, is kept as an
  empty record: no transfer is lost or made up.
- So local assets arriving in block initialization (by a cross-chain message, a scheduled call or a governance call)
  are not read. The segment waits, nothing is credited falsely, and the stuck-order alert tells.
- A transfer a runtime hook makes after the inherents carries the index of the first ordinary extrinsic, and is read as
  that extrinsic's.

## The simulated reader, for a run against a local fork (TEST only)

`examples/sim-kreivo-reader.rs` is **simulated: trusts one local node, checks no proofs**. It exists because a light
client can't follow a local fork of Kreivo. It is an example of this package: build it with
`cargo build --example sim-kreivo-reader`. It is in no release, image or package (`tests/sim_kreivo_reader.rs` holds
that), and its answers are evidence of nothing beyond the run they answer in.

- It takes no argument and reads no setting. It asks the reader host for `203.0.113.9:8000` alone (TEST-NET-3, which
  routes nowhere), and speaks JSON-RPC over HTTP to what answers.
- Its host must run under the `test` profile with `sim_dial` mapping `203.0.113.9:8000` to the fork's loopback
  address. A production host refuses `sim_dial`, and the reader can then reach nothing.
- Its reader entry: `"identity"` Kreivo's genesis, `"trust": { "rule": "light_client" }` (a network named by genesis
  hash is listed no other way), `"light_client": { "ports": [{ "protocol": "p2p", "port": 8000 }],
  "max_connections": 2 }`, and a statement key made for that run.
- The same genesis and metadata pins as the real reader's: a fork on another runtime is refused (`wrong_metadata`).
- A run that used it reports "order completed with a simulated Kreivo reader", and nothing about Kreivo's reader
  itself, which is proven apart.
