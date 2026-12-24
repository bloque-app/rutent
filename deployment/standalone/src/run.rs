//! A run's directory and the supervisor's own record of it (`run.json`).
//!
//! ```text
//! RUN/
//!   run.json            the supervisor's record: the binaries, the state machine, the ports, the key store
//!   harness.json        what the harness is handed: the transport, the callers, process control, the publication point
//!   settings.json       the core host's settings
//!   proxy.json          the credential proxy's settings
//!   revoked.json        the transport's revocation list
//!   reader-host.json    the reader host's configuration, and reader-key-store.json its key store
//!   ca/root.pem         the run's root, the one anchor; ca/intermediate.pem the intermediate the settings accept
//!   certs/              the leaves' chains: the transport's, Core's on the reader link, the reader host's
//!   callers/            each caller's chain and key
//!   secrets/            owner-only: the leaves' keys, the key store's token, the deployment's key seeds
//!   host/               the core host's volume: the log's store, the evidence store, the checkpoint store
//!   copies/             their copies, which stand for the copies kept off the core host's host
//!   publication/        the directory that stands for the checkpoints' publication point
//!   stm/                the state machine's cluster (VOS mode) or its purpose-built store; never cleared
//!   logs/               each process's pid file and its standard output and error
//!   lost/               each volume the run lost, kept for the logs
//! ```

use std::net::SocketAddr;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::util::{Failed, failed};

/// The processes the supervisor runs, by name, in the order `up` starts them.
pub const PROCESSES: [&str; 3] = [KEY_STORE, CORE_HOST, READER_HOST];
/// The sim chain (`T-030-02`, a test run's alone): one simulated public network as a process, which alone keeps the
/// network's record, started after the key store when the run is made with `--sim-reader`.
pub const SIM_CHAIN: &str = "sim-chain";
/// The core host.
pub const CORE_HOST: &str = "core-host";
/// The reader host.
pub const READER_HOST: &str = "reader-host";
/// The key store, a development container.
pub const KEY_STORE: &str = "key-store";

/// The core host's name on its transport's certificate.
pub const HOST_NAME: &str = "core-host";
/// Core's name on its reader-link certificate, which the reader host holds Core to.
pub const CORE_NAME: &str = "core";

/// Where the state machine's host runs.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum StateMachine {
    /// Three VOS replicas, served by `rutent-stm-vos-serve` as the core host's child: Linux only.
    Vos {
        /// `rutent-stm-vos-serve`.
        serve: PathBuf,
        /// The VOS node (`VOS_BIN`).
        vos_bin: PathBuf,
        /// VOS's agent program (`VOS_AGENT_ELF`).
        agent_elf: PathBuf,
        /// The state machine's program (`STM_PROGRAM_ELF`).
        program_elf: PathBuf,
        /// `rutent-stm-vos-host-check`, run on each replica's host before its node starts (`T-030-06`).
        host_check: PathBuf,
    },
    /// The purpose-built store on this host's disk: a local development run, never the deployment's CI run.
    PurposeBuilt,
}

/// The loopback ports a run listens on.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Ports {
    /// Core's transport.
    pub transport: u16,
    /// The reader host's link.
    pub reader: u16,
    /// The key store.
    pub key_store: u16,
}

impl Ports {
    /// Where the harness serves the launch stub's destination on a run made with `--sim-guests` (`D-M1`): two past the
    /// key store's, so a run's ports stay one block.
    pub fn launch_origin(&self) -> u16 {
        self.key_store + 2
    }
}

