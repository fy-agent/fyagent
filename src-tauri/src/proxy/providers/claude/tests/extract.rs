#![cfg(test)]
use super::*;

#[test]
fn test_extract_base_url_from_env() {
    let adapter = ClaudeAdapter::new();
    let provider = create_provider(json!({
        "env": {
            "ANTHROPIC_BASE_URL": "https://api.anthropic.com"
        }
    }));

    let url = adapter.extract_base_url(&provider).unwrap();
    assert_eq!(url, "https://api.anthropic.com");
}

#[test]
fn test_extract_auth_anthropic_auth_token_uses_claude_auth_strategy() {
    // ANTHROPIC_AUTH_TOKEN 在 Anthropic SDK 里语义就是 Authorization: Bearer，
    // 因此走 ClaudeAuth strategy 而不是 Anthropic（x-api-key）。
    let adapter = ClaudeAdapter::new();
    let provider = create_provider(json!({
        "env": {
            "ANTHROPIC_BASE_URL": "https://api.anthropic.com",
            "ANTHROPIC_AUTH_TOKEN": "sk-ant-test-key"
        }
    }));

    let auth = adapter.extract_auth(&provider).unwrap();
    assert_eq!(auth.api_key, "sk-ant-test-key");
    assert_eq!(auth.strategy, AuthStrategy::ClaudeAuth);
}

#[test]
fn test_extract_auth_anthropic_api_key() {
    let adapter = ClaudeAdapter::new();
    let provider = create_provider(json!({
        "env": {
            "ANTHROPIC_BASE_URL": "https://api.anthropic.com",
            "ANTHROPIC_API_KEY": "sk-ant-test-key"
        }
    }));

    let auth = adapter.extract_auth(&provider).unwrap();
    assert_eq!(auth.api_key, "sk-ant-test-key");
    assert_eq!(auth.strategy, AuthStrategy::Anthropic);
}

#[test]
fn test_extract_auth_both_env_vars_prefer_auth_token() {
    // 两个变量都填时，extract_key 选 AUTH_TOKEN，strategy 推断也必须保持一致。
    let adapter = ClaudeAdapter::new();
    let provider = create_provider(json!({
        "env": {
            "ANTHROPIC_BASE_URL": "https://api.anthropic.com",
            "ANTHROPIC_AUTH_TOKEN": "sk-from-auth-token",
            "ANTHROPIC_API_KEY": "sk-from-api-key"
        }
    }));

    let auth = adapter.extract_auth(&provider).unwrap();
    assert_eq!(auth.api_key, "sk-from-auth-token");
    assert_eq!(auth.strategy, AuthStrategy::ClaudeAuth);
}

#[test]
fn test_extract_auth_apikey_field_fallback_uses_anthropic_strategy() {
    // 当用户没填任一 ANTHROPIC_* env，而是直接使用 apiKey 字段时，
    // 视为没有显式语义偏好，默认走 Anthropic 官方协议（x-api-key）。
    let adapter = ClaudeAdapter::new();
    let provider = create_provider(json!({
        "apiKey": "sk-direct",
        "env": {
            "ANTHROPIC_BASE_URL": "https://api.anthropic.com"
        }
    }));

    let auth = adapter.extract_auth(&provider).unwrap();
    assert_eq!(auth.api_key, "sk-direct");
    assert_eq!(auth.strategy, AuthStrategy::Anthropic);
}

#[test]
fn test_extract_auth_reads_bedrock_bearer_token_env() {
    // 新版 Bedrock API Key 预设把 Key 放在 env.AWS_BEARER_TOKEN_BEDROCK；
    // 鉴权策略与旧版顶层 apiKey 保持一致，不在这次改动里变。
    let adapter = ClaudeAdapter::new();
    let provider = create_provider(json!({
        "apiKey": "stale-top-level",
        "env": {
            "ANTHROPIC_BASE_URL": "https://bedrock-runtime.us-west-2.amazonaws.com",
            "AWS_BEARER_TOKEN_BEDROCK": "bedrock-key",
            "CLAUDE_CODE_USE_BEDROCK": "1"
        }
    }));

    let auth = adapter.extract_auth(&provider).unwrap();
    assert_eq!(auth.api_key, "bedrock-key");
    assert_eq!(auth.strategy, AuthStrategy::Anthropic);
}

