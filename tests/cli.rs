use assert_cmd::Command;

#[test]
fn version_prints_package_version() {
    Command::cargo_bin("cy")
        .unwrap()
        .arg("--version")
        .assert()
        .success()
        .stdout(format!("cy {}\n", env!("CARGO_PKG_VERSION")));
}

#[test]
fn help_succeeds() {
    Command::cargo_bin("cy")
        .unwrap()
        .arg("--help")
        .assert()
        .success();
}
