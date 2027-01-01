#![cfg(test)]
use super::*;

#[test]
#[serial_test::serial]
fn config_reliability_typed_builtin_provider_keeps_missing_npm_and_extensions() {
    let temp = tempfile::tempdir().unwrap();
    let _home = TestHomeGuard::set(temp.path());
    let config = serde_json::json!({
        "name": "Builtin", "vendorExtension": { "keep": true },
        "options": { "vendorOption": 7 },
        "models": { "m": { "vendorModel": [1,2], "limit": { "vendorLimit": 17 } } }
    });
    set_provider("builtin", config.clone()).unwrap();
    let typed: crate::provider::OpenCodeProviderConfig =
        serde_json::from_value(get_providers().unwrap()["builtin"].clone()).unwrap();
    assert!(typed.npm.is_none());
    set_provider("builtin", serde_json::to_value(typed).unwrap()).unwrap();
    assert_eq!(get_providers().unwrap()["builtin"], config);
}

struct TestHomeGuard(Option<std::ffi::OsString>, crate::settings::AppSettings);
impl TestHomeGuard {
    fn set(home: &std::path::Path) -> Self {
        let previous_env = std::env::var_os("FYAGENT_TEST_HOME");
        std::env::set_var("FYAGENT_TEST_HOME", home);
        let guard = Self(previous_env, crate::settings::get_settings());
        crate::settings::update_settings(Default::default()).unwrap();
        guard
    }
}
impl Drop for TestHomeGuard {
    fn drop(&mut self) {
        crate::settings::update_settings(self.1.clone()).unwrap();
        match self.0.take() {
            Some(value) => std::env::set_var("FYAGENT_TEST_HOME", value),
            None => std::env::remove_var("FYAGENT_TEST_HOME"),
        }
    }
}

struct EnvVarGuard {
    key: &'static str,
    previous: Option<std::ffi::OsString>,
}
impl EnvVarGuard {
    fn set(key: &'static str, value: &std::ffi::OsStr) -> Self {
        let guard = Self {
            key,
            previous: std::env::var_os(key),
        };
        std::env::set_var(key, value);
        guard
    }

    fn remove(key: &'static str) -> Self {
        let guard = Self {
            key,
            previous: std::env::var_os(key),
        };
        std::env::remove_var(key);
        guard
    }
}
impl Drop for EnvVarGuard {
    fn drop(&mut self) {
        match self.previous.take() {
            Some(value) => std::env::set_var(self.key, value),
            None => std::env::remove_var(self.key),
        }
    }
}

fn write_config(home: &std::path::Path, content: &str) {
    let dir = home.join(".config").join("opencode");
    std::fs::create_dir_all(&dir).expect("create config dir");
    std::fs::write(dir.join("opencode.json"), content).expect("write config");
}

#[test]
#[serial_test::serial]
fn database_default_uses_the_explicit_home_data_directory() {
    let temp = tempfile::tempdir().expect("tempdir");
    let _guard = TestHomeGuard::set(temp.path());
    let _data_home_guard = EnvVarGuard::remove(OPENCODE_DATA_HOME_ENV);
    let _database_guard = EnvVarGuard::remove("OPENCODE_DB");

    assert_eq!(
        get_opencode_db_path(),
        temp.path()
            .join(".local")
            .join("share")
            .join("opencode")
            .join("opencode.db")
    );
}

#[test]
fn data_directory_resolver_honors_a_non_empty_macos_override() {
    let home = Path::new("/Users/tester");

    assert_eq!(
        resolve_opencode_data_dir(home, Some(OsStr::new("/Volumes/opencode-data"))),
        PathBuf::from("/Volumes/opencode-data").join("opencode")
    );
    assert_eq!(
        resolve_opencode_data_dir(home, Some(OsStr::new(""))),
        home.join(".local").join("share").join("opencode")
    );
}

#[cfg(target_os = "macos")]
#[test]
#[serial_test::serial]
fn public_database_path_reads_the_macos_data_home_override() {
    let temp = tempfile::tempdir().expect("tempdir");
    let override_root = temp.path().join("data-root");
    let _guard = EnvVarGuard::set(OPENCODE_DATA_HOME_ENV, override_root.as_os_str());
    let _database_guard = EnvVarGuard::remove("OPENCODE_DB");

    assert_eq!(
        get_opencode_db_path(),
        override_root.join("opencode").join("opencode.db")
    );
}