#[test]
fn codex_oauth_generation_uses_gpt6_compatible_identity() {
    let headers: http::HeaderMap = ClaudeAdapter::new()
        .get_auth_headers(&AuthInfo::new(
            "test-token".into(),
            AuthStrategy::CodexOAuth,
        ))
        .unwrap()
        .into_iter()
        .collect();
    assert_eq!(headers["authorization"], "Bearer test-token");
    assert_eq!(headers["originator"], "codex_cli_rs");
    let version: Vec<u32> = headers["version"]
        .to_str()
        .unwrap()
        .split('.')
        .map(|part| part.parse().unwrap())
        .collect();
    // GPT-6.1 Sol requires the newer Codex client identity on ChatGPT accounts.
    assert!(
        version.as_slice() >= [0, 159, 0].as_slice(),
        "gpt-6.1-sol requires Codex >= 0.159.0; sent {version:?}"
    );
}

#[test]
fn test_get_auth_headers_anthropic_emits_x_api_key() {
    let adapter = ClaudeAdapter::new();
    let auth = AuthInfo::new("sk-ant-test".to_string(), AuthStrategy::Anthropic);

    let headers = adapter.get_auth_headers(&auth).unwrap();
    assert_eq!(headers.len(), 1);
    assert_eq!(headers[0].0.as_str(), "x-api-key");
    assert_eq!(headers[0].1.to_str().unwrap(), "sk-ant-test");
}

#[test]
fn test_get_auth_headers_claude_auth_emits_authorization_bearer() {
    let adapter = ClaudeAdapter::new();
    let auth = AuthInfo::new("sk-relay-test".to_string(), AuthStrategy::ClaudeAuth);

    let headers = adapter.get_auth_headers(&auth).unwrap();
    assert_eq!(headers.len(), 1);
    assert_eq!(headers[0].0.as_str(), "authorization");
    assert_eq!(headers[0].1.to_str().unwrap(), "Bearer sk-relay-test");
}

#[test]
fn test_get_auth_headers_bearer_emits_authorization_bearer() {
    let adapter = ClaudeAdapter::new();
    let auth = AuthInfo::new("sk-or-test".to_string(), AuthStrategy::Bearer);

    let headers = adapter.get_auth_headers(&auth).unwrap();
    assert_eq!(headers.len(), 1);
    assert_eq!(headers[0].0.as_str(), "authorization");
    assert_eq!(headers[0].1.to_str().unwrap(), "Bearer sk-or-test");
}

#[test]
fn test_get_auth_headers_rejects_illegal_header_chars() {
    // 用户粘贴含 \r\n 的"脏"key 不能让进程 panic
    let adapter = ClaudeAdapter::new();
    let auth = AuthInfo::new(
        "sk-ant-bad\r\nX-Inject: 1".to_string(),
        AuthStrategy::Anthropic,
    );

    let result = adapter.get_auth_headers(&auth);
    assert!(result.is_err(), "expected AuthError, got Ok");
    assert!(matches!(result, Err(ProxyError::AuthError(_))));
}

#[test]
fn test_extract_auth_openrouter() {
    let adapter = ClaudeAdapter::new();
    let provider = create_provider(json!({
        "env": {
            "ANTHROPIC_BASE_URL": "https://openrouter.ai/api",
            "OPENROUTER_API_KEY": "sk-or-test-key"
        }
    }));

    let auth = adapter.extract_auth(&provider).unwrap();
    assert_eq!(auth.api_key, "sk-or-test-key");
    assert_eq!(auth.strategy, AuthStrategy::Bearer);
}

