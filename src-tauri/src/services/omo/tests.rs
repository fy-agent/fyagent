#![cfg(test)]
use super::*;

#[test]
fn test_read_jsonc_object_supports_comments_and_trailing_commas() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("omo.jsonc");
    std::fs::write(
        &path,
        r#"{
  // This is a comment
  "key": "value",
  "key2": "val//ue",
}"#,
    )
    .unwrap();

    let parsed = OmoService::read_jsonc_object(&path).unwrap();
    assert_eq!(parsed["key"], "value");
    assert_eq!(parsed["key2"], "val//ue");
}

#[test]
fn test_find_config_location_prefers_unified_opencode_block() {
    let home = tempfile::tempdir().unwrap();
    let unified_path = home.path().join(".omo").join("omo.jsonc");
    let legacy_dir = home.path().join(".config").join("opencode");
    std::fs::create_dir_all(unified_path.parent().unwrap()).unwrap();
    std::fs::create_dir_all(&legacy_dir).unwrap();
    std::fs::write(
        &unified_path,
        r#"{"[opencode]":{"agents":{}},"[codex]":{"agents":{}}}"#,
    )
    .unwrap();
    std::fs::write(
        legacy_dir.join(STANDARD.preferred_filename),
        r#"{"agents":{}}"#,
    )
    .unwrap();

    let found =
        OmoService::find_config_location(&STANDARD, &[home.path().to_path_buf()], &legacy_dir)
            .unwrap();

    assert_eq!(found, Some(OmoConfigLocation::Unified(unified_path)));
}

#[test]
fn test_find_config_location_uses_unified_when_opencode_block_is_missing() {
    let home = tempfile::tempdir().unwrap();
    let unified_path = home.path().join(".omo").join("omo.jsonc");
    let legacy_dir = home.path().join(".config").join("opencode");
    std::fs::create_dir_all(unified_path.parent().unwrap()).unwrap();
    std::fs::create_dir_all(&legacy_dir).unwrap();
    std::fs::write(&unified_path, r#"{"[codex]":{"agents":{}}}"#).unwrap();
    std::fs::write(
        legacy_dir.join(STANDARD.preferred_filename),
        r#"{"agents":{}}"#,
    )
    .unwrap();

    let found =
        OmoService::find_config_location(&STANDARD, &[home.path().to_path_buf()], &legacy_dir)
            .unwrap();

    assert_eq!(found, Some(OmoConfigLocation::Unified(unified_path)));
}

#[test]
fn test_find_config_location_uses_unified_json_fallback() {
    let home = tempfile::tempdir().unwrap();
    let unified_path = home.path().join(".omo").join("omo.json");
    let legacy_dir = home.path().join(".config").join("opencode");
    std::fs::create_dir_all(unified_path.parent().unwrap()).unwrap();
    std::fs::create_dir_all(&legacy_dir).unwrap();
    std::fs::write(&unified_path, r#"{"[opencode]":{"agents":{}}}"#).unwrap();
    std::fs::write(
        legacy_dir.join(STANDARD.preferred_filename),
        r#"{"agents":{}}"#,
    )
    .unwrap();

    let found =
        OmoService::find_config_location(&STANDARD, &[home.path().to_path_buf()], &legacy_dir)
            .unwrap();

    assert_eq!(found, Some(OmoConfigLocation::Unified(unified_path)));
}

#[cfg(windows)]
#[test]
fn test_unified_home_candidates_keeps_os_home_for_local_dirs() {
    let os_home = PathBuf::from(r"C:\Users\travis");
    let opencode_dir = PathBuf::from(r"C:\Users\travis\.config\opencode");

    let candidates = OmoService::unified_home_candidates(&os_home, &opencode_dir);

    assert_eq!(candidates, vec![os_home]);
}

#[test]
fn test_unified_config_reads_only_opencode_block() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("omo.jsonc");
    std::fs::write(
        &path,
        r#"{
  "models": {"shared": {"model": "shared/model"}},
  "[opencode]": {"agents": {"sisyphus": {"model": "openai/gpt-5.3"}}},
  "[codex]": {"agents": {"reviewer": {"model": "openai/gpt-5.4"}}}
}"#,
    )
    .unwrap();

    let obj = OmoService::read_config_object(&OmoConfigLocation::Unified(path)).unwrap();

    assert_eq!(obj["agents"]["sisyphus"]["model"], "openai/gpt-5.3");
    assert!(!obj.contains_key("models"));
    assert!(!obj.contains_key("[codex]"));
}

