use super::*;
use serial_test::serial;
use std::fs;

const FIRST: &str = "fyagent-openai-opencode-0123456789abcdef01234567";
const NEXT: &str = "fyagent-xai-opencode-76543210fedcba9876543210";
const LOCAL: &str = "http://127.0.0.1:3210";
const ORIGINAL: &str = r#"{
  // user note
  "model": "user/original",
  "provider": {"user": {"options": {"apiKey":"fixture-secret"}, "models":{"old":{}, "original":{}}}},
  "providers": {"native": {"custom":true}},
  "plugin": ["example"]
}"#;

fn provider(id: &str) -> Provider {
    let mut provider = Provider::with_id(
        id.into(),
        "synthetic".into(),
        json!({
            "npm":"@ai-sdk/openai", "name":"ChatGPT subscription",
            "options":{"baseURL":"https://example.invalid", "apiKey": PROXY_TOKEN_PLACEHOLDER},
            "models":{"chosen":{"name":"chosen"}}
        }),
        None,
    );
    provider.meta = Some(crate::provider::ProviderMeta {
        provider_type: Some(
            if id == FIRST {
                "codex_oauth"
            } else {
                "xai_oauth"
            }
            .into(),
        ),
        ..Default::default()
    });
    provider
}

fn fixture(source: Option<&str>, run: impl FnOnce(&ProxyService, &Path)) {
    let root = tempfile::tempdir().unwrap();
    let _home = crate::config::TestHomeGuard::set(root.path());
    crate::settings::reload_settings().unwrap();
    let path = get_opencode_config_path().unwrap();
    assert_eq!(path, root.path().join(".config/opencode/opencode.json"));
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    if let Some(source) = source {
        fs::write(&path, source).unwrap();
    }
    let service = ProxyService::new(Arc::new(Database::memory().unwrap()));
    bind(&service, FIRST);
    run(&service, &path);
}

fn bind(service: &ProxyService, id: &str) {
    let _guard = crate::opencode_config::lock_opencode_config();
    service
        .project_opencode_managed_locked(&provider(id), LOCAL)
        .unwrap();
}

fn read_delta(service: &ProxyService) -> String {
    service.opencode_backup().unwrap().unwrap()
}

#[test]
#[serial]
fn external_model_add_edit_delete_and_comments_survive_rebind_and_unbind() {
    fixture(Some(ORIGINAL), |service, path| {
        let record = read_delta(service);
        assert_eq!(
            serde_json::from_str::<Value>(&record).unwrap()["version"],
            2
        );
        for unrelated in [
            "fixture-secret",
            "plugin",
            "native",
            "projected",
            "before",
            "apiKey",
        ] {
            assert!(!record.contains(unrelated));
        }
        let mut desired = read_config().unwrap();
        service.validate_opencode_model_edit(&desired).unwrap();
        desired["provider"]["third"] = json!({"models":{"new":{"name":"keep"}}});
        desired["provider"]["user"]["models"] = json!({"original":{"name":"edited"}});
        desired["unknown"] = json!({"retain":[1, 2, 3]});
        service.validate_opencode_model_edit(&desired).unwrap();
        let mut doc = parse_document(&fs::read(path).unwrap()).unwrap();
        doc.apply(&desired).unwrap();
        let changed = format!("// added later\n{}", doc.validated_source().unwrap());
        fs::write(path, changed).unwrap();
        // Ordinary model saves rotate the sidecar. It cannot replace live edits.
        fs::write(path.with_file_name("opencode.json.backup"), b"{}").unwrap();
        bind(service, NEXT);
        assert!(read_config().unwrap()["provider"].get(FIRST).is_none());
        service.restore_opencode_managed().unwrap();
        let text = fs::read_to_string(path).unwrap();
        assert!(text.contains("// added later") && text.contains("// user note"));
        desired["provider"].as_object_mut().unwrap().remove(FIRST);
        desired["model"] = json!("user/original");
        assert_eq!(read_config().unwrap(), desired);
        service.restore_opencode_managed().unwrap();
        assert_eq!(fs::read_to_string(path).unwrap(), text);
    });
}

