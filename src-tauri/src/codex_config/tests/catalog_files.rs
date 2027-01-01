use super::*;

#[test]
fn resolve_catalog_path_returns_none_when_config_missing_field() {
    let base = PathBuf::from("/tmp/.codex");
    assert!(resolve_fyagent_catalog_path("", &base).is_none());
    assert!(
        resolve_fyagent_catalog_path("model = \"gpt-5\"", &base).is_none(),
        "no model_catalog_json field should yield None"
    );
}

#[test]
fn resolve_catalog_path_accepts_fyagent_owned_file() {
    let base = PathBuf::from("/tmp/.codex");
    let config = r#"model_catalog_json = "/tmp/.codex/fyagent-model-catalog.json"
"#;
    let resolved = resolve_fyagent_catalog_path(config, &base).expect("path resolves");
    assert_eq!(resolved, base.join(FYAGENT_CODEX_MODEL_CATALOG_FILENAME));
}

#[test]
fn resolve_catalog_path_rejects_user_owned_external_file() {
    let base = PathBuf::from("/tmp/.codex");
    let config = r#"model_catalog_json = "/Users/me/.codex/my-handwritten-catalog.json"
"#;
    assert!(
        resolve_fyagent_catalog_path(config, &base).is_none(),
        "external catalog files should be left alone"
    );
}

#[test]
fn build_simplified_catalog_round_trips_user_input() {
    let config = "";
    let catalog = r#"{
            "models": [
                { "slug": "deepseek-v4-pro", "display_name": "deepseek-v4-pro", "context_window": 1000000 },
                { "slug": "deepseek-v4-flash", "display_name": "DeepSeek Flash", "context_window": 1000000 }
            ]
        }"#;
    let result = build_simplified_catalog_from_texts(config, catalog).expect("entries found");
    let models = result
        .get("models")
        .and_then(|m| m.as_array())
        .expect("models array");
    assert_eq!(models.len(), 2);

    // First entry: display_name == slug → displayName squashed; explicit
    // context_window != default 128_000 → preserved.
    assert_eq!(
        models[0].get("model").and_then(|v| v.as_str()),
        Some("deepseek-v4-pro")
    );
    assert!(models[0].get("displayName").is_none());
    assert_eq!(
        models[0].get("contextWindow").and_then(|v| v.as_u64()),
        Some(1_000_000)
    );

    // Second entry: display_name distinct from slug → preserved.
    assert_eq!(
        models[1].get("displayName").and_then(|v| v.as_str()),
        Some("DeepSeek Flash")
    );
}

#[test]
fn build_simplified_catalog_squashes_default_context_window() {
    // Default fallback is 128_000 when config.toml has no model_context_window.
    let catalog = r#"{
            "models": [{ "slug": "kimi", "display_name": "kimi", "context_window": 128000 }]
        }"#;
    let result = build_simplified_catalog_from_texts("", catalog).expect("entry");
    let entry = &result.get("models").unwrap().as_array().unwrap()[0];
    assert!(
            entry.get("contextWindow").is_none(),
            "default 128_000 should be squashed so the form shows blank, matching the user's blank input"
        );
}

#[test]
fn build_simplified_catalog_respects_explicit_model_context_window() {
    // When config.toml sets model_context_window, that becomes the default fallback.
    let config = r#"model_context_window = 200000
"#;
    let catalog = r#"{
            "models": [
                { "slug": "a", "display_name": "a", "context_window": 200000 },
                { "slug": "b", "display_name": "b", "context_window": 500000 }
            ]
        }"#;
    let result = build_simplified_catalog_from_texts(config, catalog).expect("entries");
    let models = result.get("models").unwrap().as_array().unwrap();
    // Matches default → squashed.
    assert!(models[0].get("contextWindow").is_none());
    // Different from default → preserved.
    assert_eq!(
        models[1].get("contextWindow").and_then(|v| v.as_u64()),
        Some(500_000)
    );
}

