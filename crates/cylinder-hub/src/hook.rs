//! The `on_pending` hook: one command of the owner's choosing per new pending request.

use std::process::Stdio;
use std::time::Duration;

use serde_json::Value;
use tokio::io::AsyncWriteExt;

const LIMIT: Duration = Duration::from_secs(30);

/// Runs `command` with `sh -c`, with `input` as one JSON object on its standard input. A failure is
/// logged and changes nothing.
pub fn run(command: &str, input: &Value) {
    let command = command.to_owned();
    let text = format!("{input}\n");
    tokio::spawn(async move {
        match tokio::time::timeout(LIMIT, call(&command, &text)).await {
            Ok(Ok(status)) if status.success() => {}
            Ok(Ok(status)) => eprintln!("cy-hub: the on-pending hook ended with {status}"),
            Ok(Err(e)) => eprintln!("cy-hub: the on-pending hook failed: {e}"),
            Err(_) => eprintln!("cy-hub: the on-pending hook took too long and was stopped"),
        }
    });
}

async fn call(command: &str, text: &str) -> std::io::Result<std::process::ExitStatus> {
    let mut child = tokio::process::Command::new("sh")
        .arg("-c")
        .arg(command)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .spawn()?;
    if let Some(mut stdin) = child.stdin.take() {
        // A hook that does not read its input is fine.
        let _ = stdin.write_all(text.as_bytes()).await;
    }
    child.wait().await
}
