use super::*;

#[cfg(target_os = "macos")]
#[test]
fn codex_cli_candidates_are_non_empty_on_macos() {
    let candidates = codex_cli_candidates();
    assert!(
        candidates
            .iter()
            .any(|candidate| candidate == Path::new("codex")),
        "codex CLI candidates must include the PATH entry"
    );
}

#[cfg(target_os = "macos")]
#[test]
fn codex_bundled_models_command_uses_expected_program_and_args() {
    let command = codex_bundled_models_command(Path::new("codex")).unwrap();
    assert_eq!(command.get_program(), "codex");
    assert_eq!(
        command
            .get_args()
            .map(|arg| arg.to_string_lossy().into_owned())
            .collect::<Vec<_>>(),
        ["debug", "models", "--bundled"]
    );
}

#[test]
fn formal_windows_build_never_runs_user_codex_cli_fallback() {
    assert!(!codex_bundled_cli_allowed(true, true));
    assert!(codex_bundled_cli_allowed(true, false));
    assert!(codex_bundled_cli_allowed(false, true));
}

#[test]
fn successful_model_catalog_template_load_is_cached() {
    use std::cell::Cell;

    let cache = OnceCell::new();
    let calls = Cell::new(0);
    let first = get_or_load_codex_model_catalog_template(&cache, || {
        calls.set(calls.get() + 1);
        Ok(json!({ "slug": "first" }))
    })
    .expect("first template load");
    let second = get_or_load_codex_model_catalog_template(&cache, || {
        calls.set(calls.get() + 1);
        Ok(json!({ "slug": "second" }))
    })
    .expect("cached template load");

    assert_eq!(first, json!({ "slug": "first" }));
    assert_eq!(second, first);
    assert_eq!(calls.get(), 1, "successful template should load only once");
}

#[test]
fn failed_model_catalog_template_load_can_retry() {
    use std::cell::Cell;

    let cache = OnceCell::new();
    let calls = Cell::new(0);
    let first = get_or_load_codex_model_catalog_template(&cache, || {
        calls.set(calls.get() + 1);
        Err(AppError::Message("temporary failure".to_string()))
    });
    assert!(first.is_err());

    let second = get_or_load_codex_model_catalog_template(&cache, || {
        calls.set(calls.get() + 1);
        Ok(json!({ "slug": "recovered" }))
    })
    .expect("retry template load");

    assert_eq!(second, json!({ "slug": "recovered" }));
    assert_eq!(calls.get(), 2, "failed loads must not poison the cache");
}

#[test]
fn codex_cli_candidates_include_user_node_manager_bins() {
    let temp_home = tempfile::tempdir().expect("create temp home");
    let home = temp_home.path();
    let expected = [
        home.join(".nvm/versions/node/v22.14.0/bin/codex"),
        home.join(".volta/bin/codex"),
        home.join(".asdf/shims/codex"),
        home.join(".local/share/mise/shims/codex"),
        home.join(".local/share/fnm/node-versions/v22.14.0/installation/bin/codex"),
    ];

    for candidate in &expected {
        std::fs::create_dir_all(candidate.parent().expect("candidate parent"))
            .expect("create candidate parent");
        std::fs::write(candidate, "").expect("create candidate");
    }

    let mut candidates = Vec::new();
    let mut seen = HashSet::new();
    push_home_codex_cli_candidates(&mut candidates, &mut seen, home);

    for candidate in expected {
        assert!(
            candidates.contains(&candidate),
            "user-level Codex CLI candidate should be discovered: {}",
            candidate.display()
        );
    }
}

#[test]
fn codex_cli_candidates_deduplicate_entries() {
    let temp_home = tempfile::tempdir().expect("create temp home");
    let home = temp_home.path();
    let candidate = home.join(".volta/bin/codex");
    std::fs::create_dir_all(candidate.parent().expect("candidate parent"))
        .expect("create candidate parent");
    std::fs::write(&candidate, "").expect("create candidate");

    let mut candidates = Vec::new();
    let mut seen = HashSet::new();
    push_existing_codex_cli_candidate(&mut candidates, &mut seen, candidate.clone());
    push_home_codex_cli_candidates(&mut candidates, &mut seen, home);

    assert_eq!(
        candidates.iter().filter(|path| **path == candidate).count(),
        1,
        "duplicate candidates should be removed"
    );
}

#[test]
fn static_template_is_valid_json_with_slug() {
    let template =
        load_codex_model_template_static().expect("static template must parse as valid JSON");
    assert_eq!(
        template.get("slug").and_then(|v| v.as_str()),
        Some("gpt-5.5"),
        "static template slug must be gpt-5.5"
    );
}

#[test]
fn static_template_has_required_keys() {
    let template =
        load_codex_model_template_static().expect("static template must parse as valid JSON");
    for key in &[
        "model_messages",
        "base_instructions",
        "context_window",
        "display_name",
    ] {
        assert!(
            template.get(key).is_some(),
            "static template must contain key '{key}'"
        );
    }
}