#[test]
fn test_unified_config_rejects_non_object_opencode_section() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("omo.jsonc");
    let original = r#"{"[opencode]":[],"[codex]":{"agents":{}}}"#;
    std::fs::write(&path, original).unwrap();

    let read_result = OmoService::read_config_object(&OmoConfigLocation::Unified(path.clone()));
    let mut document = UnifiedConfigDocument::load(&path).unwrap();
    let write_result = document.set_opencode_section(&serde_json::json!({"agents": {}}));

    assert!(read_result.is_err());
    assert!(write_result.is_err());
    assert_eq!(std::fs::read_to_string(&path).unwrap(), original);
}

#[test]
fn test_unified_config_write_preserves_other_sections() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("omo.jsonc");
    std::fs::write(
        &path,
        r#"{
  // Migration state belongs to the shared document.
  "_migrations": ["2026-07-opencode-config-unification"],
  "[opencode]": {"agents": {"old": {"model": "old/model"}}},
  // Codex settings must survive OpenCode profile switches.
  "[codex]": {"agents": {"reviewer": {"model": "openai/gpt-5.4"}}}
}"#,
    )
    .unwrap();
    let profile_data = (
        Some(serde_json::json!({"sisyphus": {"model": "openai/gpt-5.3"}})),
        None,
        None,
    );
    let config = OmoService::build_config(&STANDARD, Some(&profile_data));

    let mut document = UnifiedConfigDocument::load(&path).unwrap();
    document.set_opencode_section(&config).unwrap();
    let _written_contents = document.save().unwrap();
    let source = std::fs::read_to_string(&path).unwrap();
    let document: Value = json5::from_str(&source).unwrap();

    assert_eq!(
        document["_migrations"],
        serde_json::json!(["2026-07-opencode-config-unification"])
    );
    assert_eq!(
        document["[codex]"]["agents"]["reviewer"]["model"],
        "openai/gpt-5.4"
    );
    assert_eq!(
        document["[opencode]"]["agents"]["sisyphus"]["model"],
        "openai/gpt-5.3"
    );
    assert!(source.contains("// Migration state belongs to the shared document."));
    assert!(source.contains("// Codex settings must survive OpenCode profile switches."));
}

#[test]
fn test_unified_config_semantic_noop_preserves_source() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("omo.jsonc");
    let original = r#"{
  "[opencode]": {
    // Keep this agent explanation and the original quoting.
    agents: {'sisyphus': {model: 'openai/gpt-5.3'}},
  },
}"#;
    std::fs::write(&path, original).unwrap();
    let root: Value = json5::from_str(original).unwrap();
    let desired = root[OPENCODE_SECTION_KEY].clone();

    let mut document = UnifiedConfigDocument::load(&path).unwrap();
    let changed = document.set_opencode_section(&desired).unwrap();

    assert!(!changed);
    assert_eq!(document.document.validated_source().unwrap(), original);
    assert_eq!(std::fs::read_to_string(&path).unwrap(), original);
}

#[test]
fn test_unified_config_merge_preserves_nested_comments() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("omo.jsonc");
    let original = r#"{
  "[opencode]": {
    // Keep the agents explanation.
    "agents": {
      "sisyphus": {
        // Keep the model explanation.
        "model": "old/model",
        "temperature": 0.2
      }
    },
    "disabled_agents": [
      "one", // Keep the first array item explanation.
      "two"
    ]
  }
}"#;
    std::fs::write(&path, original).unwrap();
    let desired = serde_json::json!({
        "agents": {
            "sisyphus": {
                "model": "new/model",
                "temperature": 0.2
            }
        },
        "disabled_agents": ["one", "two", "three"]
    });

    let mut document = UnifiedConfigDocument::load(&path).unwrap();
    assert!(document.set_opencode_section(&desired).unwrap());
    document.save().unwrap();

    let source = std::fs::read_to_string(&path).unwrap();
    let root = OmoService::read_jsonc_object(&path).unwrap();
    assert_eq!(root[OPENCODE_SECTION_KEY], desired);
    assert!(source.contains("// Keep the agents explanation."));
    assert!(source.contains("// Keep the model explanation."));
    assert!(source.contains("// Keep the first array item explanation."));
}

