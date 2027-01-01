use rutent_contracts::reader::{ChainHash, LightClientSources, ReaderQuestion, Reading, RequestId};
use rutent_contracts::router_api::{Id, Timestamp, Version};

use super::*;

// verifies: DEC-28
#[test]
fn a_reading_its_contract_refuses_does_not_leave_the_reader() {
    let genesis = GenesisHash::new(format!("0x{}", "11".repeat(32))).unwrap();
    let start = Start {
        reader: Id::new("kreivo-reader").unwrap(),
        network: Id::new("kreivo").unwrap(),
        version: Version::new("0.1.0").unwrap(),
        identity: NetworkIdentity::GenesisHash {
            hash: genesis.clone(),
        },
        trust: TrustRule::LightClient(LightClientSources::default()),
        saved: Resume::default(),
        read_from_block: None,
        history_in_flight: None,
    };
    let question = ReaderQuestion {
        request: RequestId::from_random([1; 16]).unwrap(),
        reader: start.reader.clone(),
        network: start.network.clone(),
        deadline: Timestamp::new("2027-01-01T00:00:00Z").unwrap(),
        asked: Asked::TransactionRead {
            transaction: Id::new("core-1").unwrap(),
            hash: ChainHash::new(format!("0x{}", "ab".repeat(32))).unwrap(),
        },
    };
    let reply = answer_to(&start, &question, &Ok(genesis), |_| {
        Answered::TransactionRead {
            read: Reading::NotSeen {
                from: 1000,
                to: 500,
            },
        }
    });
    assert!(
        matches!(&reply.answer, Answered::Unreadable { why } if why.as_str() == "reading_refused"),
        "{reply:?}"
    );
    assert!(reply.check().is_ok());
}
