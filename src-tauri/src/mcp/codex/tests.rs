#![cfg(test)]
use super::*;

#[test]
fn import_converts_nested_values_and_skips_datetimes() {
    let table: toml::Table = toml::from_str(
        r#"
            options = [{ flags = [true, 3, 2.5], empty = {}, list = [] }, 1979-05-27]
            unsupported = [1979-05-27, nan, inf]
            date = 1979-05-27
            "#,
    )
    .unwrap();
    assert_eq!(
        toml_value_to_json(&table["options"]),
        Some(json!([{ "flags": [true, 3, 2.5], "empty": {}, "list": [] }]))
    );
    assert_eq!(toml_value_to_json(&table["unsupported"]), None);
    assert_eq!(toml_value_to_json(&table["date"]), None);
}

#[test]
fn upsert_normalizes_non_table_mcp_servers_without_panicking() {
    // 用户手改过的 config.toml：mcp_servers 是字符串而不是表。
    // 修复前 `doc["mcp_servers"][id] = …` 会 panic。
    for malformed in [
        "mcp_servers = \"x\"\n",
        "mcp_servers = []\n",
        "mcp_servers = 42\n",
    ] {
        let mut doc = malformed
            .parse::<toml_edit::DocumentMut>()
            .expect("fixture parses");
        let table = codex_server_to_toml_table(&json!({
            "type": "stdio",
            "command": "npx"
        }))
        .expect("server table");

        upsert_mcp_server_table(&mut doc, "echo", table)
            .unwrap_or_else(|e| panic!("upsert must not fail for {malformed:?}: {e}"));

        let servers = doc
            .get("mcp_servers")
            .and_then(|item| item.as_table_like())
            .unwrap_or_else(|| panic!("mcp_servers must be normalized to a table"));
        assert!(servers.contains_key("echo"));
    }
}

#[test]
fn upsert_preserves_existing_servers_in_a_valid_table() {
    let mut doc = "[mcp_servers.keep]\ncommand = \"keep\"\n"
        .parse::<toml_edit::DocumentMut>()
        .expect("fixture parses");
    let table = codex_server_to_toml_table(&json!({
        "type": "stdio",
        "command": "npx"
    }))
    .expect("server table");

    upsert_mcp_server_table(&mut doc, "added", table).expect("upsert");

    let servers = doc
        .get("mcp_servers")
        .and_then(|item| item.as_table_like())
        .expect("table");
    assert!(servers.contains_key("keep"), "existing server must survive");
    assert!(servers.contains_key("added"));
}

#[test]
fn remove_deletes_from_inline_table_form_too() {
    // inline table 是合法 TOML，但 as_table_mut() 对它返回 None——用它做守卫
    // 会让删除静默失效：界面说移除成功，条目却还在，Codex 下次启动照样加载。
    let mut doc = "mcp_servers = { drop = { command = \"x\" }, keep = { command = \"y\" } }\n"
        .parse::<toml_edit::DocumentMut>()
        .expect("fixture parses");

    remove_mcp_server_from_doc(&mut doc, "drop");

    let servers = doc
        .get("mcp_servers")
        .and_then(|item| item.as_table_like())
        .expect("mcp_servers must still be table-like");
    assert!(
        !servers.contains_key("drop"),
        "removal must work on the inline-table form"
    );
    assert!(servers.contains_key("keep"), "siblings must survive");
}

#[test]
fn remove_is_a_noop_on_non_table_mcp_servers() {
    // 既不能 panic，也不能把用户手写的值悄悄抹掉
    let mut doc = "mcp_servers = 42\n"
        .parse::<toml_edit::DocumentMut>()
        .expect("fixture parses");

    remove_mcp_server_from_doc(&mut doc, "whatever");

    assert_eq!(doc.to_string(), "mcp_servers = 42\n");
}

