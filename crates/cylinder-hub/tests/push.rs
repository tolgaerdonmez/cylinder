//! The reserved push registration.
mod common;

use common::{World, code};

#[tokio::test]
async fn push_is_501() {
    let world = World::new().await;
    for method in ["PUT", "DELETE"] {
        let answer = world
            .call(&world.phone, method, "/v1/devices/self/push", vec![])
            .await;
        assert_eq!((answer.status, code(&answer)), (501, "push_unavailable"));
    }
}
