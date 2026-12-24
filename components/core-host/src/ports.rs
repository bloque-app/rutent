//! The core host's ports, as Core's schedule and run reach them (`T-030-01`; `T-020-48`, `T-020-61`): every job's body
//! and every rule is Core's own ([`rutent_core_orch::schedule::Jobs`]); this module only answers its
//! [`Ports`] over what the host holds, and lends Core's own parts beside the ports they are reached with. No method here
//! decides anything: each reads, asks or lends.
//!
//! What the production ports are, where the scenario assembly had a test's:
//!
//! - **The platform** is the production one, reached as [`Running`]; its proxy's records of use are what the segments and
//!   the stuck mover drain into the log ([`ProxyUses`]), never `NoProxy`.
//! - **Fresh identifiers** are the operating system's ([`crate::fresh::OsFresh`]).
//! - **The clock** is the system's, one for Core, policy and the log.
//! - **The operator's key** is the deployment's, read from its file.
//! - **The notices** go to the outbox ([`crate::notices::Outbox`]).
//! - **The holding accounts** are the register's, from the settings.
//!
//! What the scenarios add and the host doesn't: planted faults, the stand-in ledger, a tampered record, the simulated
//! world's clock, `NoProxy`. None of them is reachable from here.

use std::cell::RefCell;
use std::collections::BTreeSet;
use std::rc::Rc;

use crate::stores::LogStore;
use rutent_contracts::core_internal::calls::{
    AppendFailure, Authorisations, Comparisons, KeptStatements, Measures, Operator, StuckOrders,
};
use rutent_contracts::core_internal::{
    Actor, ActorKind, Authorisation, Destination, Entry, Frozen, Receipt, Role,
};
use rutent_contracts::module_interface::Digest;
use rutent_contracts::router_api::{Id, PolicyBounds};
use rutent_core_audit::compare::Compare;
use rutent_core_audit::log::General;
use rutent_core_audit::receipts::store::{BoundStore, LogsRead};
use rutent_core_orch::arrival::Arrivals;
use rutent_core_orch::closing::PriceDesk;
use rutent_core_orch::erasure::Statements;
use rutent_core_orch::intake::{
    Actors as IntakeActors, Desk, Destinations, HeldSession, Intake, Resolution, SessionRegister,
};
use rutent_core_orch::notice::{Channel, NoticeKey, Notices, Transport};
use rutent_core_orch::reversal::{Moving, Parts as ReversalParts, Reversals};
use rutent_core_orch::rounds::{Fresh as _, Parts as Rounds};
use rutent_core_orch::schedule::{
    Actors, MoverLent, Ports, PublicAccount, PublisherAccount, RecalculationsLent, StuckLent,
};
use rutent_core_orch::segments::{Landings, Parts as SegmentParts, Segments};
use rutent_core_orch::snapshot::Clock;
use rutent_core_orch::stuck::{Mover, OperatorSigns, Parts as StuckParts, Stuck};
use rutent_prov::catalogue::Catalogue;

use crate::host::{CoreHost, authorised};
use crate::platform::{ProxyUses, Running, Shared};
use crate::policy::{PolicyEngine, StatusReading};
use crate::stores::CoreLog;

/// The evidence store bound to the log, as an erasure settles in it.
pub struct Erasing<'a>(pub &'a BoundStore<LogStore, LogsRead>);

impl Statements for Erasing<'_> {
    fn erasable(&mut self, commitment: &Digest) -> Result<(), AppendFailure> {
        self.0.erasable(commitment)
    }

    fn erasable_overriding(&mut self, commitment: &Digest) -> Result<(), AppendFailure> {
        self.0.erasable_overriding(commitment)
    }

    fn erasable_overriding_since(
        &mut self,
        commitment: &Digest,
        decision: &Receipt,
    ) -> Result<(), AppendFailure> {
        self.0.erasable_overriding_since(commitment, decision)
    }

    fn erase(&mut self, result: &Receipt) -> Result<(), AppendFailure> {
        self.0.erase(result)
    }
}

/// The log's own record of an entry a call appended, read back from the log as it stands after the call.
pub(crate) struct LogNow<'a>(pub(crate) &'a RefCell<CoreLog>);

impl rutent_core_orch::quote::Recorded for LogNow<'_> {
    fn entry(&self, receipt: &Receipt) -> Option<Entry> {
        let log = self.0.borrow();
        let place = usize::try_from(u64::from(receipt.index)).ok()?;
        log.entries()
            .get(place)
            .filter(|(r, _)| r == receipt)
            .map(|(_, e)| e.clone())
    }

    fn history(&self) -> Frozen<(Receipt, Entry)> {
        self.0.borrow().view()
    }
}

/// The register of actors, as intake reads it: the deployment's, the one policy reads.
pub(crate) struct Acting(pub(crate) Rc<RefCell<crate::policy::Registers>>);

impl IntakeActors for Acting {
    fn acts_for(&mut self, acts: &Id, party: &Id, kind: ActorKind, role: Role) -> bool {
        self.0.borrow().acts_in(acts, party, kind, role) == Some(true)
    }
}

