# rutent contracts

The contracts every later module and runtime is written against (`PLAN.md` `DEC-3`, `DEC-4`, `DEC-5`). They
freeze at `C1` (`T-006-01`); from then on a change needs a version bump, a changelog entry naming a `DEC-*`, and the
owner's click (`DEC-20`).

## The eight contracts

All nine live in one crate, `rutent-contracts`. Each has a directory for its language-neutral artefacts and a Rust
module for its types. The host contract sits inside the state-machine package (`DEC-3`) but has its own version and
changelog. The sixth, `core-internal`, is the interfaces between Core's three parts (`T-020-01`, `PLAN.md` §4.4):
it came after `C1`, at 1.0.0, under the same rules. The seventh, `reader`, is the protocol Core and a reader host
speak over mTLS (`DEC-28`, ADR-0007 as amended, `T-020-59`), at 1.0.0 under the same rules too. The eighth, `intake`, is
Core's order intake on the core host's transport, the surface an integrator's SDK pins to (`T-030-15`), at 1.0.0 and
versioned on its own: it names nothing of `core-internal`, so `core-internal`'s majors never move an integrator. The
ninth, `operator-transport`, is every other call of the core host's transport, the operator's (`T-030-20`): each call's
request, answer, errors and the permission Core checks for it, at 1.0.0 and versioned on its own. It refers to
`core-internal`'s shapes for the bodies that carry them.

| Contract | Artefacts | Rust module | Feature |
|---|---|---|---|
| `provider-role` | `contracts/provider-role/` | `contracts/src/provider_role/` | `F-002` |
| `module-interface` | `contracts/module-interface/` | `contracts/src/module_interface/` | `F-003` |
| `router-api` | `contracts/router-api/` | `contracts/src/router_api/` | `F-004` |
| `state-machine` | `contracts/state-machine/` | `contracts/src/state_machine/` | `F-005` |
| `host` | `contracts/state-machine/host/` | `contracts/src/state_machine/host/` | `F-005` |
| `core-internal` | `contracts/core-internal/` | `contracts/src/core_internal/` | `F-020` |
| `reader` | `contracts/reader/` | `contracts/src/reader/` | `F-020` |
| `intake` | `contracts/intake/` | `contracts/src/intake/` | `F-030` |
| `operator-transport` | `contracts/operator-transport/` | `contracts/src/operator_transport/` | `F-030` |

`contracts/CONTRACTS` lists the same mapping in a form tools read. A path belongs to the contract whose artefact or
module directory is its longest matching prefix, so `contracts/state-machine/host/...` is the host contract's, not
the state machine's. The guard takes a path as touching every contract that the base or the head `CONTRACTS` assigns
it to, so a re-mapping cannot move a file out from under its contract's bump.

## Inside a contract's directory

```
contracts/<contract>/
  CHANGELOG.md                 the version and its history
  schemas/<shape>.schema.json  JSON Schema, draft 2020-12
  fixtures/valid/<case>.json   each must validate
  fixtures/invalid/<case>.json each must be rejected; the file name says why
```

- **Schemas** are the language-neutral artefact (`DEC-4`). Each has `"$schema":
  "https://json-schema.org/draft/2020-12/schema"` and an `$id` of the form `urn:rutent:<contract>:<shape>`. A schema
  that uses another contract's shape refers to it by that `$id`; it never copies it.
- **Fixtures** are plain JSON. Every invalid fixture breaks exactly one rule, named in its file name
  (`exchange-spanning-two-nodes.json`). A shape that travels as a stream has stream fixtures in JSON Lines, one
  value per line (`snapshot-stream-cut-short-before-its-end.jsonl`), checked entry by entry and as a whole.
- **Rust types** mirror the schemas with `serde`. For the router and state-machine APIs (library APIs, `DEC-4`)
  the Rust types are the API, and their records serialise to the schemas.
- **Tests** live in `contracts/tests/<contract>.rs`. They load the schemas and fixtures, assert that every valid
  fixture passes and every invalid one fails, and carry the plan's test names with a `// verifies:` comment
  (`DEC-21`). `jsonschema` is a dev-dependency only. A file directly under `contracts/tests/` whose stem is a
  contract's name, with `-` or `_` (`provider_role.rs`, `host.rs`), belongs to that contract; any other file there
  is shared.

## Versions and changelogs

The first `## <version>` heading of a contract's `CHANGELOG.md` is its current version. Each Rust module exposes
`pub const VERSION: &str` equal to it, and a test checks the two match.

```markdown
# provider-role changelog

## 0.2.0
- Operation and result schemas per role, with the statement envelope. (DEC-4, T-002-02)

## 0.1.0
- Advertisement and declaration schemas. (DEC-4, T-002-01)
```

- `C1` has happened: `T-006-01` set every contract to `1.0.0`. From there versions follow semver: a breaking change
  bumps the major, a compatible addition the minor, a fix the patch, and every change waits for the owner's click
  (`DEC-20`). Before `C1`, versions were `0.x.y`, starting at `0.1.0`.
- Every bullet names at least one `DEC-*`, and names the task that made it.
- A change to anything a contract owns needs a new top heading, greater than the base's, with at least one bullet.
  A contract that the base `CONTRACTS` lists but that owns no file at the base is new: its first version needs no
  bump, only a bullet naming a `DEC-*`. A contract that owns base files still needs a base changelog.
- Files under `contracts/` that belong to no contract (`Cargo.toml`, `src/lib.rs`, this README, `CONTRACTS`, and
  any file under `contracts/tests/` that names no contract) are shared. A change to them needs a bullet in
  `contracts/CHANGELOG.md` naming a `DEC-*`; a contract's version bump does not stand in for it.
- Every `DEC-*` a changelog bullet names, in any changelog, is a decision `PLAN.md` defines.
- A change to the root `Cargo.lock` that changes the name, version, source or checksum of a package the contracts
  crate reaches (its dependencies, theirs, and the dev-dependency), or adds or drops one, needs a bump of every
  contract, since they ship as one crate.
- A change to the root `Cargo.lock` that only adds or drops dependency edges of such packages (a feature another crate
  turns on) needs a bullet in `contracts/CHANGELOG.md` naming a `DEC-*`, like a shared file, and no contract's bump.
- A contract whose major version moves changes every shape that references it. A contract whose schemas name its
  URNs (`urn:rutent:<name>:`), or whose Rust module uses its module (`crate::<module>`, a re-export such as
  router-api's `CallKind` included, braces expanded at every depth, and `super::` read from the file's own module, mapped through `CONTRACTS`), needs a major bump too, though none of its own paths
  changed; one new at the base needs none. Only direct references count: the host follows the state machine, and a
  contract referencing the host would follow the host's own bump. A changelog whose first heading isn't a version is
  refused, touched or not, so it can't hide a major.
- The protocol's contract, provider-role, says of each change whether a party may ignore it (`REQ-PRT-2`): every new
  bullet of its changelog under a version from 4.0.0 on says `Ignorable: yes` or `Ignorable: no`, exactly one, and
  one that says `Adds a protection` says `Ignorable: no` (`T-020-45`).

The contract guard (`T-001-05`) checks exactly these rules against a base ref passed as an argument (default
`origin/main`).

## Dependencies

`serde` and `serde_json` are dependencies, and `jsonschema` (default features off) is a dev-dependency, pinned here
once for every contract. The crate is also its own dev-dependency, with the `rule-switches` feature, so the contract
tests can switch one shape rule off at a time (`T-020-45`); nothing shipped turns it on. Add nothing else without a reason in the feature notes. Every dependency needs a licence
decision in the record (`REQ-MOD-5`, `T-001-04`).