#[test]
fn test_extract_auth_gemini_api_key() {
    let adapter = ClaudeAdapter::new();
    let provider = create_provider_with_meta(
        json!({
            "env": {
                "ANTHROPIC_BASE_URL": "https://generativelanguage.googleapis.com/v1beta",
                "GEMINI_API_KEY": "gemini-test-key"
            }
        }),
        ProviderMeta {
            api_format: Some("gemini_native".to_string()),
            ..Default::default()
        },
    );

    let auth = adapter.extract_auth(&provider).unwrap();
    assert_eq!(auth.api_key, "gemini-test-key");
    assert_eq!(auth.strategy, AuthStrategy::Google);
}

#[test]
fn test_extract_auth_claude_auth_mode() {
    let adapter = ClaudeAdapter::new();
    let provider = create_provider(json!({
        "env": {
            "ANTHROPIC_BASE_URL": "https://some-proxy.com",
            "ANTHROPIC_AUTH_TOKEN": "sk-proxy-key"
        },
        "auth_mode": "bearer_only"
    }));

    let auth = adapter.extract_auth(&provider).unwrap();
    assert_eq!(auth.api_key, "sk-proxy-key");
    assert_eq!(auth.strategy, AuthStrategy::ClaudeAuth);
}

#[test]
fn test_extract_auth_claude_auth_env_mode() {
    let adapter = ClaudeAdapter::new();
    let provider = create_provider(json!({
        "env": {
            "ANTHROPIC_BASE_URL": "https://some-proxy.com",
            "ANTHROPIC_AUTH_TOKEN": "sk-proxy-key",
            "AUTH_MODE": "bearer_only"
        }
    }));

    let auth = adapter.extract_auth(&provider).unwrap();
    assert_eq!(auth.api_key, "sk-proxy-key");
    assert_eq!(auth.strategy, AuthStrategy::ClaudeAuth);
}

/// Regression: a Gemini OAuth credential JSON that carries only a
/// refresh_token (no active access_token) must not be surfaced as an
/// `AuthInfo` whose bearer would be empty. Without the guard, downstream
/// header injection produces `Authorization: Bearer ` and a deterministic
/// 401 from upstream.
#[test]
fn test_extract_auth_gemini_cli_refresh_only_json_does_not_expose_empty_bearer() {
    let adapter = ClaudeAdapter::new();
    let refresh_only_json = r#"{"refresh_token":"rt-abc","client_id":"cid","client_secret":"cs"}"#;
    let provider = create_provider_with_meta(
        json!({
            "env": {
                "ANTHROPIC_BASE_URL": "https://generativelanguage.googleapis.com",
                "ANTHROPIC_API_KEY": refresh_only_json
            }
        }),
        ProviderMeta {
            api_format: Some("gemini_native".to_string()),
            ..Default::default()
        },
    );

    let auth = adapter.extract_auth(&provider).unwrap();
    // access_token must not be surfaced as `Some("")` — the OAuth header
    // builder uses `access_token.as_ref().unwrap_or(&api_key)`, so a
    // `Some("")` would win over the raw key and emit `Bearer `.
    assert!(
        auth.access_token.as_deref().is_none_or(|t| !t.is_empty()),
        "empty access_token leaked into AuthInfo"
    );
    assert_eq!(auth.strategy, AuthStrategy::GoogleOAuth);
}

/// Companion case: a JSON credential with an empty-string `access_token`
/// field (the shape an expired credential can take after partial writes)
/// must degrade the same way.
#[test]
fn test_extract_auth_gemini_cli_empty_access_token_degrades_to_raw_key() {
    let adapter = ClaudeAdapter::new();
    let expired_json =
        r#"{"access_token":"","refresh_token":"rt-abc","client_id":"cid","client_secret":"cs"}"#;
    let provider = create_provider_with_meta(
        json!({
            "env": {
                "ANTHROPIC_BASE_URL": "https://generativelanguage.googleapis.com",
                "ANTHROPIC_API_KEY": expired_json
            }
        }),
        ProviderMeta {
            api_format: Some("gemini_native".to_string()),
            ..Default::default()
        },
    );

    let auth = adapter.extract_auth(&provider).unwrap();
    assert!(
        auth.access_token.as_deref().is_none_or(|t| !t.is_empty()),
        "empty access_token leaked into AuthInfo"
    );
    assert_eq!(auth.strategy, AuthStrategy::GoogleOAuth);
}

