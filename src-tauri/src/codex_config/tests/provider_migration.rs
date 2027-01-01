use super::*;

use super::super::provider_credentials::{
    migrate_stale_reserved_provider_tables, normalize_codex_legacy_openai_reroute,
    remove_codex_experimental_bearer_token,
};

#[test]
fn preflight_rejects_provider_table_conflicts_codex_refuses_to_load() {
    // 0.149 validates EVERY provider table (idle ones included) and
    // rejects: aws outside the Bedrock built-ins, and auth combined with
    // requires_openai_auth / env_key / experimental_bearer_token. These
    // can't be normalized away, so the switch must refuse up front —
    // with or without a carried key, official or third-party.
    let rejected = [
            // bare aws on a custom table, no requires_openai_auth anywhere
            "model_provider = \"custom\"\n\n[model_providers.custom]\nname = \"Custom\"\nbase_url = \"https://relay.example/v1\"\naws = { region = \"us-east-1\" }\n",
            // auth × requires_openai_auth — carried key skips the fallback
            // gate, so the preflight must catch it independently
            "model_provider = \"custom\"\n\n[model_providers.custom]\nname = \"Custom\"\nbase_url = \"https://relay.example/v1\"\nrequires_openai_auth = true\nauth = { command = \"my-auth\" }\n",
            // auth × env_key / experimental_bearer_token
            "model_provider = \"custom\"\n\n[model_providers.custom]\nname = \"Custom\"\nbase_url = \"https://relay.example/v1\"\nenv_key = \"MY_KEY\"\nauth = { command = \"my-auth\" }\n",
            "model_provider = \"custom\"\n\n[model_providers.custom]\nname = \"Custom\"\nbase_url = \"https://relay.example/v1\"\nexperimental_bearer_token = \"tok\"\nauth = { command = \"my-auth\" }\n",
            // an IDLE conflicting table poisons the whole config too
            "model_provider = \"active\"\n\n[model_providers.active]\nname = \"Active\"\nbase_url = \"https://relay.example/v1\"\n\n[model_providers.idle]\nname = \"Idle\"\nbase_url = \"https://idle.example/v1\"\naws = { region = \"us-east-1\" }\n",
        ] ;
    for config in rejected {
        assert!(
            preflight_codex_provider_table_conflicts(config).is_err(),
            "third-party preflight must refuse:\n{config}"
        );
        assert!(
            preflight_codex_provider_table_conflicts(config).is_err(),
            "official preflight must refuse the same shapes:\n{config}"
        );
    }

    // Loadable shapes stay accepted: command-backed auth alone, and aws
    // on the Bedrock built-ins.
    let accepted = [
            "model_provider = \"custom\"\n\n[model_providers.custom]\nname = \"Custom\"\nbase_url = \"https://relay.example/v1\"\nauth = { command = \"my-auth\" }\n",
            "model_provider = \"amazon-bedrock\"\n\n[model_providers.amazon-bedrock]\nbase_url = \"https://bedrock.example/v1\"\naws = { region = \"us-east-1\" }\n",
        ];
    for config in accepted {
        assert!(
            preflight_codex_provider_table_conflicts(config).is_ok(),
            "loadable shape must pass the preflight:\n{config}"
        );
    }
}

#[test]
fn prepare_provider_live_config_rejects_key_without_config() {
    let err = prepare_codex_provider_live_config(&json!({"OPENAI_API_KEY": "sk-test"}), "")
        .expect_err("empty config with API key should not truncate live config");

    assert!(
        err.to_string().contains("config.toml"),
        "error should explain missing config.toml, got: {err}"
    );
}

#[test]
fn prepare_provider_live_config_uses_top_level_token_for_reserved_provider() {
    let input = r#"model_provider = "openai"
model = "gpt-5"
"#;

    let output = prepare_codex_provider_live_config(&json!({"OPENAI_API_KEY": "sk-test"}), input)
        .expect("prepare live config");
    let parsed: toml::Value = toml::from_str(&output).expect("parse output");

    assert_eq!(
        parsed
            .get("experimental_bearer_token")
            .and_then(|v| v.as_str()),
        Some("sk-test")
    );
    assert!(
        parsed.get("model_providers").is_none(),
        "reserved provider tables should not be synthesized"
    );
}

