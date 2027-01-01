#![cfg(test)]
use super::*;
use crate::services::change_plan::{
    ChangeOperation, ChangePlanStatus, SecretCapabilityResult, CHANGE_PLAN_CONTRACT_VERSION,
};

fn record(now: i64) -> StoredChangePlan {
    StoredChangePlan {
        public: ChangePlan {
            request_header_preview: None,
            plan_id: "plan-1".into(),
            operation: ChangeOperation::CodexProviderSwitch,
            target_provider_id: "target".into(),
            target_provider_name: "Target".into(),
            plan_digest: "plan-digest".into(),
            baseline_digest: "baseline-digest".into(),
            db_baseline_provider_id: Some("db-current".into()),
            device_baseline_provider_id: Some("device-current".into()),
            secret_capability: SecretCapabilityResult::NoNewCredentialMaterial,
            created_at: now,
            expires_at: now + 900,
            status: ChangePlanStatus::Ready,
            adapter: descriptor_for_operation(ChangeOperation::CodexProviderSwitch),
            current_provider_code: "current_mixed".into(),
            target_provider_code: "existing_provider".into(),
            restart_expectation: RestartRequirement::Recommended,
            risks: vec![ChangePlanRisk {
                code: "local_configuration_write".into(),
                severity: "notice".into(),
            }],
            evidence_note: "usage_not_observed".into(),
        },
        target_definition_digest: "target-definition".into(),
        live_baseline_digest: "live-baseline".into(),
        target_projection_digest: "target-projection".into(),
        contract_digest: CHANGE_PLAN_CONTRACT_VERSION.into(),
    }
}

fn database() -> Database {
    let db = Database::memory().expect("database");
    db.create_change_plan_tables_for_tests().unwrap();
    db
}

fn receipt_record(
    db: &Database,
    plan_id: &str,
    operation: ChangeOperation,
    contract: &str,
) -> ChangeJobSnapshot {
    let mut plan = record(100);
    plan.public.plan_id = plan_id.into();
    plan.public.operation = operation;
    plan.contract_digest = contract.into();
    plan.public.adapter = descriptor_for_operation(operation);
    plan.public.plan_digest = approval_for(&plan.public);
    db.insert_change_plan(&plan).unwrap();
    db.admit_change_plan(
        plan_id,
        &plan.public.plan_digest,
        "baseline-digest",
        &format!("job-{plan_id}"),
        101,
    )
    .unwrap()
    .job
    .unwrap()
}

#[test]
fn receipt515_gui_recovery_does_not_advance_project_jobs() {
    use crate::services::change_plan::{
        palette, ChangeCancelCode, ChangePlanErrorCode, ChangePlanService,
    };
    let db = database();
    let id = uuid::Uuid::nil();
    let scope = palette::contract(id, id, id);
    let original = receipt_record(
        &db,
        "project-job",
        ChangeOperation::CodexProviderSwitch,
        &scope,
    );
    let state = crate::store::AppState::new(std::sync::Arc::new(db));
    let listed = ChangePlanService::list_recoverable_jobs_with_observer(&state, |_| {}).unwrap();
    assert!(listed.is_empty(), "GUI listed another scope");
    assert!(matches!(
        ChangePlanService::get_job(&state, &original.job_id),
        Err(ChangePlanErrorCode::JobNotFound)
    ));
    assert_eq!(
        ChangePlanService::cancel_job(&state, &original.job_id)
            .unwrap()
            .code,
        ChangeCancelCode::JobNotFound
    );
    let observed = state.db.palette_receipts(&scope).unwrap();
    assert_eq!(observed.len(), 1);
    assert_eq!(observed[0].revision, original.revision);
    assert_eq!(observed[0].events, original.events);
}

#[test]
fn receipt515_rejects_mismatched_approval_on_a_known_operation() {
    use crate::services::change_plan::ChangePlanService;
    let db = database();
    let op = ChangeOperation::CodexProviderSwitch;
    receipt_record(&db, "approval", op, CHANGE_PLAN_CONTRACT_VERSION);
    let state = crate::store::AppState::new(std::sync::Arc::new(db));
    let read = || {
        ChangePlanService::read_receipts(
            &state,
            ChangeReceiptQuery {
                operation: op,
                plan_id: Some("approval".into()),
                before_plan_id: None,
            },
        )
    };
    assert_eq!(read().unwrap().items.len(), 1);
    state
        .db
        .conn
        .lock()
        .unwrap()
        .execute(
            "UPDATE change_plans SET plan_digest='unrelated' WHERE plan_id='approval'",
            [],
        )
        .unwrap();
    assert!(read().is_err());
}

