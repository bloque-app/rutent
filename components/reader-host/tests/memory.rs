//! The task's memory (`T-030-07` (3), `DEC-28`; the milestone reviewer's ruling of 2026-12-04): each listed reader's
//! bound and the host's own share fit the task's limit, or the reader is refused at start-up.

mod common;

use std::sync::Arc;

use common::{StubConnector, ask, host_config, network_rules, rpc_reader, unreadable};
use rutent_reader_host::config::{READER_BOUND, TaskMemory};
use rutent_reader_host::{Host, MEMORY_DOES_NOT_FIT, Services};

/// The host over the stand-in network, with `memory` for the task.
fn start(
    readers: Vec<rutent_reader_host::ReaderConfig>,
    memory: TaskMemory,
) -> Result<Host, String> {
    let mut config = host_config(readers);
    config.memory = memory;
    let keys = common::keys_of(&config.readers);
    Host::start(
        config,
        Services {
            keys,
            network: rutent_reader_host::egress::Network {
                resolver: Arc::new(common::StubResolver::default()),
                connector: Arc::new(StubConnector::default()),
                dialer: Arc::new(common::MappedDialer::default()),
                mapped: Vec::new(),
            },
            records: Arc::new(rutent_reader_host::records::MemoryRecords::new()),
        },
    )
    .map_err(|e| e.to_string())
}

/// A reader whose memory bound does not fit the task is refused at start-up (`T-030-07` (3)): with room for one reader
/// after the host's own share, the first listed is started and the second refused. It is never started, and each
/// question to it is answered unreadable, signed, naming why, so Core raises its network as not started. A host whose
/// own share leaves the task no room is refused outright, naming both figures.
// verifies: DEC-28, NFR-3
#[test]
fn reader_whose_memory_bound_does_not_fit_the_task_is_refused_at_start_up() {
    let host_bytes = 512 << 20;
    let (first, second) = (rpc_reader("fits", &[]), rpc_reader("does-not-fit", &[]));
    let host = start(
        vec![first.clone(), second.clone()],
        TaskMemory {
            task_bytes: host_bytes + READER_BOUND,
            host_bytes,
        },
    )
    .expect("the host starts");
    let refused = ask(&host, &second, network_rules());
    assert_eq!(
        unreadable(&refused),
        Some(MEMORY_DOES_NOT_FIT),
        "{refused:?}"
    );
    assert_eq!(host.starts(&second.name), 0, "never started");
    assert_ne!(
        unreadable(&ask(&host, &first, network_rules())),
        Some(MEMORY_DOES_NOT_FIT),
        "the first fits"
    );
    drop(host);

    let none_left = start(
        vec![first],
        TaskMemory {
            task_bytes: host_bytes,
            host_bytes,
        },
    )
    .expect_err("no room for any reader");
    assert!(none_left.contains("leaves none"), "{none_left}");
    assert!(none_left.contains(&host_bytes.to_string()), "{none_left}");
}