#[test]
fn bearer_token_round_trips_through_inline_provider_tables() {
    // Inline tables (`model_providers = { ... }`) are valid TOML that
    // `as_table` rejects; the token must still land inside the provider
    // table — a top-level fallback is ignored by Codex 0.149 (401 persists).
    let input = r#"model_provider = "aihubmix"
model_providers = { aihubmix = { name = "AiHubMix", base_url = "https://aihubmix.example/v1" } }
"#;

    let output = prepare_codex_provider_live_config(&json!({"OPENAI_API_KEY": "sk-inline"}), input)
        .expect("prepare live config");
    let parsed: toml::Value = toml::from_str(&output).expect("parse output");
    assert_eq!(
        parsed
            .get("model_providers")
            .and_then(|v| v.get("aihubmix"))
            .and_then(|v| v.get("experimental_bearer_token"))
            .and_then(|v| v.as_str()),
        Some("sk-inline"),
        "token must land inside the inline provider table; got:\n{output}"
    );
    assert!(
        parsed.get("experimental_bearer_token").is_none(),
        "token must not leak to the top level for a custom provider"
    );

    assert_eq!(
        extract_codex_experimental_bearer_token(&output).as_deref(),
        Some("sk-inline"),
        "extraction must read the token back out of an inline provider table"
    );

    let cleaned = remove_codex_experimental_bearer_token(&output).expect("remove token");
    assert!(
        !cleaned.contains("experimental_bearer_token"),
        "removal must strip the token from an inline provider table; got:\n{cleaned}"
    );
}

#[test]
fn prepare_provider_live_config_skips_tables_with_explicit_auth() {
    // Codex 0.149 rejects `experimental_bearer_token` alongside `auth` /
    // `aws` at deserialization (the whole config fails to parse), and
    // `env_key` outranks the token at runtime, so injection buys nothing.
    // All three shapes must be left untouched.
    for provider_table in [
        "env_key = \"AZURE_OPENAI_API_KEY\"",
        "auth = { command = \"my-auth-helper\" }",
        "aws = { region = \"us-east-1\" }",
        // Header-based auth survives 0.149 only if we leave it alone: the
        // injected bearer would be applied after provider headers and
        // overwrite the explicit Authorization. Header names are
        // case-insensitive.
        "http_headers = { Authorization = \"Bearer header-token\" }",
        "http_headers = { authorization = \"Bearer header-token\" }",
        "env_http_headers = { AUTHORIZATION = \"MY_AUTH_ENV_VAR\" }",
    ] {
        let input = format!(
            r#"model_provider = "custom"

[model_providers.custom]
name = "Custom"
base_url = "https://example.com/v1"
{provider_table}
"#
        );

        let output =
            prepare_codex_provider_live_config(&json!({"OPENAI_API_KEY": "sk-test"}), &input)
                .expect("prepare live config");
        assert_eq!(
            output, input,
            "provider table declaring `{provider_table}` must not receive an injected token"
        );
    }

    // `requires_openai_auth = true` must NOT suppress injection: the token
    // outranks it at runtime, which is exactly what keeps a preserved
    // official OAuth login from being sent to a third-party endpoint.
    let bridge_input = r#"model_provider = "custom"

[model_providers.custom]
name = "Custom"
base_url = "https://example.com/v1"
requires_openai_auth = true
"#;
    let output =
        prepare_codex_provider_live_config(&json!({"OPENAI_API_KEY": "sk-test"}), bridge_input)
            .expect("prepare live config");
    let parsed: toml::Value = toml::from_str(&output).expect("parse output");
    assert_eq!(
        parsed
            .get("model_providers")
            .and_then(|v| v.get("custom"))
            .and_then(|v| v.get("experimental_bearer_token"))
            .and_then(|v| v.as_str()),
        Some("sk-test"),
        "requires_openai_auth tables must still receive the token (bridge contract)"
    );

    // requires_openai_auth = true disables the header guard too: without
    // the token, Codex would fall back to the preserved official OAuth
    // (applied after provider headers) and send it to the third-party
    // endpoint. The bridge contract outranks a contradictory header.
    let contradictory_input = r#"model_provider = "custom"

[model_providers.custom]
name = "Custom"
base_url = "https://example.com/v1"
requires_openai_auth = true
http_headers = { Authorization = "Bearer header-token" }
"#;
    let output = prepare_codex_provider_live_config(
        &json!({"OPENAI_API_KEY": "sk-test"}),
        contradictory_input,
    )
    .expect("prepare live config");
    assert!(
            output.contains("experimental_bearer_token = \"sk-test\""),
            "requires_openai_auth must re-enable injection despite an Authorization header; got:\n{output}"
        );

    // Non-Authorization headers are not credentials — injection proceeds.
    let plain_headers_input = r#"model_provider = "custom"

[model_providers.custom]
name = "Custom"
base_url = "https://example.com/v1"
http_headers = { x-api-version = "2026-01-01" }
"#;
    let output = prepare_codex_provider_live_config(
        &json!({"OPENAI_API_KEY": "sk-test"}),
        plain_headers_input,
    )
    .expect("prepare live config");
    assert!(
        output.contains("experimental_bearer_token = \"sk-test\""),
        "plain http_headers without Authorization must not suppress injection; got:\n{output}"
    );
}

