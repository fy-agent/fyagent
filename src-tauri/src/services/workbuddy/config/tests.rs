#![cfg(test)]
use super::*;
use crate::services::workbuddy::types::{SaveWorkBuddyModelsOutcome, WorkBuddyConfigFormat};
use sha2::Digest;

#[test]
fn backup_and_history_failures_keep_their_stage_without_exposing_native_details() {
    let backup = backup_failure(io::Error::new(io::ErrorKind::StorageFull, "private detail"));
    let snapshot = history_failure(
        crate::error::AppError::Database("private detail".into()),
        Stage::Snapshot,
        Outcome::Unknown,
    );
    assert_eq!(backup.to_dto(), snapshot.to_dto());
    assert_eq!(
        backup.into_save_receipt(),
        TargetReceipt::failure(
            "workbuddy",
            Stage::Backup,
            "storage_full",
            Outcome::NotWritten
        )
    );
    assert_eq!(
        snapshot.into_save_receipt(),
        TargetReceipt::failure(
            "workbuddy",
            Stage::Snapshot,
            "snapshot_failed",
            Outcome::Unknown
        )
    );
}

#[test]
fn overwrite_capabilities_exceed_the_required_random_entropy_floor() {
    let first = new_opaque_capability_token();
    let second = new_opaque_capability_token();

    assert_eq!(first.len(), 64);
    assert_eq!(second.len(), 64);
    assert_ne!(first, second);
}

#[cfg(target_os = "macos")]
#[test]
fn failed_publication_restores_only_its_own_preimage() {
    let temp = tempfile::TempDir::new().unwrap();
    let paths = paths(&temp);
    let original = br#"{"models":[{"id":"original"}]}"#;
    write_models(&paths, std::str::from_utf8(original).unwrap());
    fs::write(&paths.backup, b"unrelated old backup").unwrap();
    PRIMARY_WRITE_FAULT.with(|slot| *slot.borrow_mut() = Some(PrimaryWriteFault::AfterPublish));
    assert!(write_primary_with_recovery(&paths, Some(original), b"new publication").is_err());
    assert_eq!(fs::read(&paths.models).unwrap(), original);
    assert_eq!(fs::read(&paths.backup).unwrap(), b"unrelated old backup");
}

#[cfg(target_os = "macos")]
#[test]
fn failed_first_publication_recovers_absence_instead_of_an_old_backup() {
    let temp = tempfile::TempDir::new().unwrap();
    let paths = paths(&temp);
    fs::create_dir_all(&paths.directory).unwrap();
    fs::write(&paths.backup, b"unrelated old backup").unwrap();
    PRIMARY_WRITE_FAULT.with(|slot| *slot.borrow_mut() = Some(PrimaryWriteFault::AfterPublish));
    let receipt = write_primary_with_recovery(&paths, None, b"new publication")
        .unwrap_err()
        .into_save_receipt();
    assert_eq!(receipt.stage, Stage::Write);
    assert_eq!(receipt.outcome, Outcome::RollbackVerified);
    assert!(!paths.models.exists());
    assert_eq!(fs::read(&paths.backup).unwrap(), b"unrelated old backup");
}

#[cfg(target_os = "macos")]
#[test]
fn failed_publication_preserves_external_edits_before_recovery() {
    let temp = tempfile::TempDir::new().unwrap();
    let paths = paths(&temp);
    let original = br#"{"models":[]}"#;
    write_models(&paths, std::str::from_utf8(original).unwrap());
    let external = br#"{"models":[{"id":"user-new"}]}"#;
    PRIMARY_WRITE_FAULT.with(|slot| {
        *slot.borrow_mut() = Some(PrimaryWriteFault::ExternalEdit(external.to_vec()));
    });
    let receipt = write_primary_with_recovery(&paths, Some(original), b"new publication")
        .unwrap_err()
        .into_save_receipt();
    assert_eq!(receipt.stage, Stage::Rollback);
    assert_eq!(receipt.outcome, Outcome::RollbackFailed);
    assert_eq!(fs::read(&paths.models).unwrap(), external);
}