#[cfg(target_os = "windows")]
#[test]
#[serial_test::serial]
fn public_database_path_ignores_the_elevated_windows_environment() {
    let temp = tempfile::tempdir().expect("tempdir");
    let ambient_root = temp.path().join("ambient-data-root");
    let _home_guard = TestHomeGuard::set(temp.path());
    let _ambient_guard = EnvVarGuard::set(OPENCODE_DATA_HOME_ENV, ambient_root.as_os_str());

    assert_eq!(
        get_opencode_db_path(),
        temp.path()
            .join(".local")
            .join("share")
            .join("opencode")
            .join("opencode.db")
    );
}

#[test]
#[serial_test::serial]
fn native_providers_take_precedence_independently_of_key_order() {
    let temp = tempfile::tempdir().unwrap();
    let _guard = TestHomeGuard::set(temp.path());
    let legacy =
        r#""provider":{"shared":{"npm":"@ai-sdk/anthropic"},"legacy":{"npm":"@ai-sdk/openai"}}"#;
    let native = r#""providers":{"shared":{"settings":{"baseURL":"https://native.example"}},"builtin":{"models":{"alias":{"modelID":"upstream"}}}}"#;
    for text in [
        format!("{{{legacy},{native}}}"),
        format!("{{{native},{legacy}}}"),
    ] {
        write_config(temp.path(), &text);
        let providers = get_providers_with_format().unwrap();
        assert_eq!(providers.len(), 3);
        assert_eq!(providers["legacy"].1, OpenCodeConfigFormat::V1);
        assert_eq!(providers["builtin"].1, OpenCodeConfigFormat::V2);
        assert_eq!(
            providers["shared"].0,
            json!({"settings":{"baseURL":"https://native.example"}})
        );
    }
}

#[test]
#[serial_test::serial]
fn native_provider_write_and_remove_preserve_other_declarations() {
    let temp = tempfile::tempdir().unwrap();
    let _guard = TestHomeGuard::set(temp.path());
    let original = json!({
        "model": "shared/model",
        "provider": {"shared": {"npm": "@ai-sdk/anthropic"}, "legacy": {"npm": "@ai-sdk/openai"}},
        "providers": {"shared": {}, "builtin": {"body": {"metadata": {"keep": true}}}},
        "mcp": {"servers": {"example": {"type": "remote", "url": "https://mcp.example"}}},
        "plugins": [{"package": "example", "options": {"keep": true}}]
    });
    write_config(temp.path(), &original.to_string());
    let native = json!({"models": {"model": {"variants": [
        {"id": "low", "settings": {"reasoningEffort": "low"}},
        {"id": "high", "body": {"reasoning": {"effort": "high"}}}
    ]}}});
    set_provider_with_format("shared", native.clone(), OpenCodeConfigFormat::V2).unwrap();
    let mut expected = original;
    expected["providers"]["shared"] = native;
    assert_eq!(read_opencode_config().unwrap(), expected);

    let before = std::fs::read(try_get_opencode_config_path().unwrap()).unwrap();
    assert!(set_provider("shared", json!({"npm": "@ai-sdk/anthropic"})).is_err());
    assert!(
        set_provider_with_format("shared", json!({"settings": []}), OpenCodeConfigFormat::V2)
            .is_err()
    );
    assert_eq!(
        std::fs::read(try_get_opencode_config_path().unwrap()).unwrap(),
        before
    );

    remove_provider("shared").unwrap();
    expected["providers"]
        .as_object_mut()
        .unwrap()
        .remove("shared");
    expected["provider"]
        .as_object_mut()
        .unwrap()
        .remove("shared");
    assert_eq!(read_opencode_config().unwrap(), expected);
    assert!(!get_providers().unwrap().contains_key("shared"));
}

#[test]
#[serial_test::serial]
fn malformed_native_provider_does_not_hide_legacy_or_rewrite_source() {
    let temp = tempfile::tempdir().unwrap();
    let _guard = TestHomeGuard::set(temp.path());
    let original = r#"{
            "provider": {"shared": {"npm": "@ai-sdk/openai"}},
            "providers": {"shared": {"package": false}, "valid": {}}
        }"#;
    write_config(temp.path(), original);
    let providers = get_providers_with_format().unwrap();
    assert_eq!(providers["shared"].1, OpenCodeConfigFormat::V1);
    assert_eq!(providers["valid"].1, OpenCodeConfigFormat::V2);
    assert_eq!(
        std::fs::read_to_string(try_get_opencode_config_path().unwrap()).unwrap(),
        original
    );
    let updated = json!({"npm": "@ai-sdk/openai", "options": {"apiKey": "fake-new"}});
    set_provider_with_format("shared", updated.clone(), OpenCodeConfigFormat::V1).unwrap();
    let mut expected: Value = serde_json::from_str(original).unwrap();
    expected["provider"]["shared"] = updated;
    assert_eq!(read_opencode_config().unwrap(), expected);
}