#[test]
fn legacy_openai_reroute_is_normalized_into_a_custom_table() {
    let legacy = r#"# keep me
model = "gpt-5.4"
model_provider = "openai"
openai_base_url = "https://relay.example/v1"
"#;
    let normalized = normalize_codex_legacy_openai_reroute(legacy)
        .expect("normalize")
        .expect("legacy shape must be rewritten");

    assert!(
        !normalized.contains("openai_base_url"),
        "the top-level reroute must be removed; got:\n{normalized}"
    );
    assert!(
        normalized.contains("model_provider = \"cc-switch\""),
        "routing must move to the cc-switch table; got:\n{normalized}"
    );
    assert!(
        normalized.contains("[model_providers.cc-switch]"),
        "a custom provider table must be created; got:\n{normalized}"
    );
    assert!(
        normalized.contains("base_url = \"https://relay.example/v1\""),
        "the reroute URL must land in the table; got:\n{normalized}"
    );
    assert!(
        normalized.contains("wire_api = \"responses\""),
        "the built-in openai provider speaks Responses; got:\n{normalized}"
    );
    assert!(
        normalized.contains("# keep me") && normalized.contains("model = \"gpt-5.4\""),
        "unrelated content must survive; got:\n{normalized}"
    );

    // Idempotent: the normalized shape no longer matches.
    assert!(
        normalize_codex_legacy_openai_reroute(&normalized)
            .expect("normalize")
            .is_none(),
        "re-running normalization must be a no-op"
    );

    // The rewritten shape gives the key a provider-scoped slot.
    let injected =
        prepare_codex_provider_live_config(&json!({"OPENAI_API_KEY": "sk-test"}), &normalized)
            .expect("prepare live config");
    assert!(
        injected.contains("experimental_bearer_token = \"sk-test\""),
        "token must land inside the cc-switch table; got:\n{injected}"
    );
    assert_eq!(
        extract_codex_experimental_bearer_token(&injected).as_deref(),
        Some("sk-test"),
    );
}