#[test]
fn receipt515_rejects_permuted_resource_rows_before_presentation() {
    use crate::services::change_plan::ChangePlanService;
    let db = database();
    let op = ChangeOperation::CodexProviderSwitch;
    let mut original = receipt_record(&db, "resources", op, CHANGE_PLAN_CONTRACT_VERSION);
    original.resources.swap(0, 1);
    db.conn
        .lock()
        .unwrap()
        .execute(
            "UPDATE change_jobs SET resources_json=?1 WHERE plan_id='resources'",
            params![serde_json::to_string(&original.resources).unwrap()],
        )
        .unwrap();
    let state = crate::store::AppState::new(std::sync::Arc::new(db));
    assert!(ChangePlanService::read_receipts(
        &state,
        ChangeReceiptQuery {
            operation: op,
            plan_id: Some("resources".into()),
            before_plan_id: None
        }
    )
    .is_err());
}

#[test]
fn receipt515_index_is_exact_ordered_and_never_crosses_the_command_palette() {
    use crate::services::change_plan::{ChangePlanService, ChangeReceiptQuery};
    let db = database();
    let gui = CHANGE_PLAN_CONTRACT_VERSION;
    let op = ChangeOperation::CodexProviderSwitch;
    for i in 0..12 {
        receipt_record(&db, &format!("item-{i}"), op, gui);
    }
    receipt_record(
        &db,
        "subscription",
        ChangeOperation::WorkbuddySubscriptionSave,
        gui,
    );
    receipt_record(&db, "palette", op, "palette-scoped-never-gui");
    let state = crate::store::AppState::new(std::sync::Arc::new(db));
    let read = |id: Option<&str>, cursor: Option<&str>| {
        ChangePlanService::read_receipts(
            &state,
            ChangeReceiptQuery {
                operation: op,
                plan_id: id.map(str::to_owned),
                before_plan_id: cursor.map(str::to_owned),
            },
        )
    };
    let page = read(None, None).unwrap();
    assert_eq!(page.items.len(), 10);
    assert_eq!(page.items[0].job.plan_id, "item-11");
    assert_eq!(page.next_before_plan_id.as_deref(), Some("item-2"));
    let next = read(None, page.next_before_plan_id.as_deref()).unwrap();
    assert_eq!(next.items.len(), 2);
    assert_eq!(next.items[1].job.plan_id, "item-0");
    assert_eq!(next.next_before_plan_id, None);
    let exact = read(Some("item-0"), None).unwrap();
    assert_eq!(exact.items.len(), 1);
    assert_eq!(exact.items[0].job.job_id, "job-item-0");
    assert!(read(Some("item-0"), Some("item-1")).is_err());
    assert!(read(Some("../../outside"), None).is_err());
    for not_here in ["subscription", "palette", "not-found"] {
        assert!(read(Some(not_here), None).unwrap().items.is_empty());
        assert!(read(None, Some(not_here)).is_err());
    }
    state
        .db
        .conn
        .lock()
        .unwrap()
        .execute(
            "UPDATE change_jobs SET target_provider_id='unrelated' WHERE plan_id='item-0'",
            [],
        )
        .unwrap();
    assert!(read(Some("item-0"), None).is_err());
}

