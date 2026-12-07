# Moving a path from the swaps service to rutent

Owned by F-033 (`T-033-08`). For the operator, and for the owner of the SDK layer, when a path moves from the swaps
service to rutent, and when it moves back (`m4-progressive-migration`). There is no cutover of orders: rutent and the swaps
service run side by side, and each path is on one or the other, a share at a time.

**The layer that routes is not rutent's.** It lives in Bloque's SDK, built by the Swaps session (`m4-sdk-owner`). To
rutent, an order that comes through it is an ordinary order, sent over the same transport as any integrator's
(`Intake`, `Arrivals`). This runbook names that layer's switch by role, **the path switch**, and gives only the steps on
rutent's side. How the switch is flipped is the SDK owner's to write.

Three roles act here: the **operator**, who decides a move and bears the path's orders (`OBL-2`); the **SDK owner**, who
flips the path switch; and the **incident contact**, the on-call rotation of `operations/README.md`, who may pull a path
back at any hour.

## 1. Move a path forward

A path moves only when **all** of this holds. Check each, in this order, and write what you saw in the log (step 4).

1. **Every provider of the path is admitted on production rails**: `T-030-13` for the launch providers, or one of
   `T-055-01` to `T-055-09` for those that join later. A path with one provider not admitted does not move.
2. **Every network of the path is listed** (`T-030-11`), and each reader of those networks answers
   (`runbooks/reader-host-and-readers.md`).
3. **The signals of step 2 below are reported** for the path. Today they are not all reported: `slos.md` lists orders by
   state and age, stuck orders and value in flight as still to come, and each reader's answers likewise. **Until they are,
   no path moves:** a path that cannot be watched cannot be moved back on a bound.
4. **The two actors for stuck orders exist** (`runbooks/stuck-order.md`). A path's first stuck order is the wrong day to
   find out they do not.

Before the first share, the operator enters in the log (step 4) **the bounds of step 2, the shares and the periods
below, and the minimum order counts**. A share is never raised on bounds that are not in the log.

Then the operator asks the SDK owner to flip the path switch for **a share of the path's new orders**, and raises the share
in steps. A step is passed only when **both** hold: the path has run clean for the whole period, **and** at least the
minimum number of its orders have reached a final outcome in that period. A quiet day proves nothing, so a step that
has the time but not the orders **stays where it is** until it has them.

| Step | Share of the path's new orders | Clean for at least | And at least this many of its orders final |
|---|---|---|---|
| First | A small share, chosen by the operator | 24 hours | 20 |
| Second | Half | 24 hours | 100 |
| All | Every new order | 7 days before the path is called moved | 500 |

These shares, periods and counts are **proposals for v0**; the operator sets them, and a deployment that sets others
writes them into the log with its first move. "Clean" means none of the path's own signals is past its bound (step 2) and
no order of it is stuck. The host's alerts are **host-wide**, not the path's: while any alert of `slos.md` is firing, hold
the share where it is, whichever path it seems to concern, until it clears or its cause is known to be elsewhere.
If a signal the path is watched by **stops being reported**, hold the share too: a path that cannot be watched does not
move on.

**Orders already open at the swaps service finish there.** Nothing is moved mid-route in either direction.

## 2. Watch it

While a path is moving or moved, the operator reads these signals for it (`T-033-02`, `slos.md`) against the bounds below:

- orders by state and age, and stuck orders by value and age;
- each reader's answers for the path's networks;
- value in flight, against each ceiling (`OBL-5`);
- the host's alerts, which go to the incident contact (`operations/README.md`).

The bounds are the operator's, set before the first move and written into the log with it. **A path is past its bound**
when any signal is past its own, and the alert that says so is the one this runbook moves back on. The signals of the
path are not all reported yet (step 1, item 3), so the bounds can be written but not read.

## 3. Move it back

A path goes back when **it is past a bound**, or when **the incident contact pulls it**, at any hour and without the
operator's agreement first. The step is the same either way:

1. The operator, or the incident contact, asks the SDK owner to flip the path switch back: the path's **new** orders go
   to the swaps service again, and rutent is no longer offered them. **The SDK owner must be reachable at any hour.**
   Before the first share, the operator enters in the log the SDK owner's channel by role and a **second person by role**
   who can flip the switch when the first does not answer within the acknowledgement bound of `operations/README.md`.
   A path with no such channel does not move forward.
2. **Orders already open at rutent finish at rutent.** None is moved to the swaps service mid-route. An order that stops
   follows `runbooks/stuck-order.md` (ADR-0011), as any does.
3. **The path's providers' grants stay.** Moving forward again is the same step as the first, with no new admission.
4. Write the move-back in the log (step 4), with who decided it and why.

A path that moves back is looked at before it moves forward again: say what went past its bound, and the log says what
changed.

## 4. Record

Each move forward, each raised share and each move back is written to **`operations/paths.md`**, public by role: the path,
what moved (the share, or back), **who decided it by role**, when, and why. Never a name, never a customer's data. The log
is appended to, never edited.

## What is not built yet

- **The drill.** `T-033-08` calls for a drill that moves a path forward and back on the deployment, with stand-in
  providers and a stand-in for the SDK layer as the integrator, and passes in CI. It has not been written: there is no
  deployment yet (`T-030-12`), and the stand-in SDK waits on it. Until it passes, this runbook has not been tried.
- **The signals of step 2**, as above.
- **The SDK owner's own steps.** They live in Bloque's SDK, not here.