#[test]
fn test_unified_config_write_inserts_missing_opencode_section() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("omo.jsonc");
    std::fs::write(
        &path,
        r#"{
  "_migrations": ["2026-07-opencode-config-unification"],
  // Keep the Codex section in place.
  "[codex]": {"agents": {"reviewer": {"model": "openai/gpt-5.4"}}}
}"#,
    )
    .unwrap();

    let mut document = UnifiedConfigDocument::load(&path).unwrap();
    document
        .set_opencode_section(&serde_json::json!({
            "agents": {"sisyphus": {"model": "openai/gpt-5.3"}}
        }))
        .unwrap();
    document.save().unwrap();

    let source = std::fs::read_to_string(&path).unwrap();
    let root = OmoService::read_jsonc_object(&path).unwrap();
    assert_eq!(
        root["[opencode]"]["agents"]["sisyphus"]["model"],
        "openai/gpt-5.3"
    );
    assert_eq!(
        root["[codex]"]["agents"]["reviewer"]["model"],
        "openai/gpt-5.4"
    );
    assert!(source.contains("// Keep the Codex section in place."));
}

#[test]
fn test_disable_then_reenable_stays_on_unified_path() {
    let home = tempfile::tempdir().unwrap();
    let unified_path = home.path().join(".omo").join("omo.jsonc");
    let legacy_dir = home.path().join(".config").join("opencode");
    std::fs::create_dir_all(unified_path.parent().unwrap()).unwrap();
    std::fs::create_dir_all(&legacy_dir).unwrap();
    std::fs::write(
        &unified_path,
        r#"{
  "_migrations": ["2026-07-opencode-config-unification"],
  "[opencode]": {"agents": {"old": {}}},
  "[codex]": {"agents": {"reviewer": {}}}
}"#,
    )
    .unwrap();

    OmoService::remove_unified_config_section(&unified_path).unwrap();
    let location =
        OmoService::find_config_location(&STANDARD, &[home.path().to_path_buf()], &legacy_dir)
            .unwrap();
    assert_eq!(
        location,
        Some(OmoConfigLocation::Unified(unified_path.clone()))
    );

    let mut document = UnifiedConfigDocument::load(&unified_path).unwrap();
    document
        .set_opencode_section(&serde_json::json!({"agents": {"new": {}}}))
        .unwrap();
    document.save().unwrap();

    let root = OmoService::read_jsonc_object(&unified_path).unwrap();
    assert!(root["[opencode]"]["agents"].get("new").is_some());
    assert!(root.contains_key("[codex]"));
    assert_eq!(
        root["_migrations"],
        serde_json::json!(["2026-07-opencode-config-unification"])
    );
}

#[test]
fn test_unified_config_write_preserves_block_comments() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("omo.jsonc");
    let original = r#"{ /* keep */ "[opencode]": {"agents": {}} }"#;
    std::fs::write(&path, original).unwrap();
    let mut document = UnifiedConfigDocument::load(&path).unwrap();
    document
        .set_opencode_section(&serde_json::json!({"agents": {"new": {}}}))
        .unwrap();

    document.save().unwrap();
    let source = std::fs::read_to_string(&path).unwrap();
    assert!(source.contains("/* keep */"));
    assert_eq!(
        OmoService::read_jsonc_object(&path).unwrap()["[opencode]"]["agents"],
        serde_json::json!({"new": {}})
    );
}

#[test]
fn test_unified_config_write_preserves_fields_between_comment_markers() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("omo.jsonc");
    let original = r#"{
  /* block */
  "[codex]": {"agents": {"reviewer": {}}},
  // tail */
  "[opencode]": {"agents": {}}
}"#;
    std::fs::write(&path, original).unwrap();
    let mut document = UnifiedConfigDocument::load(&path).unwrap();
    document
        .set_opencode_section(&serde_json::json!({"agents": {"new": {}}}))
        .unwrap();

    document.save().unwrap();
    let source = std::fs::read_to_string(&path).unwrap();
    assert!(source.contains("/* block */"));
    assert!(source.contains("// tail */"));
    assert_eq!(
        OmoService::read_jsonc_object(&path).unwrap()["[codex]"],
        serde_json::json!({"agents":{"reviewer":{}}})
    );
}