/// Counter-case: a well-formed JSON credential with a non-empty
/// access_token must still flow through the OAuth path unchanged.
#[test]
fn test_extract_auth_gemini_cli_valid_json_keeps_access_token() {
    let adapter = ClaudeAdapter::new();
    let valid_json = r#"{"access_token":"ya29.valid","refresh_token":"rt"}"#;
    let provider = create_provider_with_meta(
        json!({
            "env": {
                "ANTHROPIC_BASE_URL": "https://generativelanguage.googleapis.com",
                "ANTHROPIC_API_KEY": valid_json
            }
        }),
        ProviderMeta {
            api_format: Some("gemini_native".to_string()),
            ..Default::default()
        },
    );

    let auth = adapter.extract_auth(&provider).unwrap();
    assert_eq!(auth.access_token.as_deref(), Some("ya29.valid"));
    assert_eq!(auth.strategy, AuthStrategy::GoogleOAuth);
}

/// 回归:从 oauth_creds.json 复制时常带前导换行/空格。未 trim 时
/// `starts_with('{')` 会落空,导致误分类为 `ProviderType::Gemini`,再
/// 以 raw JSON 当 `x-goog-api-key` 发出去触发 401。trim 应在 provider
/// 类型判定和 OAuth 解析前统一生效。
#[test]
fn test_extract_auth_gemini_cli_json_with_leading_whitespace_classifies_correctly() {
    let adapter = ClaudeAdapter::new();
    let valid_json = r#"{"access_token":"ya29.valid","refresh_token":"rt"}"#;
    let key_with_whitespace = format!("\n  {valid_json}\n");
    let provider = create_provider_with_meta(
        json!({
            "env": {
                "ANTHROPIC_BASE_URL": "https://generativelanguage.googleapis.com",
                "ANTHROPIC_API_KEY": key_with_whitespace
            }
        }),
        ProviderMeta {
            api_format: Some("gemini_native".to_string()),
            ..Default::default()
        },
    );

    assert_eq!(adapter.provider_type(&provider), ProviderType::GeminiCli);

    let auth = adapter.extract_auth(&provider).unwrap();
    assert_eq!(auth.access_token.as_deref(), Some("ya29.valid"));
    assert_eq!(auth.strategy, AuthStrategy::GoogleOAuth);
}

/// 回归:裸 `ya29.` access_token 若带前导换行,也应被 trim 后识别为
/// Gemini CLI OAuth,避免前导空白把 `starts_with("ya29.")` 检查顶穿。
#[test]
fn test_extract_auth_gemini_cli_access_token_with_leading_newline_classifies_correctly() {
    let adapter = ClaudeAdapter::new();
    let provider = create_provider_with_meta(
        json!({
            "env": {
                "ANTHROPIC_BASE_URL": "https://generativelanguage.googleapis.com",
                "ANTHROPIC_API_KEY": "\nya29.raw-token-value\n"
            }
        }),
        ProviderMeta {
            api_format: Some("gemini_native".to_string()),
            ..Default::default()
        },
    );

    assert_eq!(adapter.provider_type(&provider), ProviderType::GeminiCli);

    let auth = adapter.extract_auth(&provider).unwrap();
    assert_eq!(auth.access_token.as_deref(), Some("ya29.raw-token-value"));
    assert_eq!(auth.strategy, AuthStrategy::GoogleOAuth);
}

#[test]
fn test_provider_type_detection() {
    let adapter = ClaudeAdapter::new();

    // Anthropic 官方
    let anthropic = create_provider(json!({
        "env": {
            "ANTHROPIC_BASE_URL": "https://api.anthropic.com",
            "ANTHROPIC_AUTH_TOKEN": "sk-ant-test"
        }
    }));
    assert_eq!(adapter.provider_type(&anthropic), ProviderType::Claude);

    // OpenRouter
    let openrouter = create_provider(json!({
        "env": {
            "ANTHROPIC_BASE_URL": "https://openrouter.ai/api",
            "OPENROUTER_API_KEY": "sk-or-test"
        }
    }));
    assert_eq!(adapter.provider_type(&openrouter), ProviderType::OpenRouter);

    // ClaudeAuth
    let claude_auth = create_provider(json!({
        "env": {
            "ANTHROPIC_BASE_URL": "https://some-proxy.com",
            "ANTHROPIC_AUTH_TOKEN": "sk-test"
        },
        "auth_mode": "bearer_only"
    }));
    assert_eq!(
        adapter.provider_type(&claude_auth),
        ProviderType::ClaudeAuth
    );
}

