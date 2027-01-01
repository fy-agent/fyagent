#![cfg(test)]
use super::*;
use crate::services::managed_auth::now_timestamp;
use serde_json::json;
use tempfile::tempdir;

fn write_fixture(path: &Path, value: &Value) {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).unwrap();
    }
    fs::write(path, serde_json::to_vec_pretty(value).unwrap()).unwrap();
}

fn leak_scan(value: &Value) {
    let text = value.to_string().to_ascii_lowercase();
    for forbidden in [
        "access_token",
        "refresh_token",
        "id_token",
        "authorization_code",
        "device_code",
        "secretref",
        "secret_ref",
        "verifier",
        "rt-secret",
        "sk-secret",
        "auth.json",
    ] {
        assert!(!text.contains(forbidden), "leaked {forbidden}: {text}");
    }
}

#[test]
fn auth_json_map_zeroizes_nested_token_values() {
    let mut raw = AuthJsonMap(
        json!({
            "openai": {"access": "access-test", "refresh": "refresh-test"},
            "custom": {"nested": ["secret-test", {"key": "api-test"}]}
        })
        .as_object()
        .unwrap()
        .clone(),
    );
    raw.zeroize();
    assert_eq!(raw["openai"]["access"], "");
    assert_eq!(raw["openai"]["refresh"], "");
    assert_eq!(raw["custom"]["nested"][0], "");
    assert_eq!(raw["custom"]["nested"][1]["key"], "");
}

#[test]
fn commit_map_write_failure_preserves_input_and_blocker() {
    let dir = tempdir().unwrap();
    let blocker = dir.path().join("blocked-parent");
    fs::write(&blocker, b"keep-parent").unwrap();
    let path = blocker.join("auth.json");
    let raw =
        json!({"openai": {"type": "oauth", "access": "access-test", "refresh": "refresh-test"}})
            .as_object()
            .unwrap()
            .clone();
    assert_eq!(
        commit_map(&path, &raw, None).unwrap_err(),
        OpencodeAuthError::Io
    );
    assert_eq!(fs::read(&blocker).unwrap(), b"keep-parent");
    assert!(!path.exists());
    assert_eq!(raw["openai"]["refresh"], "refresh-test");
}

#[test]
fn observe_parses_oauth_and_api_without_leaking_secrets() {
    let dir = tempdir().unwrap();
    let path = dir.path().join(AUTH_JSON_NAME);
    write_fixture(
        &path,
        &json!({
            "openai": {
                "type": "oauth",
                "refresh": "rt-secret",
                "access": "at-secret",
                "expires": 1_700_000_000_000u64,
                "accountId": "acct_1"
            },
            "anthropic": {
                "type": "api",
                "key": "sk-secret"
            }
        }),
    );
    let observed = observe_auth_store(&path);
    assert!(observed.readable);
    assert_eq!(
        observed.closed_kind(ManagedAuthProvider::Openai),
        Some(ObservedEntryKind::Oauth)
    );
    let labels: Vec<_> = agent_auth_providers(&observed)
        .into_iter()
        .map(|(_, label)| label)
        .collect();
    assert!(labels.contains(&"OpenAI".to_string()));
    assert!(labels.contains(&"anthropic".to_string()));
    let summaries = connection_summaries(&observed, &[], &[], now_timestamp());
    let encoded = serde_json::to_value(&summaries).unwrap();
    leak_scan(&encoded);
    assert_eq!(summaries.len(), 3);
    assert_eq!(
        summaries
            .iter()
            .find(|row| row.provider == Some(ManagedAuthProvider::Openai))
            .map(|row| row.auth_status),
        Some(ManagedAuthConnectionState::Connected)
    );
    assert_eq!(
        summaries
            .iter()
            .find(|row| row.provider == Some(ManagedAuthProvider::Openai))
            .map(|row| row.credential_manager),
        Some(ManagedAuthCredentialManager::Opencode)
    );
}

#[test]
#[serial_test::serial]
fn default_path_is_auth_json_under_opencode_data_dir() {
    let home = tempfile::tempdir().unwrap();
    let _home = crate::config::TestHomeGuard::set(home.path());
    assert_eq!(
        default_auth_json_path(),
        crate::opencode_config::get_opencode_data_dir().join(AUTH_JSON_NAME)
    );
}

#[test]
fn missing_file_is_empty_not_observer_failure() {
    let dir = tempdir().unwrap();
    let path = dir.path().join("missing").join(AUTH_JSON_NAME);
    let observed = observe_auth_store(&path);
    assert!(observed.readable);
    assert!(!observed.file_present);
    assert!(observed.providers.is_empty());
    let summaries = connection_summaries(&observed, &[], &[], now_timestamp());
    assert!(summaries
        .iter()
        .all(|row| row.auth_status == ManagedAuthConnectionState::Disconnected));
}