#[test]
fn legacy_reroute_normalization_covers_exact_built_in_openai_only() {
    // Unset model_provider defaults to the built-in openai provider.
    assert!(
        normalize_codex_legacy_openai_reroute("openai_base_url = \"https://relay.example/v1\"\n")
            .expect("normalize")
            .is_some(),
        "unset model_provider defaults to the built-in openai provider"
    );

    for untouched in [
            // upstream built-in lookup is case-sensitive: `OpenAI` targets a
            // custom table, the reroute knob is inert for it
            "model_provider = \"OpenAI\"\nopenai_base_url = \"https://relay.example/v1\"\n",
            // custom provider: openai_base_url is not what routes it
            "model_provider = \"custom\"\nopenai_base_url = \"https://relay.example/v1\"\n\n[model_providers.custom]\nbase_url = \"https://aihubmix.example/v1\"\n",
            // openai_base_url is inert for non-openai built-ins
            "model_provider = \"ollama\"\nopenai_base_url = \"https://relay.example/v1\"\n",
            // nothing to rewrite
            "model_provider = \"openai\"\n",
            "openai_base_url = \"\"\n",
        ] {
            assert!(
                normalize_codex_legacy_openai_reroute(untouched)
                    .expect("normalize")
                    .is_none(),
                "shape must be left alone:\n{untouched}"
            );
        }
}

#[test]
fn legacy_reroute_normalization_never_overwrites_a_user_cc_switch_table() {
    // A user-authored [model_providers.cc-switch] proves nothing about
    // ownership — overwriting it would drop their headers/query params
    // and backfill the loss into the DB. Migration continues under the
    // first free suffixed id instead: refusing outright would let proxy
    // backup/restore (which call prepare without the safety gates) write
    // an unmigrated reroute with live auth.json credentials.
    let conflicted = r#"model_provider = "openai"
openai_base_url = "https://relay.example/v1"

[model_providers.cc-switch]
name = "Mine"
base_url = "https://mine.example/v1"
http_headers = { x-team = "42" }
"#;
    let normalized = normalize_codex_legacy_openai_reroute(conflicted)
        .expect("normalize")
        .expect("conflicted shape must still migrate");
    assert!(
        normalized.contains("model_provider = \"cc-switch-2\"")
            && normalized.contains("[model_providers.cc-switch-2]"),
        "migration must pick the first free suffixed id; got:\n{normalized}"
    );
    assert!(
        normalized.contains("name = \"Mine\"")
            && normalized.contains("base_url = \"https://mine.example/v1\"")
            && normalized.contains("x-team"),
        "the user's own table must survive untouched; got:\n{normalized}"
    );
    assert!(
        !normalized.contains("openai_base_url"),
        "the reroute must still be rewritten away; got:\n{normalized}"
    );
}

