//! The protocol cutover runner against the deployment (`T-030-08`; `REQ-PRT-2`, `REQ-PRT-4`). Runs against a deployment
//! that is up (`RUTENT_STANDALONE`), and fails without one.

use rutent_deployment_bdd::Deployment;

/// The provider-role contract's changelog, whose entries the runner reads.
fn changelog() -> String {
    format!(
        "{}/../../contracts/provider-role/CHANGELOG.md",
        env!("CARGO_MANIFEST_DIR")
    )
}

/// The runner sets an older version's cutover through the operator's command on the deployment, and its daily report,
/// run as the deployment's scheduler runs it, names the version in force until its date and every provider not yet at
/// the new one: none on this deployment, whose catalogue lists no provider's advertisement until `T-030-16`'s grants
/// do. A change whose entry doesn't say whether it may be ignored is refused before anything is set, and the report
/// after it still names the one cutover set.
// verifies: REQ-PRT-2, REQ-PRT-4
#[test]
fn cutover_runner_sets_the_cutover_and_reports_on_the_deployment() {
    let deployment = Deployment::from_env();
    deployment.up();
    let date = "2099-01-01T00:00:00Z";
    let set = deployment.cutover(
        &[
            "set",
            &changelog(),
            "--to",
            "6.0.0",
            "--from",
            "5.0.0",
            "--cutover",
            date,
        ],
        true,
    );
    assert!(
        set.status.success(),
        "{}",
        String::from_utf8_lossy(&set.stderr)
    );

    let report = |deployment: &Deployment| {
        let ran = deployment.cutover(&["report", "--to", "6.0.0"], true);
        assert!(
            ran.status.success(),
            "{}",
            String::from_utf8_lossy(&ran.stderr)
        );
        String::from_utf8_lossy(&ran.stdout).into_owned()
    };
    let first = report(&deployment);
    assert!(
        first.starts_with("cutover report: 0 of 0 providers not at 6.0.0\n"),
        "{first}"
    );
    assert!(
        first.contains(&format!("in force: 5.0.0 until {date}")),
        "{first}"
    );

    // An entry that doesn't say whether its change may be ignored: refused, and nothing set.
    let dir = std::env::temp_dir().join(format!("rutent-cutover-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("a directory");
    let silent = dir.join("CHANGELOG.md");
    std::fs::write(
        &silent,
        "# changelog\n\n## 6.0.0\n- A change that says nothing. (T-030-08)\n",
    )
    .expect("the changelog");
    let refused = deployment.cutover(
        &[
            "set",
            &silent.to_string_lossy(),
            "--to",
            "7.0.0",
            "--from",
            "6.0.0",
            "--cutover",
            date,
        ],
        true,
    );
    assert_eq!(refused.status.code(), Some(1));
    assert!(
        String::from_utf8_lossy(&refused.stderr).contains("Ignorable"),
        "{}",
        String::from_utf8_lossy(&refused.stderr)
    );
    let second = report(&deployment);
    assert!(!second.contains("in force: 6.0.0"), "nothing set: {second}");
    assert!(
        second.contains(&format!("in force: 5.0.0 until {date}")),
        "{second}"
    );
}