#[test]
fn test_unified_config_write_rejects_corrupted_output() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("omo.jsonc");
    let original = r#"{"[opencode]":{"agents":{}}}"#;
    std::fs::write(&path, original).unwrap();
    for parseable in [false, true] {
        let mut document = UnifiedConfigDocument::load(&path).unwrap();
        document
            .set_opencode_section(&serde_json::json!({"agents":{"new":{}}}))
            .unwrap();
        document.document.corrupt_output_for_test(parseable);
        assert!(document.save().is_err());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), original);
    }
}

#[test]
fn test_unified_config_write_preserves_crlf_line_endings() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("omo.jsonc");
    std::fs::write(&path, "{\r\n  \"[codex]\": {\"agents\": {}}\r\n}\r\n").unwrap();
    let mut document = UnifiedConfigDocument::load(&path).unwrap();
    document
        .set_opencode_section(&serde_json::json!({
            "agents": {"sisyphus": {"model": "openai/gpt-5.3"}}
        }))
        .unwrap();

    document.save().unwrap();

    let source = std::fs::read_to_string(&path).unwrap();
    assert!(!source.replace("\r\n", "").contains('\n'));
    assert_eq!(
        OmoService::read_jsonc_object(&path).unwrap()["[opencode]"]["agents"]["sisyphus"]["model"],
        "openai/gpt-5.3"
    );
}

#[test]
fn test_remove_unified_config_section_preserves_other_sections() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("omo.jsonc");
    std::fs::write(
        &path,
        r#"{
  "[opencode]": {"agents": {}},
  // Keep this Codex explanation when disabling OpenCode OMO.
  "[codex]": {"agents": {}},
  "_migrations": ["done"]
}"#,
    )
    .unwrap();

    assert!(OmoService::remove_unified_config_section(&path)
        .unwrap()
        .is_some());

    let source = std::fs::read_to_string(&path).unwrap();
    let root = OmoService::read_jsonc_object(&path).unwrap();
    assert!(!root.contains_key(OPENCODE_SECTION_KEY));
    assert!(root.contains_key("[codex]"));
    assert_eq!(root["_migrations"], serde_json::json!(["done"]));
    assert!(source.contains("// Keep this Codex explanation when disabling OpenCode OMO."));

    assert!(OmoService::remove_unified_config_section(&path)
        .unwrap()
        .is_none());
    assert_eq!(std::fs::read_to_string(&path).unwrap(), source);
}

#[test]
fn test_unified_config_write_rejects_concurrent_changes() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("omo.jsonc");
    std::fs::write(&path, r#"{"[opencode]":{"agents":{}}}"#).unwrap();
    let mut document = UnifiedConfigDocument::load(&path).unwrap();
    document
        .set_opencode_section(&serde_json::json!({"agents": {"new": {}}}))
        .unwrap();
    let concurrent_source = r#"{"[opencode]":{"agents":{}},"[codex]":{"changed":true}}"#;
    std::fs::write(&path, concurrent_source).unwrap();

    let result = document.save();

    assert!(result.is_err());
    assert_eq!(std::fs::read_to_string(&path).unwrap(), concurrent_source);
}

#[test]
fn test_unified_config_rejects_duplicate_opencode_sections() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("omo.jsonc");
    std::fs::write(
        &path,
        r#"{"[opencode]":{"agents":{"first":{}}},"[open\u0063ode]":{"agents":{"second":{}}}}"#,
    )
    .unwrap();

    let result = UnifiedConfigDocument::load(&path);

    assert!(result.is_err());
}

#[test]
fn test_rollback_refuses_to_overwrite_newer_contents() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("omo.jsonc");
    let original = br#"{"[opencode]":{"agents":{"old":{}}}}"#;
    let written = br#"{"[opencode]":{"agents":{"ours":{}}}}"#;
    let concurrent = br#"{"[opencode]":{"agents":{"theirs":{}}}}"#;
    std::fs::write(&path, concurrent).unwrap();

    let result = OmoService::restore_config_file_if_unchanged(&path, Some(written), Some(original));

    assert!(result.is_err());
    assert_eq!(std::fs::read(&path).unwrap(), concurrent);
}

#[test]
fn test_build_config_empty() {
    let merged = OmoService::build_config(&STANDARD, None);
    assert!(merged.is_object());
    assert!(merged.as_object().unwrap().is_empty());
}