#[cfg(all(test, target_os = "macos"))]
struct WorkbuddyPrecommitReplacementGuard;

#[cfg(all(test, target_os = "macos"))]
impl Drop for WorkbuddyPrecommitReplacementGuard {
    fn drop(&mut self) {
        WORKBUDDY_PRECOMMIT_REPLACEMENT.with(|slot| {
            *slot.borrow_mut() = None;
        });
    }
}

fn paths(temp: &tempfile::TempDir) -> WorkBuddyPaths {
    WorkBuddyPaths::from_home(&temp.path().canonicalize().unwrap())
}

fn request(expected_revision: Option<String>) -> SaveWorkBuddyModelsRequest {
    SaveWorkBuddyModelsRequest {
        base_url: "https://api.example.test".to_string(),
        api_key: "TEST-SECRET-WORKBUDDY-KEY".to_string(),
        allow_no_api_key: false,
        selected_model_ids: vec!["model-a".to_string()],
        manual_model_ids: Vec::new(),
        removed_model_ids: Vec::new(),
        clear_existing_api_keys: false,
        expected_revision,
        overwrite_token: None,
    }
}

fn write_models(paths: &WorkBuddyPaths, contents: &str) {
    fs::create_dir_all(&paths.directory).unwrap();
    fs::write(&paths.models, contents.as_bytes()).unwrap();
}

fn read_json(paths: &WorkBuddyPaths) -> Value {
    serde_json::from_slice(&fs::read(&paths.models).unwrap()).unwrap()
}

fn saved(outcome: SaveWorkBuddyModelsOutcome) -> (String, usize, usize, usize) {
    match outcome {
        SaveWorkBuddyModelsOutcome::Saved {
            revision,
            model_count,
            created_entries,
            updated_entries,
            ..
        } => (revision, model_count, created_entries, updated_entries),
        other => panic!("expected a saved outcome, got {other:?}"),
    }
}

fn overwrite(outcome: SaveWorkBuddyModelsOutcome) -> (String, Vec<String>) {
    match outcome {
        SaveWorkBuddyModelsOutcome::OverwriteConfirmationRequired {
            token,
            existing_ids,
        } => (token, existing_ids),
        other => panic!("expected an overwrite confirmation, got {other:?}"),
    }
}

#[test]
fn first_save_creates_an_object_root_without_a_backup_and_with_managed_fields() {
    let temp = tempfile::tempdir().unwrap();
    let paths = paths(&temp);
    let (_, model_count, created_entries, updated_entries) =
        saved(save_workbuddy_models_at_locked(&paths, &request(None)).unwrap());

    assert_eq!((model_count, created_entries, updated_entries), (1, 1, 0));
    assert!(
        !paths.backup.exists(),
        "first creation must not create a backup"
    );
    let root = read_json(&paths);
    let model = root["models"][0].as_object().unwrap();
    assert_eq!(model.get("id"), Some(&Value::String("model-a".to_string())));
    assert_eq!(
        model.get("apiKey"),
        Some(&Value::String("TEST-SECRET-WORKBUDDY-KEY".to_string()))
    );
    assert_eq!(
        model.get("url"),
        Some(&Value::String("https://api.example.test/v1".to_string()))
    );
    assert_eq!(model.get("supportsToolCall"), Some(&Value::Bool(true)));
}

#[test]
fn save_rejects_a_model_id_containing_the_trimmed_api_key_without_writing() {
    let temp = tempfile::tempdir().unwrap();
    let paths = paths(&temp);
    let credential = "TEST-SECRET-MODEL-ID";
    let mut request = request(None);
    request.api_key = format!("  {credential}  ");
    request.selected_model_ids = vec![format!(" prefix-{credential}-suffix ")];

    let error = save_workbuddy_models_at_locked(&paths, &request).unwrap_err();
    let serialized = serde_json::to_string(&error.to_dto()).unwrap();
    assert_eq!(error.code(), WorkBuddyErrorCode::ConfigInvalidEntry);
    assert!(!serialized.contains(credential));
    assert!(!paths.models.exists());
}