#[test]
#[serial_test::serial]
fn malformed_native_nested_fields_fall_back_to_legacy() {
    let temp = tempfile::tempdir().unwrap();
    let _guard = TestHomeGuard::set(temp.path());
    let legacy = json!({"npm": "@ai-sdk/openai", "options": {"apiKey": "fake-old"}});
    let mut invalid = vec![
        json!({"models": {"m": {"variants": {}}}}),
        json!({"settings": {"timeout": "1000"}}),
        json!({"settings": {"timeout": true}}),
        json!({"settings": {"timeout": null}}),
        json!({"settings": {"chunkTimeout": false}}),
        json!({"settings": {"compaction": {}}}),
        json!({"settings": {"compaction": {"type": "unknown"}}}),
        json!({"settings": {"transport": "sse"}}),
        json!({"headers": {"X-Tenant": 1}}),
        json!({"env": [1]}),
    ];
    for model in [
        json!(null),
        json!({"modelID": false}),
        json!({"family": []}),
        json!({"name": null}),
        json!({"package": {}}),
        json!({"disabled": "false"}),
        json!({"settings": null}),
        json!({"settings": {"compaction": "native"}}),
        json!({"headers": {"X-Tenant": false}}),
        json!({"body": []}),
        json!({"variants": [null]}),
        json!({"variants": [{}]}),
        json!({"variants": [{"id": 1}]}),
        json!({"variants": [{"id": "low", "settings": {"compaction": {"type": false}}}]}),
        json!({"variants": [{"id": "low", "headers": {"X-Tenant": null}}]}),
        json!({"variants": [{"id": "low", "body": []}]}),
        json!({"limit": []}),
        json!({"limit": {"context": "1000"}}),
        json!({"limit": {"input": 1.5}}),
        json!({"limit": {"output": null}}),
        json!({"limit": {"context": 9007199254740992_u64}}),
        json!({"capabilities": {"tools": true}}),
        json!({"capabilities": {"tools": "true", "input": [], "output": []}}),
        json!({"capabilities": {"tools": true, "input": "text", "output": []}}),
        json!({"capabilities": {"tools": true, "input": [], "output": [false]}}),
        json!({"compatibility": false}),
        json!({"compatibility": {"reasoningField": false}}),
        json!({"compatibility": {"maxTokensField": "tokens"}}),
        json!({"cost": {}}),
        json!({"cost": [{"input": 1}]}),
        json!({"cost": {"input": "1", "output": 2}}),
        json!({"cost": {"input": 1, "output": 2, "cache": {"read": false}}}),
        json!({"cost": {"input": 1, "output": 2, "cache": {"write": null}}}),
        json!({"cost": {"input": 1, "output": 2, "tier": {"type": "context"}}}),
        json!({"cost": {"input": 1, "output": 2, "tier": {"type": "other", "size": 10}}}),
        json!({"cost": {"input": 1, "output": 2, "tier": {"type": "context", "size": 1.5}}}),
    ] {
        invalid.push(json!({"models": {"m": model}}));
    }
    for key in [
        "requireReasoning",
        "requireFinishReason",
        "requireAssistantAfterTool",
        "supportsPromptCacheKey",
    ] {
        invalid.push(json!({"models": {"m": {"compatibility": {key: "true"}}}}));
    }
    for native in invalid {
        let original = json!({
            "provider": {"shared": legacy},
            "providers": {"shared": native, "native-only": native}
        });
        let source = original.to_string();
        write_config(temp.path(), &source);
        let providers = get_providers_with_format().unwrap();
        assert_eq!(providers.len(), 1, "{native}");
        assert_eq!(
            providers["shared"],
            (legacy.clone(), OpenCodeConfigFormat::V1),
            "{native}"
        );
        assert!(
            set_provider_with_format("shared", native.clone(), OpenCodeConfigFormat::V2).is_err(),
            "{native}"
        );
        assert_eq!(
            std::fs::read_to_string(try_get_opencode_config_path().unwrap()).unwrap(),
            source
        );
        let updated = json!({"npm": "@ai-sdk/openai", "options": {"apiKey": "fake-new"}});
        set_provider_with_format("shared", updated.clone(), OpenCodeConfigFormat::V1).unwrap();
        let mut expected = original;
        expected["provider"]["shared"] = updated;
        assert_eq!(read_opencode_config().unwrap(), expected);
    }
}

