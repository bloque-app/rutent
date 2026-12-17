# The operator's CA: issuing and revoking leaves, rotating the intermediate, and a compromised one

Owned by F-033 (`T-033-01`). For the operator, who holds the root (`m4-operator-ca`: **an offline root
the operator holds, and an intermediate whose key is in the operator's Vault, which issues leaf certificates online**).
Where Vault paths, accounts and the ceremony's place are, is the operator's private repository's; none is named here.

## What the repository's code holds the CA to

- **One anchor, and the intermediates by fingerprint.** `operator_ca.root` is the root's certificate; `operator_ca.intermediates`
  lists each accepted intermediate by the SHA-256 digest of its certificate (DER), in lower-case hexadecimal. The core
  host's transport holds a caller's chain to the root **through a listed intermediate**, and Core's link holds the reader
  host's certificate the same way: one under any other is refused, even one the root signed, and a leaf the root signed
  itself fails too. **The reader host's own check of Core's client certificate holds no list**: it takes a chain to the
  operator's root, the one anchor, for the subject name it names for Core (`components/reader-host/src/link.rs`), through
  any intermediate. See case 3.
- **Read at start.** The list is read when the core host starts, so a change to it is in force from the next start
  (`operations/runbooks/restart-and-reopen.md`).
- **A caller's leaf names one login**, exactly one URI subject alternative name `urn:rutent:login:<login>`; a certificate
  that names none or two fails its handshake. The login is who calls and nothing more: Core's policy decides every action.
- **A caller's leaf, and Core's own client certificate, name the `clientAuth` purpose** (extended key usage,
  `B-M-PKI-1`): the transport and the reader host each refuse a client certificate that has no such extension or that
  names other purposes alone, though the web PKI would let one with none through. The hosts' own certificates name
  `serverAuth`. Issue each leaf under a Vault PKI role of its own purpose, with the names and the purpose fixed by the
  role, so a role that issues callers' leaves issues no host's, and the reverse.
- **The core host's own certificate** (`transport.chain`: its leaf then its intermediate; `transport.key`) is issued by the
  same CA and read at start.

## 1. Issuing and revoking a leaf

**Issuing** is the intermediate's, online, by the operator's own procedure. What each leaf must be:

| Leaf | What it names | In force when |
|---|---|---|
| The core host's transport certificate | the name callers check the host by, purpose `serverAuth` | the core host is restarted on the new chain and key |
| A caller's (staff, an agent, a regulator) | exactly one `urn:rutent:login:<login>`, a login that is an actor of the register, purpose `clientAuth` | the caller presents it; the login must already be in the register (`operations/runbooks/regulator-read.md` for a regulator) |
| The reader host's | the subject name each listing names | the reader host is restarted on it, then the core host (`operations/runbooks/reader-host-and-readers.md`); a rotated leaf under the same CA and name needs no listing change |

**Revoking a caller** is by login, not by certificate: the login goes into the revocation list the core host reads
(`transport.revoked`, a JSON array of logins), which is read again for every call, so it is in force from the next
call. Its calls are refused before any entry point. The file changes only through the deployment's reviewed path,
never by hand on a host. Each change of the list is recorded in the log before a call is answered, naming the logins
added and removed, and a revoked login's first refused call under each list is recorded too. A revoked login's
certificate still completes the handshake until it expires: what it reaches is nothing.

**There is no revocation list for a leaf as such.** A leaf is ended by revoking its login, by letting it expire, or by
withdrawing its intermediate (case 3).

## 2. Rotating the intermediate, in a ceremony with the root

The root's key is brought out **by the operator alone and never onto a host, a pipeline or Vault.** The ceremony:

1. **Make the new intermediate's key in Vault**, never exported, and a certificate request for it.
2. **The ceremony:** the operator signs the request with the root's key, offline, and hands back the new intermediate's
   certificate (public). What is recorded, in the operator's private repository: the date, who attended by role, the
   new certificate's SHA-256 digest (DER, lower-case hexadecimal), the root's certificate fingerprint (unchanged), and
   that the root's key went back where it was kept. No private key is recorded or sent anywhere.
3. **Accept the new intermediate beside the old one**: add its digest to `operator_ca.intermediates` through the
   deployment's reviewed path, and restart the core host, which reads the list at start. While both are listed, a leaf
   under either is accepted. The reader host is restarted when its own leaf is replaced (step 4), not for a list: it
   holds none.
4. **Reissue the leaves under the new intermediate**: the core host's chain and key, each caller's, the reader host's (case
   1), and put each in place.