/// The supervisor's record of a run, written once by `make`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Plan {
    /// The deployment's name.
    pub name: String,
    /// The release directory holding the core host, its command line, the reader host and the platform's binaries.
    pub bin: PathBuf,
    /// Where the state machine runs.
    pub state_machine: StateMachine,
    /// The ports.
    pub ports: Ports,
    /// The key store's container image, pinned by digest.
    pub key_store_image: String,
    /// The key store's container's name.
    pub key_store_container: String,
    /// The network list the run lists at its first start (`T-030-11`, `--networks FILE`): the readers each network names are
    /// configured in the reader host, and each network is listed by the operator's `list_public_network`.
    #[serde(default)]
    pub networks: Option<PathBuf>,
    /// A file written over the list's networks by name (`--networks-overlay`): the values a template holds as `TBD`, which
    /// `rutent-internal` keeps and the loader reads by path (`T-030-11`).
    #[serde(default)]
    pub networks_overlay: Option<PathBuf>,
    /// The cgroup v2 subtree the core host bounds each provider's process under (`T-030-10`, `--cgroup`), delegated to
    /// the host's user by the deployment's workflow (or by the operator, with `Delegate=yes`). A run made without it
    /// writes `"none"`, which F-030's notes hold as a finding for a test or production deployment.
    #[serde(default)]
    pub cgroup: Option<PathBuf>,
    /// The directory holding the simulated providers' binaries (`sim-reserve-sandboxed.wasm`,
    /// `sim-exchange-sandboxed.wasm`, `sim-outside.wasm`, `T-030-02`, `--sim-guests`): the run is then made so the
    /// simulated reserve and exchange can join it, with a role for their modules at the proxy, a token and a statement
    /// key each, and the operator holding the permissions a release's admission and acceptance need. A run made
    /// without it can join none.
    #[serde(default)]
    pub sim_guests: Option<PathBuf>,
    /// The simulated network's reader and the sim chain it reads (`T-030-02`, `--sim-reader`, `--sim-chain`): a test
    /// run's alone, made with `--sim-guests`. The reader host then runs under the `test` profile and lists the
    /// simulated reserve's network, whose peer a light client dials at a public-looking address the host maps to the
    /// chain's. A run made without it is a production-profile run, and its reader host refuses any such mapping.
    #[serde(default)]
    pub sim_reader: Option<SimReader>,
    /// The simulated reader of a local fork of Kreivo (`--sim-kreivo-reader`, `--sim-kreivo-node`): a test run's alone,
    /// **simulated: trusts one local node, checks no proofs**. The reader host then runs under the `test` profile.
    #[serde(default)]
    pub sim_kreivo: Option<SimKreivo>,
    /// The ids of the providers the run lets join beside any simulated one (`--providers FILE`): each gets the
    /// providers' role at the proxy, the run is under the `test` profile and the operator holds the join permissions.
    /// Their keys and secrets are not the run's: whoever runs it writes them to the key store after `up`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub providers: Vec<String>,
    /// How long the platform waits on a module's answer (`--deadline-ms`): `make`'s default where none is named.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub deadline_ms: Option<u64>,
    /// The largest `admit_release` body (`--max-admission-bytes`): `make`'s default where none is named.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_admission_bytes: Option<u64>,
}

/// The simulated reader of Kreivo and the local fork it reads (`Plan::sim_kreivo`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SimKreivo {
    /// The reader program: the Kreivo reader package's `sim-kreivo-reader` example.
    pub program: PathBuf,
    /// The local fork's JSON-RPC endpoint, on loopback, which the reader host's dialer maps the reader's one address to.
    pub node: std::net::SocketAddr,
}

/// The simulated reader's program and the sim chain it reads (`Plan::sim_reader`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SimReader {
    /// The reader program the reader host starts: `rutent-scenarios`' `sim_reader` example, in its light-client mode.
    pub program: PathBuf,
    /// The sim chain's peer endpoint (`sim_chain --peer`), which the reader host's dialer maps the network's public
    /// address to.
    pub chain_peer: std::net::SocketAddr,
}

impl SimReader {
    /// The sim chain's program: `sim_chain`, beside the reader's own (`rutent-scenarios`' two examples).
    pub fn chain_program(&self) -> PathBuf {
        self.program.with_file_name("sim_chain")
    }

    /// Where the sim chain takes a provider's reported movements: the peer's address, the next port up.
    pub fn chain_ingest(&self) -> std::net::SocketAddr {
        std::net::SocketAddr::new(self.chain_peer.ip(), self.chain_peer.port() + 1)
    }
}

impl Plan {
    /// The processes the supervisor runs for this plan, in the order `up` starts them: [`PROCESSES`], with the sim chain
    /// after the key store for a run made with `--sim-reader`.
    pub fn processes(&self) -> Vec<&'static str> {
        let mut processes = PROCESSES.to_vec();
        if self.sim_reader.is_some() {
            processes.insert(1, SIM_CHAIN);
        }
        processes
    }
}

/// A run's directory.
#[derive(Debug, Clone)]
pub struct Run {
    /// The directory, absolute.
    pub dir: PathBuf,
}

impl Run {
    /// The run at `dir`.
    pub fn at(dir: &Path) -> Result<Run, Failed> {
        let dir = if dir.is_absolute() {
            dir.to_path_buf()
        } else {
            std::env::current_dir()
                .map_err(|e| failed("the current directory", e))?
                .join(dir)
        };
        Ok(Run { dir })
    }

    /// `RUN/<path>`.
    pub fn path(&self, path: &str) -> PathBuf {
        self.dir.join(path)
    }

    /// The supervisor's record of the run.
    pub fn plan(&self) -> Result<Plan, Failed> {
        let path = self.path("run.json");
        let text = std::fs::read(&path).map_err(|e| failed(path.display(), e))?;
        serde_json::from_slice(&text).map_err(|e| failed(path.display(), e))
    }

    /// The pid file of process `name`.
    pub fn pid_file(&self, name: &str) -> PathBuf {
        self.path(&format!("logs/{name}.pid"))
    }

    /// The log of process `name`: its standard output and error.
    pub fn log(&self, name: &str) -> PathBuf {
        self.path(&format!("logs/{name}.log"))
    }

    /// Where Core's transport listens.
    pub fn transport(&self, plan: &Plan) -> SocketAddr {
        SocketAddr::from(([127, 0, 0, 1], plan.ports.transport))
    }

    /// Where the reader host listens.
    pub fn reader(&self, plan: &Plan) -> SocketAddr {
        SocketAddr::from(([127, 0, 0, 1], plan.ports.reader))
    }
}