#[test]
#[serial_test::serial]
fn native_nested_fields_and_unknown_extensions_roundtrip() {
    let temp = tempfile::tempdir().unwrap();
    let _guard = TestHomeGuard::set(temp.path());
    let native = json!({
        "name": "Native", "package": "@opencode/ai/providers/openai", "canonical": "openai",
        "env": ["TEST_API_KEY"], "extension": [null, {"keep": true}],
        "settings": {"timeout": false, "chunkTimeout": 1.5, "transport": "websocket",
            "compaction": {"type": "native", "extension": true}, "custom": {"keep": null}},
        "headers": {"X-Tenant": "example"}, "body": {"metadata": {"keep": true}},
        "models": {"m": {
            "modelID": "upstream", "family": "gpt", "name": "Model", "package": "custom",
            "disabled": false, "extension": {"keep": [1, 2]},
            "settings": {"compaction": {"type": "summary"}, "timeout": "package-specific"},
            "headers": {"X-Model": "example"}, "body": {"custom": [null]},
            "limit": {"context": 1000.0, "input": -1, "output": 0, "extension": true},
            "capabilities": {"tools": false, "input": ["text", "custom"], "output": [], "extension": []},
            "compatibility": {"reasoningField": "custom", "requireReasoning": true,
                "maxTokensField": "max_tokens", "requireFinishReason": false,
                "requireAssistantAfterTool": true, "supportsPromptCacheKey": false, "extension": null},
            "cost": [{"input": 1.5, "output": 2, "cache": {"read": 0.5, "extension": true},
                "tier": {"type": "context", "size": 1000, "extension": null}, "extension": []}],
            "variants": [
                {"id": "high", "settings": {"compaction": {"type": "native"}, "transport": "custom"},
                    "headers": {"X-Variant": "example"}, "body": {"custom": true}, "extension": null},
                {"id": "low"}
            ]
        }}
    });
    for value in [
        native,
        json!({}),
        json!({"settings": {"timeout": 1000.5, "transport": "http"}}),
        json!({"models": {"m": {"cost": {"input": 0, "output": 0, "cache": {}}, "variants": []}}}),
        json!({"models": {"m": {"cost": [], "limit": {}, "compatibility": {"maxTokensField": "max_completion_tokens"}}}}),
    ] {
        let mut expected = json!({"provider": {"shared": {"npm": "@ai-sdk/openai"}}});
        write_config(temp.path(), &expected.to_string());
        set_provider_with_format("shared", value.clone(), OpenCodeConfigFormat::V2).unwrap();
        expected["providers"] = json!({"shared": value});
        assert_eq!(read_opencode_config().unwrap(), expected);
        assert_eq!(
            get_providers_with_format().unwrap()["shared"],
            (value, OpenCodeConfigFormat::V2)
        );
        assert!(set_provider_with_format(
            "shared",
            json!({"npm": "@ai-sdk/openai"}),
            OpenCodeConfigFormat::V1
        )
        .is_err());
        assert_eq!(read_opencode_config().unwrap(), expected);
    }
}

#[test]
#[serial_test::serial]
fn native_provider_with_v1_only_keys_still_takes_precedence() {
    let temp = tempfile::tempdir().unwrap();
    let _guard = TestHomeGuard::set(temp.path());
    // OpenCode ignores keys the native schema does not know, V1-only ones included.
    let native = json!({"settings": {"apiKey": "native"}, "options": {}});
    let renamed = json!({"npm": "@ai-sdk/openai", "options": {"apiKey": "k"}, "models": {"m": {"name": "M"}}});
    let source = json!({
        "provider": {"shared": {"npm": "@ai-sdk/openai", "options": {"apiKey": "legacy"}}},
        "providers": {"shared": native, "renamed": renamed}
    })
    .to_string();
    write_config(temp.path(), &source);

    let providers = get_providers_with_format().unwrap();
    assert_eq!(
        providers["shared"],
        (native.clone(), OpenCodeConfigFormat::V2)
    );
    assert_eq!(providers["renamed"], (renamed, OpenCodeConfigFormat::V2));
    assert!(set_provider_with_format(
        "shared",
        json!({"npm": "@ai-sdk/openai", "options": {"apiKey": "edited"}}),
        OpenCodeConfigFormat::V1
    )
    .is_err());
    assert_eq!(
        std::fs::read_to_string(try_get_opencode_config_path().unwrap()).unwrap(),
        source
    );
    // Format inference still treats V1-only keys as legacy when the source is unknown.
    assert_eq!(provider_format(&native, None), OpenCodeConfigFormat::V1);
    set_provider_with_format("shared", native.clone(), OpenCodeConfigFormat::V2).unwrap();
    assert_eq!(
        read_opencode_config().unwrap()["providers"]["shared"],
        native
    );
}

