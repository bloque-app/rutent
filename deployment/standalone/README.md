# The standalone deployment

`T-030-02`, `REQ-OPS-4`. `rutent-standalone` starts rutent's release binaries as separate processes on one Linux host:
the core host, with the state machine on three VOS replicas served as its child; the reader host; and a key store.
A directory stands for the checkpoints' publication point, and another for the copies kept off the core host's host.
A CA made for the run issues every certificate. Nothing that integrates with rutent is present: no higher-order
platform and no integrator.

The harness in `deployment/bdd/` runs tests against it from outside, through Core's transport alone, and controls its
processes through this command line.

## What runs

| Process | Binary | Ready when |
|---|---|---|
| `key-store` | the development key-store container `.github/workflows/ci.yml` pins by digest, through `docker`, on loopback, plain HTTP | it answers its health check; the deployment's four keys are then written to it |
| `core-host` | `rutent-core-host RUN/settings.json`, its state machine `rutent-stm-vos-serve RUN/stm 3 --spares 1 --host-check rutent-stm-vos-host-check` | its transport listens |
| `reader-host` | `rutent-reader-host`, with no reader | its link listens |

Each runs in a process group of its own, its pid in `RUN/logs/NAME.pid` and its output in `RUN/logs/NAME.log`. The
platform's provider processes start with a release the platform admits; it admits none yet, so none runs. The reader
host runs no reader yet: readers come with `T-031-02`.

The state machine's cluster directory, `RUN/stm`, is never cleared. A core host started again starts its server
again, which reattaches to the cluster there and starts its nodes on their own data; the core host then feeds it
the whole log again, each input it already holds answered with its first record.

The core host backs the state machine up every 30 s here (`backup` in the settings; 15 minutes at most anywhere,
`m4-backup-window`): a halted export to `RUN/backups/stm-<ms>.json`, the time it held the machine halted written to
its log. On the same period it moves ended orders' archive rows to the cold store at `RUN/cold`, each dropped from the
replicas only once it is held there; the store deletes nothing, and past 80% of its volume in use the server writes
the cold store's volume signal.

The cluster has three replicas and a spare (`T-030-06`): the spare is in the space but not started, for a replacement
to bring in when a replica is lost, and a replacement is recorded in the cluster's directory so the next start runs
the new replicas. Each node's host passes `T-010-08`'s check (`rutent-stm-vos-host-check`) before the node starts; a
start runs the replicas whose hosts pass if they are a majority, and the server writes the replica-health signal
(`rutent-stm-vos-serve: signal: replica health: ...`) to the core host's log for each one that doesn't run.

## Use

```sh
# The release binaries, and the VOS node, agent and program from components/stm/vos-program/build.sh.
cargo build --release --locked -p rutent-core-host -p rutent-reader-host -p rutent-prov --bins
cargo build --release --locked --manifest-path deployment/Cargo.toml

deployment/target/release/rutent-standalone make RUN --bin target/release \
    --key-store-image IMAGE \
    --stm-serve BUILD/client-target/release/rutent-stm-vos-serve \
    --stm-host-check BUILD/client-target/release/rutent-stm-vos-host-check \
    --vos-bin BUILD/bin/vos --vos-agent-elf BUILD/elf/vos-agent.elf --stm-program-elf BUILD/elf/stm.elf
deployment/target/release/rutent-standalone up RUN
RUTENT_STANDALONE=RUN RUTENT_RELEASE_MANIFEST=MANIFEST \
    cargo test --manifest-path deployment/Cargo.toml -- --test-threads=1
deployment/target/release/rutent-standalone down RUN
```

`IMAGE` is the key-store container's reference as `ci.yml`'s live resolver step pins it (`name:tag@sha256:...`): the
one it publishes on port 8200.

`MANIFEST` lists the release binaries' SHA-256 digests, one `digest  path` line each, as `sha256sum` writes them:
the deployment's workflow writes it once the binaries are built.

`RUN` must be empty or absent. `--ports BASE` moves the loopback ports from 18440 (the transport), 18441 (the reader
host) and 18442 (the key store). `--name` sets the deployment's name (`rutent-standalone`).