#[test]
fn test_build_config_with_profile() {
    let agents = Some(serde_json::json!({
        "sisyphus": { "model": "claude-opus-4-5" }
    }));
    let categories = None;
    let other_fields = Some(serde_json::json!({
        "$schema": "https://example.com/schema.json",
        "disabled_agents": ["explore"]
    }));
    let profile_data = (agents, categories, other_fields);
    let merged = OmoService::build_config(&STANDARD, Some(&profile_data));
    let obj = merged.as_object().unwrap();

    assert_eq!(obj["$schema"], "https://example.com/schema.json");
    assert_eq!(obj["disabled_agents"], serde_json::json!(["explore"]));
    assert!(obj.contains_key("agents"));
    assert_eq!(obj["agents"]["sisyphus"]["model"], "claude-opus-4-5");
}

#[test]
fn test_build_local_file_data_keeps_all_non_agent_category_fields_in_other() {
    let obj = serde_json::json!({
        "$schema": "https://example.com/schema.json",
        "disabled_agents": ["oracle"],
        "agents": {
            "sisyphus": { "model": "claude-opus-4-6" }
        },
        "categories": {
            "code": { "model": "gpt-5.3" }
        },
        "custom_top_level": {
            "enabled": true
        }
    });
    let obj_map = obj.as_object().unwrap().clone();

    let data = OmoService::build_local_file_data(
        &STANDARD,
        &obj_map,
        "/tmp/oh-my-opencode.jsonc".to_string(),
        None,
    );

    // All non-agents/categories fields should be in other_fields
    let other = data.other_fields.unwrap();
    let other_obj = other.as_object().unwrap();
    assert_eq!(
        other_obj.get("$schema").unwrap(),
        "https://example.com/schema.json"
    );
    assert_eq!(
        other_obj.get("disabled_agents").unwrap(),
        &serde_json::json!(["oracle"])
    );
    assert_eq!(
        other_obj.get("custom_top_level").unwrap(),
        &serde_json::json!({"enabled": true})
    );
    // agents and categories should NOT be in other_fields
    assert!(!other_obj.contains_key("agents"));
    assert!(!other_obj.contains_key("categories"));
}

#[test]
fn test_build_config_ignores_non_object_other_fields() {
    let agents = None;
    let categories = None;
    let other_fields = Some(serde_json::json!("profile_non_object"));
    let profile_data = (agents, categories, other_fields);

    let merged = OmoService::build_config(&STANDARD, Some(&profile_data));
    let obj = merged.as_object().unwrap();

    assert!(!obj.contains_key("profile_non_object"));
}

#[test]
fn test_build_config_slim_excludes_categories() {
    let agents = Some(serde_json::json!({"orchestrator": {"model": "k2"}}));
    let categories = Some(serde_json::json!({"code": {"model": "gpt"}}));
    let other_fields = Some(serde_json::json!({
        "$schema": "https://slim.schema",
        "disabled_agents": ["oracle"]
    }));
    let profile_data = (agents, categories, other_fields);

    let merged = OmoService::build_config(&SLIM, Some(&profile_data));
    let obj = merged.as_object().unwrap();

    // Slim should NOT include categories
    assert!(!obj.contains_key("categories"));

    // Slim SHOULD include these
    assert_eq!(obj["$schema"], "https://slim.schema");
    assert!(obj.contains_key("agents"));
    assert!(obj.contains_key("disabled_agents"));
}

#[test]
fn test_find_existing_config_prefers_new_name_over_old() {
    let dir = tempfile::tempdir().unwrap();
    let old_path = dir.path().join("oh-my-opencode.jsonc");
    let new_path = dir.path().join("oh-my-openagent.jsonc");

    // Create both old and new files
    std::fs::write(&old_path, r#"{"agents":{}}"#).unwrap();
    std::fs::write(&new_path, r#"{"agents":{}}"#).unwrap();

    let found = OmoService::find_existing_config_path(&STANDARD, dir.path());
    assert_eq!(
            found.unwrap(),
            new_path,
            "When both old and new config files exist, the new name (oh-my-openagent) must be preferred"
        );
}

#[test]
fn test_find_existing_config_falls_back_to_old_name() {
    let dir = tempfile::tempdir().unwrap();
    let old_path = dir.path().join("oh-my-opencode.jsonc");

    // Only old file exists
    std::fs::write(&old_path, r#"{"agents":{}}"#).unwrap();

    let found = OmoService::find_existing_config_path(&STANDARD, dir.path());
    assert_eq!(
        found.unwrap(),
        old_path,
        "When only the old config file exists, it should still be found"
    );
}