#[test]
fn rmw_preserves_unknown_keys_and_does_not_drop_undecodable_entries() {
    let dir = tempdir().unwrap();
    let path = dir.path().join(AUTH_JSON_NAME);
    write_fixture(
        &path,
        &json!({
            "openai": {
                "type": "oauth",
                "refresh": "rt-old",
                "access": "at-old",
                "expires": 1
            },
            "future-plugin": {
                "type": "mystery",
                "token": "leave-me"
            },
            "broken": 42,
            "https://example.invalid/wellknown/": {
                "type": "wellknown",
                "key": "wk-key",
                "token": "wk-token"
            }
        }),
    );
    let receipt = upsert_projection(
        &path,
        ManagedAuthProvider::Xai,
        &ProjectionEntry::Api {
            key: Zeroizing::new("sk-xai".into()),
        },
        None,
    )
    .expect("project xai");
    assert!(receipt.pending_restart);
    let raw: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    assert_eq!(raw["future-plugin"]["type"], "mystery");
    assert_eq!(raw["broken"], 42);
    assert_eq!(
        raw["https://example.invalid/wellknown/"]["type"],
        "wellknown"
    );
    assert_eq!(raw["openai"]["refresh"], "rt-old");
    assert_eq!(raw["xai"]["type"], "api");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = fs::metadata(&path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
    }
}

#[test]
fn remove_keeps_foreign_keys_and_env_rows_are_not_invented() {
    let dir = tempdir().unwrap();
    let path = dir.path().join(AUTH_JSON_NAME);
    write_fixture(
        &path,
        &json!({
            "openai": {
                "type": "oauth",
                "refresh": "rt-secret",
                "access": "at-secret",
                "expires": 9
            },
            "custom": {
                "type": "api",
                "key": "keep"
            }
        }),
    );
    remove_file_key(&path, "openai", None).expect("remove openai");
    let raw: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    assert!(raw.get("openai").is_none());
    assert_eq!(raw["custom"]["key"], "keep");
    assert!(raw.get("OPENAI_API_KEY").is_none());
}

#[test]
fn cas_rejects_stale_revision_and_leaves_file() {
    let dir = tempdir().unwrap();
    let path = dir.path().join(AUTH_JSON_NAME);
    write_fixture(
        &path,
        &json!({
            "openai": {
                "type": "api",
                "key": "keep"
            }
        }),
    );
    let error = upsert_projection(
        &path,
        ManagedAuthProvider::Openai,
        &ProjectionEntry::Api {
            key: Zeroizing::new("new".into()),
        },
        Some("mr1:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"),
    )
    .expect_err("stale");
    assert_eq!(error, OpencodeAuthError::Stale);
    let raw: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    assert_eq!(raw["openai"]["key"], "keep");
}

#[test]
fn url_keys_are_omitted_from_agent_auth_metadata() {
    let dir = tempdir().unwrap();
    let path = dir.path().join(AUTH_JSON_NAME);
    write_fixture(
        &path,
        &json!({
            "https://example.invalid/": {
                "type": "wellknown",
                "key": "wk-key",
                "token": "wk-token"
            }
        }),
    );
    let observed = observe_auth_store(&path);
    assert!(agent_auth_providers(&observed).is_empty());
    assert!(observed.unknown_entry_count >= 1);
    let encoded = serde_json::to_value(agent_auth_providers(&observed)).unwrap();
    leak_scan(&encoded);
    assert!(!serde_json::to_string(&encoded)
        .unwrap()
        .contains("example.invalid"));
}

#[test]
fn malformed_oauth_is_unknown_and_preserved() {
    let dir = tempdir().unwrap();
    let path = dir.path().join(AUTH_JSON_NAME);
    write_fixture(
        &path,
        &json!({
            "openai": {
                "type": "oauth",
                "access": "missing-refresh",
                "expires": 1
            }
        }),
    );
    let observed = observe_auth_store(&path);
    assert_eq!(
        observed.closed_kind(ManagedAuthProvider::Openai),
        Some(ObservedEntryKind::Unknown)
    );
    upsert_projection(
        &path,
        ManagedAuthProvider::Xai,
        &ProjectionEntry::Api {
            key: Zeroizing::new("sk".into()),
        },
        None,
    )
    .unwrap();
    let raw: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    assert_eq!(raw["openai"]["access"], "missing-refresh");
    assert!(raw["openai"].get("refresh").is_none());
}

#[test]
fn no_cli_path_is_used_for_observation() {
    let dir = tempdir().unwrap();
    let path = dir
        .path()
        .join(".local")
        .join("share")
        .join("opencode")
        .join(AUTH_JSON_NAME);
    write_fixture(
        &path,
        &json!({
            "xai": {
                "type": "api",
                "key": "sk-secret"
            }
        }),
    );
    let observed = observe_auth_store(&path);
    assert_eq!(
        observed.closed_kind(ManagedAuthProvider::Xai),
        Some(ObservedEntryKind::Api)
    );
    assert!(agent_auth_providers(&observed)
        .iter()
        .any(|(id, label)| { label == "xAI" && id.starts_with("p1:") && id.len() == 35 }));
}