#[test]
fn receipt515_completed_job_is_readable_in_a_new_process_on_read_only_database() {
    use crate::services::change_plan::{ChangePlanService, ChangeReceiptQuery};
    use std::{env, process::Command};
    const FLAG: &str = "FYAGENT_RECEIPT515_READONLY_DIR";
    const PREFIX: &str = "fyagent-receipt515-";
    let op = ChangeOperation::CodexProviderSwitch;
    if let Some(path) = env::var_os(FLAG) {
        let dir = std::path::PathBuf::from(path);
        assert_eq!(dir.parent(), Some(env::temp_dir().as_path()));
        assert!(dir
            .file_name()
            .unwrap()
            .to_str()
            .unwrap()
            .starts_with(PREFIX));
        let mut db = Database::memory().unwrap();
        let file = dir.join("receipt.db");
        let connection =
            rusqlite::Connection::open_with_flags(file, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
                .unwrap();
        db.conn = std::sync::Mutex::new(connection);
        let state = crate::store::AppState::new(std::sync::Arc::new(db));
        assert!(state.db.list_recoverable_change_jobs().unwrap().is_empty());
        for id in [None, Some("original".to_owned())] {
            let response = ChangePlanService::read_receipts(
                &state,
                ChangeReceiptQuery {
                    operation: op,
                    plan_id: id,
                    before_plan_id: None,
                },
            )
            .unwrap();
            assert_eq!(response.items.len(), 1);
            let row = &response.items[0].job;
            assert_eq!(row.idempotency_key, "original");
            assert_eq!(row.job_id, "job-original");
            assert_eq!(row.status, ChangeJobStatus::Succeeded);
            assert_eq!(row.events.len(), 2);
        }
        std::fs::write(dir.join("read-complete"), b"yes").unwrap();
        return;
    }
    let temp = tempfile::Builder::new().prefix(PREFIX).tempdir().unwrap();
    let dir = temp.path();
    let file = dir.join("receipt.db");
    let mut db = Database::memory().unwrap();
    db.conn = std::sync::Mutex::new(rusqlite::Connection::open(&file).unwrap());
    db.create_change_plan_tables_for_tests().unwrap();
    let mut job = receipt_record(&db, "original", op, CHANGE_PLAN_CONTRACT_VERSION);
    job.status = ChangeJobStatus::Succeeded;
    job.result_code = ChangeResultCode::Applied;
    job.revision += 1;
    job.event_seq += 1;
    let event = ChangeJobEvent {
        sequence: job.event_seq,
        phase: ChangeStepKind::Finalize,
        reason_code: "completed".into(),
        created_at: 102,
    };
    db.save_change_job(&job, &event).unwrap();
    drop(db);
    let bytes = std::fs::read(&file).unwrap();
    let full = concat!(
        module_path!(),
        "::receipt515_completed_job_is_readable_in_a_new_process_on_read_only_database"
    );
    let name = full.split_once("::").unwrap().1;
    let result = Command::new(env::current_exe().unwrap())
        .args(["--exact", name, "--test-threads=1"])
        .current_dir(dir)
        .env("FYAGENT_TEST_HOME", dir)
        .env("HOME", dir)
        .env("USERPROFILE", dir)
        .env(FLAG, dir)
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "{}\n{}",
        String::from_utf8_lossy(&result.stdout),
        String::from_utf8_lossy(&result.stderr)
    );
    assert_eq!(std::fs::read(dir.join("read-complete")).unwrap(), b"yes");
    assert_eq!(bytes, std::fs::read(file).unwrap());
}

#[test]
fn admission_is_atomic_replay_resistant_and_keeps_separate_baselines() {
    let db = database();
    db.insert_change_plan(&record(100)).unwrap();
    let stored = db.get_stored_change_plan("plan-1").unwrap().unwrap();
    assert_eq!(
        stored.public.db_baseline_provider_id.as_deref(),
        Some("db-current")
    );
    assert_eq!(
        stored.public.device_baseline_provider_id.as_deref(),
        Some("device-current")
    );
    let admitted = db
        .admit_change_plan("plan-1", "plan-digest", "baseline-digest", "job-1", 101)
        .unwrap();
    assert_eq!(admitted.kind, ChangeApplyOutcomeKind::Admitted);
    let replay = db
        .admit_change_plan("plan-1", "plan-digest", "baseline-digest", "job-2", 102)
        .unwrap();
    assert_eq!(replay.error_code, Some(ChangePlanErrorCode::Consumed));
    assert!(db.get_change_job("job-2").unwrap().is_none());
    let job = db.get_change_job("job-1").unwrap().unwrap();
    assert_eq!(job.events.len(), 1);
    assert_eq!(job.events[0].sequence, 1);
}