#[test]
fn native_provider_problem_names_the_invalid_field() {
    for (value, path) in [
        (json!(5), Some("")),
        (json!({}), None),
        (json!({"settings": {"timeout": "1"}}), Some("settings")),
        (json!({"headers": {"X": 1}}), Some("headers")),
        (json!({"models": []}), Some("models")),
        (json!({"models": {"m": null}}), Some("models.m")),
        (
            json!({"models": {"m": {"limit": {"input": "1"}}}}),
            Some("models.m.limit"),
        ),
        (
            json!({"models": {"m": {"variants": {}}}}),
            Some("models.m.variants"),
        ),
        (
            json!({"models": {"m": {"settings": {"compaction": {}}}}}),
            Some("models.m.settings"),
        ),
    ] {
        assert_eq!(native_provider_problem(&value).as_deref(), path, "{value}");
    }
    let err = validate_native_provider("p", &json!({"models": {"m": {"cost": {}}}}))
        .unwrap_err()
        .to_string();
    assert!(err.contains("models.m.cost"), "{err}");
}

#[test]
#[serial_test::serial]
fn removing_a_legacy_provider_leaves_an_invalid_native_declaration() {
    let temp = tempfile::tempdir().unwrap();
    let _guard = TestHomeGuard::set(temp.path());
    write_config(
        temp.path(),
        r#"{"provider":{"shared":{"npm":"@ai-sdk/openai"}},"providers":{"shared":{"package":false},"orphan":{"package":false}}}"#,
    );
    remove_provider("shared").unwrap();
    remove_provider("orphan").unwrap();
    assert_eq!(
        read_opencode_config().unwrap(),
        json!({"provider": {}, "providers": {"shared": {"package": false}}})
    );
}

#[test]
fn provider_fragment_picks_from_a_full_config_like_the_reader() {
    let legacy = json!({"npm": "@ai-sdk/openai"});
    let full =
        |native: Value| json!({"provider": {"shared": legacy}, "providers": {"shared": native}});
    assert_eq!(
        provider_fragment("shared", &full(json!({"package": false})), None).unwrap(),
        (&legacy, OpenCodeConfigFormat::V1)
    );
    assert_eq!(
        provider_fragment("shared", &full(json!({})), None).unwrap(),
        (&json!({}), OpenCodeConfigFormat::V2)
    );
    // Without a legacy entry an invalid native one is still chosen, so that
    // validation reports its field instead of an unrelated fallback.
    assert_eq!(
        provider_fragment(
            "shared",
            &json!({"providers": {"shared": {"package": false}}}),
            None
        )
        .unwrap()
        .1,
        OpenCodeConfigFormat::V2
    );
    assert!(provider_fragment("other", &full(json!({})), None).is_err());
    assert_eq!(
        provider_fragment("shared", &json!({}), Some(OpenCodeConfigFormat::V2)).unwrap(),
        (&json!({}), OpenCodeConfigFormat::V2)
    );
}

#[test]
#[serial_test::serial]
fn read_rejects_non_object_root_instead_of_panicking_downstream() {
    let temp = tempfile::tempdir().expect("tempdir");
    let _guard = TestHomeGuard::set(temp.path());

    // 顶层数组/标量会让下游 `config["provider"] = …` 触发 serde_json panic。
    // 顶层 null 例外——serde_json 会把它自动升级成对象，本来就不炸。
    for malformed in ["[]", "[{\"a\":1}]", "42", "\"oops\""] {
        write_config(temp.path(), malformed);
        let result = read_opencode_config();
        assert!(
            result.is_err(),
            "non-object root must be rejected: {malformed}"
        );
    }

    write_config(temp.path(), "{\"model\": \"x\"}");
    assert!(
        read_opencode_config().is_ok(),
        "a normal object config must still load"
    );
}

