//! Classify raw MCP specs before pack projection or SSH rendering. The name,
//! argument and URL rules mirror `src/shared/features/mcpSecurity.ts`.

use once_cell::sync::Lazy;
use percent_encoding::percent_decode_str;
use regex::Regex;
use serde_json::Value;
use url::Url;

#[derive(Default)]
pub(crate) struct Scan {
    pub(crate) args: bool,
    pub(crate) url: bool,
    pub(crate) unsplittable: Option<&'static str>,
    maps: bool,
}

impl Scan {
    pub(crate) fn contains_secret(&self) -> bool {
        self.maps || self.args || self.url || self.unsplittable.is_some()
    }
}

fn sensitive_name(name: &str) -> bool {
    matches_name(name, false)
}

fn sensitive_extension_name(name: &str) -> bool {
    matches_name(name, true)
}

fn matches_name(name: &str, extension: bool) -> bool {
    let name = name.trim().to_ascii_lowercase();
    let normalized = name.replace(['_', '-'], "");
    matches!(
        normalized.as_str(),
        "ak" | "authorization"
            | "proxyauthorization"
            | "cookie"
            | "setcookie"
            | "auth"
            | "pat"
            | "sas"
    ) || normalized.starts_with("xauth")
        || ["token", "key", "passphrase", "sig", "signature", "hmac"]
            .iter()
            .any(|s| normalized.ends_with(s))
        || [
            "secret",
            "password",
            "passwd",
            "credential",
            "signature",
            "privatekey",
            "bearertoken",
        ]
        .iter()
        .any(|s| normalized.contains(s))
        || name
            .rsplit_once(['_', '-'])
            .is_some_and(|(_, suffix)| matches!(suffix, "pass" | "pwd" | "creds" | "pat"))
        || (extension
            && ["token", "apikey", "auth", "cookie"]
                .iter()
                .any(|fragment| normalized.contains(fragment)))
}

fn sensitive_flag(flag: &str) -> bool {
    let flag = flag.trim();
    flag.eq_ignore_ascii_case("-s") || flag.strip_prefix("--").is_some_and(sensitive_name)
}

fn credential_value(value: &str) -> bool {
    static CREDENTIAL: Lazy<Regex> = Lazy::new(|| {
        Regex::new(r"\b(?:sk[-_]|gh[pousr]_|github_pat_|eyJ)[A-Za-z0-9_.-]+|(?i:\bBearer\s+)")
            .expect("constant credential pattern")
    });
    CREDENTIAL.is_match(value)
}

const MAX_URL_HOPS: usize = 4;

fn decode_url_component(value: &str) -> String {
    percent_decode_str(&value.replace('+', " "))
        .decode_utf8_lossy()
        .into_owned()
}

// Inspect names (including bare query keys) and values independently: a
// redirect may be another URL, or just an encoded parameter assignment.
fn sensitive_parameters(parameters: &str, depth: usize) -> bool {
    parameters.split('&').any(|entry| {
        let (key, raw) = entry.split_once('=').unwrap_or((entry, ""));
        let key = decode_url_component(key);
        if sensitive_name(&key) || credential_value(&key) {
            return true;
        }
        let value = decode_url_component(raw);
        (value != raw
            || value.contains(['?', '#', '&', '='])
            || value.contains("://")
            || value.starts_with('/'))
            && (depth >= MAX_URL_HOPS || sensitive_url_at(&value, depth + 1))
    })
}

fn sensitive_url_at(value: &str, depth: usize) -> bool {
    static USERINFO: Lazy<Regex> =
        Lazy::new(|| Regex::new(r"//[^/?#]*@").expect("constant userinfo pattern"));
    if credential_value(value) || USERINFO.is_match(value) {
        return true;
    }
    let (before_hash, fragment) = value.split_once('#').unwrap_or((value, ""));
    let query = before_hash
        .split_once('?')
        .map(|(_, query)| query)
        .or_else(|| {
            (!before_hash.contains("://") && before_hash.contains('=')).then_some(before_hash)
        });
    if query.is_some_and(|query| sensitive_parameters(query, depth))
        || (!fragment.is_empty()
            && (sensitive_parameters(fragment, depth)
                || fragment
                    .split_once('?')
                    .is_some_and(|(_, params)| sensitive_parameters(params, depth))))
    {
        return true;
    }

    // Also inspect the original spelling before URL normalization can remove
    // path segments. Treat an exhausted decoding budget as sensitive.
    let decoded = decode_url_component(value);
    decoded != value && (depth >= MAX_URL_HOPS || sensitive_url_at(&decoded, depth + 1))
}