#[test]
fn http_headers_are_only_written_to_codex_http_headers() {
    let table = codex_server_to_toml_table(&json!({
        "type": "http",
        "url": "https://mcp.example.com",
        "headers": {
            "Authorization": "Bearer top-secret",
            "X-Api-Key": "also-secret"
        },
        "timeout": 30
    }))
    .unwrap();

    let headers = table
        .get("http_headers")
        .and_then(|item| item.as_table())
        .expect("Codex http_headers table should be written");
    assert_eq!(
        headers.get("Authorization").and_then(|item| item.as_str()),
        Some("Bearer top-secret")
    );
    assert!(
        table.get("headers").is_none(),
        "legacy headers must not be emitted a second time"
    );
    assert!(table.get("timeout").is_none());
}

#[test]
fn strict_fields_are_filtered_only_for_codex_output() {
    let mut spec = json!({
        "type": "http", "url": "https://example.com/mcp",
        "http_headers": {"X-Test": "test"}, "env_http_headers": {"X-Token": "API_TOKEN"},
        "bearer_token_env_var": "API_TOKEN", "startup_timeout_sec": 2.5, "tool_timeout_sec": 60,
        "enabled": false, "enabled_tools": [], "tools": {"echo": {"approval_mode": "prompt"}},
    });
    let extras = json!({
        "timeout": 1, "timeout_ms": 1000, "connection_timeout": 1, "read_timeout": 5,
        "autoApprove": ["echo"], "alwaysAllow": ["echo"], "custom_client_option": true,
    });
    for (key, value) in extras.as_object().unwrap() {
        spec[key] = value.clone();
    }
    let codex = codex_server_to_toml_table(&spec).unwrap();
    let other = json_server_to_toml_table(&spec).unwrap();
    for (key, value) in extras.as_object().unwrap() {
        assert!(!codex.contains_key(key), "{key} reached Codex");
        assert!(
            other.contains_key(key),
            "{key} missing from shared projection"
        );
        assert_eq!(&spec[key], value);
    }
    let decoded: toml::Value =
        toml::from_str(&toml_edit::DocumentMut::from(codex).to_string()).unwrap();
    for key in [
        "url",
        "http_headers",
        "env_http_headers",
        "bearer_token_env_var",
        "startup_timeout_sec",
        "tool_timeout_sec",
        "enabled",
        "enabled_tools",
        "tools",
    ] {
        assert_eq!(
            serde_json::to_value(&decoded[key]).unwrap(),
            spec[key],
            "{key}"
        );
    }
}

#[test]
fn codex_mcp_table_omits_type_field() {
    // Codex 的 [mcp_servers.*] 没有 `type` 字段：传输方式由 command / url 推断。
    // 写出 `type` 会被 Codex 0.158+ 当作未知配置字段告警。
    for spec in [
        json!({ "type": "stdio", "command": "echo", "args": ["hi"] }),
        json!({ "type": "http", "url": "https://mcp.example.com/mcp" }),
    ] {
        let table = codex_server_to_toml_table(&spec).unwrap();
        assert!(
            table.get("type").is_none(),
            "Codex MCP table must not contain a `type` field"
        );
    }
}

#[test]
fn spec_without_type_is_written_by_its_url_or_command() {
    // 面板 JSON 模式粘贴的 `{"url": …}` 不带 type：必须按 url 写，
    // 不能写成 `command = ""` + `url`（Codex 会拒绝加载整份配置）。
    let remote = codex_server_to_toml_table(&json!({
        "url": "https://mcp.example.com/mcp",
        "headers": { "Authorization": "Bearer t" }
    }))
    .unwrap();
    assert_eq!(
        remote.get("url").and_then(|item| item.as_str()),
        Some("https://mcp.example.com/mcp")
    );
    assert!(remote.get("command").is_none());
    assert!(remote.get("http_headers").is_some());
    assert!(remote.get("headers").is_none());

    // 显式 stdio 却只有 url：同样按 url 写。
    let mislabeled = codex_server_to_toml_table(&json!({
        "type": "stdio",
        "command": "",
        "url": "https://mcp.example.com/mcp"
    }))
    .unwrap();
    assert!(mislabeled.get("command").is_none());
    assert!(mislabeled.get("url").is_some());

    // 没有 type、只有 command：仍是 stdio。
    let local =
        codex_server_to_toml_table(&json!({ "command": "npx", "args": ["-y", "x"] })).unwrap();
    assert_eq!(
        local.get("command").and_then(|item| item.as_str()),
        Some("npx")
    );
    assert!(local.get("url").is_none());
}