#[test]
fn rejected_admissions_create_no_job_or_event() {
    for (digest, baseline, now, secret, expected) in [
        (
            "wrong",
            "baseline-digest",
            101,
            "no_new_credential_material",
            ChangePlanErrorCode::InvalidDigest,
        ),
        (
            "plan-digest",
            "drifted",
            101,
            "no_new_credential_material",
            ChangePlanErrorCode::Stale,
        ),
        (
            "plan-digest",
            "baseline-digest",
            1000,
            "no_new_credential_material",
            ChangePlanErrorCode::Expired,
        ),
        (
            "plan-digest",
            "baseline-digest",
            101,
            "secret_dependency_unavailable",
            ChangePlanErrorCode::SecretDependencyUnavailable,
        ),
    ] {
        let db = database();
        db.insert_change_plan(&record(100)).unwrap();
        db.conn
            .lock()
            .unwrap()
            .execute(
                "UPDATE change_plans SET secret_capability=?1 WHERE plan_id='plan-1'",
                [secret],
            )
            .unwrap();
        let outcome = db
            .admit_change_plan("plan-1", digest, baseline, "rejected", now)
            .unwrap();
        assert_eq!(outcome.error_code, Some(expected));
        assert!(db.get_change_job("rejected").unwrap().is_none());
        let event_count: i64 = db
            .conn
            .lock()
            .unwrap()
            .query_row("SELECT COUNT(*) FROM change_job_events", [], |row| {
                row.get(0)
            })
            .unwrap();
        assert_eq!(event_count, 0);
    }
}

#[test]
fn legacy_v1_steps_and_events_normalize_without_schema_migration() {
    let db = database();
    db.insert_change_plan(&record(100)).unwrap();
    db.conn
            .lock()
            .unwrap()
            .execute_batch(
                r#"
                UPDATE change_plans
                   SET status='consumed', consumed_at=101
                 WHERE plan_id='plan-1';
                INSERT INTO change_jobs (
                    job_id, plan_id, target_provider_id, revision, event_seq, status,
                    result_code, steps_json, resources_json, restart_requirement,
                    usage_evidence, recovery_state, diagnostic_code, live_config_changed,
                    created_at, updated_at
                ) VALUES (
                    'legacy-job', 'plan-1', 'target', 3, 3, 'running', 'running',
                    '[{"kind":"precheck","status":"succeeded","code":"ok"},{"kind":"apply","status":"running","code":"writer_started"},{"kind":"readback","status":"pending","code":"pending"},{"kind":"reconcile","status":"pending","code":"pending"}]',
                    '[{"kind":"provider_db_current","status":"pending","code":"pending"},{"kind":"device_current","status":"pending","code":"pending"},{"kind":"target_definition","status":"pending","code":"pending"},{"kind":"codex_live_projection","status":"pending","code":"pending"}]',
                    'unknown', 'not_observed', 'not_needed', NULL, 0, 101, 103
                );
                INSERT INTO change_job_events (job_id, event_seq, phase, reason_code, created_at)
                VALUES
                    ('legacy-job', 1, 'precheck', 'planned', 101),
                    ('legacy-job', 2, 'apply', 'writer_started', 102),
                    ('legacy-job', 3, 'reconcile', 'legacy_reconcile', 103);
                "#,
            )
            .unwrap();

    let job = db.get_change_job("legacy-job").unwrap().unwrap();
    assert_eq!(
        job.steps.iter().map(|step| step.kind).collect::<Vec<_>>(),
        vec![
            ChangeStepKind::Precheck,
            ChangeStepKind::Snapshot,
            ChangeStepKind::ManagedWrite,
            ChangeStepKind::Readback,
            ChangeStepKind::Finalize,
        ]
    );
    assert_eq!(
        job.steps
            .iter()
            .find(|step| step.kind == ChangeStepKind::Snapshot)
            .unwrap()
            .code,
        "legacy_not_recorded"
    );
    assert_eq!(
        job.events
            .iter()
            .map(|event| event.phase)
            .collect::<Vec<_>>(),
        vec![
            ChangeStepKind::Precheck,
            ChangeStepKind::ManagedWrite,
            ChangeStepKind::Finalize,
        ]
    );

    let raw_steps: String = db
        .conn
        .lock()
        .unwrap()
        .query_row(
            "SELECT steps_json FROM change_jobs WHERE job_id='legacy-job'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert!(raw_steps.contains("\"apply\""));
    assert!(raw_steps.contains("\"reconcile\""));
}
