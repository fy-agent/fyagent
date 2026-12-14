use super::*;
use serde_json::json;

const NOW: i64 = 1_880_000_000_123;
const TOML: &str = "model='fixture'\nmodel_provider='fixture-id'\n[model_providers.fixture-id]\nbase_url='https://fixture.invalid'\nwire_api='responses'\n";
const JSONC: &str = r#"{
    // unowned content and a private value must stay local
    "plugin": ["extra"],
    "provider": {"fixture-id":{"options":{"baseURL":"https://fixture.invalid","apiKey":"fixture-secret"},"models":{"m":{}}}},
}"#;

fn db_with_provider(app: &str, config: Value) -> Database {
    let db = Database::memory().unwrap();
    let provider = Provider::with_id("fixture-id".into(), "fixture-user".into(), config, None);
    db.save_provider_record(app, &provider).unwrap();
    if app == "codex" {
        db.set_current_provider(app, &provider.id).unwrap();
    }
    db
}

fn check(db: &Database, agent: AgentCatalogId, text: &str) -> StateDiagnostics {
    inspect(
        db,
        agent,
        NOW,
        || Ok(None),
        || Ok(Some(text.as_bytes().to_vec())),
    )
}

#[test]
fn stale_binding_never_triggers_repair() {
    let db = db_with_provider("codex", json!({"config": TOML}));
    let result = inspect(
        &db,
        AgentCatalogId::Codex,
        NOW,
        || Ok(Some("orphan".into())),
        || Ok(Some(TOML.as_bytes().to_vec())),
    );
    assert_eq!(result.database.evidence, Evidence::BindingMissing);
    assert_eq!(result.configuration.evidence, Evidence::SyntaxOnly);
    assert_eq!(
        db.get_current_provider("codex").unwrap().as_deref(),
        Some("fixture-id")
    );
}

#[test]
fn no_history_write_or_process_probe() {
    let db = db_with_provider("codex", json!({"config": TOML, "credentialRef": "missing"}));
    let result = check(
        &db,
        AgentCatalogId::Codex,
        &format!("{TOML}\n[mcp_servers.other]\ncommand='fixture-secret'"),
    );
    assert_eq!(result.database.status, Status::Normal);
    assert_eq!(result.configuration.evidence, Evidence::FieldsMatch);
    assert_eq!(result.credentials.evidence, Evidence::CredentialMissing);
    assert_eq!(result.adoption.evidence, Evidence::NoAdoptionProof);
    assert_eq!(result.adoption.status, Status::Unknown);
    let wire = serde_json::to_value(result).unwrap();
    assert_eq!(wire["agentId"], "codex");
    assert_eq!(wire["credentials"]["status"], "error");
    assert_eq!(wire["configuration"]["checkedAtMs"], NOW);
    assert!(!wire.to_string().contains("fixture"));
}

#[test]
fn codex_separates_drift_missing_invalid_and_unreadable_files() {
    let db = db_with_provider("codex", json!({"config": TOML}));
    for (from, to) in [
        ("fixture.invalid", "new.invalid"),
        ("'fixture'", "'other'"),
        ("responses", "chat"),
    ] {
        let report = check(&db, AgentCatalogId::Codex, &TOML.replace(from, to));
        assert_eq!(report.configuration.status, Status::Drift);
        assert_eq!(report.database.status, Status::Normal);
    }
    for (bytes, status, evidence) in [
        (Ok(None), Status::Drift, Evidence::FileMissing),
        (Ok(Some(vec![0xff])), Status::Error, Evidence::InvalidFile),
        (
            Ok(Some(b"model=[".to_vec())),
            Status::Error,
            Evidence::InvalidFile,
        ),
        (Err(()), Status::Unknown, Evidence::ReadFailed),
    ] {
        let result = inspect(&db, AgentCatalogId::Codex, NOW, || Ok(None), || bytes);
        assert_eq!(
            (result.configuration.status, result.configuration.evidence),
            (status, evidence)
        );
    }
}

#[test]
fn opencode_checks_managed_legacy_and_native_routes_without_disclosing_contents() {
    let db = db_with_provider(
        "opencode",
        json!({"options":{"baseURL":"https://fixture.invalid"},"models":{"m":{}}}),
    );
    let result = check(&db, AgentCatalogId::OpenCode, JSONC);
    assert_eq!(result.configuration.evidence, Evidence::FieldsMatch);
    assert!(!serde_json::to_string(&result).unwrap().contains("fixture"));
    for changed in [
        JSONC.replace("fixture.invalid", "other.invalid"),
        JSONC.replace("\"m\"", "\"other\""),
        "{}".into(),
    ] {
        assert_eq!(
            check(&db, AgentCatalogId::OpenCode, &changed)
                .configuration
                .evidence,
            Evidence::FieldsChanged
        );
    }
    for invalid in ["[", "[]", r#"{"provider": []}"#] {
        assert_eq!(
            check(&db, AgentCatalogId::OpenCode, invalid)
                .configuration
                .evidence,
            Evidence::InvalidFile
        );
    }
    let native = json!({"providers":{"fixture-id":{"package":"fixture-package","models":{"m":{"name":"M"}}}}});
    let db = db_with_provider("opencode", native.clone());
    assert_eq!(
        check(&db, AgentCatalogId::OpenCode, &native.to_string())
            .configuration
            .evidence,
        Evidence::FieldsMatch
    );
    assert_eq!(
        check(&db, AgentCatalogId::OpenCode, JSONC)
            .configuration
            .evidence,
        Evidence::FieldsChanged
    );
}