/// Policy's session register, as intake reads it: the sessions the engine opened.
pub(crate) struct Held(pub(crate) Rc<RefCell<PolicyEngine>>);

impl SessionRegister for Held {
    fn unread(&mut self) -> bool {
        self.0.borrow().register().is_unread()
    }

    fn held(&mut self, session: &Id) -> Option<HeldSession> {
        self.0
            .borrow()
            .register()
            .sessions()
            .iter()
            .rev()
            .find(|s| &s.session == session)
            .map(|s| HeldSession {
                holder: s.holder.clone(),
                expires_at: s.expires_at.clone(),
            })
    }
}

/// Where a destination resolves: the destination reserve's register of accounts, the deployment's.
///
/// "Not yet" differs from "no" (`REQ-ORD-24`): an account the register doesn't hold is `NotYet`, so intake makes the
/// order wait and an arrival's filing waits too, where both were refused. A registration the register holds but that
/// names no usable owner can't be deposited to, and is `Refused`. One removed after it was held is not known now, and
/// is `NotYet` as well.
///
/// The running host's register comes from its settings, built once, so a destination not registered yet resolves only
/// after the settings change and the caller asks again: nothing in the host ends the wait, and nothing bounds it yet
/// (see the PLAN row "Bound how long an order waits on a destination not resolved yet"). A changed registration
/// answers its new owner, which intake compares with the owner the customer accepted. At an automatic deposit's
/// filing the money has already arrived, so the host writes a line for the wait ([`Owners::note_money_waiting`]).
pub(crate) struct Owners(pub(crate) Rc<RefCell<crate::policy::Registers>>);

impl Destinations for Owners {
    fn resolve(&mut self, destination: &Destination) -> Resolution {
        match self.0.borrow().accounts.get(destination.account.as_str()) {
            Some(owner) => Id::new(owner.as_str()).map_or(Resolution::Refused, Resolution::Owner),
            None => Resolution::NotYet,
        }
    }

    fn money_waiting(&mut self, reserve: &Id, arrival: &Receipt) {
        if let Some(line) = self.note_money_waiting(reserve, arrival) {
            eprintln!("{line}");
        }
    }
}

/// The prefix of the line the host writes, loudly, when the filing of an automatic deposit waits on a destination not
/// registered yet: the money has arrived, and before this the filing was refused and recorded.
pub const MONEY_WAITING_PREFIX: &str =
    "rutent-core-host: ALERT destination not registered yet: money waiting ";

impl Owners {
    /// The line to write for the deposit at `arrival` held by `reserve`, the first time it is told in this run of the
    /// host; `None` after, so a filing asked again while it waits writes it once. The host remembers it for its run
    /// alone, so it comes again after a restart.
    pub(crate) fn note_money_waiting(&mut self, reserve: &Id, arrival: &Receipt) -> Option<String> {
        let told = (
            reserve.as_str().to_owned(),
            format!("{}/{}", arrival.log.as_str(), arrival.index.get()),
        );
        let line = format!(
            "{MONEY_WAITING_PREFIX}reserve={} arrival={}",
            told.0, told.1
        );
        self.0
            .borrow_mut()
            .money_waiting_told
            .insert(told)
            .then_some(line)
    }
}

impl CoreHost {
    /// Lends intake and its desk: what Core's commands on an order, and arrivals, reach.
    pub(crate) fn with_desk<T>(
        &mut self,
        call: impl FnOnce(&mut Intake, &mut Desk<'_, '_>) -> T,
    ) -> T {
        let core = self.core.clone();
        let operator = self.operator.clone();
        let prices = self.current_prices();
        let cell = RefCell::new(Running {
            platform: &mut self.platform,
        });
        let mut asking = Shared(&cell);
        let mut charges = self.policy.clone();
        let mut persons = self.policy.clone();
        let mut parts = Rounds {
            catalogue: &mut self.catalogue,
            clock: &self.clock,
            exposures: &self.exposures,
            releases: &self.releases,
            log: &mut self.general,
            evidence: &mut self.keeper,
            charges: &mut charges,
            persons: &mut persons,
            providers: &mut asking,
            operator_key: &mut self.signer,
            fresh: &mut self.fresh,
            issued: &mut self.issued,
        };
        let mut owners = Owners(Rc::clone(&self.deployed.registers));
        let mut acting = Acting(Rc::clone(&self.deployed.registers));
        let mut held = Held(Rc::clone(self.policy.engine()));
        let mut authorisations = self.policy.clone();
        let mut decisions = self.policy.clone();
        let mut reads = StatusReading {
            policy: self.policy.clone(),
            orders: self.sources.opened_orders(),
        };
        let log = Rc::clone(&self.log);
        let recorded = LogNow(&log);
        let mut desk = Desk {
            parts: &mut parts,
            destinations: &mut owners,
            authorisations: &mut authorisations,
            decisions: &mut decisions,
            actors: &mut acting,
            sessions: &mut held,
            reads: &mut reads,
            bounds: &self.bounds,
            prices: &prices,
            core: &core,
            operator: &operator,
            holds: &mut self.holds,
            kept: &mut self.kept,
            recorded: &recorded,
            terms: &mut self.segments,
        };
        call(&mut self.intake, &mut desk)
    }

