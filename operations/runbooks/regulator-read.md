# A regulator's read of the audit trail

Owned by F-033 (`T-033-07`). For the operator when a regulator asks to read the audit trail (`REQ-AUD-12`). **No
regulator is named** (`PS-65`: no jurisdiction is assumed; `m4-regulator-read`): this is the process, ready for the day
one asks. The read itself is Core's (`T-020-55`); the drills below run it on the deployment with a stand-in regulator.

## What a read is

The operator's login grants a regulator a named permission to read the trail. The regulator calls `read_trail`, naming
that permission. Core's policy decides the read, and **records it before anything is handed over**: the trail the
regulator is handed is the whole log up to and including that read's own entry, with no paging (`F-020`'s notes). A read
policy does not allow hands over nothing of the trail: the answer is `withheld`, the same for every reason (no
permission named, one never granted, one revoked), and each refused read is recorded too.

## Granting

1. **The operator decides the grant.** Who in the operator's staff does is the operator's own process, kept in its
   private repository; Core records only the decision. The grant is the operator login's call (`grant_permission`),
   which the register must let that login make (`change:grant` in the standalone deployment's register): a login
   without it is refused, and the refusal is recorded.
2. **The regulator is an actor of the register.** The register is part of the core host's settings, read at start: a new
   regulator login is a settings change (`registers.actors`, in the role `regulator`) and a restart of the core host
   (`operations/runbooks/restart-and-reopen.md`). Policy knows no login the register does not list.
3. **The regulator's certificate** is issued under the operator's CA and carries exactly one URI subject alternative
   name, `urn:rutent:login:<login>`, naming that actor's login (a certificate naming none or two fails its handshake;
   one under a withdrawn intermediate fails it too). How a leaf is issued, and by which intermediate, is the operator
   CA's runbook, which waits on `m4-operator-ca` and is not written yet.
4. **Make the grant**: `grant_permission` with the role `operator`, a **permission name no other grant has used**, the
   grantee (`party`, `acts` the regulator's login, `role` `regulator`, `kind`), and the scope `{ "kind": "trail" }`. A name
   that an earlier grant used, in force or since revoked, is refused; only the same request again while it is in force
   is accepted as it was (policy's `reuses`). Read the answer: `done` carries the decision, which is in the log.
5. **Give the regulator the permission's name**, and the transport address and certificate, by the channel the operator
   keeps for it. The name is not a secret of the transport; the grant is what lets it read.

## What the grant does not have

- **No expiry.** The call carries a permission, a grantee and a scope, and nothing about time: a grant ends only by
  revocation. A time-limited read is the operator revoking at the date, by its own calendar. An expiry in the grant
  would be a contract change (`operations`' form item, if the owner wants it); it is not decided here.
- **A narrower scope reads nothing today.** The grant's `scope` is any read Core's policy knows (an order, an order's
  state, a segment, the trail, a resource, evidence, a filed order, the advertised versions), and policy covers a narrower
  read by a grant over a wider one (a permission over one order covers its segments). But the transport gives a regulator
  one call, `read_trail`, and only a `{ "kind": "trail" }` grant covers it: a grant over anything narrower lets the
  regulator read nothing through the transport. A regulator's read of less than the whole trail is not built, and is what
  the owner would weigh for `m4-regulator-read`.

## Revoking

`revoke_permission`, with the same body as the grant (permission, grantee, scope). It is refused where no such grant is in
force. A read after it, naming the revoked permission, is `withheld` and recorded. Revocation and a later grant are
held as the log holds them if Core reopens in between: the second grant is under a fresh permission name, the revoked one is never granted again (drill 3).

## What to check after a grant

- The log holds the grant's decision, and the regulator's first read ends with its own record: who read (the
  login), by which permission, and what (`{ "kind": "trail" }`).
- A read by the regulator that names no permission is `withheld` and recorded.

## Drills

| Drill | Where |
|---|---|
| A regulator holding the read permission is handed the trail, and the read is recorded: who read, by which permission, what; a second read follows with its own record alone | `deployment/bdd/tests/scenarios.rs`: `regulator_holding_the_read_permission_is_handed_the_trail_and_the_read_is_recorded_on_the_deployment`, on the deployment |
| A caller without the permission is handed nothing, whether it names none, one never granted, or a revoked one; each refusal is recorded | the same file: `caller_without_the_read_permission_is_handed_nothing_of_the_trail_on_the_deployment` |
| A grant revoked and granted again under a fresh name before Core reopens is held as the log holds it: the first revoked, the second in force, the revoked name never granted again | the same file: `read_grant_revoked_and_granted_again_before_core_reopens_is_held_on_the_deployment` |
| A call without a certificate reaches nothing; one with the regulator's certificate and no permission reaches the transport and is withheld | `deployment/bdd/tests/deployment.rs`, on the deployment |

The stand-in regulator in these drills is a login the test deployment's register lists; no real regulator is named.

## Not covered here

Naming a regulator, and any agreement with one (`m4-regulator-read`, the owner's); issuing the regulator's certificate
(the operator CA's runbook, `m4-operator-ca`); the appointed checker's read of the log, which is `T-033-06`'s.
