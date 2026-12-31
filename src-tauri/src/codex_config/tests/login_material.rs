use super::*;

#[test]
fn openai_account_material_mirrors_codex_account_probe() {
    assert!(codex_auth_has_openai_account_material(&json!({
        "OPENAI_API_KEY": "sk-test"
    })));
    assert!(codex_auth_has_openai_account_material(&json!({
        "auth_mode": "chatgpt",
        "tokens": { "access_token": "acc" }
    })));
    assert!(codex_auth_has_openai_account_material(&json!({
        "personal_access_token": "pat"
    })));
    // Bedrock credentials make account_state() fail on a
    // requires_openai_auth provider, so they must not count as a login.
    assert!(!codex_auth_has_openai_account_material(&json!({
        "bedrock_api_key": "bedrock"
    })));
    assert!(!codex_auth_has_openai_account_material(&json!({
        "last_refresh": "2026-09-01T00:00:00Z",
        "tokens": { "account_id": "acct" }
    })));
    assert!(!codex_auth_has_openai_account_material(&json!({
        "OPENAI_API_KEY": "   "
    })));

    // Precedence mirrors AuthDotJson::resolved_mode: an implicit Bedrock
    // credential outranks a leftover OPENAI_API_KEY, so the pair is still
    // Bedrock and must not be promoted to an OpenAI login.
    assert!(!codex_auth_has_openai_account_material(&json!({
        "OPENAI_API_KEY": "sk-stale",
        "bedrock_api_key": "bedrock"
    })));
    assert!(!codex_auth_has_openai_account_material(&json!({
        "OPENAI_API_KEY": "sk-stale",
        "bedrock_access_keys": { "access_key_id": "a", "secret_access_key": "s" }
    })));
    // An explicit auth_mode wins outright, in both directions.
    assert!(!codex_auth_has_openai_account_material(&json!({
        "auth_mode": "bedrockApiKey",
        "OPENAI_API_KEY": "sk-stale",
        "bedrock_api_key": "bedrock"
    })));
    assert!(codex_auth_has_openai_account_material(&json!({
        "auth_mode": "apikey",
        "OPENAI_API_KEY": "sk-live",
        "bedrock_api_key": "bedrock"
    })));
    // personal_access_token outranks the API key even when blank: Codex
    // then attempts PAT auth with nothing and ends up signed out.
    assert!(!codex_auth_has_openai_account_material(&json!({
        "personal_access_token": "",
        "OPENAI_API_KEY": "sk-live"
    })));
    // agent_identity only counts under an explicit mode; implicitly the
    // payload resolves to ChatGPT, which has no tokens here.
    assert!(!codex_auth_has_openai_account_material(&json!({
        "agent_identity": "jwt"
    })));
    assert!(codex_auth_has_openai_account_material(&json!({
        "auth_mode": "agentIdentity",
        "agent_identity": "jwt"
    })));
    // `auth_mode: null` is absent to serde; a string it rejects fails the
    // whole load (exact-match, so casing matters); headers auth cannot be
    // loaded from storage at all.
    assert!(codex_auth_has_openai_account_material(&json!({
        "auth_mode": null,
        "OPENAI_API_KEY": "sk-live"
    })));
    assert!(!codex_auth_has_openai_account_material(&json!({
        "auth_mode": "ApiKey",
        "OPENAI_API_KEY": "sk-live"
    })));
    assert!(!codex_auth_has_openai_account_material(&json!({
        "auth_mode": "headers",
        "OPENAI_API_KEY": "sk-live"
    })));
}

#[test]
fn auth_store_mode_reads_top_level_cli_auth_credentials_store() {
    assert_eq!(
        codex_config_auth_store_mode("model = \"gpt-5\"\n"),
        CodexAuthStoreMode::File
    );
    assert_eq!(
        codex_config_auth_store_mode("cli_auth_credentials_store = \"file\"\n"),
        CodexAuthStoreMode::File
    );
    assert_eq!(
        codex_config_auth_store_mode("cli_auth_credentials_store = \"keyring\"\n"),
        CodexAuthStoreMode::Keyring
    );
    assert_eq!(
        codex_config_auth_store_mode("cli_auth_credentials_store = \"auto\"\n"),
        CodexAuthStoreMode::Auto
    );
    assert_eq!(
        codex_config_auth_store_mode("cli_auth_credentials_store = \"ephemeral\"\n"),
        CodexAuthStoreMode::Ephemeral
    );
    // Codex's serde is lowercase-only; anything else fails its load.
    assert_eq!(
        codex_config_auth_store_mode("cli_auth_credentials_store = \"Keyring\"\n"),
        CodexAuthStoreMode::Unknown
    );
    // Only the top-level key counts.
    assert_eq!(
        codex_config_auth_store_mode(
            "[model_providers.x]\ncli_auth_credentials_store = \"keyring\"\n"
        ),
        CodexAuthStoreMode::File
    );
}

#[test]
fn credential_login_material_only_counts_real_credentials() {
    assert!(codex_auth_has_credential_login_material(&json!({
        "tokens": { "access_token": "t" }
    })));
    assert!(codex_auth_has_credential_login_material(&json!({
        "tokens": { "refresh_token": "r" }
    })));
    assert!(codex_auth_has_credential_login_material(&json!({
        "personal_access_token": "pat"
    })));

    // API key and pure metadata are not credentials in this predicate's
    // sense — they must not shield a stale key from cleanup.
    assert!(!codex_auth_has_credential_login_material(&json!({
        "OPENAI_API_KEY": "sk-x"
    })));
    assert!(!codex_auth_has_credential_login_material(&json!({
        "OPENAI_API_KEY": "sk-x",
        "last_refresh": "2026-01-01T00:00:00Z",
        "tokens": { "account_id": "acct-meta-only" }
    })));
    assert!(!codex_auth_has_credential_login_material(&json!({})));
}

#[test]
fn stale_third_party_residue_detection() {
    // Shapes a preserve-off third-party switch leaves behind: cleared.
    assert!(codex_live_auth_is_stale_third_party_residue(&json!({
        "OPENAI_API_KEY": "sk-third-party"
    })));
    assert!(codex_live_auth_is_stale_third_party_residue(&json!({
        "auth_mode": "apikey",
        "OPENAI_API_KEY": "sk-third-party"
    })));
    assert!(codex_live_auth_is_stale_third_party_residue(&json!({
        "OPENAI_API_KEY": "sk-third-party",
        "last_refresh": "2026-01-01T00:00:00Z",
        "tokens": { "account_id": "acct-meta-only" }
    })));

    // Anything carrying a real credential must survive untouched.
    assert!(!codex_live_auth_is_stale_third_party_residue(&json!({
        "OPENAI_API_KEY": "sk-x",
        "tokens": { "access_token": "t" }
    })));
    assert!(!codex_live_auth_is_stale_third_party_residue(&json!({
        "auth_mode": "chatgpt",
        "OPENAI_API_KEY": null,
        "tokens": { "access_token": "official-oauth-token" }
    })));

    // Nothing to clear.
    assert!(!codex_live_auth_is_stale_third_party_residue(&json!({})));
    assert!(!codex_live_auth_is_stale_third_party_residue(&json!({
        "OPENAI_API_KEY": ""
    })));
}
