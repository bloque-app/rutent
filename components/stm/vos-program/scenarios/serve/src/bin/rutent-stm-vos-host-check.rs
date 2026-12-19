//! `T-010-08`'s host check for one VOS node's host, run there before the node starts (`T-030-06`, `EXP-1`'s `G-37`):
//! Linux x86_64, kernel 6.7 or later, and a userfaultfd that gives write-protect, which the JIT needs. It exits 0 when
//! the host passes and 1 when it fails, saying why, and the cluster then starts no node on that host
//! (`rutent_stm_vos::cluster::HostCheck`). `RUTENT_STM_NODE` names the node it is run for.
//!
//! The third part of `host-check.sh`, the JIT's perf map naming the program, needs a node that has run the program,
//! so it can't be checked before one starts: CI runs it on the build host, and every test's end checks each node it
//! started (`backend_proof`). `VOS_DEV=1` is a development run on the interpreter, which needs none of this.

use rutent_stm_vos::cluster::NODE_VAR;
use rutent_stm_vos::platform::Facts;

fn main() {
    let node = std::env::var(NODE_VAR).unwrap_or_else(|_| "?".to_owned());
    if std::env::var("VOS_DEV").is_ok_and(|v| v == "1") {
        println!("node {node}: a development run on the interpreter, checked for nothing");
        return;
    }
    let facts = Facts::read();
    match facts.assert_jit() {
        Ok(()) => println!(
            "node {node}: the host passes: {}, kernel {}",
            rutent_stm_vos::platform::shown(&facts.os),
            rutent_stm_vos::platform::shown(&facts.kernel)
        ),
        Err(why) => {
            eprintln!("node {node}: the host fails: {why}");
            std::process::exit(1);
        }
    }
}
