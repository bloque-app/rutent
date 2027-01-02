# Operating rutent

Owned by F-033 (`T-033-04`). This page says who an alert goes to. The signals and their alerts are in
[`slos.md`](slos.md); what the operator does for each situation is in [`runbooks/`](runbooks/).

## The incident contact

Every alert of `T-033-02` (each row of the table in `slos.md`, and `MetricsStale`, which the operator's monitoring
raises) is routed to **the incident contact**: one shared address, answered by an on-call rotation (`m4-incident-contact`).
No alert goes to a person's own address, and none is left to be found by someone reading a dashboard.

| Role | Who it is | Where it is written |
|---|---|---|
| **Incident address** | The operator's shared mailbox or paging alias for rutent | The operator's private repository, with the monitoring configuration. This page does not name it: the address of a deployment is the operator's to publish. |
| **On call** | The first person on the rotation, who answers the incident address | The operator's private repository: the members and the schedule |
| **Next on the rotation** | The person after the one on call | The same |
| **Owner** | The deployment's owner, last on the rotation | The same |

The members and the schedule live in the operator's private repository, never here: a name in this repository would
outlive the person's turn.

## Acknowledgement

An alert is **acknowledged** when the person on call says so in the monitoring tool. An alert not acknowledged within
the bound below is raised again, to the next on the rotation, and so on to the owner. Past the owner nothing is raised
again: the owner is the last who answers, so the operator keeps the owner's own channel open.

| Setting | Value | Meaning |
|---|---|---|
| `acknowledge_within` | **15 minutes** (proposed for v0; the operator sets it) | How long an alert may wait before it goes to the next on the rotation. It is a setting of the operator's monitoring tool, not of the host. |

The 15 minutes is a proposal, not a derived figure: it is the same length as the backup window (`m4-backup-window`), so
no alert waits unseen longer than the work a restore may lose. A deployment that sets a different value writes it here,
in the same commit as the monitoring change.

## What belongs to the monitoring, not to the host

The host writes its signals to a file (`slos.md`) and opens no port. Routing, acknowledgement and re-raising are the
operator's monitoring tool's; the host does not know who is on call. So the two checks that `T-033-04` calls for are
**deployment checks**, run against the operator's monitoring when it is set up and after any change to it:

1. Every alert the host's file can raise routes to the incident address: list the names in `slos.md`, and for each
   one confirm the tool sends it there.
2. An alert nobody acknowledges within the bound reaches the next on the rotation: raise a test alert, leave it, and
   watch it move.

Neither is a test of this repository, and neither has been run: there is no deployment yet (`T-030-12`).

What this repository does hold is the routing those checks look for, in [`monitoring/`](monitoring/): Prometheus rules,
one for each alert of `slos.md` and `MetricsStale`, each labelled `route: incident`, and an Alertmanager route that sends
that label to the one `incident` receiver and to no other, with `repeat_interval` set to the acknowledgement bound. The
address in it is a placeholder, and the escalation to the next on the rotation is the paging service's own setting. The
core host's test `every_alert_routes_to_the_incident_contact` holds the rules to the host's list of alerts in both
directions, so an alert cannot be added without a route.

## Security reports

Reports of a weakness are meant to go to the same contact, but no reporting channel is published yet; see
[`SECURITY.md`](../SECURITY.md).
