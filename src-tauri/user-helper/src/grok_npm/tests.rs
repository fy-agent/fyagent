#![cfg(test)]
use super::*;

#[test]
fn claude_reuses_exact_version_registry_and_narrow_script_policy() {
    let plan =
        GrokNpmInstallPlan::for_execution("2.1.261", GrokNpmRegistry::Tencent, true).unwrap();
    let args = plan.npm_argv_for(OfficialNpmTool::Claude);
    assert!(args.contains(&"@anthropic-ai/claude-code@2.1.261".to_string()));
    assert!(args.contains(&"--include=optional".to_string()));
    assert!(args.contains(&"--allow-scripts=@anthropic-ai/claude-code".to_string()));
    assert!(args
        .iter()
        .all(|arg| !arg.contains("@latest") && !arg.contains("config")));
    assert!(!args.iter().any(|arg| arg.contains("xai")));
    assert!(OfficialNpmTool::Claude
        .current_platform_package()
        .unwrap()
        .starts_with("@anthropic-ai/claude-code-"));
}

fn sample_plan(allow: bool) -> GrokNpmInstallPlan {
    GrokNpmInstallPlan::new(
            "1.0.13",
            GrokNpmRegistry::Tencent,
            "sha512-rBMEx/7ND5DaBRGwzi6fEyf4ZWy4yStPnZ38UaIM2smZzg4E0fieDfLKPK8eRF4l2Xe4+5kSdCAVop99+whG4A==",
            "@xai-official/grok-darwin-arm64",
            "sha512-Nctnwkzj550E512RZ+n+IUuhqGPZ2L7z/ZTIlZdVn0KqZHfzC58vIZPMBzdcOkoK42IrJlLD6GS7Eo6c1y+VGw==",
            allow,
        )
        .expect("valid sample plan")
        .with_reserve_budget_bytes(1024 * 1024 * 3)
        .expect("valid budget")
}

#[test]
fn registry_order_is_tencent_huawei_npmmirror_npmjs() {
    assert_eq!(
        GrokNpmRegistry::ALL.map(GrokNpmRegistry::as_str),
        [
            "https://mirrors.tencent.com/npm/",
            "https://repo.huaweicloud.com/repository/npm/",
            "https://registry.npmmirror.com/",
            "https://registry.npmjs.org/",
        ]
    );
}

#[test]
fn argv_uses_exact_version_and_never_latest_or_npm_config() {
    let argv = sample_plan(false).npm_argv();
    assert_eq!(
        argv,
        [
            "i",
            "-g",
            "@xai-official/grok@1.0.13",
            "--registry=https://mirrors.tencent.com/npm/",
            "--@xai-official:registry=https://mirrors.tencent.com/npm/",
        ]
    );
    assert!(argv.iter().all(|arg| !arg.contains("@latest")));
    assert!(argv.iter().all(|arg| !arg.contains("config")));
    assert!(argv
        .iter()
        .all(|arg| !arg.contains("dangerously-allow-all")));
}

#[test]
fn npm_12_adds_narrow_allow_scripts_and_npm_11_omits_it() {
    let with_flag = sample_plan(false).with_npm_major(12).npm_argv();
    assert!(with_flag.contains(&"--allow-scripts=@xai-official/grok".to_string()));
    let without_flag = sample_plan(false).with_npm_major(11).npm_argv();
    assert!(without_flag
        .iter()
        .all(|arg| !arg.contains("allow-scripts")));
    assert!(!npm_major_allows_scripts(11));
    assert!(npm_major_allows_scripts(12));
}

#[test]
fn missing_plan_is_rejected_and_does_not_invent_latest() {
    assert_eq!(
        npm_install_argv_or_reject(None),
        Err(GrokNpmPlanError::Missing)
    );
    let argv = npm_install_argv_or_reject(Some(&sample_plan(true))).expect("plan argv");
    assert!(!argv.iter().any(|arg| arg.contains("@latest")));
}

#[test]
fn registry_allowlist_rejects_userinfo_http_and_unknown_hosts() {
    assert!(GrokNpmRegistry::parse_allowed("https://mirrors.tencent.com/npm/").is_some());
    assert!(GrokNpmRegistry::parse_allowed("http://mirrors.tencent.com/npm/").is_none());
    assert!(GrokNpmRegistry::parse_allowed("https://user:pw@mirrors.tencent.com/npm/").is_none());
    assert!(GrokNpmRegistry::parse_allowed("https://registry.npmjs.org:8443/").is_none());
    assert!(GrokNpmRegistry::parse_allowed("https://example.com/npm/").is_none());
    assert!(GrokNpmRegistry::parse_allowed("https://mirrors.tencent.com/npm/?x=1").is_none());
}

