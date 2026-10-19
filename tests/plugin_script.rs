//! The `deploy-box-ssh` script plugin sample (X-6), installed through the trust model, with a
//! fake `ssh` that records its arguments.

mod plugin_support;

use std::path::{Path, PathBuf};
use std::time::Duration;

use cylinder::kernel::Verdict;
use cylinder::plugins::Session;
use cylinder::plugins::trust::{self, OwnerConfig};
use plugin_support::{end, grant, kernel, options, repo, script};

fn fake_ssh(dir: &Path) -> PathBuf {
    std::fs::create_dir_all(dir).unwrap();
    script(
        dir,
        "ssh",
        r#"echo "$*" >> "$(dirname "$0")/ssh.log"
if [ "$3" = "fail-box" ] && [ "$5" = "open" ]; then echo "cannot reach fail-box" >&2; exit 7; fi
if [ "$5" = "open" ]; then echo "s-123"; fi"#,
    );
    dir.join("ssh")
}

async fn open(root: &Path, ssh: &Path) -> Session {
    let state = root.join("state");
    let config_dir = root.join("config");
    std::fs::create_dir_all(&config_dir).unwrap();
    std::fs::write(
        config_dir.join(trust::CONFIG_FILE),
        format!(
            "[plugins.deploy-box-ssh.config]\nssh = {:?}\n",
            ssh.display().to_string()
        ),
    )
    .unwrap();
    let journal = cylinder::state::open(&state).unwrap();
    let mut config = OwnerConfig::load(&config_dir).unwrap();
    let cand = trust::candidate(
        &repo().join("plugins/samples/deploy-box-ssh"),
        &config.publishers(),
        true,
    )
    .unwrap();
    trust::pin(
        &state,
        &mut config,
        &journal,
        &cand,
        "plugin.install",
        "auto",
        None,
    )
    .unwrap();
    let approved = cylinder::plugins::approvals::all(journal.store()).unwrap();
    let (plugins, problems) = trust::installed(&state, &config, &approved);
    assert_eq!(problems, Vec::new());
    let k = kernel(vec![("deploy-box:*", Verdict::Auto)]);
    Session::open(journal, &k, plugins, options(Duration::from_secs(20)), None)
        .await
        .unwrap()
}

fn log(ssh: &Path) -> String {
    std::fs::read_to_string(ssh.with_file_name("ssh.log")).unwrap_or_default()
}

#[tokio::test]
async fn deploy_box_ssh_issues_and_revokes() {
    let root = tempfile::tempdir().unwrap();
    let ssh = fake_ssh(&root.path().join("bin"));
    let s = open(root.path(), &ssh).await;
    let k = kernel(vec![("deploy-box:*", Verdict::Auto)]);
    let (fiber, leases) = grant(&s, &k, &["deploy-box:web-1#run"]).await.unwrap();
    assert_eq!(
        leases,
        vec![serde_json::json!({ "host": "web-1", "session": "s-123" })]
    );
    assert_eq!(
        log(&ssh),
        format!("-o BatchMode=yes web-1 cy-deploy-session open {fiber}\n")
    );
    end(&s, &fiber).await;
    assert!(
        log(&ssh).ends_with("-o BatchMode=yes web-1 cy-deploy-session close s-123\n"),
        "{}",
        log(&ssh)
    );
    s.close().await;
}

#[tokio::test]
async fn a_failing_issue_script_fails_the_grant_and_its_intent_is_compensated() {
    let root = tempfile::tempdir().unwrap();
    let ssh = fake_ssh(&root.path().join("bin"));
    let s = open(root.path(), &ssh).await;
    let k = kernel(vec![("deploy-box:*", Verdict::Auto)]);
    let err = grant(&s, &k, &["deploy-box:fail-box#run"])
        .await
        .unwrap_err();
    assert!(err.contains("script `./issue.sh`"), "{err}");
    assert!(err.contains("exit status 7"), "{err}");
    assert!(err.contains("cannot reach fail-box"), "{err}");
    // The rollback ran the revoke script without a handle: it closes the grant's sessions.
    assert!(
        log(&ssh).contains("-o BatchMode=yes fail-box cy-deploy-session close-all"),
        "{}",
        log(&ssh)
    );
    s.close().await;
}