    /// Lends the arrivals with intake's desk.
    pub(crate) fn with_arrivals<T>(
        &mut self,
        call: impl FnOnce(&mut Arrivals, &mut Desk<'_, '_>) -> T,
    ) -> T {
        let mut arrivals = std::mem::take(&mut self.arrivals);
        let out = self.with_desk(|_, desk| call(&mut arrivals, desk));
        self.arrivals = arrivals;
        out
    }
}

/// The deployment's ports over the core host, for Core's schedule and run.
pub struct Due<'a>(pub &'a mut CoreHost);

impl Ports for Due<'_> {
    fn clock(&self) -> &dyn Clock {
        &self.0.clock
    }

    fn actors(&self) -> Actors {
        Actors {
            core: self.0.core.clone(),
            operator: self.0.operator.clone(),
        }
    }

    fn history(&self) -> Frozen<(Receipt, Entry)> {
        // Room is made first where the log can be borrowed for writing. Where a `Ref` of the log is alive (it cannot be
        // today, but a panic here would be a new way to fail), the view is taken under a shared borrow: the same full,
        // current history, only without the room-making.
        match self.0.log.try_borrow_mut() {
            Ok(mut log) => log.frozen(),
            Err(_) => self.0.log.borrow().view(),
        }
    }

    fn kept(&mut self, commitment: &Digest) -> Option<Vec<u8>> {
        let kept = KeptStatements::kept(&mut self.0.kept, commitment).ok()??;
        rutent_core_audit::receipts::store::bearing_out(&kept)
    }

    fn in_force(&mut self, order: &Id, authorisation: &Id) -> Option<Authorisation> {
        let logged = self.0.log.borrow();
        authorised(
            logged.entries().iter().map(|(_, e)| e),
            order,
            authorisation,
        )
    }

    fn intake(&self) -> &Intake {
        &self.0.intake
    }

    fn arrivals(&self) -> &Arrivals {
        &self.0.arrivals
    }

    fn mover(&self) -> &Mover {
        &self.0.mover
    }

    fn segments(&self) -> &Segments {
        &self.0.segments
    }

    fn stuck(&self) -> &Stuck {
        &self.0.stuck
    }

    fn reversals(&self) -> &Reversals {
        &self.0.reversals
    }

    fn catalogue(&self) -> &Catalogue {
        &self.0.catalogue
    }

    fn fresh(&mut self) -> Id {
        self.0.fresh.id()
    }

    fn bounds(&self) -> PolicyBounds {
        self.0.bounds.clone()
    }

    fn late_answers(&mut self, transactions: &BTreeSet<String>) -> Vec<(String, Vec<u8>)> {
        self.0
            .platform
            .late_answers(transactions)
            .into_iter()
            .map(|(_, transaction, bytes)| (transaction, bytes))
            .collect()
    }

    fn late_kept(&mut self, transaction: &str) {
        let _ = self.0.platform.late_kept(transaction);
    }

    fn public_accounts(&self) -> Vec<PublicAccount> {
        // The register names each account, its asset and its decimals; the host's holdings give the wallet's own
        // record of each order. The register is the definition of what is checked (`T-020-63`).
        let registers = self.0.deployed.registers.borrow();
        let holdings = self.0.holdings.borrow();
        registers
            .holding_accounts
            .values()
            .map(|account| PublicAccount {
                node: account.node.clone(),
                provider: account.provider.clone(),
                asset: account.asset.clone(),
                decimals: account.decimals,
                attribution: holdings
                    .account(&account.node)
                    .map(|a| a.attribution())
                    .unwrap_or_default(),
            })
            .collect()
    }

    fn reserve_accounts(&self) -> Vec<rutent_core_orch::schedule::ReserveAccount> {
        self.0
            .deployed
            .registers
            .borrow()
            .reserve_holding_accounts
            .values()
            .map(|a| rutent_core_orch::schedule::ReserveAccount {
                node: a.node.clone(),
                owner: a.reserve.clone(),
                asset: a.asset.clone(),
                decimals: a.decimals,
            })
            .collect()
    }

    fn publisher_accounts(&self) -> Vec<PublisherAccount> {
        self.0
            .deployed
            .registers
            .borrow()
            .publisher_accounts
            .values()
            .cloned()
            .collect()
    }

    /// Refreshes the prices Core quotes from, asking each granted tuple's module through the platform in the operator's
    /// name ([`rutent_core_orch::rounds::prices::refresh`], `T-030-16`).
    fn refresh_prices(&mut self) -> Vec<rutent_core_orch::rounds::prices::Refreshed> {
        let host = &mut *self.0;
        let operator = host.operator.clone();
        let bounds = host.bounds.clone();
        let mut charges = host.policy.clone();
        let mut persons = host.policy.clone();
        let cell = RefCell::new(Running {
            platform: &mut host.platform,
        });
        let mut asking = Shared(&cell);
        let mut parts = Rounds {
            catalogue: &mut host.catalogue,
            clock: &host.clock,
            exposures: &host.exposures,
            releases: &host.releases,
            log: &mut host.general,
            evidence: &mut host.keeper,
            charges: &mut charges,
            persons: &mut persons,
            providers: &mut asking,
            operator_key: &mut host.signer,
            fresh: &mut host.fresh,
            issued: &mut host.issued,
        };
        rutent_core_orch::rounds::prices::refresh(&mut parts, &operator, &bounds, &mut host.prices)
    }

    /// Asks the start-up check again of each listed network whose reader failed it (`T-030-17`): it lists the network
    /// once the reader passes, and tells the operator once in a spell, as the check at start does.
    fn recheck_readers(&mut self) -> Vec<rutent_core_orch::closing::readers::Rechecked> {
        let host = &mut *self.0;
        let Some(now) = host.clock.now().timestamp() else {
            return Vec::new();
        };
        let now = u64::try_from(now.unix_nanos() / 1_000_000_000).unwrap_or(0);
        let history = host.log.borrow_mut().frozen();
        let mut channel = Channel {
            notices: &mut host.notices,
            key: &mut host.notice_key,
            transport: &mut host.outbox,
        };
        let desk = rutent_core_orch::segments::RaiseDesk {
            log: &mut host.general,
            clock: &host.clock,
            fresh: &mut host.fresh,
            operator: &mut channel,
            core: &host.core,
        };
        let (tried, raised) = host
            .readers
            .recheck(now, &history, &mut host.catalogue, desk);
        // A started reader is asked its rules each tick: it gives them only while its finalised head moves.
        host.readers.probe_heads();
        if let Err(e) = raised {
            eprintln!(
                "the core host could not record that a reader still does not pass: {e:?}; it will try again"
            );
        }
        for each in &tried {
            *host
                .reader_recheck_attempts
                .entry(each.network.clone())
                .or_default() += 1;
            eprintln!("{}", note_of(each));
        }
        tried
    }

    /// Stores a checkpoint for every tick due, then writes each the checkpointer hands out, with its opening, to the
    /// publication point, in tick order (`T-030-05` (3)), and acknowledges them once all are there. Where one isn't
    /// written, none is acknowledged: the checkpointer hands every one out again on the next tick, and those already
    /// there are written again as no-ops (`REQ-AUD-14`, at least once).
    fn run_checkpoints(&mut self) -> Result<usize, String> {
        let host = &mut *self.0;
        let ran = host.checkpoints.run_due();
        let mut published = 0;
        let mut failed = None;
        for checkpoint in &ran.published {
            let opening = serde_json::from_slice::<serde_json::Value>(checkpoint)
                .ok()
                .and_then(|c| c["tick"].as_str().map(str::to_owned))
                .and_then(|tick| {
                    host.checkpoints
                        .kept()
                        .iter()
                        .find(|k| k.opening.tick.as_str() == tick)
                        .map(|k| (tick, serde_json::to_vec(&k.opening)))
                });
            let written = match opening {
                Some((tick, Ok(opening))) => host.publication.publish(&tick, checkpoint, &opening),
                _ => Err("a checkpoint handed out has no opening in the store".to_owned()),
            };
            if let Err(why) = written {
                failed = Some(why);
                break;
            }
            published += 1;
        }
        if failed.is_none() && host.checkpoints.acknowledge(&ran).is_err() {
            failed = Some("the checkpoint store didn't take the acknowledgement".to_owned());
        }
        host.checkpoints_pending = if failed.is_none() {
            0
        } else {
            ran.published.len()
        };
        // How long one has waited (`OBL-8`): from the tick that first left one unpublished until a tick publishes all.
        host.checkpoints_unpublished_since = if host.checkpoints_pending == 0 {
            None
        } else {
            host.checkpoints_unpublished_since
                .or_else(|| Some(std::time::Instant::now()))
        };
        match (ran.stopped, failed) {
            (Some(why), _) => Err(format!("{why:?}")),
            (None, Some(why)) => Err(why),
            (None, None) => Ok(published),
        }
    }

    fn fed(&mut self) {
        self.0.fed();
    }

    fn with_intake(&mut self, with: &mut dyn FnMut(&mut Intake)) {
        with(&mut self.0.intake);
    }

    fn with_authorisations(
        &mut self,
        with: &mut dyn FnMut(
            &mut dyn Authorisations,
            &mut dyn rutent_core_orch::arrival::FiledOrders,
        ),
    ) {
        let mut policy = self.0.policy.clone();
        let mut filed = crate::policy::FiledOn(self.0.sources.opened_orders());
        with(&mut policy, &mut filed);
    }

    fn with_linked(&mut self, with: &mut dyn FnMut(&mut rutent_core_orch::stuck::Linked)) {
        with(&mut self.0.linked);
    }

    fn with_recalculations(&mut self, with: &mut RecalculationsLent<'_>) {
        let host = &mut *self.0;
        let prices = host.current_prices();
        let mut charges = host.policy.clone();
        let mut persons = host.policy.clone();
        let cell = RefCell::new(Running {
            platform: &mut host.platform,
        });
        let mut asking = Shared(&cell);
        let log = Rc::clone(&host.log);
        let recorded = LogNow(&log);
        let mut parts = rutent_core_orch::recalc::Parts {
            catalogue: &mut host.catalogue,
            clock: &host.clock,
            exposures: &mut host.exposures,
            releases: &host.releases,
            log: &mut host.general,
            evidence: &mut host.keeper,
            charges: &mut charges,
            persons: &mut persons,
            providers: &mut asking,
            operator_key: &mut host.signer,
            fresh: &mut host.fresh,
            issued: &mut host.issued,
            segments: &mut host.segments,
            kept: &mut host.kept,
            recorded: &recorded,
        };
        with(&mut host.recalculations, &mut parts, &prices);
    }

    fn with_hand_on(
        &mut self,
        with: &mut dyn FnMut(
            &mut rutent_core_orch::hand_on::HandOn,
            &mut rutent_core_orch::hand_on::Parts<'_>,
        ),
    ) {
        let host = &mut *self.0;
        let mut parts = rutent_core_orch::hand_on::Parts {
            clock: &host.clock,
            log: &mut host.general,
            fresh: &mut host.fresh,
            segments: &mut host.segments,
            exposures: &mut host.exposures,
            stuck: &mut host.stuck,
        };
        with(&mut host.hand_on, &mut parts);
    }

    fn with_mover(&mut self, with: &mut MoverLent<'_>) {
        let host = &mut *self.0;
        let operator = host.operator.clone();
        let mut policy = host.policy.clone();
        let resting = host.segments.resting_totals();
        let landings = host.segments.landings_known();
        let key = host.signer.clone();
        let reserve_key = host.signer.clone();
        let running = RefCell::new(Running {
            platform: &mut host.platform,
        });
        let mut parts = StuckParts {
            clock: &host.clock,
            log: &mut host.general,
            fresh: &mut host.fresh,
            issued: &host.issued,
            segments: &mut host.segments,
            exposures: &mut host.exposures,
        };
        // The production proxy's records of use, drained with each move the mover carries out (`REQ-MDL-8`).
        let mut uses = ProxyUses(&running);
        let mut modules = Shared(&running);
        let mut wallets = crate::holding::HeldWallets {
            holdings: &host.holdings,
            running: &running,
            key,
            bounds: &host.bounds,
            maker: host.operator.acts.clone(),
            clock: &host.clock,
            resting,
        };
        let log = crate::holding::LogHandle(Rc::clone(&host.log));
        // The reserves a hand-on may start a route at, lent with what the arm reads: with them the reserve arm runs, and
        // without them it refuses every hand-on (G1).
        let mut reserves = crate::holding::HeldReserves {
            running: &running,
            key: reserve_key,
            bounds: &host.bounds,
            maker: host.operator.acts.clone(),
            clock: &host.clock,
            catalogue: &host.catalogue,
        };
        let books = crate::holding::ReserveBooks {
            log: crate::holding::LogHandle(Rc::clone(&host.log)),
            holdings: &host.holdings,
            catalogue: &host.catalogue,
            landings,
        };
        let mut delivering = host
            .mover
            .on(rutent_core_orch::stuck::Ports {
                modules: &mut modules,
                uses: &mut uses,
                evidence: &mut host.keeper,
                catalogue: &host.catalogue,
                operator_key: &mut host.signer,
                bounds: &host.bounds,
                operator: &operator,
            })
            .handing_on(rutent_core_orch::stuck::HandingOn {
                withdrawals: &mut wallets,
                routes: &host.linked,
                log: &log,
            })
            .reserving(rutent_core_orch::stuck::ReserveHanding {
                starts: &mut reserves,
                routes: &host.linked,
                reads: &books,
            });
        with(
            &mut host.stuck,
            &mut parts,
            &mut policy as &mut dyn rutent_core_orch::schedule::StuckPolicy,
            &mut delivering,
        );
    }

    fn with_segments(&mut self, with: &mut dyn FnMut(&mut Segments, &mut SegmentParts<'_>)) {
        let host = &mut *self.0;
        let running = RefCell::new(Running {
            platform: &mut host.platform,
        });
        let mut modules = Shared(&running);
        // The production proxy's records of use, drained with each operation the segments carry out (`REQ-MDL-8`).
        let mut uses = ProxyUses(&running);
        // Core's own pass over its adapter: each question its readers are asked once in it (`T-020-60` (3)).
        let mut grading = rutent_core_orch::closing::Evidenced {
            catalogue: &host.catalogue,
            records: rutent_core_orch::closing::Public::of(&host.readers),
            books: &host.books,
            closing: &mut host.closing,
        };
        let mut decisions = host.policy.clone();
        let mut channel = Channel {
            notices: &mut host.notices,
            key: &mut host.notice_key,
            transport: &mut host.outbox,
        };
        let mut parts = SegmentParts {
            clock: &host.clock,
            catalogue: &host.catalogue,
            log: &mut host.general,
            evidence: &mut host.keeper,
            decisions: &mut decisions,
            modules: &mut modules,
            uses: &mut uses,
            grading: &mut grading,
            operator_key: &mut host.signer,
            fresh: &mut host.fresh,
            issued: &host.issued,
            exposures: &mut host.exposures,
            channel: &mut channel,
        };
        with(&mut host.segments, &mut parts);
    }

    fn with_reversals(
        &mut self,
        with: &mut dyn FnMut(&mut Reversals, &mut ReversalParts<'_>, &mut Moving<'_>),
    ) {
        let host = &mut *self.0;
        let (core, operator) = (host.core.clone(), host.operator.clone());
        let mut running = Running {
            platform: &mut host.platform,
        };
        let mut decisions = host.policy.clone();
        let mut moving = Moving {
            decisions: &mut decisions,
            modules: &mut running,
        };
        let mut parts = ReversalParts {
            clock: &host.clock,
            catalogue: &mut host.catalogue,
            log: &mut host.general,
            evidence: &mut host.keeper,
            fresh: &mut host.fresh,
            issued: &host.issued,
            segments: &mut host.segments,
            exposures: &mut host.exposures,
            core: &core,
            operator: &operator,
        };
        with(&mut host.reversals, &mut parts, &mut moving);
    }

    fn with_reversal_desk(&mut self, with: &mut rutent_core_orch::schedule::ReversalsLent<'_>) {
        let host = &mut *self.0;
        let (core, operator) = (host.core.clone(), host.operator.clone());
        let mut running = Running {
            platform: &mut host.platform,
        };
        let mut decisions = host.policy.clone();
        let mut actors = Acting(Rc::clone(&host.deployed.registers));
        let mut desk = rutent_core_orch::schedule::ReversalDesk {
            key: &mut host.signer,
            decisions: &mut decisions,
            platform: &mut running,
            stuck: &mut host.stuck,
            actors: &mut actors,
            records: rutent_core_orch::closing::Public::of(&host.readers),
            closing: &host.closing,
        };
        let mut parts = ReversalParts {
            clock: &host.clock,
            catalogue: &mut host.catalogue,
            log: &mut host.general,
            evidence: &mut host.keeper,
            fresh: &mut host.fresh,
            issued: &host.issued,
            segments: &mut host.segments,
            exposures: &mut host.exposures,
            core: &core,
            operator: &operator,
        };
        with(&mut host.reversals, &mut parts, &mut desk);
    }

    fn with_stuck(&mut self, with: &mut StuckLent<'_>) {
        let host = &mut *self.0;
        let mut policy = host.policy.clone();
        let mut channel = Channel {
            notices: &mut host.notices,
            key: &mut host.notice_key,
            transport: &mut host.outbox,
        };
        let mut parts = StuckParts {
            clock: &host.clock,
            log: &mut host.general,
            fresh: &mut host.fresh,
            issued: &host.issued,
            segments: &mut host.segments,
            exposures: &mut host.exposures,
        };
        with(
            &mut host.stuck,
            &mut parts,
            &mut policy as &mut dyn StuckOrders,
            &mut channel as &mut dyn Operator,
        );
    }

    fn with_settling(
        &mut self,
        live: &rutent_core_orch::segments::Live<'_>,
        with: &mut rutent_core_orch::schedule::SettlingLent<'_>,
    ) {
        let host = &mut *self.0;
        let running = RefCell::new(Running {
            platform: &mut host.platform,
        });
        let mut modules = Shared(&running);
        // The production proxy's records of use, drained with each operation the segments carry out (`REQ-MDL-8`).
        let mut uses = ProxyUses(&running);
        // Core's own pass over its adapter, as the segments' own settlement is graded (`T-020-60` (3)).
        let mut grading = rutent_core_orch::closing::Evidenced {
            catalogue: &host.catalogue,
            records: rutent_core_orch::closing::Public::of(&host.readers),
            books: &host.books,
            closing: &mut host.closing,
        };
        let mut decisions = host.policy.clone();
        let mut policy = host.policy.clone();
        let mut channel = Channel {
            notices: &mut host.notices,
            key: &mut host.notice_key,
            transport: &mut host.outbox,
        };
        let mut parts = StuckParts {
            clock: &host.clock,
            log: &mut host.general,
            fresh: &mut host.fresh,
            issued: &host.issued,
            segments: &mut host.segments,
            exposures: &mut host.exposures,
        };
        let mut settling = rutent_core_orch::stuck::Settling {
            catalogue: &host.catalogue,
            evidence: &mut host.keeper,
            decisions: &mut decisions,
            modules: &mut modules,
            uses: &mut uses,
            grading: &mut grading,
            operator_key: &mut host.signer,
            channel: &mut channel,
            live,
        };
        with(
            &mut host.stuck,
            &mut parts,
            &mut policy as &mut dyn StuckOrders,
            &mut settling,
        );
    }

    fn with_landings(&mut self, with: &mut dyn FnMut(&mut Segments, &mut dyn Landings)) {
        let host = &mut *self.0;
        let Some(made_at) = host.clock.now().timestamp() else {
            return;
        };
        let mut key = host.signer.clone();
        let operator =
            OperatorSigns::new(&mut key, &host.bounds, host.operator.acts.clone(), made_at);
        let holdings = Rc::clone(&host.holdings);
        let mut held = holdings.borrow_mut();
        let mut landing = crate::holding::Landing {
            holdings: &mut held,
            platform: &mut host.platform,
            operator: &operator,
        };
        with(&mut host.segments, &mut landing);
    }

    fn with_audit(
        &mut self,
        with: &mut dyn FnMut(&mut Segments, &mut dyn Comparisons, &mut dyn Measures),
    ) {
        let host = &mut *self.0;
        let channel = Channel {
            notices: &mut host.notices,
            key: &mut host.notice_key,
            transport: &mut host.outbox,
        };
        let mut compare = Compare::new(
            Compare::<CoreLog, Channel<'_>, rutent_core_audit::log::SystemClock>::core_audit(
                host.core.party.clone(),
            ),
            General::new(&host.log),
            channel,
            rutent_core_audit::log::SystemClock,
        );
        let mut measures = rutent_core_audit::measures::Record::new(
            rutent_core_audit::measures::Record::<CoreLog, rutent_core_audit::log::SystemClock>::core_audit(
                host.core.party.clone(),
            ),
            General::new(&host.log),
            rutent_core_audit::log::SystemClock,
        );
        with(&mut host.segments, &mut compare, &mut measures);
    }

    fn with_prices(&mut self, with: &mut dyn FnMut(PriceDesk<'_>, &Segments)) {
        let host = &mut *self.0;
        let core: Actor = host.core.clone();
        let desk = PriceDesk {
            prices: &mut host.reported,
            log: &mut host.general,
            clock: &host.clock,
            core: &core,
        };
        with(desk, &host.segments);
    }

    fn with_arrivals(&mut self, with: &mut dyn FnMut(&mut Arrivals, &mut Desk<'_, '_>)) {
        self.0.with_arrivals(|arrivals, desk| with(arrivals, desk));
    }

    fn with_notices(
        &mut self,
        with: &mut dyn FnMut(&mut Notices, &mut dyn NoticeKey, &mut dyn Transport),
    ) {
        let host = &mut *self.0;
        with(&mut host.notices, &mut host.notice_key, &mut host.outbox);
    }
}