#[test]
fn latest_is_never_a_valid_plan_version() {
    assert_eq!(
        GrokNpmInstallPlan::for_execution("latest", GrokNpmRegistry::Npmjs, false),
        Err(GrokNpmPlanError::LatestForbidden)
    );
    assert_eq!(
        GrokNpmInstallPlan::for_execution("@latest", GrokNpmRegistry::Npmmirror, false),
        Err(GrokNpmPlanError::LatestForbidden)
    );
}

#[test]
fn current_platform_package_is_a_product_host_optional() {
    let package = current_platform_package().expect("product host");
    assert!(
        package.starts_with("@xai-official/grok-darwin-")
            || package.starts_with("@xai-official/grok-win32-")
    );
}

#[test]
fn compact_control_round_trips_and_absent_is_empty() {
    let plan = sample_plan(true);
    assert_eq!(GROK_NPM_PLAN_HEADER_BYTES, crate::BRIDGE_CONTROL_BYTES);
    assert_eq!(MAX_NPM_TARGET_BYTES, crate::MAX_TOOL_DEST_BYTES);
    assert_eq!(
        GROK_NPM_PLAN_CONTROL_BYTES,
        GROK_NPM_PLAN_HEADER_BYTES + 4 * GROK_NPM_DEST_SLOT_BYTES
    );
    let encoded = plan.encode_control();
    assert_eq!(encoded.len(), GROK_NPM_PLAN_CONTROL_BYTES);
    let decoded = decode_plan_control(&encoded)
        .expect("decode")
        .expect("present");
    assert_eq!(decoded.version(), "1.0.13");
    assert_eq!(decoded.registry(), GrokNpmRegistry::Tencent);
    assert!(decoded.allow_install_scripts());
    assert_eq!(decoded.npm_target(), None);
    let absent = encode_plan_control(None);
    assert_eq!(decode_plan_control(&absent), Ok(None));
}

#[test]
fn env_pairs_can_rebuild_a_plan_without_trusting_latest() {
    let plan = sample_plan(true);
    let pairs = plan.env_pairs();
    let get = |key: &str| {
        pairs
            .iter()
            .find(|(name, _)| *name == key)
            .map(|(_, value)| value.clone())
    };
    let rebuilt = plan_from_env(get).expect("env plan");
    assert_eq!(rebuilt.install_spec(), "@xai-official/grok@1.0.13");
    assert_eq!(rebuilt.registry(), GrokNpmRegistry::Tencent);
    assert!(get(GROK_NPM_REGISTRY_ENV).is_some());
    assert_eq!(
        plan_from_env(|_| Some("https://evil.example/npm/".to_string())),
        Err(GrokNpmPlanError::InvalidRegistry)
    );
}

#[test]
fn parse_npm_major_reads_the_first_numeric_line() {
    assert_eq!(parse_npm_major("11.4.2\n"), Some(11));
    assert_eq!(parse_npm_major("10.9.0"), Some(10));
    assert_eq!(parse_npm_major("not a version"), None);
    assert!(version_is_at_least("1.0.13", "1.0.13"));
    assert!(version_is_at_least("1.0.14", "1.0.13"));
    assert!(!version_is_at_least("1.0.12", "1.0.13"));
}

#[test]
fn control_v2_round_trips_dependency_and_budget() {
    let plan = sample_plan(true)
        .with_dependency(CLOSED_DEP_IARNA_TOML_NAME, "3.0.0")
        .unwrap()
        .with_reserve_budget_bytes(3072)
        .unwrap();
    let encoded = plan.encode_control();
    let decoded = decode_plan_control(&encoded).unwrap().unwrap();
    assert_eq!(decoded.version(), "1.0.13");
    assert_eq!(
        decoded.dependency(),
        Some((CLOSED_DEP_IARNA_TOML_NAME, "3.0.0"))
    );
    assert_eq!(decoded.reserve_budget_bytes(), Some(3072));
    let grok_argv = decoded.npm_argv_for(OfficialNpmTool::Grok);
    assert!(grok_argv.contains(&"@iarna/toml@3.0.0".to_string()));
    assert!(grok_argv.contains(&"--@iarna:registry=https://mirrors.tencent.com/npm/".to_string()));
}

