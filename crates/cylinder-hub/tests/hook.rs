//! The nudge hook.
mod common;

use std::time::Duration;

use common::{HOLD, World, held, undone};
use cylinder_approval::Verb;
use serde_json::Value;

#[tokio::test]
async fn the_hook_gets_no_agent_text() {
    let dir = tempfile::tempdir().unwrap();
    let out = dir.path().join("out");
    let command = format!("cat >> '{}'; exit 1", out.display());
    let world = World::with(|o| o.on_pending = Some(command)).await;
    let request = world.asked("devbox", "strong").await;
    world
        .sync("devbox", |b| b.requests.push(request.signed().clone()))
        .await;
    tokio::time::sleep(Duration::from_millis(800)).await;
    let text = std::fs::read_to_string(&out).unwrap();
    assert_eq!(text.lines().count(), 1, "once per request");
    let input: Value = serde_json::from_str(&text).unwrap();
    assert_eq!(input["id"], request.id.as_str());
    assert_eq!(input["title"], "github-worker on acme/lib");
    let link = format!("cylinder-approver://request/{}", request.id);
    assert_eq!(input["link"], link);
    for agent in ["AGENT-", "fix-123", "claude-code"] {
        assert!(!text.contains(agent), "{agent}");
    }
    assert_eq!(world.get("/v1/summary").await["pending"], 1);
}

/// The hook is where an alert for a new request starts. One that waits again is not a new one.
#[tokio::test]
async fn a_request_that_was_answered_and_taken_back_is_not_announced_again() {
    let dir = tempfile::tempdir().unwrap();
    let out = dir.path().join("out");
    let command = format!("cat >> '{}'", out.display());
    let world = World::with(|o| o.on_pending = Some(command)).await;
    let request = world.asked_holding("devbox", "strong").await;
    let decision = world.signed(&world.phone, &request, Verb::Approve, None);
    world
        .post(&world.phone, &request.id, decision.signed())
        .await;
    for report in [held(&world, &decision, HOLD), undone(&world, &decision)] {
        // A box hands an open request over in every call.
        world
            .sync("devbox", |b| {
                b.requests.push(request.signed().clone());
                b.resolutions.push(report);
            })
            .await;
    }
    assert_eq!(world.get("/v1/summary").await["pending"], 1);
    tokio::time::sleep(Duration::from_millis(800)).await;
    let text = std::fs::read_to_string(&out).unwrap();
    assert_eq!(text.lines().count(), 1, "{text}");
}
