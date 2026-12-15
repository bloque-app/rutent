# For Wednesday, 16 Dec 2026: amendments to `SPEC.md` waiting for a ruling

Six changes the code or an earlier ruling made, which `SPEC.md` doesn't say yet. Each either weakens a MUST, names
who bears a loss, or is a design choice made without an amendment, so none is applied: each waits for the owner and
the lead. Every one has a file of its own with the exact before and after text. The eight amendments that only record
what the code does, and weaken nothing, are already applied in `SPEC.md` v0.5.0-draft (`AMD-010` to `AMD-017`; see the
index in `README.md`).

## The amendments

**`AMD-018`: the shared credential proxy in v0.** v0 runs one proxy that unseals every provider's secrets. It answers
each module only about its own provider, so a compromised module still can't read another's; but if the proxy itself is
broken, every provider's secrets are exposed. The owner accepted this on 6 Nov while every provider is Bloque's own, with
one proxy per provider before any outside provider joins. `SPEC.md` still says each provider's secrets open only to
that provider's own code (`REQ-MDL-6`) and that the threat is bounded (`THR-79`). **Recommendation:** add an
accepted-limits row saying this plainly and fix `THR-79`'s ending to match, and keep `REQ-MDL-6` and `REQ-MDL-9` as
they are, binding before any outside provider is admitted (the `M5` gate, `DEC-10`). Plan the tasks of `F-051`, the
per-provider credential proxies, which don't exist yet.

**`AMD-019`: holding accounts a reserve owns at a public node.** Merged on 13 Dec ("Shape A"): at a public network, the
account where value rests between steps may now be a reserve's own account instead of a plain wallet the operator
holds. The reserve must declare it; only that reserve's steps start there; a linked order starts on the reserve's own
signed record; and the balance check treats that account's balance as the reserve's word and only raises it when it
is short, never when it is over, because the reserve's books hold other people's money too. That changes "the balance
equals what orders hold" into "the balance covers it" for those accounts (`INV-1`, `REQ-AUD-15`, `AC-39`).
**Recommendation:** accept, with the reserve's word labelled as such everywhere; "equals" can't hold at an account
that also holds the reserve's other customers. Decide whether such a node should count as the reserve's word for the
evidence floor too.

**`AMD-020`: a stuck order's resolution closes its unpaid reversals.** Merged on 14 Dec: when the operator resolves a
stuck part by moving all of its value, any refund a provider still owed on that part is closed as "unpaid". rutent
stops asking for it, and a later statement from the provider is kept but completes nothing; the debt still shows on
the provider's list. The operator has already borne the loss, so who pays doesn't change, but a provider that pays
late can no longer clear its listed debt through rutent. **Recommendation:** accept the closure (paying the refund
after the operator moved the value would pay twice), and decide what clears the listed debt when a provider pays
late: the suggestion is a raise to the operator, who clears it by a recorded decision.

**`AMD-021`: a revoked login's repeated calls are counted, not each recorded.** When a revoked login keeps calling,
the first refusal under each revocation list is written to the log and the rest are only counted. `REQ-AUD-1` says
every refusal is recorded. **Recommendation:** accept: the login is already shut out and its first refusal is on the
record, and recording every retry would let a stolen certificate fill the log. Keep the count in the operator's
signals.

**`AMD-022`: a reserve that reports one deposit twice bears the loss.** Two arrival reports under different
references look like two real deposits, and each can fund an order. The contract says the reserve that signed both
bears the loss; `SPEC.md` names no one. **Recommendation:** accept: only the reserve can know the two reports are one
deposit, and it signed both.

**`AMD-023`: the checker is Bloque's own compliance staff in v0.** `SPEC.md` promises a checker outside the operator
who sees any rewrite of history (`REQ-AUD-9`, `INV-6`, `GUA-3`). The owner appointed Bloque's own compliance staff for v0
(`m4-appointed-checker`), calling it an operating detail; but staff of the operator aren't outside it.
**Recommendation:** add an accepted-limits row for v0 saying the check holds against everyone at the operator outside
that team, and name when an outside checker is appointed (before v1, or before the first outside provider, whichever
comes first).

## Known code gaps against the spec (being fixed, not design questions)

On both of these `SPEC.md` is right and the code changes; no amendment is written for them. Listed
here so Wednesday's review sees them. Both verified at `m4` `236b0003`.

- **A destination that can't be resolved yet is answered "no", never "not yet"** (`REQ-ORD-24`: "'Not yet' MUST differ
  from 'no'"). The resolver type has all three answers (`components/core-orch/src/intake/mod.rs:104-113`), but the
  production resolver answers only "resolves to this owner" or "refused" (`components/core-host/src/ports.rs:135-141`).
  The implementers add the "not yet" answer.
- **The step that carries out a move ignores the permit it is given** (`components/core-orch/src/segments/ports.rs:187-193`,
  `let _permitted = effect;`). Safety today rests on `INV-7`: the decided effect is written to the log before it is
  carried out. The implementers harden it so the platform checks that the operation it sends is the one the permit names.