#[test]
#[serial_test::serial]
fn set_mcp_server_normalizes_non_object_section() {
    let temp = tempfile::tempdir().expect("tempdir");
    let _guard = TestHomeGuard::set(temp.path());

    // `"mcp": []` 时旧代码的 as_object_mut 返回 None → 写入静默失效
    write_config(temp.path(), "{\"model\": \"keep-me\", \"mcp\": []}");

    set_mcp_server("echo", json!({"command": "npx"})).expect("set must succeed");

    let config = read_opencode_config().expect("reload");
    assert_eq!(
        config["mcp"]["echo"]["command"], "npx",
        "server must actually be written"
    );
    assert_eq!(
        config["model"], "keep-me",
        "unrelated user config must be preserved"
    );
}

#[test]
#[serial_test::serial]
fn unicode_line_comments_do_not_panic_or_poison_later_writes() {
    let temp = tempfile::tempdir().unwrap();
    let _home = TestHomeGuard::set(temp.path());
    std::fs::create_dir_all(get_opencode_dir()).unwrap();
    let path = get_opencode_dir().join("opencode.jsonc");

    for suffix in [
        "// 中文",
        "// 😀",
        "/* 中文 */ // 尾",
        "// ab\u{2028}",
        "// 中文\u{2028}",
        "// ab\u{2029}",
        "// 中文\u{2029}",
    ] {
        let source = format!("{{\"provider\":{{}}}} {suffix}");
        std::fs::write(&path, &source).unwrap();

        // Startup import uses this read path without holding the write lock.
        let read = std::panic::catch_unwind(read_opencode_config)
            .expect("valid Unicode line comments must not panic during reads")
            .unwrap();
        assert_eq!(read, json!({"provider":{}}));
        assert_eq!(std::fs::read(&path).unwrap(), source.as_bytes());

        // These inputs used to unwind while holding opencode_config_lock.
        std::panic::catch_unwind(|| set_provider("first", json!({"name":"First"})))
            .expect("valid Unicode line comments must not panic during edits")
            .unwrap();
        assert!(!opencode_config_lock().is_poisoned());
        assert!(std::fs::read_to_string(&path).unwrap().ends_with(suffix));

        // Repeat the reported recovery scenario: replace the config with plain
        // JSON and verify all three writers still work in the same process.
        std::fs::write(&path, "{}").unwrap();
        set_provider("next", json!({"name":"Next"})).unwrap();
        set_mcp_server("tool", json!({"type":"local","command":["echo"]})).unwrap();
        add_plugin("oh-my-openagent@latest").unwrap();
        assert_eq!(
            read_opencode_config().unwrap(),
            json!({
                "provider":{"next":{"name":"Next"}},
                "mcp":{"tool":{"type":"local","command":["echo"]}},
                "plugin":["oh-my-openagent@latest"]
            })
        );
    }
}

#[test]
fn remove_missing_plugin_does_not_create_config_file() {
    let temp = tempfile::tempdir().expect("tempdir");
    let path = temp.path().join("opencode.json");

    let result = edit_config(
        || Ok(path.clone()),
        |config| remove_plugins(config, &["oh-my-openagent"]),
    )
    .unwrap();

    assert!(!result);
    assert!(!path.exists());
}

#[test]
fn remove_missing_plugin_preserves_existing_source() {
    let temp = tempfile::tempdir().expect("tempdir");
    let path = temp.path().join("opencode.json");
    let original = r#"{
  // Keep formatting when the target plugin is absent.
  "plugin": ["unrelated-plugin"],
  "theme": "dark",
}"#;
    std::fs::write(&path, original).unwrap();

    let result = edit_config(
        || Ok(path.clone()),
        |config| remove_plugins(config, &["oh-my-openagent"]),
    )
    .unwrap();

    assert!(!result);
    assert_eq!(std::fs::read_to_string(&path).unwrap(), original);
}

#[test]
fn add_existing_plugin_preserves_existing_source() {
    let temp = tempfile::tempdir().expect("tempdir");
    let path = temp.path().join("opencode.json");
    let original = r#"{
  // Keep comments and formatting when the plugin is already configured.
  plugin: ['oh-my-openagent@latest'],
  theme: 'dark',
}"#;
    std::fs::write(&path, original).unwrap();

    edit_config(
        || Ok(path.clone()),
        |config| insert_plugin(config, "oh-my-openagent@latest"),
    )
    .unwrap();

    assert_eq!(std::fs::read_to_string(&path).unwrap(), original);
}