#[test]
#[serial]
fn exact_rebind_restores_original_or_absent_file_and_distinguishes_null() {
    for original in [
        Some(ORIGINAL),
        None,
        Some(r#"{"model":null,"provider":{}}"#),
    ] {
        fixture(original, |service, path| {
            bind(service, NEXT);
            service.restore_opencode_managed().unwrap();
            assert_eq!(fs::read(path).ok().as_deref(), original.map(str::as_bytes));
        });
    }
}

#[test]
#[serial]
fn changed_owned_fields_missing_slots_and_native_shadows_are_never_removed() {
    fixture(Some(ORIGINAL), |service, path| {
        let record = read_delta(service);
        let valid = read_config().unwrap();
        for case in 0..6 {
            let mut changed = valid.clone();
            match case {
                0 => changed["model"] = json!("user/original"),
                1 => {
                    changed["provider"][FIRST]["options"]["baseURL"] =
                        json!("https://example.invalid")
                }
                2 => {
                    changed["provider"].as_object_mut().unwrap().remove(FIRST);
                }
                3 => changed["providers"][FIRST] = json!({}),
                4 => changed["provider"][NEXT] = json!({}),
                _ => changed["provider"][FIRST]["unknown"] = json!(true),
            }
            let bytes = serde_json::to_vec(&changed).unwrap();
            fs::write(path, &bytes).unwrap();
            assert!(service.validate_opencode_model_edit(&changed).is_err());
            assert!(service
                .validate_opencode_managed_projection(&provider(NEXT))
                .is_err());
            assert!(service.restore_opencode_managed().is_err());
            assert_eq!(fs::read(path).unwrap(), bytes);
            assert_eq!(read_delta(service), record);
        }
    });
}

#[test]
#[serial]
fn legacy_and_unknown_records_block_edits_only_exact_legacy_can_recover() {
    fixture(Some(ORIGINAL), |service, path| {
        let valid = read_config().unwrap();
        let bytes = fs::read(path).unwrap();
        let original = ORIGINAL.as_bytes();
        let legacy = json!({"version":1,"original":original,"before":original,"projected":valid,
                            "postimage_sha256":hash(&bytes)});
        for case in 0..3 {
            let mut invalid = legacy.clone();
            match case {
                0 => invalid["version"] = json!(7),
                1 => {
                    invalid.as_object_mut().unwrap().remove("before");
                }
                _ => invalid["original"] = json!(b"{}"),
            }
            service
                .db
                .save_live_backup_sync("opencode", &invalid.to_string())
                .unwrap();
            assert!(service.validate_opencode_model_edit(&valid).is_err());
            assert!(service.restore_opencode_managed().is_err());
            assert_eq!(fs::read(path).unwrap(), bytes);
        }
        service
            .db
            .save_live_backup_sync("opencode", &legacy.to_string())
            .unwrap();
        assert!(service.validate_opencode_model_edit(&valid).is_err());
        let changed = [b"// external\n".as_slice(), &bytes].concat();
        fs::write(path, &changed).unwrap();
        assert!(service.restore_opencode_managed().is_err());
        assert_eq!(fs::read(path).unwrap(), changed);
        fs::write(path, &bytes).unwrap();
        service.restore_opencode_managed().unwrap();
        assert_eq!(fs::read(path).unwrap(), original);
    });
}

#[test]
#[serial]
fn interrupted_rebind_recovers_before_and_after_publishing_file() {
    for after in [false, true] {
        fixture(Some(ORIGINAL), |service, path| {
            let before = fs::read(path).unwrap();
            let mut config = read_config().unwrap();
            let delta = Delta::project(
                service.opencode_delta().unwrap(),
                path,
                Some(&before),
                &mut config,
                &provider(NEXT),
                LOCAL,
            )
            .unwrap();
            service.persist_opencode_delta(&delta).unwrap();
            if after {
                write_opencode_config_value(&config).unwrap();
            }
            assert!(service
                .validate_opencode_model_edit(&read_config().unwrap())
                .is_err());
            service.restore_opencode_managed().unwrap();
            assert_eq!(fs::read_to_string(path).unwrap(), ORIGINAL);
        });
    }
}

#[test]
#[serial]
fn proof_is_bound_to_the_selected_file_and_rejects_ambiguous_entries() {
    fixture(Some(ORIGINAL), |service, path| {
        let bytes = fs::read(path).unwrap();
        let other = path.with_extension("jsonc");
        fs::write(&other, &bytes).unwrap();
        assert!(service
            .validate_opencode_model_edit(&read_config().unwrap())
            .is_err());
        assert!(service.restore_opencode_managed().is_err());
        assert_eq!(fs::read(&other).unwrap(), bytes);
        fs::remove_file(other).unwrap();
        let original = String::from_utf8(bytes).unwrap();
        for changed in [
            original.replacen('{', "{ \"model\":\"user/shadow\",", 1),
            original.replacen(
                &format!("\"{FIRST}\""),
                &format!("\"{FIRST}\": {{}}, \"{FIRST}\""),
                1,
            ),
        ] {
            assert_ne!(changed, original);
            fs::write(path, &changed).unwrap();
            let parsed = crate::opencode_config::read_opencode_config().unwrap();
            assert!(service.validate_opencode_model_edit(&parsed).is_err());
            assert!(service.restore_opencode_managed().is_err());
            assert_eq!(fs::read_to_string(path).unwrap(), changed);
        }
    });
}

#[test]
fn unproven_slots_and_invalid_saved_options_are_not_admitted() {
    let mut stored = provider(FIRST);
    stored.settings_config["options"] = json!("malformed");
    assert!(projected_provider(&stored, LOCAL).is_err());
    let mut config = json!({"provider": {"user": {"models":{}}}});
    assert!(delta::validate_slots(&config, None).is_ok());
    config["provider"][FIRST] = json!({});
    assert!(delta::validate_slots(&config, None).is_err());
    assert!(delta::validate_slots(&json!({"model":format!("{FIRST}/chosen")}), None).is_err());
}