#[test]
fn codex_mcp_table_only_carries_the_chosen_transports_fields() {
    // Codex 对同时带 command 和 url 的条目、带 args/env 的 url 条目都拒绝加载。
    let stdio = codex_server_to_toml_table(&json!({
        "type": "stdio",
        "command": "npx",
        "url": "https://stray.example.com",
        "headers": { "X": "y" }
    }))
    .unwrap();
    assert!(stdio.get("url").is_none());
    assert!(stdio.get("headers").is_none());
    assert!(stdio.get("http_headers").is_none());

    let remote = codex_server_to_toml_table(&json!({
        "type": "http",
        "url": "https://mcp.example.com/mcp",
        "command": "stray",
        "args": ["a"],
        "env": { "A": "b" },
        "cwd": "/tmp"
    }))
    .unwrap();
    for key in ["command", "args", "env", "cwd"] {
        assert!(remote.get(key).is_none(), "{key} must not be written");
    }
}

#[test]
fn codex_only_fields_follow_their_transport() {
    // 从 Codex 导入的专属字段原样存在规范里。传输方式被手改之后留下的那些，
    // Codex 同样会拒绝加载整份配置；放在适用的传输方式下则必须照常写出。
    let stdio_only = json!({ "env_vars": ["TOKEN"] });
    let url_only = json!({
        "env_http_headers": { "X-Key": "TOKEN" },
        "http_headers_helper": "helper",
        "bearer_token_env_var": "TOKEN",
        "oauth_resource": "https://mcp.example.com"
    });
    let spec = |base: Value| {
        let mut spec = base;
        for extra in [&stdio_only, &url_only] {
            for (key, value) in extra.as_object().unwrap() {
                spec[key] = value.clone();
            }
        }
        spec["scopes"] = json!(["read"]);
        spec
    };
    let keys = |fields: &Value| {
        fields
            .as_object()
            .unwrap()
            .keys()
            .cloned()
            .collect::<Vec<_>>()
    };

    let stdio =
        codex_server_to_toml_table(&spec(json!({ "type": "stdio", "command": "npx" }))).unwrap();
    for key in keys(&stdio_only) {
        assert!(stdio.get(&key).is_some(), "{key} belongs to stdio entries");
    }
    for key in keys(&url_only) {
        assert!(
            stdio.get(&key).is_none(),
            "{key} must not reach a stdio entry"
        );
    }
    assert!(stdio.get("scopes").is_some());

    let remote = codex_server_to_toml_table(&spec(
        json!({ "type": "http", "url": "https://mcp.example.com/mcp" }),
    ))
    .unwrap();
    for key in keys(&url_only) {
        assert!(remote.get(&key).is_some(), "{key} belongs to url entries");
    }
    for key in keys(&stdio_only) {
        assert!(
            remote.get(&key).is_none(),
            "{key} must not reach a url entry"
        );
    }
    assert!(remote.get("scopes").is_some());
}

#[test]
fn codex_entry_transport_type_infers_from_url() {
    // 显式 type 优先
    let explicit: toml::value::Table =
        toml::from_str("type = \"sse\"\nurl = \"https://x/sse\"\n").expect("fixture parses");
    assert_eq!(codex_entry_transport_type(&explicit), "sse");

    // 无 type：有 url → http（否则 HTTP server 会被误判成 stdio）
    let http: toml::value::Table =
        toml::from_str("url = \"https://x/mcp\"\n").expect("fixture parses");
    assert_eq!(codex_entry_transport_type(&http), "http");

    // 无 type：只有 command → stdio
    let stdio: toml::value::Table =
        toml::from_str("command = \"npx\"\nargs = [\"-y\", \"server\"]\n").expect("fixture parses");
    assert_eq!(codex_entry_transport_type(&stdio), "stdio");
}