/// The private nodes' books, as Core takes its publishers' records of them (`REQ-ORD-41`, `T-020-58`): the last record
/// each provider gave for each node and order, kept until its order's segments there settle, and read with Core's own
/// combining rule ([`rutent_core_orch::closing::publishers::combined`]). They live in memory and rebuild from the next
/// asking after a restart, as `Books` says. A node's providers' records are read in their providers' order by name.
#[derive(Debug, Default)]
pub struct KeptBooks {
    records: RefCell<
        std::collections::BTreeMap<
            (String, String, String),
            rutent_contracts::provider_role::Statement<
                rutent_contracts::provider_role::InnerSegments,
            >,
        >,
    >,
}

impl rutent_core_orch::closing::Books for KeptBooks {
    fn recorded(
        &self,
        node: &str,
        transactions: &[Id],
    ) -> Option<rutent_core_orch::closing::Recorded> {
        let records: Vec<_> = self
            .records
            .borrow()
            .iter()
            .filter(|((_, at, _), _)| at == node)
            .map(|(_, record)| record.clone())
            .collect();
        rutent_core_orch::closing::publishers::combined(&records, transactions)
    }

    fn took(
        &self,
        provider: &str,
        node: &str,
        order: &str,
        record: rutent_contracts::provider_role::Statement<
            rutent_contracts::provider_role::InnerSegments,
        >,
    ) {
        self.records.borrow_mut().insert(
            (provider.to_owned(), node.to_owned(), order.to_owned()),
            record,
        );
    }