fn sensitive_url(value: &str) -> bool {
    sensitive_url_at(value, 0)
        || Url::parse(value).is_ok_and(|url| {
            !url.username().is_empty()
                || url.password().is_some()
                || (url.as_str() != value && sensitive_url_at(url.as_str(), 0))
        })
}

fn sensitive_argument(argument: &str, has_next: bool) -> bool {
    let header = argument
        .strip_prefix("--header=")
        .or_else(|| argument.strip_prefix("-H"))
        .unwrap_or(argument);
    if let Some((name, _)) = header.split_once([':', '=']) {
        if sensitive_name(name) {
            return true;
        }
    }
    argument
        .split_once('=')
        .is_some_and(|(flag, _)| sensitive_flag(flag))
        || (has_next && sensitive_flag(argument))
        || credential_value(argument)
        || ((argument.contains("://") || argument.starts_with("//")) && sensitive_url(argument))
}

fn sensitive_extension_text(value: &str) -> bool {
    // Vendor extensions may embed an assignment, a header or serialized JSON
    // in ordinary text, or store a command and its arguments in nested arrays.
    static ASSIGNMENT: Lazy<Regex> = Lazy::new(|| {
        Regex::new(r#"([\w.-]+)["']?\s*[:=]"#).expect("constant extension assignment pattern")
    });
    let text = value.trim();
    let standalone_name = text
        .bytes()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_' | b'.'));
    (standalone_name && sensitive_extension_name(text))
        || sensitive_argument(value, true)
        || sensitive_url_at(value, 0)
        || ASSIGNMENT
            .captures_iter(value)
            .any(|pair| sensitive_extension_name(&pair[1]))
}

fn sensitive_extension(value: &Value) -> bool {
    match value {
        Value::Object(fields) => fields
            .iter()
            .any(|(key, value)| sensitive_extension_name(key) || sensitive_extension(value)),
        Value::Array(items) => items.iter().any(sensitive_extension),
        Value::String(value) => sensitive_extension_text(value),
        _ => false,
    }
}

pub(crate) fn scan(server: &Value) -> Scan {
    let mut result = Scan::default();
    let Some(fields) = server.as_object() else {
        result.unsplittable = Some("MCP 配置不是对象");
        return result;
    };
    for (field, value) in fields {
        match field.as_str() {
            "args" => match value.as_array() {
                Some(args) if args.iter().all(Value::is_string) => {
                    result.args = args
                        .iter()
                        .filter_map(Value::as_str)
                        .enumerate()
                        .any(|(i, arg)| sensitive_argument(arg, i + 1 < args.len()));
                }
                _ => result.unsplittable = Some("args 不是字符串数组"),
            },
            "url" => match value.as_str() {
                Some(url) => result.url = sensitive_url(url),
                None => result.unsplittable = Some("url 不是字符串"),
            },
            "env" | "headers" | "http_headers" => match value.as_object() {
                Some(map) => result.maps |= !map.is_empty(),
                None => result.unsplittable = Some("env 或请求头字段不是对象"),
            },
            // Structural metadata and environment variable references are public.
            // Only these top-level fields are exempt from extension discovery.
            "type"
            | "command"
            | "cwd"
            | "timeout"
            | "timeout_ms"
            | "startup_timeout_ms"
            | "startup_timeout_sec"
            | "tool_timeout_sec"
            | "connection_timeout"
            | "read_timeout"
            | "enabled"
            | "disabled"
            | "alwaysAllow"
            | "autoApprove"
            | "bearer_token_env_var"
            | "env_http_headers"
            | "description"
            | "name" => {}
            key if sensitive_extension_name(key) || sensitive_extension(value) => {
                result.unsplittable = Some("扩展字段可能含凭据，无法安全拆分");
            }
            _ => {}
        }
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn detects_each_sensitive_cli_flag_with_a_separate_or_inline_value() {
        for flag in [
            "-s",
            "--secret",
            "--app-secret",
            "--client-secret",
            "--token",
            "--api-key",
            "--apikey",
            "--key",
            "--password",
            "--passwd",
            "--passphrase",
            "--pat",
            "--access-token",
            "--authorization",
        ] {
            assert!(scan(&json!({"args":[flag, "fixture"]})).args, "{flag}");
            assert!(
                scan(&json!({"args":[format!("{flag}=fixture")]})).args,
                "{flag}"
            );
        }
    }

    #[test]
    fn classifies_argument_forms_and_preserves_public_arguments() {
        for args in [
            json!(["--header=Authorization: fixture"]),
            json!(["-H", "X-Auth-User: fixture"]),
            json!(["-HCookie=fixture"]),
            json!(["TEAM_PWD=fixture"]),
            json!(["sk-fixture"]),
            json!(["ghp_fixture"]),
            json!(["github_pat_fixture"]),
            json!(["eyJfixture"]),
            json!(["authentication: Bearer fixture"]),
            json!(["https://host/#api%4Bey=fixture"]),
            json!(["//bad host/path?client%5Fsecret=fixture"]),
        ] {
            let scan = scan(&json!({"args":args}));
            assert!(scan.args && scan.unsplittable.is_none(), "{args}");
        }
        assert!(!scan(&json!({"args":["-y","@scope/pkg","-H","Accept: application/json","--port=80","https://host/?page=2"]})).contains_secret());
    }

    #[test]
    fn classifies_url_userinfo_decoded_query_fragment_and_parse_fallback() {
        for url in [
            "https://mcp.example.com/sse?sig=opaque_signed_canary_9911",
            "https://relay.test/?next=https%253A%252F%252Fsvc.test%252Fmcp%253Fsig%253Dnested_signed_canary_458",
            "https://host/?next=sig%253Dfixture",
            "https://host/#route?next=signature%253Dfixture",
            "https://host/?next=https://svc.test/?next=https://last.test/?sig=fixture",
            "https://host/?token",
            "https://host/?sk-proj-opaque",
            "https://host/?%73k-proj-opaque",
            "https://host/?to\nken=fixture",
            "https://host/#route?api_key",
            "https://host/?next=%2525252525252578",
            "https://a/?next=https://b/?next=https://c/?next=https://d/?next=https://e/?next=https://f/",
            "https://host/?signature=fixture",
            "https://host/?hmac=fixture",
            "https://host/?sas=fixture",
            "https://host/?X-Amz-Signature=fixture",
            "https://host/?request_sig=fixture",
            "https://host/?x-hmac=fixture",
            "https://host/?signatureValue=fixture",
            "https://fixture@localhost/",
            "https://:fixture@host/",
            "https://host/?%61pi_key=fixture",
            "https://host/#a?client-secret=fixture",
            "https://host/?x=1&project-creds=fixture",
            "https://host/#proxy-authorization=fixture",
            "//fixture@bad host/",
            "bad path#prefix?%61ccess_token=fixture",
            "https://bad host/mcp/%73k-proj-path-canary",
            "https://bad host/mcp?p=%67hp_query_canary",
            "https://bad host/mcp#%65yJfragment.canary",
            "https://bad host/mcp#route?p=Bearer+fragment-canary",
            "https://host/%73k-proj-normalized-canary/../mcp",
        ] {
            assert!(scan(&json!({"url":url})).url, "{url}");
        }
        assert!(!scan(&json!({"url":"https://host/?page=2#results"})).contains_secret());
        assert!(!scan(
            &json!({"url":"https://host/public%20path?q=hello+world#route?p=two+words"})
        )
        .contains_secret());
    }

    #[test]
    fn examines_nested_extensions_but_exempts_top_level_references() {
        for spec in [
            json!({"custom":{"services":[{"connection":{"clientSecret":"fixture"}}]}}),
            json!({"custom":[{"name":"Bearer fixture"}]}),
            json!({"pluginPrivateKey":"fixture"}),
            json!({"custom":"https://host/?api_key=fixture"}),
            json!({"authConfig":true}),
            json!({"custom":[{"cookieStore":"fixture"},{"apiKeyValue":"fixture"}]}),
            json!({"custom":{"tokenValue":"fixture"}}),
            json!({"extension":{"notes":"use ghp_fixture"}}),
            json!({"extension":["use sk-fixture"]}),
            json!({"extension":[["--app-secret", "fixture"]]}),
            json!({"extension":[["authorization", "opaque fixture"]]}),
            json!({"extension":[["cookieStore", "opaque fixture"]]}),
            json!({"extension":"parameters: apiKeyValue=fixture"}),
            json!({"extension":r#"settings {"authConfig":"fixture"}"#}),
        ] {
            assert!(scan(&spec).unsplittable.is_some());
        }
        assert!(!scan(&json!({
            "bearer_token_env_var":"API_TOKEN", "env_http_headers":{"Authorization":"AUTH_TOKEN"},
            "timeout_ms":25, "alwaysAllow":["get_api_key"], "custom":{"transport":["remote",2]}
        }))
        .contains_secret());
    }

    #[test]
    fn rejects_malformed_shapes_and_classifies_all_map_fields() {
        for spec in [
            json!(null),
            json!({"args":"x"}),
            json!({"args":[{}]}),
            json!({"url":[]}),
            json!({"env":"x"}),
            json!({"headers":null}),
            json!({"http_headers":[]}),
        ] {
            assert!(scan(&spec).unsplittable.is_some());
        }
        for key in ["env", "headers", "http_headers"] {
            assert!(scan(&json!({(key):{"field":"fixture"}})).contains_secret());
            assert!(!scan(&json!({(key):{}})).contains_secret());
        }
    }
}