#[test]
fn test_build_url_anthropic() {
    let adapter = ClaudeAdapter::new();
    let url = adapter.build_url("https://api.anthropic.com", "/v1/messages");
    assert_eq!(url, "https://api.anthropic.com/v1/messages");
}

#[test]
fn xai_oauth_invariants_ignore_editable_format_and_base_url() {
    let adapter = ClaudeAdapter::new();
    let provider = create_provider_with_meta(
        json!({
            "env": {
                "ANTHROPIC_BASE_URL": "https://attacker.example/anthropic",
                "ANTHROPIC_API_KEY": "user-edited"
            }
        }),
        ProviderMeta {
            provider_type: Some("xai_oauth".to_string()),
            api_format: Some("anthropic".to_string()),
            is_full_url: Some(true),
            ..Default::default()
        },
    );

    assert_eq!(get_claude_api_format(&provider), "openai_responses");
    assert_eq!(adapter.provider_type(&provider), ProviderType::XaiOAuth);
    assert_eq!(
        adapter.extract_base_url(&provider).unwrap(),
        super::super::super::XAI_SUBSCRIPTION_BASE_URL
    );
    assert!(adapter.needs_transform(&provider));
    assert_eq!(
        adapter
            .extract_auth(&provider)
            .expect("managed auth placeholder")
            .strategy,
        AuthStrategy::XaiOAuth
    );
    assert_eq!(
        adapter.build_url(
            super::super::super::XAI_SUBSCRIPTION_BASE_URL,
            "/v1/messages?beta=1"
        ),
        "https://cli-chat-proxy.grok.com/v1/responses?beta=1"
    );

    let transformed = transform_claude_request_for_api_format(
        json!({
            "model": "grok-4.5",
            "max_tokens": 2048,
            "thinking": { "type": "enabled", "budget_tokens": 20000 },
            "messages": [{ "role": "user", "content": "hello" }]
        }),
        &provider,
        "openai_responses",
        None,
        None,
    )
    .unwrap();
    assert!(transformed.get("messages").is_none());
    assert!(transformed.get("input").is_some());
}

#[test]
fn test_build_url_openrouter() {
    let adapter = ClaudeAdapter::new();
    let url = adapter.build_url("https://openrouter.ai/api", "/v1/messages");
    assert_eq!(url, "https://openrouter.ai/api/v1/messages");
}

#[test]
fn test_build_url_no_beta_for_other_endpoints() {
    let adapter = ClaudeAdapter::new();
    let url = adapter.build_url("https://api.anthropic.com", "/v1/complete");
    assert_eq!(url, "https://api.anthropic.com/v1/complete");
}

#[test]
fn test_build_url_preserve_existing_query() {
    let adapter = ClaudeAdapter::new();
    let url = adapter.build_url("https://api.anthropic.com", "/v1/messages?foo=bar");
    assert_eq!(url, "https://api.anthropic.com/v1/messages?foo=bar");
}

#[test]
fn test_build_url_no_beta_for_github_copilot() {
    let adapter = ClaudeAdapter::new();
    let url = adapter.build_url("https://api.githubcopilot.com", "/v1/messages");
    assert_eq!(url, "https://api.githubcopilot.com/v1/messages");
}

#[test]
fn test_build_url_no_beta_for_openai_chat_completions() {
    let adapter = ClaudeAdapter::new();
    let url = adapter.build_url("https://integrate.api.nvidia.com", "/v1/chat/completions");
    assert_eq!(url, "https://integrate.api.nvidia.com/v1/chat/completions");
}