`--providers FILE` lets the providers `FILE` names, a JSON list of ids, join the run, with or without `--sim-guests`:
the proxy gives each the `providers` role, `up` makes that role's token and policy, the operator holds the join
permissions and the run is under the `test` profile. It is refused with a production network list, and is for simulated
or sandbox answers only, never real money or production keys. The run makes no key or secret for them: write them to the
key store after each `up` (it is in memory), under its `secret` mount (KV version 2), at
`rutent/providers/keys/<id>/<public key>` and `rutent/providers/secrets/<id>/<name>`. An id is letters, digits, `.`,
`_` and `-`, starting with a letter or digit, at most 128, and not a simulated provider's.

`--deadline-ms MS` is how long the platform waits on a module's answer (30000 by default, at most 120000), and
`--max-admission-bytes BYTES` the largest `admit_release` body (32 MiB by default, at most 64 MiB).

## The verbs

| Verb | What it does |
|---|---|
| `make RUN ...` | writes the run: its CA, the settings, the keys' seeds, `harness.json`; starts nothing |
| `up RUN` | starts each process not running, in order, each ready before the next |
| `down RUN` | stops every process, the key store last |
| `status RUN` | each process's pid, or null (the key store: whether its container runs) |
| `processes RUN` | every live process of each group the supervisor started, the children included, with its command line |
| `start`, `restart RUN PROCESS` | starts a process, or stops and starts it, and waits until it is ready; non-zero if it ended first |
| `kill RUN PROCESS [--signal SIG]` | signals the process's group (`TERM` by default); for a signal that ends it, waits until the group is gone |
| `kill-replica RUN NODE [--signal SIG]` | signals replica `NODE`'s VOS node alone (`TERM` by default), the core host and the other replicas running on; for a signal that ends it, waits until it has ended; refused on the purpose-built state machine and where the replica doesn't run |
| `kill-provider RUN [PID] [--signal SIG]` | signals a provider's process the core host's platform started (`PID`, as `processes` lists it, or every one), with the jail it runs in, alone; for a signal that ends it, waits until it has ended; refused where none runs |
| `lose-volume RUN` | the core host's volume (`RUN/host`) is lost, as a lost disk is: kept under `RUN/lost`, an empty one in its place |
| `restore RUN` | runs the release `rutent-core-host restore RUN/settings.json` |
| `tamper-copy RUN alter\|remove`, `untamper-copy RUN` | tampers with the log's copy, keeping it as it was, and puts it back |
| `digest RUN` | the SHA-256 of the log's store and copy, and of the evidence store and its copy |
| `restore-stm RUN [BACKUP]` | runs the release `rutent-core-host restore-stm RUN/settings.json`: the state machine's cluster directory moved aside, and the latest backup under `RUN/backups` (or `BACKUP`) imported onto fresh nodes; the core host's next start holds what the backup lacks |
| `backups RUN` | the state machine's backups the core host wrote, by file name, oldest first |
| `key-store-as-reader-host RUN METHOD PATH` | the status the key store answers `METHOD PATH` (under `/v1/`) with the reader host's token, never the body: the token's reach (`T-030-07`) |
| `log RUN PROCESS` | what the core host or the reader host wrote to its standard output and error |
| `fail-host RUN NODE`, `heal-host RUN` | from the core host's next start, replica `NODE`'s host fails its check (the settings' host check becomes `failing-host` in front of the real one), and puts the real check back |
| `failing-host RUN NODE CHECK` | `fail-host`'s check, which the state machine's server runs for each node: fails for `NODE`, runs `CHECK` for any other |
| `identity RUN` | the run's name and the public halves of its keys, as another deployment's settings name it (`T-030-09`) |
| `hold-apart RUN IDENTITY` | the core host's settings hold the run apart from the deployment `IDENTITY` (another run's `identity`) names |
| `take-identity RUN OTHER-RUN name\|key`, `own-identity RUN` | the harness's fault: the run wears the other run's name, or its receipts key in this run's key store; and puts its own back |
| `register-sim-providers RUN` | puts the simulated providers' publishers' accounts and the customer's accounts in the core host's register, read at its next start |
| `join-provider RUN MANIFEST [--from grant\|advertise\|floors\|admit\|accept]` | joins the provider `MANIFEST` names through Core's transport as the operator (`PROV-ADMIT` (2)): signs its statements with its advertising key (see below), grants it, takes its advertisement, sets the evidence floor on each tuple the manifest names, admits its release and accepts it. It prints one JSON line per step as Core carries it out (`{"step": ..., "answer": ...}`), and at the first step not carried out stops, naming it. A join stopped part-way is finished with `--from` that step: nothing tracks where it stopped, and Core refuses a second grant or a second admission of one version. `make --sim-guests` writes each simulated provider's manifest under `RUN/providers/`, its key under `RUN/secrets/providers/` |
| `add-network RUN READER-ENTRY` | adds a network after the first start (`PROV-ADMIT` (2)): `READER-ENTRY` is one reader as `reader-host.json` names it, without a statement key; the run makes that key (its seed under `RUN/secrets/reader-seeds.json` and in the key store), adds the entry to the reader host's configuration, restarts the reader host and asks Core to list the network as the operator. An add that stops after its files are written (the key store, the reader host or the listing) names its step and is rolled back: both files put back, the key removed from the key store, the reader host restarted on its old configuration; so the same entry can be added again; prints what Core told (a reader that fails Core's start-up check is listed `not_started`) and records it in `RUN/networks.added` |