    fn forget(&self, order: &str, node: &str) {
        self.records
            .borrow_mut()
            .retain(|(_, n, o), _| n != node || o != order);
    }
}

/// The line the core host writes for one attempt of the readers' re-check, once each (`T-030-17`).
fn note_of(each: &rutent_core_orch::closing::readers::Rechecked) -> String {
    if each.started {
        format!(
            "the core host lists {}: its reader passed the start-up check at attempt {}",
            each.network, each.attempt
        )
    } else {
        format!(
            "the core host asked {}'s reader again (attempt {}): it still does not pass, {:?}",
            each.network, each.attempt, each.why
        )
    }
}

#[cfg(test)]
mod owners {
    use super::*;

    fn destination(account: &str) -> Destination {
        serde_json::from_value(serde_json::json!({
            "reserve": "reserve-wallet", "node": { "network": "polygon" }, "account": account,
        }))
        .expect("a destination")
    }

    fn register(accounts: &[(&str, &str)]) -> (Owners, Rc<RefCell<crate::policy::Registers>>) {
        let registers = Rc::new(RefCell::new(crate::policy::Registers {
            accounts: accounts
                .iter()
                .map(|(a, o)| ((*a).to_owned(), (*o).to_owned()))
                .collect(),
            ..crate::policy::Registers::default()
        }));
        (Owners(Rc::clone(&registers)), registers)
    }

