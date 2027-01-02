//! Which release the operator's private destination opens for, when the platform makes the call: the one the operator
//! names by the digests of both its parts, and no other release of the same provider, whichever is the newest
//! (`REQ-MDL-7`).

#[path = "module_support/mod.rs"]
mod common;

use std::net::{IpAddr, Ipv4Addr};
use std::num::NonZeroU16;
use std::sync::{Arc, Mutex};

use common::{OPERATION, Probe, binding, install, languages, spec, withdrawal};
use rutent_conformance::boundary::{Admitted, BoundaryHarness, Endpoint, Handled, ModuleBinding};
use rutent_contracts::module_interface::{AddressBlock, Host, Identifier};
use rutent_prov::egress::{
    ConnectError, Connector, Dial, OpenedDestination, PrivateDestination, Request, Response,
};

/// The private destination's connector: it keeps each name dialled and answers `200`.
#[derive(Clone, Default)]
struct Dials(Arc<Mutex<Vec<String>>>);

impl Connector for Dials {
    fn exchange(&self, dial: &Dial<'_>, _: &Request) -> Result<Response, ConnectError> {
        self.0
            .lock()
            .expect("the dials")
            .push(dial.name.as_str().to_owned());
        Ok(Response {
            status: 200,
            headers: Vec::new(),
            body: Vec::new(),
        })
    }
}

/// Release 1.0.0 keeps running the segments that began on it while 1.1.0 is the newest accepted and in force. Named
/// by its digests, each release reaches the destination and the other, running beside it, does not.
// verifies: REQ-MDL-7, REQ-MDL-4, THR-79
#[test]
fn a_private_destination_opens_for_the_release_named_and_no_other_release_of_the_provider() {
    let languages = languages();
    let language = languages
        .iter()
        .find(|l| *l == "rs")
        .unwrap_or(&languages[0]);
    let provider = "privately";
    let host = format!("api.{provider}.example");
    let endpoint = Endpoint::https(&host);
    let mut binding = binding("reserve");
    binding.serve(&endpoint, IpAddr::V4(Ipv4Addr::new(10, 20, 0, 5)), None);
    let probe = Probe::Tell {
        operation: OPERATION.to_owned(),
        endpoint: endpoint.clone(),
    };
    let release = |binding: &mut common::WasmBinding, version: &str| {
        let module = spec(provider, version, Vec::new(), true);
        match install(
            binding,
            &module,
            language,
            "reserve",
            std::slice::from_ref(&probe),
        ) {
            Admitted::Artefact(artefact) => artefact.received,
            other => panic!("{version}: {other:?}"),
        }
    };

    let older = release(&mut binding, "1.0.0");
    for n in [1, 3] {
        let transaction = Identifier::new(format!("tx-{provider}-{n}")).expect("an identifier");
        binding
            .begin_segment(provider, &transaction)
            .expect("a segment on 1.0.0");
    }
    let newer = release(&mut binding, "1.1.0");
    assert_ne!(older, newer, "the releases' digests differ");

    // Transactions 1 and 3 run on 1.0.0; 2 and 4 on 1.1.0.
    for (named, calls) in [
        (newer, [(1, "1.0.0", "refused"), (2, "1.1.0", "completed")]),
        (older, [(3, "1.0.0", "completed"), (4, "1.1.0", "refused")]),
    ] {
        let dials = Dials::default();
        let destination = PrivateDestination::new(
            Identifier::new(provider).expect("an identifier"),
            named,
            Host::new(host.clone()).expect("a host"),
            NonZeroU16::new(443).expect("a port"),
            vec![AddressBlock::new("10.20.0.0/24".to_owned()).expect("a block")],
        )
        .expect("a private destination");
        binding
            .world
            .open_private_destination(OpenedDestination::with_connector(
                destination,
                dials.clone(),
            ));
        for (n, version, told) in calls {
            let Handled::Answered(result) = binding.handle(provider, &withdrawal(provider, n))
            else {
                panic!("{version} didn't answer {n}")
            };
            let value = serde_json::to_value(&result.statement).expect("JSON");
            assert_eq!(
                value["outcome"]["evidence"][0]["reference"],
                format!("{provider}-{version}-{told}"),
                "transaction {n}"
            );
        }
        assert_eq!(*dials.0.lock().expect("the dials"), vec![host.clone()]);
    }
}