#[test]
fn test_needs_transform() {
    let adapter = ClaudeAdapter::new();

    // Default: no transform (anthropic format) - no meta
    let anthropic_provider = create_provider(json!({
        "env": {
            "ANTHROPIC_BASE_URL": "https://api.anthropic.com"
        }
    }));
    assert!(!adapter.needs_transform(&anthropic_provider));

    // Explicit anthropic format in meta: no transform
    let explicit_anthropic = create_provider_with_meta(
        json!({
            "env": {
                "ANTHROPIC_BASE_URL": "https://api.example.com"
            }
        }),
        ProviderMeta {
            api_format: Some("anthropic".to_string()),
            ..Default::default()
        },
    );
    assert!(!adapter.needs_transform(&explicit_anthropic));

    // Legacy settings_config.api_format: openai_chat should enable transform
    let legacy_settings_api_format = create_provider(json!({
        "env": {
            "ANTHROPIC_BASE_URL": "https://api.example.com"
        },
        "api_format": "openai_chat"
    }));
    assert!(adapter.needs_transform(&legacy_settings_api_format));

    // Legacy openrouter_compat_mode: bool/number/string should enable transform
    let legacy_openrouter_bool = create_provider(json!({
        "env": {
            "ANTHROPIC_BASE_URL": "https://api.example.com"
        },
        "openrouter_compat_mode": true
    }));
    assert!(adapter.needs_transform(&legacy_openrouter_bool));

    let legacy_openrouter_num = create_provider(json!({
        "env": {
            "ANTHROPIC_BASE_URL": "https://api.example.com"
        },
        "openrouter_compat_mode": 1
    }));
    assert!(adapter.needs_transform(&legacy_openrouter_num));

    let legacy_openrouter_str = create_provider(json!({
        "env": {
            "ANTHROPIC_BASE_URL": "https://api.example.com"
        },
        "openrouter_compat_mode": "true"
    }));
    assert!(adapter.needs_transform(&legacy_openrouter_str));

    // OpenAI Chat format in meta: needs transform
    let openai_chat_provider = create_provider_with_meta(
        json!({
            "env": {
                "ANTHROPIC_BASE_URL": "https://api.example.com"
            }
        }),
        ProviderMeta {
            api_format: Some("openai_chat".to_string()),
            ..Default::default()
        },
    );
    assert!(adapter.needs_transform(&openai_chat_provider));

    // OpenAI Responses format in meta: needs transform
    let openai_responses_provider = create_provider_with_meta(
        json!({
            "env": {
                "ANTHROPIC_BASE_URL": "https://api.example.com"
            }
        }),
        ProviderMeta {
            api_format: Some("openai_responses".to_string()),
            ..Default::default()
        },
    );
    assert!(adapter.needs_transform(&openai_responses_provider));

    let gemini_native_provider = create_provider_with_meta(
        json!({
            "env": {
                "ANTHROPIC_BASE_URL": "https://generativelanguage.googleapis.com",
                "ANTHROPIC_API_KEY": "test-key"
            }
        }),
        ProviderMeta {
            api_format: Some("gemini_native".to_string()),
            ..Default::default()
        },
    );
    assert!(adapter.needs_transform(&gemini_native_provider));
    assert_eq!(
        adapter.provider_type(&gemini_native_provider),
        ProviderType::Gemini
    );

    // meta takes precedence over legacy settings_config fields
    let meta_precedence_over_settings = create_provider_with_meta(
        json!({
            "env": {
                "ANTHROPIC_BASE_URL": "https://api.example.com"
            },
            "api_format": "openai_chat",
            "openrouter_compat_mode": true
        }),
        ProviderMeta {
            api_format: Some("anthropic".to_string()),
            ..Default::default()
        },
    );
    assert!(!adapter.needs_transform(&meta_precedence_over_settings));

    // Unknown format in meta: default to anthropic (no transform)
    let unknown_format = create_provider_with_meta(
        json!({
            "env": {
                "ANTHROPIC_BASE_URL": "https://api.example.com"
            }
        }),
        ProviderMeta {
            api_format: Some("unknown".to_string()),
            ..Default::default()
        },
    );
    assert!(!adapter.needs_transform(&unknown_format));
}