#[test]
fn save_rejects_a_document_over_the_read_limit_without_writing() {
    let temp = tempfile::tempdir().unwrap();
    let paths = paths(&temp);
    let mut request = request(None);
    request.manual_model_ids = vec!["m".repeat(super::super::document::MAX_CONFIG_BYTES as usize)];

    let error = save_workbuddy_models_at_locked(&paths, &request).unwrap_err();

    assert_eq!(error.code(), WorkBuddyErrorCode::ConfigWriteFailed);
    assert!(!paths.models.exists());
    assert!(!paths.backup.exists());
    assert!(!paths.directory.exists());
}

#[test]
fn array_root_round_trips_unknown_fields_and_stays_an_array() {
    let temp = tempfile::tempdir().unwrap();
    let paths = paths(&temp);
    write_models(&paths, r#"[{"id":"old","unknown":{"kept":true}}]"#);
    let revision = get_workbuddy_status_at(&paths).unwrap().revision;
    let mut request = request(revision);
    request.selected_model_ids = vec!["new".to_string()];

    saved(save_workbuddy_models_at_locked(&paths, &request).unwrap());
    let root = read_json(&paths);
    let models = root.as_array().expect("legacy root must remain an array");
    assert_eq!(models[0]["unknown"], serde_json::json!({"kept": true}));
    assert_eq!(models[1]["id"], "new");
}

#[test]
fn object_root_missing_models_adds_only_models_and_preserves_top_level_order_and_values() {
    let temp = tempfile::tempdir().unwrap();
    let paths = paths(&temp);
    write_models(&paths, r#"{"theme":"dark","future":{"kept":true}}"#);
    let revision = get_workbuddy_status_at(&paths).unwrap().revision;

    saved(save_workbuddy_models_at_locked(&paths, &request(revision)).unwrap());
    let root = read_json(&paths);
    assert_eq!(root["theme"], "dark");
    assert_eq!(root["future"], serde_json::json!({"kept": true}));
    assert_eq!(root["models"][0]["id"], "model-a");
}

#[test]
fn existing_object_and_model_key_order_survive_a_non_conflicting_append() {
    let temp = tempfile::tempdir().unwrap();
    let paths = paths(&temp);
    write_models(
        &paths,
        r#"{"first":1,"models":[{"id":"old","z":true,"a":{"kept":1}}],"last":2}"#,
    );
    let revision = get_workbuddy_status_at(&paths).unwrap().revision;
    let mut request = request(revision);
    request.selected_model_ids = vec!["new".to_string()];

    saved(save_workbuddy_models_at_locked(&paths, &request).unwrap());
    let serialized = String::from_utf8(fs::read(&paths.models).unwrap()).unwrap();
    let root_first = serialized.find("\"first\"").unwrap();
    let root_models = serialized.find("\"models\"").unwrap();
    let root_last = serialized.find("\"last\"").unwrap();
    let model_id = serialized.find("\"id\": \"old\"").unwrap();
    let model_z = serialized.find("\"z\": true").unwrap();
    let model_a = serialized.find("\"a\"").unwrap();
    assert!(root_first < root_models && root_models < root_last);
    assert!(model_id < model_z && model_z < model_a);
}

#[test]
fn status_and_id_projection_are_deidentified_unique_and_consistent() {
    let temp = tempfile::tempdir().unwrap();
    let paths = paths(&temp);
    write_models(
        &paths,
        r#"{"models":[{"id":" model-a ","apiKey":"first"},{"id":"model-a","apiKey":"second"},{"id":"Model-A"}]}"#,
    );

    let status = get_workbuddy_status_at(&paths).unwrap();
    let ids = get_workbuddy_model_ids_at(&paths).unwrap();
    let serialized_status = serde_json::to_string(&status).unwrap();
    assert_eq!(status.path, crate::config::display_user_path(&paths.models));
    assert_eq!(
        status.backup_path,
        crate::config::display_user_path(&paths.backup)
    );
    assert_eq!(status.format, WorkBuddyConfigFormat::ObjectRoot);
    assert_eq!(status.model_count, 2);
    assert_eq!(ids.ids, ["model-a", "Model-A"]);
    assert_eq!(ids.revision, status.revision);
    assert!(!serialized_status.contains("first"));
    assert!(!serialized_status.contains("model-a"));
}

#[test]
fn malicious_local_document_never_reaches_status_or_model_id_dtos() {
    let temp = tempfile::tempdir().unwrap();
    let paths = paths(&temp);
    let credential = "TEST-SECRET-LOCAL-DOCUMENT-KEY";
    write_models(
        &paths,
        &serde_json::json!({
            "models": [
                { "id": "safe-model", "apiKey": credential },
                { "id": format!("prefix-{credential}-suffix"), "apiKey": "other-key" }
            ]
        })
        .to_string(),
    );

    for error in [
        get_workbuddy_status_at(&paths).unwrap_err(),
        get_workbuddy_model_ids_at(&paths).unwrap_err(),
    ] {
        let serialized = serde_json::to_string(&error.to_dto()).unwrap();
        assert_eq!(error.code(), WorkBuddyErrorCode::ConfigInvalidEntry);
        assert!(!serialized.contains(credential));
    }
}

#[test]
fn invalid_documents_fail_without_backup_or_primary_repair() {
    let temp = tempfile::tempdir().unwrap();
    let paths = paths(&temp);
    for (contents, expected_code) in [
        (r#""root""#, WorkBuddyErrorCode::ConfigRootUnsupported),
        (r#"{"models":{}}"#, WorkBuddyErrorCode::ConfigModelsNotArray),
        (
            r#"{"models":[{"id":"ok"},7]}"#,
            WorkBuddyErrorCode::ConfigInvalidEntry,
        ),
        (r#"[{"id":"  "}]"#, WorkBuddyErrorCode::ConfigInvalidEntry),
    ] {
        write_models(&paths, contents);
        let before = fs::read(&paths.models).unwrap();
        let error = save_workbuddy_models_at_locked(&paths, &request(None)).unwrap_err();
        assert_eq!(error.code(), expected_code);
        assert_eq!(fs::read(&paths.models).unwrap(), before);
        assert!(!paths.backup.exists());
        let _ = fs::remove_file(&paths.models);
    }
}

#[test]
fn existing_ids_require_one_aggregate_confirmation_and_do_not_write_at_preflight() {
    let temp = tempfile::tempdir().unwrap();
    let paths = paths(&temp);
    write_models(&paths, r#"[{"id":"a"},{"id":"b"}]"#);
    let before = fs::read(&paths.models).unwrap();
    let revision = get_workbuddy_status_at(&paths).unwrap().revision;
    let mut request = request(revision);
    request.selected_model_ids = vec!["b".to_string(), "c".to_string(), "a".to_string()];

    let (_, existing_ids) = overwrite(save_workbuddy_models_at_locked(&paths, &request).unwrap());
    assert_eq!(existing_ids, ["b", "a"]);
    assert_eq!(fs::read(&paths.models).unwrap(), before);
    assert!(!paths.backup.exists());
}

#[test]
fn confirmed_mixed_save_updates_all_historical_matches_and_preserves_every_other_field() {
    let temp = tempfile::tempdir().unwrap();
    let paths = paths(&temp);
    write_models(
        &paths,
        r#"{"models":[
                {"id":" model-a ","url":"old-1","apiKey":"first","name":"kept-1","onlyReasoning":true,"reasoning":{"future":1},"future":"one"},
                {"id":"other","future":"untouched"},
                {"id":"model-a","url":"old-2","apiKey":"second","vendor":"kept-2","maxInputTokens":99,"future":"two"}
            ]}"#,
    );
    let revision = get_workbuddy_status_at(&paths).unwrap().revision;
    let mut request = request(revision);
    request.selected_model_ids = vec!["model-a".to_string(), "new".to_string()];

    let (token, existing_ids) =
        overwrite(save_workbuddy_models_at_locked(&paths, &request).unwrap());
    assert_eq!(existing_ids, ["model-a"]);
    request.overwrite_token = Some(token);
    let (_, _, created_entries, updated_entries) =
        saved(save_workbuddy_models_at_locked(&paths, &request).unwrap());
    assert_eq!((created_entries, updated_entries), (1, 2));

    let root = read_json(&paths);
    let models = root["models"].as_array().unwrap();
    assert_eq!(models.len(), 4);
    assert_eq!(models[0]["id"], " model-a ");
    assert_eq!(models[0]["url"], "https://api.example.test/v1");
    assert_eq!(models[0]["apiKey"], "TEST-SECRET-WORKBUDDY-KEY");
    assert_eq!(models[0]["name"], "kept-1");
    assert_eq!(models[0]["onlyReasoning"], true);
    assert_eq!(models[0]["reasoning"], serde_json::json!({"future": 1}));
    assert_eq!(
        models[1],
        serde_json::json!({"id":"other","future":"untouched"})
    );
    assert_eq!(models[2]["vendor"], "kept-2");
    assert_eq!(models[2]["maxInputTokens"], 99);
    assert_eq!(models[3]["id"], "new");
}

#[test]
fn empty_key_preserves_each_existing_key_unless_explicitly_cleared() {
    let temp = tempfile::tempdir().unwrap();
    let paths = paths(&temp);
    write_models(
        &paths,
        r#"[{"id":"model-a","apiKey":"first-key"},{"id":"model-a","apiKey":"second-key"}]"#,
    );
    let revision = get_workbuddy_status_at(&paths).unwrap().revision;
    let mut request = request(revision);
    request.api_key.clear();
    request.allow_no_api_key = true;
    let (token, _) = overwrite(save_workbuddy_models_at_locked(&paths, &request).unwrap());
    request.overwrite_token = Some(token);
    let (revision, ..) = saved(save_workbuddy_models_at_locked(&paths, &request).unwrap());
    let kept = read_json(&paths);
    assert_eq!(kept[0]["apiKey"], "first-key");
    assert_eq!(kept[1]["apiKey"], "second-key");

    request.expected_revision = Some(revision);
    request.clear_existing_api_keys = true;
    request.overwrite_token = None;
    let (token, _) = overwrite(save_workbuddy_models_at_locked(&paths, &request).unwrap());
    request.overwrite_token = Some(token);
    saved(save_workbuddy_models_at_locked(&paths, &request).unwrap());
    let cleared = read_json(&paths);
    assert_eq!(cleared[0]["apiKey"], "");
    assert_eq!(cleared[1]["apiKey"], "");
}

#[test]
fn available_models_follows_the_three_object_root_branches_without_migration() {
    let temp = tempfile::tempdir().unwrap();
    let paths = paths(&temp);

    for (contents, expected) in [
        (r#"{"models":[]}"#, None),
        (
            r#"{"models":[],"availableModels":[]}"#,
            Some(serde_json::json!([])),
        ),
        (
            r#"{"models":[],"availableModels":["old","model-a"]}"#,
            Some(serde_json::json!(["old", "model-a"])),
        ),
    ] {
        write_models(&paths, contents);
        let revision = get_workbuddy_status_at(&paths).unwrap().revision;
        let mut request = request(revision);
        request.selected_model_ids = vec!["model-a".to_string(), "model-b".to_string()];
        saved(save_workbuddy_models_at_locked(&paths, &request).unwrap());
        let root = read_json(&paths);
        match expected {
            None => assert!(root.get("availableModels").is_none()),
            Some(Value::Array(items)) if items.is_empty() => {
                assert_eq!(root["availableModels"], serde_json::json!([]));
            }
            Some(Value::Array(_)) => assert_eq!(
                root["availableModels"],
                serde_json::json!(["old", "model-a", "model-b"])
            ),
            Some(_) => unreachable!(),
        }
    }

    write_models(&paths, r#"[{"id":"old"}]"#);
    let revision = get_workbuddy_status_at(&paths).unwrap().revision;
    let mut request = request(revision);
    request.selected_model_ids = vec!["new".to_string()];
    saved(save_workbuddy_models_at_locked(&paths, &request).unwrap());
    assert!(read_json(&paths).get("availableModels").is_none());
}

#[test]
fn delete_only_save_removes_existing_ids_without_url_or_key() {
    let temp = tempfile::tempdir().unwrap();
    let paths = paths(&temp);
    write_models(
        &paths,
        r#"{"models":[{"id":"keep-me"},{"id":"drop-me"}],"availableModels":["keep-me","drop-me"]}"#,
    );
    let revision = get_workbuddy_status_at(&paths).unwrap().revision;
    let mut request = request(revision);
    request.base_url.clear();
    request.api_key.clear();
    request.selected_model_ids.clear();
    request.removed_model_ids = vec!["drop-me".to_string()];

    let (token, existing_ids) =
        overwrite(save_workbuddy_models_at_locked(&paths, &request).unwrap());
    assert_eq!(existing_ids, ["drop-me"]);
    request.overwrite_token = Some(token);
    let (_, model_count, created_entries, updated_entries) =
        saved(save_workbuddy_models_at_locked(&paths, &request).unwrap());
    assert_eq!((model_count, created_entries, updated_entries), (1, 0, 0));

    let root = read_json(&paths);
    assert_eq!(root["models"], serde_json::json!([{ "id": "keep-me" }]));
    assert_eq!(root["availableModels"], serde_json::json!(["keep-me"]));
}

#[test]
fn overlapping_removed_and_target_ids_fail_closed_without_a_write() {
    let temp = tempfile::tempdir().unwrap();
    let paths = paths(&temp);
    write_models(&paths, r#"[{"id":"model-a"}]"#);
    let before = fs::read(&paths.models).unwrap();
    let revision = get_workbuddy_status_at(&paths).unwrap().revision;
    let mut request = request(revision);
    request.removed_model_ids = vec!["model-a".to_string()];
    let error = save_workbuddy_models_at_locked(&paths, &request).unwrap_err();
    assert_eq!(error.code(), WorkBuddyErrorCode::ConfigInvalidEntry);
    assert_eq!(fs::read(&paths.models).unwrap(), before);
    assert!(!paths.backup.exists());
}

#[test]
fn invalid_available_models_aborts_without_backup_or_primary_write() {
    let temp = tempfile::tempdir().unwrap();
    let paths = paths(&temp);
    for contents in [
        r#"{"models":[],"availableModels":{}}"#,
        r#"{"models":[],"availableModels":["valid",2]}"#,
    ] {
        write_models(&paths, contents);
        let before = fs::read(&paths.models).unwrap();
        let revision = get_workbuddy_status_at(&paths).unwrap().revision;
        let error = save_workbuddy_models_at_locked(&paths, &request(revision)).unwrap_err();
        assert_eq!(error.code(), WorkBuddyErrorCode::ConfigInvalidEntry);
        assert_eq!(fs::read(&paths.models).unwrap(), before);
        assert!(!paths.backup.exists());
        let _ = fs::remove_file(&paths.models);
    }
}

#[test]
fn overwrite_token_is_one_time_binds_the_full_normalized_request_and_detects_concurrency() {
    let temp = tempfile::tempdir().unwrap();
    let paths = paths(&temp);
    write_models(&paths, r#"[{"id":"model-a","apiKey":"old"}]"#);
    let revision = get_workbuddy_status_at(&paths).unwrap().revision;
    let request = request(revision);
    let before = fs::read(&paths.models).unwrap();

    let (token, _) = overwrite(save_workbuddy_models_at_locked(&paths, &request).unwrap());
    let mut key_changed = request.clone();
    key_changed.api_key = "another-secret".to_string();
    key_changed.overwrite_token = Some(token.clone());
    assert_eq!(
        save_workbuddy_models_at_locked(&paths, &key_changed)
            .unwrap_err()
            .code(),
        WorkBuddyErrorCode::OverwriteTokenInvalid
    );
    assert_eq!(fs::read(&paths.models).unwrap(), before);

    let mut consumed = request.clone();
    consumed.overwrite_token = Some(token);
    assert_eq!(
        save_workbuddy_models_at_locked(&paths, &consumed)
            .unwrap_err()
            .code(),
        WorkBuddyErrorCode::OverwriteTokenInvalid
    );

    let (token, _) = overwrite(save_workbuddy_models_at_locked(&paths, &request).unwrap());
    fs::write(
        &paths.models,
        r#"[{"id":"model-a","apiKey":"externally-rotated"}]"#,
    )
    .unwrap();
    let mut concurrent = request.clone();
    concurrent.overwrite_token = Some(token.clone());
    assert_eq!(
        save_workbuddy_models_at_locked(&paths, &concurrent).unwrap(),
        SaveWorkBuddyModelsOutcome::ConcurrentModification
    );
    assert_eq!(
        save_workbuddy_models_at_locked(&paths, &concurrent)
            .unwrap_err()
            .code(),
        WorkBuddyErrorCode::OverwriteTokenInvalid
    );
    assert!(!paths.backup.exists());
}

#[test]
fn expired_overwrite_token_is_rejected_without_a_write() {
    let temp = tempfile::tempdir().unwrap();
    let paths = paths(&temp);
    write_models(&paths, r#"[{"id":"model-a"}]"#);
    let revision = get_workbuddy_status_at(&paths).unwrap().revision;
    let request = request(revision);
    let (token, _) = overwrite(save_workbuddy_models_at_locked(&paths, &request).unwrap());
    expire_overwrite_token_for_test(&token);
    let before = fs::read(&paths.models).unwrap();
    let mut confirmation = request;
    confirmation.overwrite_token = Some(token);

    assert_eq!(
        save_workbuddy_models_at_locked(&paths, &confirmation)
            .unwrap_err()
            .code(),
        WorkBuddyErrorCode::OverwriteTokenExpired
    );
    assert_eq!(fs::read(&paths.models).unwrap(), before);
}

#[test]
fn revision_is_opaque_and_any_api_key_only_change_becomes_a_concurrent_outcome() {
    let temp = tempfile::tempdir().unwrap();
    let paths = paths(&temp);
    let original = br#"[{"id":"model-a","apiKey":"correct-horse-battery-staple"}]"#;
    write_models(&paths, std::str::from_utf8(original).unwrap());
    let stale_revision = get_workbuddy_status_at(&paths).unwrap().revision.unwrap();
    assert_ne!(stale_revision, format!("{:x}", Sha256::digest(original)));

    fs::write(
        &paths.models,
        r#"[{"id":"model-a","apiKey":"externally-rotated"}]"#,
    )
    .unwrap();
    let before = fs::read(&paths.models).unwrap();
    assert_eq!(
        save_workbuddy_models_at_locked(&paths, &request(Some(stale_revision))).unwrap(),
        SaveWorkBuddyModelsOutcome::ConcurrentModification
    );
    assert_eq!(fs::read(&paths.models).unwrap(), before);
    assert!(!paths.backup.exists());
}

#[cfg(target_os = "macos")]
#[test]
fn external_edit_after_initial_revision_check_is_not_overwritten() {
    let temp = tempfile::tempdir().unwrap();
    let paths = paths(&temp);
    write_models(&paths, r#"[{"id":"model-a","apiKey":"old-key"}]"#);
    let revision = get_workbuddy_status_at(&paths).unwrap().revision;
    let external = br#"[{"id":"model-a","apiKey":"editor-key","note":"external"}]"#.to_vec();
    let _clear_hook = WorkbuddyPrecommitReplacementGuard;
    WORKBUDDY_PRECOMMIT_REPLACEMENT.with(|slot| {
        *slot.borrow_mut() = Some(external.clone());
    });
    let mut save_request = request(revision);
    save_request.selected_model_ids = vec!["model-b".to_string()];

    assert_eq!(
        save_workbuddy_models_at_locked(&paths, &save_request).unwrap(),
        SaveWorkBuddyModelsOutcome::ConcurrentModification
    );
    assert_eq!(fs::read(&paths.models).unwrap(), external);
    assert!(!paths.backup.exists());
}

#[test]
fn backup_is_the_immediately_previous_file_and_failed_backup_keeps_primary() {
    let temp = tempfile::tempdir().unwrap();
    let paths = paths(&temp);
    write_models(&paths, r#"[{"id":"old"}]"#);
    let original = fs::read(&paths.models).unwrap();
    let revision = get_workbuddy_status_at(&paths).unwrap().revision;
    let mut first = request(revision);
    first.selected_model_ids = vec!["first".to_string()];
    saved(save_workbuddy_models_at_locked(&paths, &first).unwrap());
    assert_eq!(fs::read(&paths.backup).unwrap(), original);

    let before = fs::read(&paths.models).unwrap();
    let revision = get_workbuddy_status_at(&paths).unwrap().revision;
    let _ = fs::remove_file(&paths.backup);
    fs::create_dir(&paths.backup).unwrap();
    let error = save_workbuddy_models_at_locked(&paths, &request(revision)).unwrap_err();
    assert_eq!(error.code(), WorkBuddyErrorCode::ConfigBackupFailed);
    assert_eq!(fs::read(&paths.models).unwrap(), before);
}

#[tokio::test]
#[serial_test::serial]
async fn concurrent_snapshot_saves_are_serialized_and_the_losing_revision_is_not_written() {
    let temp = tempfile::tempdir().unwrap();
    let paths = paths(&temp);
    let (first, second) = tokio::join!(
        save_workbuddy_models_at(paths.clone(), request(None)),
        save_workbuddy_models_at(paths.clone(), request(None)),
    );

    let outcomes = [first.unwrap(), second.unwrap()];
    assert!(outcomes.iter().any(|outcome| matches!(
        outcome,
        SaveWorkBuddyModelsOutcome::Saved {
            snapshot_id: Some(_),
            ..
        }
    )));
    assert!(outcomes
        .iter()
        .any(|outcome| matches!(outcome, SaveWorkBuddyModelsOutcome::ConcurrentModification)));
    assert_eq!(read_json(&paths)["models"].as_array().unwrap().len(), 1);
}

#[test]
fn error_and_success_dtos_never_serialize_the_request_api_key() {
    let temp = tempfile::tempdir().unwrap();
    let paths = paths(&temp);
    let request = request(None);
    let outcome = save_workbuddy_models_at_locked(&paths, &request).unwrap();
    let serialized_outcome = serde_json::to_string(&outcome).unwrap();
    assert!(!serialized_outcome.contains("TEST-SECRET-WORKBUDDY-KEY"));

    let error = WorkBuddyError::new(WorkBuddyErrorCode::ConfigNoTargetModels).to_dto();
    assert!(!serde_json::to_string(&error)
        .unwrap()
        .contains("TEST-SECRET-WORKBUDDY-KEY"));
}

#[cfg(target_os = "macos")]
#[test]
fn failed_replacement_never_deletes_an_existing_target() {
    let temp = tempfile::tempdir().unwrap();
    let target = temp.path().join("models.json");
    fs::create_dir(&target).unwrap();

    assert!(write_credential_file_atomically(&target, b"new").is_err());
    assert!(
        target.is_dir(),
        "replacement failure must preserve the target"
    );
    assert!(
        fs::read_dir(temp.path()).unwrap().all(|entry| !entry
            .unwrap()
            .file_name()
            .to_string_lossy()
            .contains(".tmp.")),
        "failed replacement must clean the same-directory temporary file"
    );
}

#[cfg(target_os = "macos")]
#[test]
fn credential_files_are_created_with_user_only_permissions() {
    use std::os::unix::fs::PermissionsExt;

    let temp = tempfile::tempdir().unwrap();
    let paths = paths(&temp);
    saved(save_workbuddy_models_at_locked(&paths, &request(None)).unwrap());
    assert_eq!(
        fs::metadata(&paths.models).unwrap().permissions().mode() & 0o077,
        0
    );

    let revision = get_workbuddy_status_at(&paths).unwrap().revision;
    let mut next = request(revision);
    next.selected_model_ids = vec!["model-b".to_string()];
    saved(save_workbuddy_models_at_locked(&paths, &next).unwrap());
    assert_eq!(
        fs::metadata(&paths.backup).unwrap().permissions().mode() & 0o077,
        0
    );
}