#[test]
fn stale_reserved_tables_are_renamed_with_fallback_aware_routing() {
    // Older cc-switch takeover projections created reserved
    // [model_providers.openai]/[.ollama]/[.lmstudio] tables; Codex 0.148+
    // rejects the whole config at load. Tables are renamed and made
    // loadable; the route follows unless the table would resolve
    // auth.json with no injected token to short-circuit it.
    let stale = r#"model_provider = "openai"
model = "gpt-5.4"

[model_providers.openai]
name = "OpenAI"
base_url = "https://relay.example/v1"
http_headers = { x-team = "42" }
"#;

    // With an injectable key: follow the renamed table and inject into it
    // — snapping back to the built-in provider would silently bill the
    // preserved official account (or 401 with preservation off).
    let prepared = prepare_codex_provider_live_config(&json!({"OPENAI_API_KEY": "sk-test"}), stale)
        .expect("prepare live config");
    assert!(
        !prepared.contains("[model_providers.openai]")
            && prepared.contains("[model_providers.cc-switch]")
            && prepared.contains("x-team")
            && prepared.contains("wire_api = \"responses\""),
        "the table must be renamed losslessly (wire_api defaulted); got:\n{prepared}"
    );
    assert!(
        prepared.contains("model_provider = \"cc-switch\""),
        "with a key the route must follow the renamed table; got:\n{prepared}"
    );
    assert_eq!(
        extract_codex_experimental_bearer_token(&prepared).as_deref(),
        Some("sk-test"),
        "the key must land in the followed table"
    );

    // Keyless but the table carries its own credentials (plain
    // Authorization header): follow — 0.149 resolves it unauthenticated
    // and the provider headers survive. The name-less table is also
    // backfilled so the renamed table loads at all.
    let header_auth_stale = r#"model_provider = "openai"

[model_providers.openai]
base_url = "https://relay.example/v1"
http_headers = { Authorization = "Bearer own-key" }
"#;
    let keyless = prepare_codex_provider_live_config(&json!({}), header_auth_stale)
        .expect("prepare live config without token");
    assert!(
        keyless.contains("model_provider = \"cc-switch\"") && keyless.contains("own-key"),
        "self-authenticating tables must keep their route; got:\n{keyless}"
    );
    assert!(
            keyless.contains("name = \"Custom\""),
            "a missing name must be backfilled — 0.149 rejects the whole config otherwise; got:\n{keyless}"
        );

    // Keyless with no credentials at all (requires_openai_auth defaults
    // to false): follow — 0.149 resolves such a table unauthenticated
    // and never reads auth.json, so the local/relay route is kept. A
    // stale `wire_api = "chat"` is normalized: 0.149 removed the chat
    // wire API and rejects the whole config on any non-"responses"
    // value.
    let unauthenticated_stale = r#"model_provider = "openai"

[model_providers.openai]
name = "Local Ollama"
base_url = "http://127.0.0.1:11434/v1"
wire_api = "chat"
"#;
    let local = prepare_codex_provider_live_config(&json!({}), unauthenticated_stale)
        .expect("prepare live config without token");
    assert!(
        local.contains("model_provider = \"cc-switch\"")
            && local.contains("wire_api = \"responses\"")
            && !local.contains("wire_api = \"chat\""),
        "unauthenticated tables keep their route and chat wire_api is normalized; got:\n{local}"
    );

    // Keyless but the table carries its own scoped token: follow —
    // `experimental_bearer_token` is second in the 0.149 short-circuit
    // chain, the table authenticates itself.
    let scoped_token_stale = r#"model_provider = "openai"

[model_providers.openai]
name = "Relay"
base_url = "https://relay.example/v1"
experimental_bearer_token = "own-scoped-token"
"#;
    let scoped = prepare_codex_provider_live_config(&json!({}), scoped_token_stale)
        .expect("prepare live config without token");
    assert!(
        scoped.contains("model_provider = \"cc-switch\"") && scoped.contains("own-scoped-token"),
        "tables with a scoped token must keep their route; got:\n{scoped}"
    );

    // Keyless with no usable credentials (requires_openai_auth only):
    // never follow — the route snaps back to the built-in provider so a
    // requires_openai_auth fallback cannot resolve auth.json against a
    // stale third-party address.
    let fallback_stale = r#"model_provider = "openai"

[model_providers.openai]
base_url = "https://relay.example/v1"
requires_openai_auth = true
"#;
    let snapped = prepare_codex_provider_live_config(&json!({}), fallback_stale)
        .expect("prepare live config without token");
    assert!(
        snapped.contains("model_provider = \"openai\"")
            && !snapped.contains("[model_providers.openai]")
            && snapped.contains("[model_providers.cc-switch]"),
        "credential-less tables are renamed but the route snaps back; got:\n{snapped}"
    );

    // Official context never follows, even with credentials in the table.
    let official = migrate_stale_reserved_provider_tables(header_auth_stale, true, true)
        .expect("migrate")
        .expect("stale table must still be renamed");
    assert!(
        official.contains("model_provider = \"openai\"")
            && official.contains("[model_providers.cc-switch]"),
        "official routes never follow a renamed table; got:\n{official}"
    );

    // All three reserved ids are migrated; inactive ones never retarget
    // the route.
    let multi_stale = r#"model_provider = "third"

[model_providers.third]
base_url = "https://third.example/v1"

[model_providers.ollama]
base_url = "http://127.0.0.1:11434/v1"

[model_providers.lmstudio]
base_url = "http://127.0.0.1:1234/v1"
"#;
    let cleaned = migrate_stale_reserved_provider_tables(multi_stale, false, true)
        .expect("migrate")
        .expect("stale tables must be renamed");
    assert!(
        !cleaned.contains("[model_providers.ollama]")
            && !cleaned.contains("[model_providers.lmstudio]")
            && cleaned.contains("[model_providers.cc-switch]")
            && cleaned.contains("[model_providers.cc-switch-2]")
            && cleaned.contains("model_provider = \"third\""),
        "every reserved table is renamed, the active route stays; got:\n{cleaned}"
    );

    // Upstream reserved-id validation is case-sensitive: `OpenAI` is a
    // legitimate custom id and must not be touched.
    let custom_case_variant = r#"model_provider = "OpenAI"

[model_providers.OpenAI]
base_url = "https://mine.example/v1"
"#;
    assert!(
        migrate_stale_reserved_provider_tables(custom_case_variant, false, true)
            .expect("migrate")
            .is_none(),
        "case-variant custom ids are not stale residue"
    );

    // Nothing to migrate -> no rewrite.
    assert!(
        migrate_stale_reserved_provider_tables("model = \"gpt-5\"\n", false, true)
            .expect("migrate")
            .is_none()
    );
}