#[test]
fn missing_database_evidence_does_not_mask_file_errors_or_create_drift() {
    let db = Database::memory().unwrap();
    let missing = inspect(&db, AgentCatalogId::Codex, NOW, || Ok(None), || Ok(None));
    assert_eq!(missing.database.evidence, Evidence::NoManagedSource);
    assert_eq!(missing.configuration.status, Status::Unknown);
    let broken = inspect(
        &db,
        AgentCatalogId::Codex,
        NOW,
        || Err(()),
        || Ok(Some(b"[".to_vec())),
    );
    assert_eq!(broken.database.evidence, Evidence::ReadFailed);
    assert_eq!(broken.configuration.evidence, Evidence::InvalidFile);
}

#[test]
fn simultaneous_selection_change_cannot_validate_an_old_file() {
    let db = db_with_provider("codex", json!({"config": TOML}));
    let reads = std::cell::Cell::new(0);
    let report = inspect(
        &db,
        AgentCatalogId::Codex,
        NOW,
        || {
            let n = reads.get();
            reads.set(n + 1);
            Ok((n > 0).then(|| "other".into()))
        },
        || Ok(Some(TOML.as_bytes().to_vec())),
    );
    assert_eq!(report.configuration.evidence, Evidence::StateChanged);
    assert_eq!(report.database.status, Status::Unknown);
}

#[test]
fn unsupported_target_is_not_probed() {
    let db = Database::memory().unwrap();
    let report = inspect(&db, AgentCatalogId::Omp, NOW, || panic!(), || panic!());
    for layer in [
        report.database,
        report.configuration,
        report.credentials,
        report.adoption,
    ] {
        assert_eq!(layer.evidence, Evidence::UnsupportedTarget);
        assert_eq!(layer.status, Status::Unknown);
    }
}

#[test]
fn only_positive_evidence_can_indicate_a_lock_expiry_or_pending_restart() {
    assert_eq!(local_evidence(Some(true)), Evidence::VaultLocked);
    for locked in [None, Some(false)] {
        assert_eq!(local_evidence(locked), Evidence::MetadataUnavailable);
    }
    let seconds = NOW / 1000;
    assert_eq!(
        auth_evidence(CredentialStatus::Ready, Some(seconds), NOW),
        Evidence::CredentialExpired
    );
    assert_eq!(
        auth_evidence(CredentialStatus::Ready, Some(seconds + 1), NOW),
        Evidence::MetadataUnavailable
    );
    assert_eq!(
        auth_evidence(CredentialStatus::Revoked, Some(seconds), NOW),
        Evidence::CredentialRevoked
    );
    assert_eq!(
        auth_evidence(CredentialStatus::SecretMissing, None, NOW),
        Evidence::CredentialMissing
    );
    assert_eq!(
        adoption_evidence(ConnectionStatus::Connected, false),
        Evidence::NoAdoptionProof
    );
    assert_eq!(
        adoption_evidence(ConnectionStatus::Disconnected, true),
        Evidence::NoAdoptionProof
    );
    assert_eq!(
        adoption_evidence(ConnectionStatus::Connected, true),
        Evidence::PendingReload
    );
    assert_eq!(
        adoption_evidence(ConnectionStatus::PendingRestart, false),
        Evidence::PendingReload
    );
}

#[test]
fn pending_restart_is_scoped_to_the_target_and_diagnosis_performs_no_sql_writes() {
    use crate::services::managed_auth::{ConnectionRecord, ManagedAuthRequestMode};
    let db = db_with_provider("codex", json!({"config": TOML}));
    db.managed_auth_upsert_connection(&ConnectionRecord {
        connection_id: "fixture-connection".into(),
        consumer: ManagedAuthConsumer::Codex,
        target_id: "fixture-target".into(),
        provider_slot: "fixture-slot".into(),
        credential_id: None,
        desired_revision: "fixture-new".into(),
        observed_revision: Some("fixture-old".into()),
        status: ConnectionStatus::PendingRestart,
        request_mode: ManagedAuthRequestMode::ThirdPartyApi,
        request_provider_label: Some("fixture-label".into()),
        official_session_preserved: None,
        pending_restart: true,
        created_at: 1,
        updated_at: 2,
    })
    .unwrap();
    let changes = || -> i64 {
        db.conn
            .lock()
            .unwrap()
            .query_row("SELECT total_changes()", [], |r| r.get(0))
            .unwrap()
    };
    let before = changes();
    let report = check(&db, AgentCatalogId::Codex, TOML);
    assert_eq!(report.adoption.evidence, Evidence::PendingReload);
    assert_eq!(report.adoption.status, Status::Unknown);
    assert_eq!(report.configuration.status, Status::Normal);
    assert!(!serde_json::to_string(&report).unwrap().contains("fixture"));
    assert_eq!(
        check(&db, AgentCatalogId::OpenCode, JSONC)
            .adoption
            .evidence,
        Evidence::NoAdoptionProof
    );
    assert_eq!(changes(), before);
}