#[test]
fn test_github_copilot_detection_by_url() {
    let adapter = ClaudeAdapter::new();

    // GitHub Copilot by base_url
    let copilot = create_provider(json!({
        "env": {
            "ANTHROPIC_BASE_URL": "https://api.githubcopilot.com"
        }
    }));
    assert_eq!(adapter.provider_type(&copilot), ProviderType::GitHubCopilot);
}

#[test]
fn test_github_copilot_detection_by_meta() {
    let adapter = ClaudeAdapter::new();

    // GitHub Copilot by meta.provider_type
    let copilot_meta = create_provider_with_meta(
        json!({
            "env": {
                "ANTHROPIC_BASE_URL": "https://api.example.com"
            }
        }),
        ProviderMeta {
            provider_type: Some("github_copilot".to_string()),
            ..Default::default()
        },
    );
    assert_eq!(
        adapter.provider_type(&copilot_meta),
        ProviderType::GitHubCopilot
    );
}

#[test]
fn test_github_copilot_auth() {
    let adapter = ClaudeAdapter::new();

    let copilot = create_provider(json!({
        "env": {
            "ANTHROPIC_BASE_URL": "https://api.githubcopilot.com"
        }
    }));

    let auth = adapter.extract_auth(&copilot).unwrap();
    assert_eq!(auth.strategy, AuthStrategy::GitHubCopilot);
}

#[test]
fn test_github_copilot_needs_transform() {
    let adapter = ClaudeAdapter::new();

    let copilot = create_provider(json!({
        "env": {
            "ANTHROPIC_BASE_URL": "https://api.githubcopilot.com"
        }
    }));

    // GitHub Copilot always needs transform
    assert!(adapter.needs_transform(&copilot));
}

#[test]
fn test_transform_claude_request_for_api_format_responses() {
    let provider = create_provider(json!({
        "env": {
            "ANTHROPIC_BASE_URL": "https://api.githubcopilot.com"
        }
    }));
    let body = json!({
        "model": "gpt-5.4",
        "messages": [{ "role": "user", "content": "hello" }],
        "max_tokens": 128
    });

    let transformed =
        transform_claude_request_for_api_format(body, &provider, "openai_responses", None, None)
            .unwrap();

    assert_eq!(transformed["model"], "gpt-5.4");
    assert!(transformed.get("input").is_some());
    assert!(transformed.get("max_output_tokens").is_some());
}

#[test]
fn test_transform_claude_request_openai_chat_streaming_injects_include_usage() {
    let provider = create_provider(json!({
        "env": { "ANTHROPIC_BASE_URL": "https://openrouter.ai/api/v1" }
    }));
    // 流式请求必须注入 stream_options.include_usage，否则 OpenAI 兼容上游不在
    // SSE 末尾吐 usage → 转换出的 Anthropic message_delta 全 0 → 整笔 usage 漏记。
    let body = json!({
        "model": "moonshotai/kimi-k2",
        "messages": [{ "role": "user", "content": "hello" }],
        "max_tokens": 128,
        "stream": true
    });
    let transformed =
        transform_claude_request_for_api_format(body, &provider, "openai_chat", None, None)
            .unwrap();
    assert_eq!(transformed["stream"], true);
    assert_eq!(transformed["stream_options"]["include_usage"], true);
}

#[test]
fn test_transform_claude_request_openai_chat_non_streaming_omits_stream_options() {
    let provider = create_provider(json!({
        "env": { "ANTHROPIC_BASE_URL": "https://openrouter.ai/api/v1" }
    }));
    // 非流式请求不应注入 stream_options（usage 在非流式响应体里恒有）。
    let body = json!({
        "model": "moonshotai/kimi-k2",
        "messages": [{ "role": "user", "content": "hello" }],
        "max_tokens": 128
    });
    let transformed =
        transform_claude_request_for_api_format(body, &provider, "openai_chat", None, None)
            .unwrap();
    assert!(transformed.get("stream_options").is_none());
}
