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
4. Until then the reader stays refusing and answers nothing. Once the reader's answers are wired into Core (a later
   row), Core will treat the network's movements as unreadable, so orders wait; nothing is failed or refunded because
   of it.

A different genesis hash is not an upgrade: it is another chain, and the pin of `specs/PINS` is not changed for it.

## Re-pinning the relay checkpoint

The relay chain's checkpoint in `specs/kusama-light.json` is re-pinned weekly, from two independent public Kusama
sources that agree on the block and its hash; CI's age test goes red at seven days. A running reader is not re-gated:
only a (re)start refuses a stale checkpoint, so a reader started on a good checkpoint keeps serving past the bound.

## The metric says the reader is not readable: "head_not_advancing"

The reader tracks the finalised head its light client gives (number and hash) and when it last moved up, and answers the
network's rules, which Core asks of a started reader on every tick, only while that head advanced within the last 5
minutes. Where it did not (a client still at its checkpoint, with no peers or no sync), Core's
`rutent_reader_last_answer_readable{network}` reads 0 with `rutent_reader_unreadable_reason` `head_not_advancing`, and
the reader's log (the host forwards it) says `finalised head: height N, age Ss since it last advanced`. Check that the
host reaches the network's peers; a restart from a checkpoint is no fix when the checkpoint itself is stale (see the
weekly re-pin above).
