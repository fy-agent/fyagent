#![cfg(test)]
use super::super::stack_ops::{codex_publishes_stack_models, codex_stack_notice};
use super::*;

fn stack_read_fixture() -> (AppState, StackState) {
    let state = AppState::new(Arc::new(Database::memory().unwrap()));
    let route = codex_native("route", "https://route.example/v1", "", None);
    let member = codex_native("member", "https://member.example/v1", "", None);
    state.db.save_provider("codex", &route).unwrap();
    state.db.save_provider("codex", &member).unwrap();
    let mut stack = StackState {
        enabled: true,
        ..Default::default()
    };
    stack::allocate_key(&mut stack, &member);
    stack.members.push(member.id);
    state::update(&DeviceStore::for_device(), |live| {
        let app = live.apps.entry("codex".into()).or_default();
        app.set_mode_state(ModeState {
            mode: Some(Mode::Proxy),
            attached: true,
            proxy_route: Some("route".into()),
            ..Default::default()
        });
        app.stack = stack.clone();
    })
    .unwrap();
    (state, stack)
}

#[tokio::test]
#[serial]
async fn stack_route_read_errors_are_propagated() {
    let _home = Home::new();
    let (state, _) = stack_read_fixture();
    // Leave the member query valid, so stack_views must fail on the route read.
    state
        .db
        .conn
        .lock()
        .unwrap()
        .execute(
            "UPDATE providers SET name = x'ff' WHERE id = 'route' AND app_type = 'codex'",
            [],
        )
        .unwrap();
    let stack = settled_stack(&AppType::Codex).unwrap();
    let error = attached_route(&state, &AppType::Codex).unwrap_err();
    assert_eq!(codex_stack_notice(&state, &stack).unwrap_err(), error);
    assert_eq!(
        codex_publishes_stack_models(&state, &stack).unwrap_err(),
        error
    );
    assert_eq!(stack_views(&state, &AppType::Codex).unwrap_err(), error);
    assert_eq!(
        stack_view_with_clients(&state, &AppType::Codex)
            .await
            .unwrap_err(),
        error
    );
}

#[tokio::test]
#[serial]
async fn stack_published_member_read_errors_are_propagated() {
    let _home = Home::new();
    let (state, stack) = stack_read_fixture();
    state
        .db
        .conn
        .lock()
        .unwrap()
        .execute(
            "UPDATE providers SET name = x'ff' WHERE id = 'member' AND app_type = 'codex'",
            [],
        )
        .unwrap();
    assert!(attached_route(&state, &AppType::Codex).unwrap().is_some());
    let error = stack::published_members(&state.db, &AppType::Codex, &stack, Some("route"))
        .unwrap_err()
        .to_string();
    assert_eq!(codex_stack_notice(&state, &stack).unwrap_err(), error);
    assert_eq!(
        codex_publishes_stack_models(&state, &stack).unwrap_err(),
        error
    );
    assert_eq!(stack_views(&state, &AppType::Codex).unwrap_err(), error);
    assert_eq!(
        stack_view_with_clients(&state, &AppType::Codex)
            .await
            .unwrap_err(),
        error
    );
}

#[test]
#[serial]
fn stack_reads_keep_normal_members_and_catalog_notice() {
    let _home = Home::new();
    let (state, stack) = stack_read_fixture();
    let route = codex_native(
        "route",
        "https://route.example/v1",
        "model_catalog_json = \"/tmp/user-models.json\"\n",
        None,
    );
    state.db.save_provider("codex", &route).unwrap();
    assert!(codex_publishes_stack_models(&state, &stack).unwrap());
    let view = stack_views(&state, &AppType::Codex).unwrap();
    assert!(view.active);
    assert_eq!(view.notice, Some("routeOwnsCatalog"));
    assert_eq!(view.members.len(), 1);
    assert_eq!(view.members[0].provider_id, "member");
    assert!(!view.members[0].model_ids.is_empty());

    state::update(&DeviceStore::for_device(), |live| {
        live.apps.get_mut("codex").unwrap().attached = false;
    })
    .unwrap();
    assert_eq!(codex_stack_notice(&state, &stack).unwrap(), None);
    assert!(!codex_publishes_stack_models(&state, &stack).unwrap());
}