    fn owner(text: &str) -> Resolution {
        Resolution::Owner(Id::new(text).expect("an id"))
    }

    /// A destination the register holds no account for yet is not a no: the host answers `NotYet`, so intake makes the
    /// order wait instead of refusing it (`REQ-ORD-24`: "not yet" differs from "no"; the unresolved case).
    // verifies: REQ-ORD-24
    #[test]
    fn a_destination_the_register_does_not_hold_yet_is_not_yet() {
        let (mut owners, _) = register(&[("acct-1", "party-a")]);
        assert_eq!(
            owners.resolve(&destination("acct-unregistered")),
            Resolution::NotYet
        );
    }

    /// An account the register holds resolves to its owner.
    // verifies: REQ-ORD-24
    #[test]
    fn a_registered_destination_resolves_to_its_owner() {
        let (mut owners, _) = register(&[("acct-1", "party-a")]);
        assert_eq!(owners.resolve(&destination("acct-1")), owner("party-a"));
    }

    /// The late case: a destination that waited as `NotYet` resolves once the register holds it, on the next answer.
    // verifies: REQ-ORD-24
    #[test]
    fn a_destination_registered_later_resolves_on_the_next_answer() {
        let (mut owners, registers) = register(&[]);
        assert_eq!(
            owners.resolve(&destination("acct-late")),
            Resolution::NotYet
        );
        registers
            .borrow_mut()
            .accounts
            .insert("acct-late".to_owned(), "party-b".to_owned());
        assert_eq!(owners.resolve(&destination("acct-late")), owner("party-b"));
    }