#[test]
fn control_v2_rejects_dirty_tail_and_v1_and_unknown_tag() {
    let plan = sample_plan(true)
        .with_dependency(CLOSED_DEP_IARNA_TOML_NAME, "3.0.0")
        .unwrap();
    let mut encoded = plan.encode_control();

    // 1. Dirty unused tail (byte 75 != 0) fails closed with Missing
    encoded[75] = 0xAA;
    assert_eq!(
        decode_plan_control(&encoded),
        Err(GrokNpmPlanError::Missing)
    );
    encoded[75] = 0;

    // 2. Older protocol v1 payload fails with Missing
    encoded[8] = 1;
    assert_eq!(
        decode_plan_control(&encoded),
        Err(GrokNpmPlanError::Missing)
    );
    encoded[8] = GROK_NPM_PLAN_CONTROL_VERSION;

    // 3. Unknown dep tag fails closed with UnsupportedDependency
    encoded[45] = 2;
    assert_eq!(
        decode_plan_control(&encoded),
        Err(GrokNpmPlanError::UnsupportedDependency)
    );
    encoded[45] = CLOSED_DEP_TAG_IARNA_TOML;

    // 4. Zero budget fails closed with InvalidSize
    encoded[63..71].copy_from_slice(&0_u64.to_le_bytes());
    assert_eq!(
        decode_plan_control(&encoded),
        Err(GrokNpmPlanError::InvalidSize)
    );
}

fn sample_npm_target() -> crate::NpmTargetBinding {
    crate::NpmTargetBinding::new(
        r"D:\npm-prefix",
        r"D:\npm\cache-a",
        r"C:\Users\alice\AppData\Local\Temp",
        r"C:\Program Files\nodejs\npm.cmd",
    )
    .expect("dest")
}

#[test]
fn control_v3_round_trips_exact_npm_target_and_rejects_sibling_or_identity_drift() {
    use crate::admit_confirmed_npm_target;
    let plan = sample_plan(true)
        .with_dependency(CLOSED_DEP_IARNA_TOML_NAME, "3.0.0")
        .unwrap()
        .with_reserve_budget_bytes(3072)
        .unwrap()
        .with_npm_target(sample_npm_target());
    let encoded = plan.encode_control();
    assert_eq!(encoded[8], 3);
    assert_eq!(encoded[71], 1);
    let decoded = decode_plan_control(&encoded).unwrap().unwrap();
    assert_eq!(decoded.npm_target(), Some(&sample_npm_target()));
    let observed = crate::NpmDestinationObservation {
        prefix: sample_npm_target().prefix().to_string(),
        cache: sample_npm_target().cache().to_string(),
        temp: sample_npm_target().temp().to_string(),
        npm_identity: sample_npm_target().npm_identity().to_string(),
        available_bytes: 99,
    };
    assert_eq!(
        admit_confirmed_npm_target(decoded.npm_target(), &observed),
        Ok(())
    );
    let mut sibling = observed.clone();
    sibling.cache = r"D:\npm\cache-b".into();
    assert_eq!(
        admit_confirmed_npm_target(decoded.npm_target(), &sibling),
        Err(crate::NpmTargetError::Drifted)
    );
    let mut identity = observed.clone();
    identity.npm_identity = r"E:\Volta\bin\npm.cmd".into();
    assert_eq!(
        admit_confirmed_npm_target(decoded.npm_target(), &identity),
        Err(crate::NpmTargetError::Drifted)
    );
    encoded_v2_is_rejected(&encoded);
    let mut dirty_dest = encoded;
    dirty_dest[80 + GROK_NPM_DEST_SLOT_BYTES - 1] = 0xAA;
    assert_eq!(
        decode_plan_control(&dirty_dest),
        Err(GrokNpmPlanError::Missing)
    );
}