#[test]
fn case_variant_reserved_ids_are_custom_providers() {
    // Upstream's built-in lookup and reserved-id validation are both
    // case-sensitive, so [model_providers.OpenAI] is a legitimate custom
    // provider — the token must land inside its table, not in a dead
    // top-level field.
    let case_variant = r#"model_provider = "OpenAI"
model = "gpt-5.4"

[model_providers.OpenAI]
name = "Mine"
base_url = "https://mine.example/v1"
wire_api = "responses"
"#;
    assert!(is_custom_codex_model_provider_id("OpenAI"));
    assert!(is_custom_codex_model_provider_id("Ollama"));
    assert!(!is_custom_codex_model_provider_id("openai"));
    // `oss` / `ollama-chat` are NOT reserved on 0.148/0.149 — both load
    // as ordinary custom tables, so the token must reach them too.
    assert!(is_custom_codex_model_provider_id("oss"));
    assert!(is_custom_codex_model_provider_id("ollama-chat"));

    let legacy_alias = r#"model_provider = "oss"

[model_providers.oss]
name = "My OSS Relay"
base_url = "https://oss.example/v1"
"#;
    let alias_prepared =
        prepare_codex_provider_live_config(&json!({"OPENAI_API_KEY": "sk-oss"}), legacy_alias)
            .expect("prepare live config");
    let alias_parsed: toml::Value = toml::from_str(&alias_prepared).expect("parse output");
    assert!(
        alias_parsed
            .get("model_providers")
            .and_then(|mp| mp.get("oss"))
            .and_then(|t| t.get("experimental_bearer_token"))
            .is_some(),
        "the token must land inside the oss custom table; got:\n{alias_prepared}"
    );
    assert!(
        alias_parsed.get("experimental_bearer_token").is_none(),
        "no dead top-level token for legacy-alias ids; got:\n{alias_prepared}"
    );

    let prepared =
        prepare_codex_provider_live_config(&json!({"OPENAI_API_KEY": "sk-test"}), case_variant)
            .expect("prepare live config");
    assert!(
        prepared.contains("[model_providers.OpenAI]"),
        "the custom table must survive; got:\n{prepared}"
    );
    assert_eq!(
        extract_codex_experimental_bearer_token(&prepared).as_deref(),
        Some("sk-test"),
    );
    let parsed: toml::Value = toml::from_str(&prepared).expect("parse output");
    assert!(
        parsed
            .get("model_providers")
            .and_then(|mp| mp.get("OpenAI"))
            .and_then(|t| t.get("experimental_bearer_token"))
            .is_some(),
        "the token must land inside the case-variant custom table; got:\n{prepared}"
    );
    assert!(
        parsed.get("experimental_bearer_token").is_none(),
        "no dead top-level token; got:\n{prepared}"
    );
}