#[test]
fn non_managed_opencode_sources_do_not_imply_an_expected_file() {
    let db = Database::memory().unwrap();
    let mut p = Provider::with_id(
        "fixture-id".into(),
        "fixture".into(),
        json!({"npm":"fixture"}),
        None,
    );
    p.meta
        .get_or_insert_with(Default::default)
        .live_config_managed = Some(false);
    db.save_provider_record("opencode", &p).unwrap();
    let report = inspect(&db, AgentCatalogId::OpenCode, NOW, || panic!(), || Ok(None));
    assert_eq!(report.database.evidence, Evidence::NoManagedSource);
    assert_eq!(report.configuration.status, Status::Unknown);
    assert_eq!(report.credentials.status, Status::NotApplicable);
}

#[test]
fn invalid_record_does_not_turn_a_valid_file_into_a_drift_claim() {
    let db = db_with_provider("codex", json!({"config":"[broken"}));
    let report = check(&db, AgentCatalogId::Codex, TOML);
    assert_eq!(report.database.evidence, Evidence::InvalidRecord);
    assert_eq!(report.configuration.evidence, Evidence::SyntaxOnly);
}

#[test]
fn a_database_row_without_a_projected_route_is_not_proof_of_a_missing_file() {
    let db = db_with_provider("codex", json!({"auth":{}}));
    let report = inspect(&db, AgentCatalogId::Codex, NOW, || Ok(None), || Ok(None));
    assert_eq!(report.configuration.status, Status::Unknown);
    assert_eq!(report.configuration.evidence, Evidence::FileMissing);
}

#[test]
fn malformed_managed_legacy_options_are_not_valid_provider_fields() {
    let db = db_with_provider("opencode", json!({"npm":"fixture"}));
    let invalid = r#"{"provider":{"fixture-id":{"npm":"fixture","options":[]}}}"#;
    assert_eq!(
        check(&db, AgentCatalogId::OpenCode, invalid)
            .configuration
            .evidence,
        Evidence::InvalidFile
    );
}
#[test]
fn opencode_v2_alias_requires_the_same_actual_model_and_enabled_state() {
    let native = json!({"providers":{"fixture-id":{"package":"fixture-package","models":{"m":{"name":"M","modelID":"first","disabled":false}}}}});
    let db = db_with_provider("opencode", native.clone());
    assert_eq!(
        check(&db, AgentCatalogId::OpenCode, &native.to_string())
            .configuration
            .evidence,
        Evidence::FieldsMatch
    );
    for (field, value) in [
        ("modelID", json!("changed")),
        ("disabled", json!(true)),
        ("package", json!("other")),
    ] {
        let mut edited = native.clone();
        edited["providers"]["fixture-id"]["models"]["m"][field] = value;
        assert_eq!(
            check(&db, AgentCatalogId::OpenCode, &edited.to_string())
                .configuration
                .evidence,
            Evidence::FieldsChanged
        );
    }
}

#[test]
fn diagnostic515_revision_binds_the_file_and_source_even_when_all_four_statuses_match() {
    let db = db_with_provider("codex", json!({"config":TOML}));
    let inspect_at = |now, body: &str| {
        serde_json::to_value(inspect(
            &db,
            AgentCatalogId::Codex,
            now,
            || Ok(None),
            || Ok(Some(body.as_bytes().to_vec())),
        ))
        .unwrap()
    };
    let a = inspect_at(NOW, TOML);
    let b = inspect_at(NOW + 1200, TOML);
    let c = inspect_at(NOW + 1200, &format!("{TOML}\n# local-only-fixture"));
    assert_eq!(a["configuration"]["status"], c["configuration"]["status"]);
    assert_eq!(a["evidenceRevision"].as_str().map(str::len), Some(64));
    assert_eq!(a["evidenceRevision"], b["evidenceRevision"]);
    assert_ne!(b["evidenceRevision"], c["evidenceRevision"]);
    assert!(!c.to_string().contains("local-only-fixture"));
}
#[test]
fn diagnostic515_missing_selection_change_still_invalidates_previous_evidence() {
    let db = Database::memory().unwrap();
    let get = |id: &str| {
        inspect(
            &db,
            AgentCatalogId::Codex,
            NOW,
            || Ok(Some(id.to_string())),
            || Ok(None),
        )
    };
    let a = get("missing-A");
    let b = get("missing-B");
    assert_eq!(a.database.evidence, Evidence::BindingMissing);
    assert_ne!(a.evidence_revision, b.evidence_revision);
}
