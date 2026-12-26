//! The state machine's host, as the core host feeds it (`T-030-01`'s ports; `DEC-26`, ADR-0002): every input the log
//! takes, in the log's order, is submitted to a host of the host contract running `rutent-stm`'s `Stm`.
//!
//! Two hosts, as the settings choose:
//!
//! - **Served** ([`Served`]): a host served by another process over the host server's wire, one JSON request per line on
//!   its standard input and one answer per line on its standard output. This is how VOS's replicas are reached: the
//!   client links VOS, whose licence keeps it out of this workspace's lock (`T-010-05`), so it runs in a process of its
//!   own, as `rutent-stm-vos-serve` does for the VOS scenarios. The wire's types are `rutent-stm-vos-wire`'s, written
//!   here again over the contract's own types, since that crate is a member of the client's workspace, not this one.
//!   Which server runs, and on which replicas, is the deployment's (`T-030-02`, `T-030-06`).
//! - **Purpose-built** ([`purpose_built`]): ADR-0002's fallback on this host's disk.
//!
//! **Fed from the log, every time.** The host takes each input once (`exactly-once`): a repeat is answered with its
//! first record. So a host that starts feeds every input the log holds from the first, and the state machine holds what
//! the log does whatever the host held before; nothing is fed that the log doesn't hold.
//!
//! **Backed up halted, restored onto an empty directory** (`T-030-06`). [`Machine::back_up`] halts the host, exports
//! everything it holds and resumes it, the export taken or not; [`import`] makes a host holding exactly an export's
//! entries on the machine's empty directory, and resumes it.

use std::io::{BufRead, BufReader, Write};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};

use rutent_contracts::core_internal::{Entry, What};
use rutent_contracts::state_machine::host::TransitionRecord;
use rutent_contracts::state_machine::host::{
    Delivery, Host, HostError, RefusalRecord, SnapshotEntry,
};
use rutent_contracts::state_machine::{Id, Order, RecordedInput};
use rutent_stm::Stm;
use rutent_stm::purpose_built_store::{DiskStore, PurposeBuiltHost};
use serde::{Deserialize, Serialize};

use crate::settings;

/// A host running `Stm`, as the core host feeds and reads it.
pub trait Machine {
    /// Records and applies one input.
    ///
    /// # Errors
    ///
    /// As the host refuses or fails.
    fn submit(&mut self, input: RecordedInput) -> Result<Delivery, HostError>;
    /// Every order with a record.
    ///
    /// # Errors
    ///
    /// As the host fails.
    fn orders(&mut self) -> Result<Vec<Id>, HostError>;
    /// An order's current state.
    ///
    /// # Errors
    ///
    /// As the host fails.
    fn state(&mut self, order: &Id) -> Result<Option<Order>, HostError>;
    /// A halted export (`T-030-06`): the host halted, everything it holds exported, and the host resumed, whether the
    /// export was taken or not. A submit while it is halted would be refused; the core host makes none meanwhile, since
    /// it backs up on the thread that feeds.
    ///
    /// # Errors
    ///
    /// As the host refuses to halt, export or resume: [`BackUpFailed::StillHalted`] where the resume failed, even
    /// when the export was taken, since the host may be left halted.
    fn back_up(&mut self) -> Result<Vec<SnapshotEntry>, BackUpFailed>;
    /// Moves the archive rows of ended orders to the state machine's cold store, off the replicas (`T-030-06` (5)):
    /// how many. A host with no cold store, the purpose-built one, moves none.
    ///
    /// # Errors
    ///
    /// As the host fails: the rows before the one that failed are moved, and that one is still held.
    fn sweep_cold(&mut self) -> Result<u64, HostError> {
        Ok(0)
    }
}

/// Why a halted export failed (`T-030-06`).
#[derive(Debug)]
pub enum BackUpFailed {
    /// The host refused to halt, or to export: it isn't left halted.
    Taken(HostError),
    /// The host's resume failed: it may be left halted, taking no submit.
    StillHalted(HostError),
}

/// The directory the machine `settings` name keeps its store under: the served host's first argument, or the
/// purpose-built store's directory.
///
/// # Errors
///
/// Where a served host is given no directory.
pub fn directory(settings: &settings::StateMachine) -> Result<&std::path::Path, HostError> {
    match settings {
        settings::StateMachine::PurposeBuilt { dir } => Ok(dir),
        settings::StateMachine::Served { args, .. } => args
            .first()
            .map(std::path::Path::new)
            .ok_or_else(|| unavailable("the served state machine is given no directory")),
    }
}

