# AMD-019: holding accounts a reserve owns at a public node

| Field | Value |
|---|---|
| id | `AMD-019` |
| date | 2026-12-14 |
| changes | `REQ-CAT-23`, `REQ-AUD-15`, `REQ-ORD-40`, `INV-1`, `AC-39` |
| status | awaiting a ruling |
| source | The reserve-owned holding account design of `F-020` ("Shape A" in the code): PRs #646 (`70eafa3c`), #647 (`33c30d57`), #649 (`ccf2d0c9`), #651 (`0aa46133`), #648 (`c4edc22d`), merged 13 Dec 2026; `contracts/provider-role/CHANGELOG.md:4-30`; `contracts/core-internal/CHANGELOG.md:4-24`, `:34-61`; `components/prov/src/catalogue/mod.rs:380-395`; `components/core-audit/src/compare/holding.rs:76-82` |

## What the code does

Until Shape A, a public node's holding account was always a plain wallet the operator registers and controls. Now the
operator's register may also name, at a public node, an account a reserve provider owns, which that reserve declares in
its own signed declaration (`holding_accounts`); an entry the reserve doesn't declare isn't in force. Then:

- only that reserve's tuples start at the node, and Core raises `reserve_holding` when the log shows value there
  without a kept holder, a holder that differs from the live entry, or a segment out of the node by another provider;
- a linked order handed on from such a node starts on the reserve's own signed record (`hand_on_start`, which moves no
  value), not on a withdrawal from a wallet;
- the balance check reads that account's balance as the reserve's word (`Word::Reserve`) and treats it as met when it
  covers what orders hold there, since the reserve's books hold others' value too: a short balance is raised, an over
  one isn't.

## Before

> | `REQ-CAT-23` | Every node where value rests between segments MUST have a holding account. For a public node the operator MUST register it, by default a plain wallet, as a module outside the core. For a private node, its publisher MUST give the operator a way to interact with its holding account, such as an interface to its record of funds. | … |

> | `REQ-AUD-15` | rutent MUST be able to verify, for each holding account, that its balance equals the sum of the value held there for each order. A difference MUST raise to the operator, and only detects (as `REQ-ORD-9`). At a private node the balance is its publisher's word, labelled as such. | … |

> `REQ-ORD-40`, last sentence: "For a route handed on under `REQ-ORD-43`, the holding account's own record proves the withdrawal; at a private node, that's its publisher's word, labelled as such."

> `INV-1`, second sentence: "Across all orders, value evidenced at a node MUST equal its holding account's balance, and a difference MUST be raised under `REQ-AUD-15`."

> `AC-39`: "Given a holding account shared by several orders, when its balance matches their sum, then nothing is raised; when it is short or over, then the operator is raised and nothing else changes. At a private node, the balance is labelled its publisher's word."

## After (proposed)

> `REQ-CAT-23`: "Every node where value rests between segments MUST have a holding account. For a public node the operator MUST register it, by default a plain wallet, as a module outside the core, or else an account a reserve provider owns there, which that reserve MUST declare as its own; only that reserve's segments then start at the node. For a private node, …" (rest unchanged)

> `REQ-AUD-15`: "… At a private node the balance is its publisher's word, labelled as such. At a public node whose holding account a reserve owns, the balance is that reserve's word, labelled as such; since its books hold others' value too, only a balance short of the sum MUST be raised there."

> `REQ-ORD-40`, last sentence: "For a route handed on under `REQ-ORD-43`, the holding account's own record proves the withdrawal; at a private node, that's its publisher's word, labelled as such, and where a reserve owns the holding account, the reserve starts the route on its own signed record, which moves no value and is that reserve's word, labelled as such."

> `INV-1`, second sentence: "Across all orders, value evidenced at a node MUST equal its holding account's balance, or be covered by it where a reserve owns that account, and a difference MUST be raised under `REQ-AUD-15`."

> `AC-39`: "… when it is short or over, then the operator is raised and nothing else changes. At a private node, the balance is labelled its publisher's word; at an account a reserve owns, it is labelled that reserve's word, and only a short balance is raised."

## Why it waits

It is a design choice made in code with no amendment, and it weakens two MUSTs: `INV-1`'s and
`REQ-AUD-15`'s "equals" becomes "covers" at such accounts, so an over-balance is no longer detected there. It also
moves what value at a public node rests on, from a wallet balance anyone can read on chain to a reserve's own word.

## Recommendation

Accept, with the labels as written: a reserve's own books can't equal the sum held for rutent's orders, so "covers" is
the only check that can hold there, and the reserve's word is labelled as every private-node statement is.
To be ruled: whether such a node should also count as its reserve's word for the evidence floor (`REQ-ORD-39`), as a
private node's does.
