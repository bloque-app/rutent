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