#[test]
fn build_simplified_catalog_squashes_inferred_modalities_and_keeps_overrides() {
    let catalog = r#"{
            "models": [
                { "slug": "gpt-5.4", "input_modalities": ["text", "image"] },
                { "slug": "qwen3-coder-plus", "input_modalities": ["text"] },
                { "slug": "gpt-text-override", "input_modalities": ["text"] },
                { "slug": "glm-5.2", "input_modalities": ["text", "image"] }
            ]
        }"#;

    let result = build_simplified_catalog_from_texts("", catalog).expect("entries");
    let models = result.get("models").unwrap().as_array().unwrap();

    assert!(
        models[0].get("inputModalities").is_none(),
        "GPT text+image is inferred and must not become a sticky hidden override"
    );
    assert!(
        models[1].get("inputModalities").is_none(),
        "confirmed text-only capability is inferred and must remain registry-driven"
    );
    assert_eq!(
        models[2].get("inputModalities"),
        Some(&json!(["text"])),
        "an unknown model explicitly forced to text-only must round-trip"
    );
    assert_eq!(
        models[3].get("inputModalities"),
        Some(&json!(["text", "image"])),
        "an explicit image override for a registered text-only model must round-trip"
    );
}

#[test]
fn build_simplified_catalog_returns_none_when_unparseable() {
    assert!(build_simplified_catalog_from_texts("", "not json").is_none());
    assert!(build_simplified_catalog_from_texts("", "{}").is_none());
    assert!(
        build_simplified_catalog_from_texts("", r#"{"models": []}"#).is_none(),
        "empty models array should yield None so the field is not inserted at all"
    );
    assert!(
        build_simplified_catalog_from_texts("", r#"{"models": [{"display_name": "no slug"}]}"#,)
            .is_none(),
        "entries lacking slug are skipped; a fully-skipped catalog yields None"
    );
}

#[test]
#[cfg(target_os = "windows")]
fn set_catalog_json_field_writes_filename_ignoring_smb_unc_path() {
    let input = r#"model_provider = "custom"
model = "glm-5"
"#;
    let unc_path = Path::new(r"\\server\profiles\user\.codex\fyagent-model-catalog.json");

    let result = set_codex_model_catalog_json_field(input, Some(unc_path)).unwrap();
    let parsed: toml::Value = toml::from_str(&result).unwrap();

    let written_path = parsed
        .get("model_catalog_json")
        .and_then(|v| v.as_str())
        .expect("model_catalog_json should be set");
    assert_eq!(
        written_path, FYAGENT_CODEX_MODEL_CATALOG_FILENAME,
        "should write only the relative filename, not the UNC path"
    );
}

#[test]
fn set_catalog_json_field_writes_filename_for_any_path() {
    let input = r#"model_provider = "custom"
model = "glm-5"
"#;
    let regular_path = Path::new("/Users/user/.codex/fyagent-model-catalog.json");

    let result = set_codex_model_catalog_json_field(input, Some(regular_path)).unwrap();
    let parsed: toml::Value = toml::from_str(&result).unwrap();

    assert_eq!(
        parsed.get("model_catalog_json").and_then(|v| v.as_str()),
        Some(FYAGENT_CODEX_MODEL_CATALOG_FILENAME),
        "should write only the relative filename, not the full path"
    );
}

#[test]
fn set_catalog_json_none_removes_fyagent_owned_by_filename() {
    // A config copied from another supported host may contain an absolute
    // path. The None arm still removes the FyAgent-owned file by name.
    let input = r#"model_catalog_json = "/Users/me/.codex/fyagent-model-catalog.json"
"#;
    let result = set_codex_model_catalog_json_field(input, None).unwrap();
    let parsed: toml::Value = toml::from_str(&result).unwrap();
    assert!(
        parsed.get("model_catalog_json").is_none(),
        "None arm should remove fyagent-owned field regardless of path format"
    );
}

#[test]
fn set_catalog_json_none_preserves_user_owned_catalog() {
    let input = r#"model_catalog_json = "/Users/me/.codex/my-custom-catalog.json"
"#;
    let result = set_codex_model_catalog_json_field(input, None).unwrap();
    let parsed: toml::Value = toml::from_str(&result).unwrap();
    assert_eq!(
        parsed.get("model_catalog_json").and_then(|v| v.as_str()),
        Some("/Users/me/.codex/my-custom-catalog.json"),
        "None arm should NOT remove user-owned catalog"
    );
}

#[test]
fn set_catalog_json_some_preserves_user_owned_catalog() {
    // When CC Switch generates a catalog (Some arm), it must still respect a
    // user-managed external catalog file instead of clobbering it with the
    // cc-switch-owned filename. Only an absent or cc-switch-owned pointer is
    // claimed; this mirrors the None arm's ownership rule.
    let input = r#"model_provider = "custom"
model = "glm-5"
model_catalog_json = "/Users/me/.codex/my-custom-catalog.json"
"#;
    let catalog_path = Path::new("/tmp/cc-switch-model-catalog.json");
    let result = set_codex_model_catalog_json_field(input, Some(catalog_path)).unwrap();
    let parsed: toml::Value = toml::from_str(&result).unwrap();
    assert_eq!(
        parsed.get("model_catalog_json").and_then(|v| v.as_str()),
        Some("/Users/me/.codex/my-custom-catalog.json"),
        "Some arm should NOT clobber a user-owned catalog (full path)"
    );
}

#[test]
fn set_catalog_json_some_preserves_user_owned_relative_filename() {
    // A bare custom filename (no directory component) is also user-owned
    // and must be preserved by the Some arm.
    let input = r#"model_provider = "custom"
model = "glm-5"
model_catalog_json = "my-custom-catalog.json"
"#;
    let catalog_path = Path::new("/tmp/cc-switch-model-catalog.json");
    let result = set_codex_model_catalog_json_field(input, Some(catalog_path)).unwrap();
    let parsed: toml::Value = toml::from_str(&result).unwrap();
    assert_eq!(
        parsed.get("model_catalog_json").and_then(|v| v.as_str()),
        Some("my-custom-catalog.json"),
        "Some arm should NOT clobber a relative user-owned catalog"
    );
}

#[test]
fn resolve_catalog_finds_relative_filename() {
    let config_text = r#"model_provider = "custom"
model_catalog_json = "fyagent-model-catalog.json"
"#;
    let base_dir = PathBuf::from("/Users/user/.codex");
    let result = resolve_fyagent_catalog_path(config_text, &base_dir);
    assert_eq!(
        result,
        Some(base_dir.join(FYAGENT_CODEX_MODEL_CATALOG_FILENAME)),
        "relative filename should resolve under base_dir for file I/O"
    );
}

#[test]
fn resolve_catalog_ignores_user_owned_relative() {
    let config_text = r#"model_catalog_json = "my-custom-catalog.json"
"#;
    let base_dir = PathBuf::from("/Users/user/.codex");
    let result = resolve_fyagent_catalog_path(config_text, &base_dir);
    assert_eq!(
        result, None,
        "user-owned catalog should not be claimed by FyAgent"
    );
}

#[test]
fn resolve_catalog_rejects_absolute_path_outside_config_dir() {
    let config_text = r#"model_catalog_json = "/tmp/secret/fyagent-model-catalog.json"
"#;
    let base_dir = PathBuf::from("/Users/user/.codex");
    let result = resolve_fyagent_catalog_path(config_text, &base_dir);
    assert_eq!(
        result, None,
        "absolute path outside ~/.codex must not be accepted"
    );
}

#[test]
fn resolve_catalog_accepts_absolute_path_inside_config_dir() {
    let config_text = r#"model_catalog_json = "/Users/user/.codex/fyagent-model-catalog.json"
"#;
    let base_dir = PathBuf::from("/Users/user/.codex");
    let result = resolve_fyagent_catalog_path(config_text, &base_dir);
    assert_eq!(
        result,
        Some(base_dir.join(FYAGENT_CODEX_MODEL_CATALOG_FILENAME)),
        "absolute path inside ~/.codex should be accepted"
    );
}

#[test]
fn resolve_catalog_rejects_traversal_to_parent_directory() {
    let config_text = r#"model_catalog_json = "../fyagent-model-catalog.json"
"#;
    let base_dir = PathBuf::from("/Users/user/.codex");
    let result = resolve_fyagent_catalog_path(config_text, &base_dir);
    assert_eq!(
        result, None,
        "relative traversal outside ~/.codex must not be accepted"
    );
}

#[test]
fn resolve_catalog_rejects_symlink_escaping_config_dir() {
    // 词法包含可被符号链接绕过：~/.codex/link -> 外部目录，
    // "link/fyagent-model-catalog.json" 词法上在 base 内，真实读取却落到
    // base 外。canonicalize 之后的二次校验必须拒绝。
    let temp = tempfile::tempdir().expect("tempdir");
    let base_dir = temp.path().join("codex");
    let outside_dir = temp.path().join("outside");
    fs::create_dir_all(&base_dir).expect("create base");
    fs::create_dir_all(&outside_dir).expect("create outside");
    let escaped_file = outside_dir.join(FYAGENT_CODEX_MODEL_CATALOG_FILENAME);
    fs::write(&escaped_file, r#"{"models":[]}"#).expect("write escaped catalog");

    #[cfg(target_os = "macos")]
    std::os::unix::fs::symlink(&outside_dir, base_dir.join("link")).expect("symlink");
    #[cfg(windows)]
    std::os::windows::fs::symlink_dir(&outside_dir, base_dir.join("link")).expect("symlink");

    let config_text = r#"model_catalog_json = "link/fyagent-model-catalog.json"
"#;
    let result = resolve_fyagent_catalog_path(config_text, &base_dir);
    assert_eq!(
        result, None,
        "symlink escaping the config dir must be rejected after canonicalization"
    );
}

#[test]
fn resolve_catalog_accepts_real_file_inside_config_dir() {
    // 存在于 base 内的真实文件：canonical 校验通过后仍应接受
    let temp = tempfile::tempdir().expect("tempdir");
    let base_dir = temp.path().join("codex");
    fs::create_dir_all(&base_dir).expect("create base");
    let catalog_file = base_dir.join(FYAGENT_CODEX_MODEL_CATALOG_FILENAME);
    fs::write(&catalog_file, r#"{"models":[]}"#).expect("write catalog");

    let config_text = r#"model_catalog_json = "fyagent-model-catalog.json"
"#;
    let result = resolve_fyagent_catalog_path(config_text, &base_dir);
    let resolved = result.expect("real file inside config dir should be accepted");
    assert_eq!(
        resolved.file_name().and_then(|n| n.to_str()),
        Some(FYAGENT_CODEX_MODEL_CATALOG_FILENAME)
    );
}

#[test]
fn set_catalog_json_none_removes_relative_path() {
    let input = r#"model_catalog_json = "fyagent-model-catalog.json"
"#;
    let result = set_codex_model_catalog_json_field(input, None).unwrap();
    let parsed: toml::Value = toml::from_str(&result).unwrap();
    assert!(
        parsed.get("model_catalog_json").is_none(),
        "None arm should remove relative FyAgent-owned field"
    );
}

#[test]
fn read_limited_string_rejects_oversized_file() {
    let temp = tempfile::tempdir().expect("tempdir");
    let path = temp.path().join("huge.json");
    let file = std::fs::File::create(&path).expect("create");
    file.set_len(MAX_CODEX_CATALOG_BYTES + 1).expect("set_len");

    let result = read_limited_string(&path, MAX_CODEX_CATALOG_BYTES);
    assert!(
        result.is_err(),
        "file larger than MAX_CODEX_CATALOG_BYTES must be rejected"
    );
}