#[cfg(target_os = "macos")]
#[test]
#[serial_test::serial]
fn path_disclosure_does_not_fall_back_after_probe_error() {
    let temp = tempfile::tempdir().unwrap();
    let _guard = TestHomeGuard::set(temp.path());
    let dir = get_opencode_dir();
    std::fs::create_dir_all(&dir).unwrap();
    let jsonc = dir.join("opencode.jsonc");
    std::os::unix::fs::symlink(&jsonc, &jsonc).unwrap();
    std::fs::write(dir.join("opencode.json"), "{}").unwrap();

    assert!(try_get_opencode_config_path().is_err());
    assert!(get_opencode_config_path().is_err());
}

#[test]
#[serial_test::serial]
fn selection_and_crud_preserve_selected_file_and_leave_other_file_untouched() {
    for custom in [false, true] {
        for (has_json, has_jsonc) in [(false, false), (true, false), (false, true), (true, true)] {
            let temp = tempfile::tempdir().unwrap();
            let _guard = TestHomeGuard::set(temp.path());
            let dir = if custom {
                let dir = temp.path().join("custom");
                crate::settings::update_settings(crate::settings::AppSettings {
                    opencode_config_dir: Some(dir.to_string_lossy().into_owned()),
                    ..Default::default()
                })
                .unwrap();
                dir
            } else {
                temp.path().join(".config/opencode")
            };
            std::fs::create_dir_all(&dir).unwrap();
            let json_path = dir.join("opencode.json");
            let jsonc_path = dir.join("opencode.jsonc");
            let original = "{\r\n\t/* 中文注释 */\r\n\t\"model\": \"keep\", // 模型\r\n\t\"provider\": {},\r\n\t\"mcp\": {},\r\n}\r\n";
            if has_json {
                std::fs::write(&json_path, original).unwrap();
            }
            if has_jsonc {
                std::fs::write(&jsonc_path, original).unwrap();
            }
            let selected = if has_jsonc { &jsonc_path } else { &json_path };
            assert_eq!(try_get_opencode_config_path().unwrap(), *selected);
            remove_provider("missing").unwrap();
            remove_mcp_server("missing").unwrap();
            assert_eq!(selected.exists(), has_json || has_jsonc);

            for value in ["first", "updated"] {
                set_provider("escaped\"供应商", json!({"options":{"apiKey":value}})).unwrap();
                set_mcp_server("tool", json!({"type":"local","command":[value]})).unwrap();
                assert_eq!(
                    get_providers().unwrap()["escaped\"供应商"]["options"]["apiKey"],
                    value
                );
                assert_eq!(get_mcp_servers().unwrap()["tool"]["command"][0], value);
                let before = std::fs::read(selected).unwrap();
                let modified = std::fs::metadata(selected).unwrap().modified().unwrap();
                set_provider("escaped\"供应商", json!({"options":{"apiKey":value}})).unwrap();
                set_mcp_server("tool", json!({"type":"local","command":[value]})).unwrap();
                assert_eq!(std::fs::read(selected).unwrap(), before);
                assert_eq!(
                    std::fs::metadata(selected).unwrap().modified().unwrap(),
                    modified
                );
            }
            add_plugin("unrelated").unwrap();
            add_plugin("oh-my-opencode@latest").unwrap();
            assert_eq!(
                read_opencode_config().unwrap()["plugin"],
                json!(["unrelated", "oh-my-openagent@latest"])
            );
            add_plugin("oh-my-opencode-slim@latest").unwrap();
            assert_eq!(
                read_opencode_config().unwrap()["plugin"],
                json!(["unrelated", "oh-my-opencode-slim@latest"])
            );
            assert!(remove_plugins_by_prefixes(&SLIM_OMO_PLUGIN_PREFIXES).unwrap());
            assert_eq!(
                read_opencode_config().unwrap()["plugin"],
                json!(["unrelated"])
            );
            remove_provider("escaped\"供应商").unwrap();
            remove_mcp_server("tool").unwrap();
            assert!(get_providers().unwrap().is_empty());
            assert!(get_mcp_servers().unwrap().is_empty());
            let saved = std::fs::read_to_string(selected).unwrap();
            if has_json || has_jsonc {
                assert!(saved.contains("\t/* 中文注释 */\r\n\t\"model\": \"keep\", // 模型\r\n"));
                assert!(!saved.replace("\r\n", "").contains('\n'));
            }
            if has_json && has_jsonc {
                assert_eq!(std::fs::read_to_string(&json_path).unwrap(), original);
            }
            assert_eq!(jsonc_path.exists(), has_jsonc);
            assert_eq!(json_path.exists(), has_json || !has_jsonc);
        }
    }
}