    /// The changed case: a registration that changes hands answers its new owner, not a no and not the old owner, so
    /// intake sees the change and makes the order wait for the customer.
    // verifies: REQ-ORD-24
    #[test]
    fn a_changed_registration_answers_the_new_owner() {
        let (mut owners, registers) = register(&[("acct-1", "party-a")]);
        assert_eq!(owners.resolve(&destination("acct-1")), owner("party-a"));
        registers
            .borrow_mut()
            .accounts
            .insert("acct-1".to_owned(), "party-c".to_owned());
        assert_eq!(owners.resolve(&destination("acct-1")), owner("party-c"));
    }

    /// A registration the register holds but that names no owner can't be deposited to: that is a no, `Refused`.
    // verifies: REQ-ORD-24
    #[test]
    fn a_registration_that_names_no_usable_owner_is_refused() {
        let (mut owners, _) = register(&[("acct-1", "")]);
        assert_eq!(owners.resolve(&destination("acct-1")), Resolution::Refused);
    }
}

#[cfg(test)]
mod money_waiting {
    use super::*;

    fn receipt(index: u64) -> Receipt {
        serde_json::from_value(serde_json::json!({
            "log": "log-main", "index": index,
            "entry": { "algorithm": "sha-256", "value": "1b".repeat(32) },
        }))
        .expect("a receipt")
    }

