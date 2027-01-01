use super::*;
use crate::services::{
    batch_toggle::{preferences, recorded::Request},
    snapshot_domains::ManagedSnapshotDomain,
};

#[test]
#[serial_test::serial]
fn prefs499_skill_reinstallation_and_clear_invalidate_old_preference() {
    let f = Fixture::new();
    let state = crate::store::AppState::new(f.db.clone());
    let id = f.install("demo");
    let selected =
        || preferences::selected(&f.db.assignment_preferences().unwrap(), true, &id, "codex");
    let configure = |enabled| {
        let request = Request {
            operation_id: uuid::Uuid::new_v4().to_string(),
            target_id: "skill.bulk".into(),
            operations: vec![operation(&id, SkillTargetId::Codex, enabled)],
            preconfigure_only: true,
        };
        let preview = request.preview(&state).unwrap();
        let receipt = request.execute(&state, &preview).unwrap();
        assert_eq!(receipt.confirmed_net_changed_count, 1);
        receipt.snapshot_id.unwrap()
    };
    configure(true);
    assert!(selected());
    assert!(f.db.delete_skill(&id).unwrap());
    assert_eq!(f.install("demo"), id);
    assert!(!selected());
    configure(true);
    let old_disable = configure(false);
    f.db.clear_skills().unwrap();
    assert_eq!(f.install("demo"), id);
    let domain = ManagedSnapshotDomain(&state);
    assert!(matches!(
        undo(&old_disable, false, None, &domain),
        Err(AppError::Config(code)) if code == "snapshot_unrestorable"
    ));
    assert!(!selected());
    assert!(!f.apps(&id).codex);
}

#[test]
#[serial_test::serial]
fn recovery499_mixed_observation_and_activation_is_read_only_and_checks_postimage() {
    use crate::services::{batch_toggle::recorded::lookup, change_snapshot::receipts::ItemState};
    use SkillTargetId::Codex;

    let f = Fixture::new();
    review_copy_mode();
    let state = crate::store::AppState::new(f.db.clone());
    let existing = Resource::resolve("observed", Some(Codex)).unwrap();
    write_skill(&existing, "Existing");
    let original = fs::read(existing.join("SKILL.md")).unwrap();
    let managed = f.install("managed");
    let ids = ["local:observed", managed.as_str()];
    let catalogue = SkillService::get_all_installed(&f.db).unwrap();
    let operations = ids
        .iter()
        .map(|&id| {
            let skill = catalogue.iter().find(|entry| entry.id == id).unwrap();
            let mut cell = operation(id, Codex, true);
            let mut expected = json!(skill);
            expected["sourceRevision"] =
                json!(SkillService::assignment_source_revision(skill).unwrap());
            cell.expected_identity = Some(expected);
            cell
        })
        .collect();
    let request = Request {
        operation_id: uuid::Uuid::new_v4().to_string(),
        target_id: "skill.bulk".into(),
        operations,
        preconfigure_only: false,
    };
    let ticket = request.preview(&state).unwrap();
    let receipt = request.execute(&state, &ticket).unwrap();
    assert_eq!(receipt.confirmed_net_changed_count, 1);
    assert_eq!(receipt.items[0].state, ItemState::Unchanged);
    assert_eq!(receipt.items[1].state, ItemState::Confirmed);
    assert!(f.apps(&managed).codex);
    assert!(f.db.get_installed_skill(ids[0]).unwrap().is_none());

    // Simulate a lost renderer result. Lookup has only the operation ID and
    // must resolve the unchanged item without adopting it or repeating work.
    let changes = || {
        f.db.conn
            .lock()
            .unwrap()
            .query_row("SELECT total_changes()", [], |row| row.get::<_, i64>(0))
            .unwrap()
    };
    let fresh = crate::store::AppState::new(f.db.clone());
    let writes = changes();
    let read = |resolve| lookup(&fresh, &request.operation_id, resolve);
    let recovered = read(true).unwrap().unwrap();
    assert_eq!(recovered["ids"], json!(ids));
    assert_eq!(recovered["receipt"], json!(receipt));
    assert_eq!(read(false).unwrap().unwrap(), json!(receipt));
    assert!(!recovered.to_string().contains("assignmentProof"));
    let records = crate::services::batch_toggle::recorded::pending(&fresh, "skill").unwrap();
    assert_eq!(records[0]["changedIndices"], json!([1]));
    assert_eq!(records[0]["missingCount"], 0);

    let installed = Resource::resolve("managed", Some(Codex))
        .unwrap()
        .join("SKILL.md");
    fs::write(&installed, "edited externally").unwrap();
    for resolve in [true, false] {
        if let Ok(Some(reply)) = read(resolve) {
            let result = reply.get("receipt").unwrap_or(&reply);
            assert_eq!(result["confirmedNetChangedCount"], 0);
            assert_ne!(result["state"], "confirmed");
            assert_ne!(result["items"][1]["state"], "confirmed");
        }
    }
    assert_eq!(fs::read(&installed).unwrap(), b"edited externally");
    assert_eq!(changes(), writes);
    assert_eq!(f.new_history().len(), 1);
    assert!(f.db.get_installed_skill(ids[0]).unwrap().is_none());
    assert!(!Resource::resolve("observed", None).unwrap().exists());
    assert_eq!(fs::read(existing.join("SKILL.md")).unwrap(), original);
}

