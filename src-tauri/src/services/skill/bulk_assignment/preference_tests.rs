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
    assert_eq!(
        undo(&old_disable, false, None, &domain).unwrap().status,
        "conflict"
    );
    assert!(!selected());
    assert!(!f.apps(&id).codex);
}