/// Makes the machine `settings` name, on its directory, which must be empty or missing, a host holding exactly what
/// `entries` hold, and resumes it (`T-030-06`'s restore). The host is stopped once it is made.
///
/// # Errors
///
/// As the host refuses the import or the resume: an import onto a directory that holds a store is refused.
pub fn import(
    settings: &settings::StateMachine,
    entries: Vec<SnapshotEntry>,
) -> Result<(), HostError> {
    match settings {
        settings::StateMachine::PurposeBuilt { dir } => {
            if std::fs::read_dir(dir).is_ok_and(|mut items| items.next().is_some()) {
                return Err(unavailable(format!(
                    "{} holds a store: an import needs an empty directory",
                    dir.display()
                )));
            }
            std::fs::create_dir_all(dir)
                .map_err(|e| unavailable(format!("{}: {e}", dir.display())))?;
            let mut host = PurposeBuiltHost::<Stm>::import(
                DiskStore::at(dir),
                Box::new(entries.into_iter().map(Ok)),
            )?;
            Host::<Stm>::resume(&mut host)
        }
        settings::StateMachine::Served { program, args } => {
            let mut served = Served::spawn(program, args)?;
            match served.call(&Request::Import { entries: &entries })? {
                Answer::Done => {}
                other => {
                    return Err(unavailable(format!(
                        "the server imported nothing: {other:?}"
                    )));
                }
            }
            match served.call(&Request::Resume)? {
                Answer::Done => Ok(()),
                other => Err(unavailable(format!("not a resume's answer: {other:?}"))),
            }
        }
    }
}

/// The purpose-built store's host on its directory.
///
/// # Errors
///
/// As the host refuses to open.
pub fn purpose_built(dir: &std::path::Path) -> Result<Box<dyn Machine>, HostError> {
    std::fs::create_dir_all(dir).map_err(|e| HostError::Unavailable {
        reason: format!("{}: {e}", dir.display()),
    })?;
    Ok(Box::new(Hosted(PurposeBuiltHost::<Stm>::open(
        DiskStore::at(dir),
    )?)))
}

/// The host `settings` name.
///
/// # Errors
///
/// As the host refuses to open, or its server to start.
pub fn open(settings: &settings::StateMachine) -> Result<Box<dyn Machine>, HostError> {
    match settings {
        settings::StateMachine::PurposeBuilt { dir } => purpose_built(dir),
        settings::StateMachine::Served { program, args } => {
            Ok(Box::new(Served::start(program, args)?))
        }
    }
}

/// Any host of the host contract running `Stm`, as a [`Machine`].
struct Hosted<H>(H);

impl<H: Host<Stm>> Machine for Hosted<H> {
    fn submit(&mut self, input: RecordedInput) -> Result<Delivery, HostError> {
        self.0.submit(input)
    }

    fn orders(&mut self) -> Result<Vec<Id>, HostError> {
        self.0.orders()
    }

    fn state(&mut self, order: &Id) -> Result<Option<Order>, HostError> {
        self.0.state(order)
    }

    fn back_up(&mut self) -> Result<Vec<SnapshotEntry>, BackUpFailed> {
        self.0.halt().map_err(BackUpFailed::Taken)?;
        let exported = self
            .0
            .export()
            .and_then(|stream| stream.collect::<Result<Vec<_>, _>>());
        self.0.resume().map_err(BackUpFailed::StillHalted)?;
        exported.map_err(BackUpFailed::Taken)
    }
}