#[test]
fn legacy_reroute_normalization_handles_inline_model_providers() {
    // Proxy backup/restore call prepare without the safety gates, so an
    // inline `model_providers = { … }` next to a legacy reroute must be
    // migrated too — skipping it would leave the key in a dead top-level
    // field beside live auth.json credentials.
    let inline_shape = r#"model_provider = "openai"
openai_base_url = "https://relay.example/v1"
model_providers = { mine = { name = "Mine", base_url = "https://mine.example/v1" } }
"#;
    let prepared =
        prepare_codex_provider_live_config(&json!({"OPENAI_API_KEY": "sk-test"}), inline_shape)
            .expect("prepare live config");
    assert!(
        !prepared.contains("openai_base_url"),
        "the reroute must be rewritten away; got:\n{prepared}"
    );
    assert!(
        prepared.contains("model_provider = \"cc-switch\"") && prepared.contains("cc-switch = {"),
        "migration must add an inline member matching the container style; got:\n{prepared}"
    );
    assert!(
        prepared.contains("mine = {") && prepared.contains("https://mine.example/v1"),
        "the user's inline table must survive untouched; got:\n{prepared}"
    );
    assert_eq!(
        extract_codex_experimental_bearer_token(&prepared).as_deref(),
        Some("sk-test"),
        "the key must resolve for the migrated inline provider"
    );
}

#[test]
fn update_toml_field_refuses_other_reserved_built_in_ids() {
    // ollama/lmstudio have no top-level reroute knob and Codex 0.148+
    // rejects any [model_providers.ollama]/[model_providers.lmstudio]
    // table at load — refusing beats writing a config Codex cannot start
    // with.
    for reserved in ["ollama", "lmstudio"] {
        let input = format!("model_provider = \"{reserved}\"\n");
        let err = update_codex_toml_field(&input, "base_url", "http://127.0.0.1:5000/v1")
            .expect_err("reserved id must be refused");
        assert!(
            err.contains(reserved),
            "the error must name the offending id; got: {err}"
        );
    }

    // Case variants are legitimate custom ids upstream — they keep the
    // normal custom-table path.
    let output = update_codex_toml_field(
        "model_provider = \"Ollama\"\n",
        "base_url",
        "http://127.0.0.1:5000/v1",
    )
    .expect("case-variant custom id must stay writable");
    assert!(
        output.contains("[model_providers.Ollama]"),
        "case variants take the custom table path; got:\n{output}"
    );
}

#[test]
fn update_toml_field_backfills_provider_name() {
    // 0.149 rejects the whole config when any non-bedrock provider table
    // has an empty/missing `name` — and this function historically
    // created exactly such tables. Creating or touching a table must
    // leave it loadable.
    let created = update_codex_toml_field(
        "model_provider = \"myrelay\"\n",
        "base_url",
        "https://relay.example/v1",
    )
    .expect("update");
    assert!(
        created.contains("name = \"myrelay\""),
        "a newly created table must get a non-empty name; got:\n{created}"
    );

    let existing_nameless = r#"model_provider = "myrelay"

[model_providers.myrelay]
base_url = "https://old.example/v1"
"#;
    let touched = update_codex_toml_field(existing_nameless, "base_url", "https://new.example/v1")
        .expect("update");
    assert!(
        touched.contains("name = \"myrelay\""),
        "touching a name-less table must backfill the name; got:\n{touched}"
    );

    let existing_named = r#"model_provider = "myrelay"

[model_providers.myrelay]
name = "My Relay"
base_url = "https://old.example/v1"
"#;
    let kept = update_codex_toml_field(existing_named, "base_url", "https://new.example/v1")
        .expect("update");
    assert!(
        kept.contains("name = \"My Relay\"") && !kept.contains("name = \"myrelay\""),
        "an existing name must never be overwritten; got:\n{kept}"
    );
}

