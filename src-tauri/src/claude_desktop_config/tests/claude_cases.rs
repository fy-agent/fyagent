#![cfg(test)]
use super::*;

#[test]
fn claude_desktop_official_provider_restores_1p_mode() {
    let temp = TempDir::new().expect("tempdir");
    let paths = test_paths(temp.path());
    let direct = direct_provider("direct");
    let db = test_db();

    apply_provider_to_paths(&db, &direct, &paths).expect("apply direct provider");
    apply_provider_to_paths(&db, &official_provider(), &paths).expect("restore official provider");

    let normal: Value = read_json_file(&paths.normal_config_path).expect("read normal config");
    let threep: Value = read_json_file(&paths.threep_config_path).expect("read 3p config");
    let meta: Value = read_json_file(&paths.meta_path).expect("read meta");

    assert_eq!(normal["deploymentMode"], json!("1p"));
    assert_eq!(threep["deploymentMode"], json!("1p"));
    let profile: Value = read_json_file(&paths.profile_path).expect("profile is kept");
    assert!(profile.get("inferenceGatewayApiKey").is_none());
    assert!(meta.get("appliedId").is_none());
}

#[test]
fn claude_desktop_compatibility_filters_non_direct_providers() {
    let direct = direct_provider("direct");
    assert!(is_compatible_direct_provider(&direct));

    let mut claude_official = Provider::with_id(
        "claude-official".to_string(),
        "Claude Official".to_string(),
        json!({"env": {}}),
        Some("https://www.anthropic.com/claude-code".to_string()),
    );
    claude_official.category = Some("official".to_string());
    assert!(!is_compatible_direct_provider(&claude_official));

    let mut openai_format = direct_provider("openai");
    openai_format.meta = Some(ProviderMeta {
        api_format: Some("openai_chat".to_string()),
        ..Default::default()
    });
    assert!(!is_compatible_direct_provider(&openai_format));

    let mut copilot = direct_provider("copilot");
    copilot.meta = Some(ProviderMeta {
        provider_type: Some("github_copilot".to_string()),
        ..Default::default()
    });
    assert!(!is_compatible_direct_provider(&copilot));

    let mut full_url = direct_provider("full_url");
    full_url.meta = Some(ProviderMeta {
        is_full_url: Some(true),
        ..Default::default()
    });
    assert!(!is_compatible_direct_provider(&full_url));

    let missing_bearer = Provider::with_id(
        "x-api-key".to_string(),
        "x-api-key".to_string(),
        json!({
            "env": {
                "ANTHROPIC_BASE_URL": "https://gateway.example.com",
                "ANTHROPIC_API_KEY": "sk-ant"
            }
        }),
        None,
    );
    assert!(!is_compatible_direct_provider(&missing_bearer));
}