#[test]
#[serial_test::serial]
fn invalid_selected_config_never_falls_back_or_overwrites_files() {
    let temp = tempfile::tempdir().unwrap();
    let _guard = TestHomeGuard::set(temp.path());
    write_config(temp.path(), "{\"model\":\"fallback\"}");
    let path = get_opencode_dir().join("opencode.jsonc");
    for invalid in ["{broken", "[]", "null", "42", "\"text\""] {
        std::fs::write(&path, invalid).unwrap();
        assert!(read_opencode_config().is_err());
        assert!(set_provider("p", json!({})).is_err());
        assert!(remove_provider("p").is_err());
        assert!(set_mcp_server("m", json!({})).is_err());
        assert!(remove_mcp_server("m").is_err());
        assert!(add_plugin("oh-my-openagent").is_err());
        assert!(remove_plugins_by_prefixes(&STANDARD_OMO_PLUGIN_PREFIXES).is_err());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), invalid);
    }
    assert_eq!(
        std::fs::read_to_string(get_opencode_dir().join("opencode.json")).unwrap(),
        "{\"model\":\"fallback\"}"
    );
    std::fs::remove_file(&path).unwrap();
    std::fs::create_dir(&path).unwrap();
    assert!(read_opencode_config().is_err());
    assert!(set_provider("p", json!({})).is_err());
}

#[test]
fn edits_detect_external_changes_and_pin_the_selected_path() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("opencode.json");
    for original in [None, Some("{}")] {
        if let Some(original) = original {
            std::fs::write(&path, original).unwrap();
        }
        let error = edit_config(
            || resolve_config_path(temp.path()),
            |value| {
                value["model"] = json!("ours");
                std::fs::write(&path, "{\"model\":\"external\"}").unwrap();
            },
        )
        .unwrap_err();
        assert!(error.to_string().contains("changed on disk"));
        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            "{\"model\":\"external\"}"
        );
    }
    edit_config(
        || resolve_config_path(temp.path()),
        |value| {
            value["model"] = json!("ours");
            std::fs::write(temp.path().join("opencode.jsonc"), "{}").unwrap();
        },
    )
    .unwrap();
    assert_eq!(
        read_opencode_config_from_path(&path).unwrap()["model"],
        "ours"
    );
    assert_eq!(
        std::fs::read_to_string(temp.path().join("opencode.jsonc")).unwrap(),
        "{}"
    );
    assert!(edit_config(
        || Ok(path.clone()),
        |value| {
            value["model"] = json!("next");
            std::fs::remove_file(&path).unwrap();
        }
    )
    .is_err());
    assert!(!path.exists());
}

#[test]
fn path_lookup_propagates_access_errors() {
    let temp = tempfile::tempdir().unwrap();
    assert!(resolve_config_path(&temp.path().join("invalid\0directory")).is_err());
}

#[cfg(windows)]
#[test]
fn unreadable_selected_file_never_falls_back() {
    use std::os::windows::fs::OpenOptionsExt;
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("opencode.jsonc");
    std::fs::write(&path, "{}").unwrap();
    std::fs::write(temp.path().join("opencode.json"), "{\"keep\":true}").unwrap();
    let held = std::fs::OpenOptions::new()
        .read(true)
        .share_mode(0)
        .open(&path)
        .unwrap();
    assert!(edit_config(
        || resolve_config_path(temp.path()),
        |value| value["new"] = json!(true)
    )
    .is_err());
    drop(held);
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "{}");
    assert_eq!(
        std::fs::read_to_string(temp.path().join("opencode.json")).unwrap(),
        "{\"keep\":true}"
    );
}

#[test]
fn invalid_output_never_overwrites_original_config() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("opencode.jsonc");
    let original = "{/* keep */\"model\":\"original\"}";
    std::fs::write(&path, original).unwrap();
    for parseable in [false, true] {
        let _guard = opencode_config_lock().lock().unwrap();
        let mut document = OpenCodeDocument::load(&path).unwrap();
        document
            .document
            .apply(&json!({"model":"changed"}))
            .unwrap();
        document.document.corrupt_output_for_test(parseable);
        assert!(document.save().is_err());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), original);
    }
}