#[test]
#[serial_test::serial]
fn recovery499_missing_observation_releases_only_the_conflicted_batch() {
    use crate::services::{
        batch_toggle::recorded::{acknowledge, pending},
        change_snapshot::receipts::lose_next_assignment_result,
    };
    use SkillTargetId::Codex;
    let f = Fixture::new();
    review_copy_mode();
    let state = crate::store::AppState::new(f.db.clone());
    let existing = Resource::resolve("observed", Some(Codex)).unwrap();
    write_skill(&existing, "Existing");
    let managed = f.install("managed");
    let ids = ["local:observed", managed.as_str()];
    let catalogue = SkillService::get_all_installed(&f.db).unwrap();
    let operations = ids
        .iter()
        .map(|&id| {
            let skill = catalogue.iter().find(|entry| entry.id == id).unwrap();
            let mut cell = operation(id, Codex, true);
            let mut expected = json!(skill);
            expected["sourceRevision"] =
                json!(SkillService::assignment_source_revision(skill).unwrap());
            cell.expected_identity = Some(expected);
            cell
        })
        .collect();
    let request = Request {
        operation_id: uuid::Uuid::new_v4().to_string(),
        target_id: "skill.bulk".into(),
        operations,
        preconfigure_only: false,
    };
    let ticket = request.preview(&state).unwrap();
    lose_next_assignment_result();
    assert!(request.execute(&state, &ticket).is_err());
    let reopened = crate::store::AppState::new(f.db.clone());
    assert_eq!(
        pending(&reopened, "skill").unwrap()[0]["state"],
        "confirmed"
    );
    fs::rename(
        &existing,
        existing.parent().unwrap().parent().unwrap().join("outside"),
    )
    .unwrap();
    let rows = pending(&reopened, "skill").unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0]["state"], "conflict");
    assert_eq!(rows[0]["missingCount"], 1);
    assert_eq!(rows[0]["changedIndices"], json!([]));
    assert_eq!(
        rows[0]["operations"],
        json!([{"id": managed,"target":"codex","enabled":true}])
    );
    assert_eq!(
        serde_json::json!(acknowledge(&reopened, &request.operation_id, None).unwrap()),
        rows[0]
    );
    assert_eq!(pending(&reopened, "skill").unwrap(), rows);
    let delivery = crate::services::batch_toggle::recorded::delivery_id(&rows[0]);
    acknowledge(&reopened, &request.operation_id, Some(&delivery)).unwrap();
    assert!(pending(&reopened, "skill").unwrap().is_empty());
    assert!(f.apps(&managed).codex);
    assert!(!existing.exists());
}

#[test]
#[serial_test::serial]
fn receipt508_pending_assignment_blocks_skill_toggle_and_reissued_preference() {
    let f = Fixture::new();
    let state = crate::store::AppState::new(f.db.clone());
    let id = f.install("waiting");
    let make = || Request {
        operation_id: uuid::Uuid::new_v4().to_string(),
        target_id: "skill.bulk".into(),
        operations: vec![operation(&id, SkillTargetId::Codex, true)],
        preconfigure_only: true,
    };
    let request = make();
    let ticket = request.preview(&state).unwrap();
    crate::services::change_snapshot::receipts::stop_after_reserving_assignment();
    assert!(request.execute(&state, &ticket).is_err());
    let reopened = crate::store::AppState::new(f.db.clone());
    let blocked = make().preview(&reopened).is_err();
    let legacy = SkillService::toggle_target(&f.db, &id, &SkillTargetId::Codex, true);
    assert!(
        blocked && legacy.is_err(),
        "preview blocked={blocked}, old entry blocked={}",
        legacy.is_err()
    );
    assert!(!f.apps(&id).codex);
}