5. **Withdraw the old one** once every leaf is under the new: take its digest off the list through the reviewed path and
   restart the core host. A certificate still under it now fails its handshake
   (`components/core-host/tests/transport.rs`: `certificate_under_a_withdrawn_intermediate_reaches_no_entry_point`).
6. Read the start's lines and a caller's first call. A caller that fails here still holds a leaf under the old one.

A leaf rotation under an intermediate that stays is case 1 alone; the reader host's is drilled
(`deployment/bdd/tests/reader_host.rs`: `reader_hosts_certificate_rotates_with_no_listing_change`).

## 3. A compromised intermediate, in this order

Contain first, then replace. The root is not compromised in this case: if it is, the owner decides, and it is not this
runbook's.

1. **Withdraw it at once**: take its digest off `operator_ca.intermediates` through the reviewed path and **restart the
   core host immediately**. From that start no certificate under it reaches an entry point of the core host, even one
   the root signed, and Core refuses a reader host's certificate through it.
   **The reader host's side is not stopped by this.** Its check of Core's client certificate holds no intermediates
   list, only the root, so a leaf under the withdrawn intermediate for Core's subject name is still accepted there,
   and there is no withdraw on that side, because its anchor is the root. What a holder of such a leaf gets from the
   reader host: the reader's signed answers to public-record questions, and connection slots (bounded, with one kept for
   Core). It moves no value and reaches no entry point of the core host. What contains it is that the reader host's
   port is reachable from Core's network alone (`link.rs`): confirm that it is, and where it is not, close it to other
   networks first. A leaf for Core's name that was issued under the compromised intermediate is a leaf nothing on the
   reader host's side can end until the root is replaced, which is the owner's decision, not this runbook's.
2. **Revoke every login whose leaf was issued under it and may be in the wrong hands** (case 1), without waiting for
   the replacement: a login revoked is refused from the next call.
3. **Make the replacement** (case 2, steps 1 to 4) and put the reissued leaves in place, the reader host's and the core
   host's among them.
4. **Read the log for what was done in the window.** The log names the login of each call, **not the intermediate that
   issued the certificate**: it cannot say which calls came through the compromised one. Read the calls of the logins
   whose leaves it issued, from when it may first have been used.
5. Record the incident, the digest withdrawn and the digest accepted, in the operator's private repository, with the
   `notAfter` of every leaf that was issued under the withdrawn intermediate (a leaf also ends there, which bounds the
   reader host's side above); the owner is told.

**If the operator's own key is stolen**, that is not a case of this runbook's: a key-change entry the stolen key signed
proves nothing, so the case is **always a fresh deployment identity** (halt, a new identity, re-announce it), even if the
owner chooses to have a key-change entry at all (`m4-key-rotation`, open for the owner's ruling, reserved).

## What never happens

- The root's key is **never** in Vault, in a pipeline, or on a host; it is brought out by the operator alone for a ceremony
  and returned.
- An intermediate's private key **never** leaves Vault; a leaf's private key is never in a repository or a ticket.
- The core host's settings, the revocation list and `operator_ca.intermediates` are **never** changed by hand on a host:
  only through the deployment's reviewed path.
- A certificate is **never** accepted because the root signed it alone: it must be under a listed intermediate.

## Not covered here

**The key of the commitments to a destination's owner (`destination-owner-mac`)** is held beside those, 32 random bytes the
core host reads once as it starts. **Rotating it in place leaves every customer order accepted under the old value told, after
the next restart, that its owner changed**: the version recorded is a constant, so a new value gives a different mac, which
reads as another owner. A real rotation raises `DESTINATION_OWNER_KEY_VERSION` in code together with the new value (an order
accepted under the old version then waits, not yet, rather than being told its owner changed), and is made **only with no
customer order in flight**, until the store names its versions. A key absent or unreadable at start makes the host write an
`ALERT the key destination-owner-mac ...` line and keep running: customer orders wait before their last segment until the
host restarts with the key.

The operator's, the receipts', the checkpoints' and the notices' keys, and a provider's or a reader's statement keys:
this repository holds no procedure that rotates them, and the operator's key is part of the deployment's identity (the
name every statement made for it carries), so a change of it is the owner's to decide (`m4-key-rotation`), not a step of this runbook. The
Vault accounts, paths and the ceremony's place and attendees (the operator's private repository). A drill that rotates
every key and certificate in one run is not run: the drills are the two named above, on the transport and the reader
host.