/// One call on the host server's wire (`rutent-stm-vos-wire`'s `Request`).
#[derive(Debug, Serialize)]
#[serde(tag = "call", rename_all = "snake_case")]
enum Request<'a> {
    Open,
    Import { entries: &'a [SnapshotEntry] },
    Submit { input: &'a RecordedInput },
    Orders,
    State { order: &'a Id },
    Halt,
    Resume,
    Export,
    SweepCold,
}

/// One answer on the wire (`rutent-stm-vos-wire`'s `Answer`).
#[derive(Debug, Deserialize)]
#[serde(tag = "answer", rename_all = "snake_case")]
enum Answer {
    Done,
    Recorded { record: TransitionRecord },
    AlreadyRecorded { record: TransitionRecord },
    Orders { orders: Vec<Id> },
    State { state: Option<Order> },
    Entries { entries: Vec<SnapshotEntry> },
    Swept { dropped: u64 },
    Failed { error: WireError },
}

/// A host error, as the wire carries it (`rutent-stm-vos-wire`'s `Error`).
#[derive(Debug, Deserialize)]
#[serde(tag = "error", rename_all = "snake_case")]
enum WireError {
    RecordIdReused { refusal: Box<RefusalRecord> },
    Halted,
    NotHalted,
    SnapshotRefused { reason: String },
    ImportIncomplete,
    Unavailable { reason: String },
}

impl From<WireError> for HostError {
    fn from(e: WireError) -> Self {
        match e {
            WireError::RecordIdReused { refusal } => HostError::RecordIdReused { refusal },
            WireError::Halted => HostError::Halted,
            WireError::NotHalted => HostError::NotHalted,
            WireError::SnapshotRefused { reason } => HostError::SnapshotRefused { reason },
            WireError::ImportIncomplete => HostError::ImportIncomplete,
            WireError::Unavailable { reason } => HostError::Unavailable { reason },
        }
    }
}

/// A host served by another process over the wire. Dropped, it closes the server's standard input, which ends the
/// server: `rutent-stm-vos-serve` then stops the nodes it started before it exits, so none of them is left holding its
/// store for the next start to find locked. A server that hasn't ended within [`SERVER_STOPS_WITHIN`] is killed.
pub struct Served {
    child: Child,
    to: Option<ChildStdin>,
    from: BufReader<ChildStdout>,
}

/// How long a dropped [`Served`] waits for its server to end once its input is closed, before it kills it.
pub const SERVER_STOPS_WITHIN: std::time::Duration = std::time::Duration::from_secs(10);

fn unavailable(reason: impl Into<String>) -> HostError {
    HostError::Unavailable {
        reason: reason.into(),
    }
}

impl Served {
    /// Starts the server `program` with `args`, and opens its host.
    ///
    /// # Errors
    ///
    /// Where the server can't be started, or its host doesn't open.
    pub fn start(program: &std::path::Path, args: &[String]) -> Result<Self, HostError> {
        let mut served = Self::spawn(program, args)?;
        match served.call(&Request::Open)? {
            Answer::Done => Ok(served),
            other => Err(unavailable(format!("the server opened no host: {other:?}"))),
        }
    }

    /// Starts the server `program` with `args`, its host not opened yet.
    fn spawn(program: &std::path::Path, args: &[String]) -> Result<Self, HostError> {
        let mut child = Command::new(program)
            .args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .spawn()
            .map_err(|e| unavailable(format!("{}: {e}", program.display())))?;
        let to = child.stdin.take().ok_or_else(|| unavailable("no stdin"))?;
        let from = BufReader::new(
            child
                .stdout
                .take()
                .ok_or_else(|| unavailable("no stdout"))?,
        );
        Ok(Served {
            child,
            to: Some(to),
            from,
        })
    }

    fn call(&mut self, request: &Request<'_>) -> Result<Answer, HostError> {
        let mut line = serde_json::to_vec(request).map_err(|e| unavailable(e.to_string()))?;
        line.push(b'\n');
        let to = self
            .to
            .as_mut()
            .ok_or_else(|| unavailable("the server is stopping"))?;
        to.write_all(&line)
            .and_then(|()| to.flush())
            .map_err(|e| unavailable(format!("the server: {e}")))?;
        let mut answer = String::new();
        let read = self
            .from
            .read_line(&mut answer)
            .map_err(|e| unavailable(format!("the server: {e}")))?;
        if read == 0 {
            return Err(unavailable("the server ended"));
        }
        match serde_json::from_str(&answer).map_err(|e| unavailable(e.to_string()))? {
            Answer::Failed { error } => Err(error.into()),
            answer => Ok(answer),
        }
    }
}

impl Drop for Served {
    fn drop(&mut self) {
        drop(self.to.take());
        let until = std::time::Instant::now() + SERVER_STOPS_WITHIN;
        while std::time::Instant::now() < until {
            match self.child.try_wait() {
                Ok(None) => std::thread::sleep(std::time::Duration::from_millis(20)),
                Ok(Some(_)) | Err(_) => return,
            }
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl Machine for Served {
    fn submit(&mut self, input: RecordedInput) -> Result<Delivery, HostError> {
        match self.call(&Request::Submit { input: &input })? {
            Answer::Recorded { record } => Ok(Delivery::Recorded(record)),
            Answer::AlreadyRecorded { record } => Ok(Delivery::AlreadyRecorded(record)),
            other => Err(unavailable(format!("not a submit's answer: {other:?}"))),
        }
    }

    fn orders(&mut self) -> Result<Vec<Id>, HostError> {
        match self.call(&Request::Orders)? {
            Answer::Orders { orders } => Ok(orders),
            other => Err(unavailable(format!("not the orders: {other:?}"))),
        }
    }

    fn state(&mut self, order: &Id) -> Result<Option<Order>, HostError> {
        match self.call(&Request::State { order })? {
            Answer::State { state } => Ok(state),
            other => Err(unavailable(format!("not a state: {other:?}"))),
        }
    }

    fn back_up(&mut self) -> Result<Vec<SnapshotEntry>, BackUpFailed> {
        // A halt asked and not answered may have taken: the host is then treated as left halted.
        match self
            .call(&Request::Halt)
            .map_err(BackUpFailed::StillHalted)?
        {
            Answer::Done => {}
            other => {
                return Err(BackUpFailed::Taken(unavailable(format!(
                    "not a halt's answer: {other:?}"
                ))));
            }
        }
        let exported = match self.call(&Request::Export) {
            Ok(Answer::Entries { entries }) => Ok(entries),
            Ok(other) => Err(unavailable(format!("not an export's answer: {other:?}"))),
            Err(e) => Err(e),
        };
        match self
            .call(&Request::Resume)
            .map_err(BackUpFailed::StillHalted)?
        {
            Answer::Done => exported.map_err(BackUpFailed::Taken),
            other => Err(BackUpFailed::StillHalted(unavailable(format!(
                "not a resume's answer: {other:?}"
            )))),
        }
    }

    fn sweep_cold(&mut self) -> Result<u64, HostError> {
        match self.call(&Request::SweepCold)? {
            Answer::Swept { dropped, .. } => Ok(dropped),
            other => Err(unavailable(format!("not a sweep's answer: {other:?}"))),
        }
    }
}

/// The inputs the log holds, in its order.
pub fn inputs_of(
    entries: &[(rutent_contracts::core_internal::Receipt, Entry)],
) -> Vec<RecordedInput> {
    entries
        .iter()
        .filter_map(|(_, e)| match e {
            Entry::Verified(v) => match &v.what {
                What::Input { input } => Some(input.clone()),
                _ => None,
            },
            Entry::Stated(_) => None,
        })
        .collect()
}

/// The machine, and how far into the log's inputs it has been fed.
pub struct Feed {
    machine: Box<dyn Machine>,
    fed: usize,
}

impl Feed {
    /// A feed into `machine`, which has been fed nothing by this host yet.
    pub fn new(machine: Box<dyn Machine>) -> Self {
        Self { machine, fed: 0 }
    }

    /// Feeds every input of `inputs`, the log's in its order, past the ones already fed, but those of an order `held`
    /// says is held since the state machine's restore (`T-030-06`): they are passed over, and fed only once the order
    /// is released ([`Feed::feed_order`]).
    ///
    /// # Errors
    ///
    /// The host's first failure: what follows it is fed on the next call.
    pub fn feed(
        &mut self,
        inputs: &[RecordedInput],
        held: &dyn Fn(&str) -> bool,
    ) -> Result<(), HostError> {
        while let Some(input) = inputs.get(self.fed) {
            if !held(input.subject.order.as_str()) {
                self.machine.submit(input.clone())?;
            }
            self.fed += 1;
        }
        Ok(())
    }

    /// Feeds every input of `inputs` (the log's, in its order) that names `order`, from the first: an order released
    /// from its hold since the state machine's restore (`T-030-06`). An input the host holds already is answered with
    /// its first record (`exactly-once`).
    ///
    /// # Errors
    ///
    /// The host's first failure: the order's inputs are fed again from the first on the next call.
    pub fn feed_order(&mut self, inputs: &[RecordedInput], order: &str) -> Result<(), HostError> {
        for input in inputs
            .iter()
            .filter(|input| input.subject.order.as_str() == order)
        {
            self.machine.submit(input.clone())?;
        }
        Ok(())
    }

    /// How many inputs it fed.
    pub fn fed(&self) -> usize {
        self.fed
    }

    /// The machine, to read.
    pub fn machine(&mut self) -> &mut dyn Machine {
        &mut *self.machine
    }
}