## The simulated reader of Kreivo (TEST only)

**Simulated: trusts one local node, checks no proofs.** `make ... --sim-kreivo-reader PROGRAM --sim-kreivo-node ADDR:PORT`
is for a run against a local fork of Kreivo, which its light client can't follow. `PROGRAM` is the Kreivo reader
package's `sim-kreivo-reader` example and `ADDR:PORT` the fork's JSON-RPC endpoint, on loopback. The run is a `test`
run: its reader host maps the reader's one address to the fork (`sim_dial`), and the program's hash goes into
`RUN/stand-ins.json`. `make` writes the reader's entry at `RUN/sim-kreivo-reader.json`; write the route assets'
spellings into its `assets`, then `add-network RUN RUN/sim-kreivo-reader.json` after `up`. A production list naming a
`sim-` program is refused, as is one added to a production-profile run. Core runs under the `test` profile too, with or
without `--sim-guests`. Every other program added to the run is still a binary of the release, and the reader is taken
only from the path the run was made with, with the bytes it hashed. Its answers are evidence of nothing beyond the run.

The host actions (`lose-volume`, `restore`, the copy's tampering) are refused while the core host runs.

## A provider's statements: `rutent-provider-sign`

`rutent-provider-sign`, built beside the supervisor, signs a provider's statements outside any run (`PROV-ADMIT` (1)).
It works against any deployment, this one or the production stack. It writes the body of each operator call that
brings the provider in on its standard output, for `rutent-core-call`'s `BODY` (`-`):

```sh
rutent-provider-sign grant|advertise|admit-release|accept MANIFEST --context FILE [--ahead SECONDS]
```

| Body | Call |
|---|---|
| `grant` | `grant`: the provider's first advertisement, and the operator's terms |
| `advertise` | `advertise`: its advertisement, made after the grant's effect |
| `admit-release` | `admit_release`: its release assertion (its declaration and its two binaries' SHA-256 digests) and the binaries |
| `accept` | `change_release`: its release accepted under its statement key |

- **`MANIFEST`** names the provider's advertisement, its module's declaration, its two binaries and its advertising
  key's file; `src/provider.rs` gives its form.
- **`FILE`** holds the deployment's identity and its protocol version (`deployment`, `protocol_version`); a run's
  `harness.json` holds both.
- **Signing:** each statement is signed with the advertising key over its RFC 8785 canonical form, as the contracts'
  signing rule gives. A value with no exact canonical form here is refused, never repaired: a number that is not an
  integer, or a noncharacter.
- **The key:** its file must be exactly 0600 or 0400, checked on the one handle the seed is read from; `accept` reads no key. The key is never printed, logged or put in
  an error.
- **Timing:** a statement is made `SECONDS` from now. The defaults are those of the harness's `sim.rs`: 0 for the
  grant, 3 for the advertisement and 4 for the release assertion, and never more than 300 (the catalogue's skew). Make each one just before you send it: an
  advertisement is accepted only if it was made after its grant's effect, and within the catalogue's skew of its
  receipt.

## On a Mac: the purpose-built store, for local runs only

VOS's nodes need Linux (a kernel of 6.7 or later, with userfaultfd write-protect). On another host, `make` takes
`--state-machine purpose-built`, which puts the state machine in the core host's purpose-built store under `RUN/stm`
(ADR-0002's fallback) and starts no VOS node. It is a development run: the deployment's CI job runs VOS. The test that
reads each process's executable through `/proc` runs on Linux alone.