    /// The line names the reserve, the arrival and the words, and each deposit is told once in a run of the host.
    // verifies: REQ-ORD-24
    #[test]
    fn a_deposit_waiting_on_its_destination_is_told_once_with_its_reserve_and_arrival() {
        let registers = Rc::new(RefCell::new(crate::policy::Registers::default()));
        let mut owners = Owners(Rc::clone(&registers));
        let reserve = Id::new("reserve-bank-co").expect("an id");
        let line = owners
            .note_money_waiting(&reserve, &receipt(7))
            .expect("the first time is told");
        assert!(line.starts_with(MONEY_WAITING_PREFIX), "{line}");
        assert!(line.contains("reserve=reserve-bank-co"), "{line}");
        assert!(line.contains("arrival=log-main/7"), "{line}");
        assert_eq!(owners.note_money_waiting(&reserve, &receipt(7)), None);
        assert!(owners.note_money_waiting(&reserve, &receipt(8)).is_some());
    }

    /// A registration removed after it was held is not known now, and maybe later: `NotYet`, not a no.
    // verifies: REQ-ORD-24
    #[test]
    fn a_registration_removed_after_it_was_held_answers_not_yet() {
        let registers = Rc::new(RefCell::new(crate::policy::Registers {
            accounts: [("acct-1".to_owned(), "party-a".to_owned())].into(),
            ..crate::policy::Registers::default()
        }));
        let mut owners = Owners(Rc::clone(&registers));
        let destination: Destination = serde_json::from_value(serde_json::json!({
            "reserve": "reserve-wallet", "node": { "network": "polygon" }, "account": "acct-1",
        }))
        .expect("a destination");
        assert!(matches!(owners.resolve(&destination), Resolution::Owner(_)));
        registers.borrow_mut().accounts.remove("acct-1");
        assert_eq!(owners.resolve(&destination), Resolution::NotYet);
    }
}
