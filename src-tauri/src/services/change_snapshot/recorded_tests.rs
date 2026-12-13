use super::*;

fn recorded() -> WriteRequest {
    WriteRequest {
        operation_id: uuid::Uuid::new_v4().to_string(),
        request_digest: "a".repeat(64),
        target_id: "mcp.bulk".into(),
        expected_revision: "synthetic-revision".into(),
        preview_id: uuid::Uuid::new_v4().to_string(),
    }
}

#[test]
#[serial_test::serial]
fn restart_lookup_recovers_only_the_bound_closed_result() {
    let write = recorded();
    let snapshot = uuid::Uuid::new_v4().to_string();
    assert!(lookup_operation(&write.operation_id).unwrap().is_none());
    let input = ["synthetic-private-credential", "untouched"];
    let reply = execute_recorded(&write, "mcp.bulk", &input, || {
        let pending = lookup_operation(&write.operation_id).unwrap().unwrap();
        assert_eq!(pending.pending_verification_count, 2);
        assert!(pending.items.iter().all(|item| !item.committed));
        Ok(OperationResult {
            snapshot_id: Some(snapshot.clone()),
            items: vec![
                OperationItem {
                    index: 0,
                    state: ItemState::Confirmed,
                    committed: true,
                    snapshot_id: Some(snapshot.clone()),
                },
                OperationItem {
                    index: 1,
                    state: ItemState::Unchanged,
                    committed: false,
                    snapshot_id: None,
                },
            ],
        })
    })
    .unwrap();
    assert_eq!(reply.confirmed_net_changed_count, 1);
    assert_eq!(reply.submitted_count, 2);
    assert_eq!(reply.state, ItemState::Confirmed);
    assert_eq!(reply.snapshot_id.as_deref(), Some(snapshot.as_str()));
    // Reopen through the read-only service. This path never uses the in-process cache.
    let readback = lookup_operation(&write.operation_id).unwrap().unwrap();
    assert_eq!(reply, readback);
    assert_eq!(
        execute_recorded(&write, "mcp.bulk", &input, || panic!(
            "must not write again"
        ))
        .unwrap(),
        reply
    );
    assert_eq!(
        execute_recorded(&write, "mcp.bulk", &["different"], || panic!(
            "must not write again"
        ))
        .unwrap_err()
        .reason,
        "operation_conflict"
    );
    let encoded = serde_json::to_string(&readback).unwrap();
    assert!(encoded.contains("\"confirmedNetChangedCount\":1"));
    assert!(!encoded.contains("synthetic-private-credential"));
    let data = std::fs::read(super::super::storage::directory().join("history.sqlite3")).unwrap();
    for marker in [
        input[0],
        &write.operation_id,
        &write.preview_id,
        &write.expected_revision,
    ] {
        assert!(!data
            .windows(marker.len())
            .any(|window| window == marker.as_bytes()));
    }
}

#[test]
#[serial_test::serial]
fn interruption_and_invalid_indices_never_release_a_second_attempt() {
    for panic in [false, true] {
        let write = recorded();
        let attempt = execute_recorded(&write, "mcp.bulk", &[1u8], || {
            if panic {
                panic!("synthetic disconnect")
            }
            Ok(OperationResult {
                snapshot_id: None,
                items: vec![OperationItem {
                    index: 1,
                    state: ItemState::Failed,
                    committed: false,
                    snapshot_id: None,
                }],
            })
        });
        assert!(attempt.is_err());
        let readback = lookup_operation(&write.operation_id).unwrap().unwrap();
        assert_eq!(readback.state, ItemState::PendingVerification);
        assert_eq!(
            execute_recorded(&write, "mcp.bulk", &[1u8], || panic!("must not retry")).unwrap(),
            readback
        );
    }
}