#[test]
fn pinned_invocation_uses_confirmed_executable_and_cannot_follow_later_path_or_config() {
    let dest = sample_npm_target();
    let plan = sample_plan(true)
        .with_dependency(CLOSED_DEP_IARNA_TOML_NAME, "3.0.0")
        .unwrap()
        .with_npm_target(dest.clone());
    let invocation =
        pinned_npm_install_invocation(Some(&plan), OfficialNpmTool::Grok).expect("pinned");
    assert_eq!(invocation.program(), dest.npm_identity());
    assert_ne!(invocation.program(), "npm");
    assert!(invocation
        .args()
        .iter()
        .any(|arg| arg == &format!("--prefix={}", dest.prefix())));
    assert!(invocation
        .args()
        .iter()
        .any(|arg| arg == &format!("--cache={}", dest.cache())));
    assert_eq!(invocation.temp(), dest.temp());
    assert!(!invocation.program().contains("Volta"));
    assert!(!invocation
        .args()
        .iter()
        .any(|arg| arg.contains("cache-b") || arg.contains("other-prefix")));
    assert_eq!(
        pinned_npm_install_invocation(Some(&sample_plan(true)), OfficialNpmTool::Claude),
        Err(GrokNpmPlanError::Missing)
    );
    let config_dest = crate::NpmTargetBinding::new(
        "/Users/demo/.config/npm",
        "/Users/demo/Library/Caches/config-cache",
        "/tmp/npm temp",
        "/usr/local/bin/npm",
    )
    .expect("config dest");
    let spaced = sample_plan(true).with_npm_target(config_dest.clone());
    let invocation =
        pinned_npm_install_invocation(Some(&spaced), OfficialNpmTool::Claude).expect("config path");
    assert!(invocation
        .args()
        .iter()
        .any(|arg| arg == "--prefix=/Users/demo/.config/npm"));
    assert!(invocation
        .args()
        .iter()
        .any(|arg| arg == "--cache=/Users/demo/Library/Caches/config-cache"));
    assert_eq!(invocation.temp(), "/tmp/npm temp");
    let latest = GrokNpmInstallPlan::for_execution("latest", GrokNpmRegistry::Npmjs, false);
    assert_eq!(latest, Err(GrokNpmPlanError::LatestForbidden));
    let closed = sample_plan(true);
    assert!(
        !npm_install_argv_or_reject_for(Some(&closed), OfficialNpmTool::Claude)
            .expect("closed argv")
            .iter()
            .any(|arg| arg.contains("@latest") || arg.contains("config"))
    );
}

fn encoded_v2_is_rejected(encoded: &[u8; GROK_NPM_PLAN_CONTROL_BYTES]) {
    let mut v2 = *encoded;
    v2[8] = 2;
    assert_eq!(decode_plan_control(&v2), Err(GrokNpmPlanError::Missing));
}

#[test]
fn claude_never_installs_toml_and_rejects_plan_with_dependency() {
    let grok_plan = sample_plan(true)
        .with_dependency(CLOSED_DEP_IARNA_TOML_NAME, "3.0.0")
        .unwrap();
    assert_eq!(
        npm_install_argv_or_reject_for(Some(&grok_plan), OfficialNpmTool::Claude),
        Err(GrokNpmPlanError::UnsupportedDependency)
    );
    let claude_plan = sample_plan(true);
    let claude_argv = npm_install_argv_or_reject_for(Some(&claude_plan), OfficialNpmTool::Claude)
        .expect("claude admission");
    assert!(!claude_argv.iter().any(|arg| arg.contains("toml")));
    assert!(!claude_argv.iter().any(|arg| arg.contains("@iarna")));
}

#[test]
fn windows_dispatch_admission_rejects_old_frame_and_zero_budget() {
    assert_eq!(
        npm_install_argv_or_reject_for(None, OfficialNpmTool::Claude),
        Err(GrokNpmPlanError::Missing)
    );
    let mut encoded = sample_plan(true)
        .with_dependency(CLOSED_DEP_IARNA_TOML_NAME, "3.0.0")
        .unwrap()
        .encode_control();
    encoded[8] = 1;
    assert_eq!(
        decode_plan_control(&encoded),
        Err(GrokNpmPlanError::Missing)
    );
    encoded[8] = GROK_NPM_PLAN_CONTROL_VERSION;
    encoded[75] = 0xAA;
    assert_eq!(
        decode_plan_control(&encoded),
        Err(GrokNpmPlanError::Missing)
    );
    encoded[75] = 0;
    encoded[45] = 2;
    assert_eq!(
        decode_plan_control(&encoded),
        Err(GrokNpmPlanError::UnsupportedDependency)
    );
    encoded[45] = CLOSED_DEP_TAG_IARNA_TOML;
    encoded[63..71].copy_from_slice(&0_u64.to_le_bytes());
    assert_eq!(
        decode_plan_control(&encoded),
        Err(GrokNpmPlanError::InvalidSize)
    );
    let unbounded =
        GrokNpmInstallPlan::for_execution("1.0.13", GrokNpmRegistry::Tencent, true).unwrap();
    assert_eq!(
        npm_install_argv_or_reject_for(Some(&unbounded), OfficialNpmTool::Grok),
        Err(GrokNpmPlanError::InvalidSize)
    );
}

#[test]
fn for_execution_plan_lacks_dependency_proving_macos_must_use_plan_for_registry() {
    let execution_plan =
        GrokNpmInstallPlan::for_execution("1.0.13", GrokNpmRegistry::Tencent, true).unwrap();
    let grok_argv = execution_plan.npm_argv_for(OfficialNpmTool::Grok);
    // for_execution does NOT include @iarna/toml@3.0.0, which catches the old macOS bug!
    assert!(!grok_argv.iter().any(|arg| arg.contains("@iarna/toml")));
}