#[test]
fn update_toml_field_leaves_bedrock_tables_nameless() {
    // 0.149 lets the Bedrock built-ins override only
    // base_url/auth/http_headers/aws.*; any other non-default field —
    // `name` included — fails the built-in merge for the whole config.
    // The proxy takeover rewrites base_url + wire_api through this
    // function, so the name backfill must skip both reserved ids.
    // (wire_api survives because "responses" is the only value 0.149
    // deserializes, which equals the default.)
    for id in ["amazon-bedrock", "amazon-bedrock-runtime"] {
        let input = format!(
                "model_provider = \"{id}\"\n\n[model_providers.{id}]\nbase_url = \"https://bedrock.example/v1\"\n"
            );
        let rerouted = update_codex_toml_field(&input, "base_url", "http://127.0.0.1:5000/v1")
            .expect("update base_url");
        let rerouted =
            update_codex_toml_field(&rerouted, "wire_api", "responses").expect("update wire_api");
        assert!(
            rerouted.contains("base_url = \"http://127.0.0.1:5000/v1\"")
                && rerouted.contains("wire_api = \"responses\""),
            "the takeover overrides must land in the table; got:\n{rerouted}"
        );
        assert!(
            !rerouted.contains("name ="),
            "bedrock tables must never receive a name; got:\n{rerouted}"
        );
    }
}

#[test]
fn prepare_normalizes_legacy_reroute_for_every_caller() {
    // prepare_codex_provider_live_config is the single normalize→inject
    // entry point — takeover backup rebuilds and restore call it directly,
    // so the legacy shape must be migrated here, not only in the switch
    // path's plan.
    let legacy = r#"model_provider = "openai"
model = "gpt-5.4"
openai_base_url = "https://relay.example/v1"
"#;
    let prepared =
        prepare_codex_provider_live_config(&json!({"OPENAI_API_KEY": "sk-test"}), legacy)
            .expect("prepare live config");
    assert!(
        !prepared.contains("openai_base_url") && prepared.contains("[model_providers.cc-switch]"),
        "prepare must rewrite the legacy reroute shape; got:\n{prepared}"
    );
    assert_eq!(
        extract_codex_experimental_bearer_token(&prepared).as_deref(),
        Some("sk-test"),
        "the key must land in the rewritten provider table"
    );
    // No token → nothing to protect, the shape passes through untouched.
    let untouched = prepare_codex_provider_live_config(&json!({}), legacy)
        .expect("prepare live config without token");
    assert_eq!(untouched, legacy);
}

#[test]
fn prepare_backfills_names_on_plain_custom_tables() {
    // 0.149 rejects the whole config over any name-less custom table,
    // active or not — plain config-only switches never go through the
    // update path, so prepare itself must normalize. Bedrock tables are
    // the mirror image: adding `name` there fails the built-in merge,
    // so the reserved ids must stay untouched.
    let config = r#"model_provider = "myrelay"

[model_providers.myrelay]
base_url = "https://relay.example/v1"

[model_providers.idle]
base_url = "https://idle.example/v1"

[model_providers.amazon-bedrock]
base_url = "https://bedrock.example/v1"
"#;
    let prepared =
        prepare_codex_provider_live_config(&json!({"OPENAI_API_KEY": "sk-test"}), config)
            .expect("prepare live config");
    assert!(
        prepared.contains("name = \"myrelay\"") && prepared.contains("name = \"idle\""),
        "custom tables (active or not) must get a non-empty name; got:\n{prepared}"
    );
    assert!(
        !prepared.contains("name = \"amazon-bedrock\""),
        "bedrock tables must never receive a name; got:\n{prepared}"
    );

    // The keyless path (official cards, key-less providers) writes the
    // same file and must normalize too.
    let keyless = prepare_codex_provider_live_config(&json!({}), config)
        .expect("prepare live config without token");
    assert!(
        keyless.contains("name = \"myrelay\"") && keyless.contains("name = \"idle\""),
        "the keyless path must backfill names too; got:\n{keyless}"
    );
}
