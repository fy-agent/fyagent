#![cfg(test)]
use super::*;

fn fixture_sha512() -> String {
    use base64::Engine;
    format!(
        "sha512-{}",
        base64::engine::general_purpose::STANDARD.encode([0u8; 64])
    )
}

fn grok_fixture_json() -> String {
    let hash = fixture_sha512();
    let platform = current_platform_package().expect("current platform");
    format!(
        r#"{{"channel":"stable","package":"@xai-official/grok","version":"1.2.3","integrity":{{"@xai-official/grok":"{hash}","{platform}":"{hash}"}}}}"#
    )
}

#[test]
fn published_root_reads_latest_document_version_not_the_tag() {
    let hash = fixture_sha512();
    let platform = OfficialNpmTool::Grok
        .current_platform_package()
        .expect("platform");
    let json = serde_json::json!({
        "name": "@xai-official/grok",
        "version": "1.0.25",
        "dist": { "integrity": hash, "unpackedSize": 18363 },
    });
    let published = parse_published_root(OfficialNpmTool::Grok, platform, &json).unwrap();
    assert_eq!(published.version, "1.0.25");
    assert_eq!(published.platform_version, "1.0.25");
    assert_eq!(published.root_size, 18363);
    assert!(parse_published_root(
        OfficialNpmTool::Grok,
        platform,
        &serde_json::json!({
            "name": "@xai-official/grok",
            "version": "latest",
            "dist": { "integrity": hash, "unpackedSize": 18363 },
        })
    )
    .is_err());
}

#[test]
fn published_root_reads_optional_package_version_and_dependencies() {
    let hash = fixture_sha512();
    let platform = OfficialNpmTool::Grok
        .current_platform_package()
        .expect("platform");
    let mut json = serde_json::json!({
        "name": "@xai-official/grok",
        "version": "1.0.25",
        "dist": { "integrity": hash, "unpackedSize": 18363 },
        "dependencies": {
            "@iarna/toml": "^3.0.0"
        }
    });
    let mut deps = serde_json::Map::new();
    deps.insert(platform.to_string(), serde_json::json!("1.0.26"));
    json.as_object_mut().expect("object").insert(
        "optionalDependencies".to_string(),
        serde_json::Value::Object(deps),
    );
    let published = parse_published_root(OfficialNpmTool::Grok, platform, &json).unwrap();
    assert_eq!(published.version, "1.0.25");
    assert_eq!(published.platform_version, "1.0.26");
    assert_eq!(published.root_size, 18363);
    assert_eq!(
        published
            .declared_dependencies
            .get("@iarna/toml")
            .map(String::as_str),
        Some("^3.0.0")
    );
}

#[test]
fn published_root_rejects_missing_or_zero_unpacked_size() {
    let hash = fixture_sha512();
    let platform = OfficialNpmTool::Grok
        .current_platform_package()
        .expect("platform");
    for invalid_dist in [
        serde_json::json!({ "integrity": hash }),
        serde_json::json!({ "integrity": hash, "unpackedSize": 0 }),
        serde_json::json!({ "integrity": hash, "unpackedSize": -1 }),
        serde_json::json!({ "integrity": hash, "unpackedSize": "large" }),
    ] {
        let json = serde_json::json!({
            "name": "@xai-official/grok",
            "version": "1.0.25",
            "dist": invalid_dist,
        });
        assert_eq!(
            parse_published_root(OfficialNpmTool::Grok, platform, &json).unwrap_err(),
            GrokNpmPlanError::InvalidSize
        );
    }
}

#[test]
fn resolve_declared_dependency_freezes_iarna_toml_and_rejects_others() {
    assert_eq!(
        resolve_declared_dependency("@iarna/toml", "^3.0.0"),
        Ok("3.0.0")
    );
    assert_eq!(
        resolve_declared_dependency("@iarna/toml", "~3.0.0"),
        Ok("3.0.0")
    );
    assert_eq!(
        resolve_declared_dependency("@iarna/toml", "=3.0.0"),
        Ok("3.0.0")
    );
    assert_eq!(
        resolve_declared_dependency("@iarna/toml", "3.0.0"),
        Ok("3.0.0")
    );
    // Strictly reject unproven or broader ranges
    assert_eq!(
        resolve_declared_dependency("@iarna/toml", "^3.1.0"),
        Err(GrokNpmPlanError::UnsupportedDependency)
    );
    assert_eq!(
        resolve_declared_dependency("@iarna/toml", "^3.0.1"),
        Err(GrokNpmPlanError::UnsupportedDependency)
    );
    assert_eq!(
        resolve_declared_dependency("@iarna/toml", "~3.1.0"),
        Err(GrokNpmPlanError::UnsupportedDependency)
    );
    assert_eq!(
        resolve_declared_dependency("@iarna/toml", ">=3.0.0"),
        Err(GrokNpmPlanError::UnsupportedDependency)
    );
    assert_eq!(
        resolve_declared_dependency("@iarna/toml", "*"),
        Err(GrokNpmPlanError::UnsupportedDependency)
    );
    assert_eq!(
        resolve_declared_dependency("@iarna/toml", "3.x"),
        Err(GrokNpmPlanError::UnsupportedDependency)
    );
    assert_eq!(
        resolve_declared_dependency("@iarna/toml", "^4.0.0"),
        Err(GrokNpmPlanError::UnsupportedDependency)
    );
    assert_eq!(
        resolve_declared_dependency("lodash", "^4.17.21"),
        Err(GrokNpmPlanError::UnsupportedDependency)
    );
}

#[test]
fn parse_published_root_rejects_malformed_dependencies() {
    let hash = fixture_sha512();
    let platform = OfficialNpmTool::Grok
        .current_platform_package()
        .expect("platform");
    for invalid_deps in [
        serde_json::json!(["@iarna/toml"]),
        serde_json::json!(123),
        serde_json::json!("^3.0.0"),
        serde_json::json!({ "@iarna/toml": 300 }),
        serde_json::json!({ "@iarna/toml": ["3.0.0"] }),
    ] {
        let json = serde_json::json!({
            "name": "@xai-official/grok",
            "version": "1.0.25",
            "dist": { "integrity": hash, "unpackedSize": 1000 },
            "dependencies": invalid_deps,
        });
        assert_eq!(
            parse_published_root(OfficialNpmTool::Grok, platform, &json).unwrap_err(),
            GrokNpmPlanError::UnsupportedDependency
        );
    }
}

fn platform_optional_name(tool: OfficialNpmTool, suffix: &str) -> String {
    format!("{}-{suffix}", tool.package())
}

fn sibling_platform_package(tool: OfficialNpmTool, current: &str) -> String {
    closed_platform_suffixes(tool)
        .iter()
        .map(|suffix| platform_optional_name(tool, suffix))
        .find(|name| name != current)
        .expect("closed suffix table has a non-current sibling")
}

fn vendor_optionals(tool: OfficialNpmTool, version: &str) -> serde_json::Value {
    let mut deps = serde_json::Map::new();
    for suffix in closed_platform_suffixes(tool) {
        deps.insert(
            platform_optional_name(tool, suffix),
            serde_json::json!(version),
        );
    }
    serde_json::Value::Object(deps)
}

#[test]
fn published_root_admits_vendor_sibling_shapes_and_rejects_unknown_or_peer_graphs() {
    let hash = fixture_sha512();
    let grok_platform = OfficialNpmTool::Grok
        .current_platform_package()
        .expect("platform");
    let grok_valid = serde_json::json!({
        "name": "@xai-official/grok",
        "version": "1.0.34",
        "dist": { "integrity": hash, "unpackedSize": 18363 },
        "dependencies": { "@iarna/toml": "^3.0.0" },
        "optionalDependencies": vendor_optionals(OfficialNpmTool::Grok, "1.0.34"),
        "peerDependencies": {}
    });
    let published = parse_published_root(OfficialNpmTool::Grok, grok_platform, &grok_valid)
        .expect("grok vendor shape");
    assert_eq!(published.version, "1.0.34");
    assert_eq!(published.platform_version, "1.0.34");
    assert_eq!(
        published.declared_dependencies.get("@iarna/toml"),
        Some(&"^3.0.0".to_string())
    );
    assert!(!published
        .declared_dependencies
        .keys()
        .any(|name| { name.starts_with("@xai-official/grok-") || name == "left-pad" }));

    let claude_platform = OfficialNpmTool::Claude
        .current_platform_package()
        .expect("claude platform");
    let claude_valid = serde_json::json!({
        "name": "@anthropic-ai/claude-code",
        "version": "2.1.278",
        "dist": { "integrity": hash, "unpackedSize": 4096 },
        "dependencies": {},
        "optionalDependencies": vendor_optionals(OfficialNpmTool::Claude, "2.1.278")
    });
    let claude = parse_published_root(OfficialNpmTool::Claude, claude_platform, &claude_valid)
        .expect("claude vendor shape");
    assert_eq!(claude.declared_dependencies.len(), 0);
    assert_eq!(claude.platform_version, "2.1.278");

    let mut extra_optionals = serde_json::Map::new();
    extra_optionals.insert(grok_platform.to_string(), serde_json::json!("1.0.25"));
    extra_optionals.insert("left-pad".to_string(), serde_json::json!("1.3.0"));
    let extra_optional = serde_json::json!({
        "name": "@xai-official/grok",
        "version": "1.0.25",
        "dist": { "integrity": hash, "unpackedSize": 18363 },
        "dependencies": { "@iarna/toml": "^3.0.0" },
        "optionalDependencies": extra_optionals
    });
    assert_eq!(
        parse_published_root(OfficialNpmTool::Grok, grok_platform, &extra_optional).unwrap_err(),
        GrokNpmPlanError::UnsupportedDependency
    );

    let mut prefix_only_optionals = serde_json::Map::new();
    prefix_only_optionals.insert(grok_platform.to_string(), serde_json::json!("1.0.25"));
    prefix_only_optionals.insert(
        platform_optional_name(OfficialNpmTool::Grok, "invented"),
        serde_json::json!("1.0.25"),
    );
    let prefix_only = serde_json::json!({
        "name": "@xai-official/grok",
        "version": "1.0.25",
        "dist": { "integrity": hash, "unpackedSize": 18363 },
        "optionalDependencies": prefix_only_optionals
    });
    assert_eq!(
        parse_published_root(OfficialNpmTool::Grok, grok_platform, &prefix_only).unwrap_err(),
        GrokNpmPlanError::UnsupportedDependency
    );
    let claude_only_suffix = CLAUDE_PLATFORM_SUFFIXES
        .iter()
        .copied()
        .find(|suffix| !GROK_PLATFORM_SUFFIXES.contains(suffix))
        .expect("claude closed table has a suffix grok does not");
    assert!(is_closed_platform_optional(
        OfficialNpmTool::Claude,
        &platform_optional_name(OfficialNpmTool::Claude, claude_only_suffix)
    ));
    assert!(!is_closed_platform_optional(
        OfficialNpmTool::Grok,
        &platform_optional_name(OfficialNpmTool::Grok, claude_only_suffix)
    ));
    assert!(!is_closed_platform_optional(
        OfficialNpmTool::Grok,
        &platform_optional_name(OfficialNpmTool::Grok, "invented")
    ));

    let sibling = sibling_platform_package(OfficialNpmTool::Grok, grok_platform);
    for invalid_sibling_spec in ["npm:left-pad@1.3.0", "^1.0.25", "latest", "@latest"] {
        let mut optionals = serde_json::Map::new();
        optionals.insert(grok_platform.to_string(), serde_json::json!("1.0.25"));
        optionals.insert(sibling.clone(), serde_json::json!(invalid_sibling_spec));
        let alias = serde_json::json!({
            "name": "@xai-official/grok",
            "version": "1.0.25",
            "dist": { "integrity": hash, "unpackedSize": 18363 },
            "optionalDependencies": optionals
        });
        assert!(
            parse_published_root(OfficialNpmTool::Grok, grok_platform, &alias).is_err(),
            "{invalid_sibling_spec}"
        );
    }
    let mut distinct = serde_json::Map::new();
    distinct.insert(grok_platform.to_string(), serde_json::json!("1.0.25"));
    distinct.insert(sibling, serde_json::json!("1.0.26"));
    let distinct_sibling = serde_json::json!({
        "name": "@xai-official/grok",
        "version": "1.0.25",
        "dist": { "integrity": hash, "unpackedSize": 18363 },
        "optionalDependencies": distinct
    });
    assert_eq!(
        parse_published_root(OfficialNpmTool::Grok, grok_platform, &distinct_sibling)
            .expect("distinct exact siblings")
            .platform_version,
        "1.0.25"
    );

    let root_peers = serde_json::json!({
        "name": "@xai-official/grok",
        "version": "1.0.25",
        "dist": { "integrity": hash, "unpackedSize": 18363 },
        "dependencies": { "@iarna/toml": "^3.0.0" },
        "optionalDependencies": vendor_optionals(OfficialNpmTool::Grok, "1.0.25"),
        "peerDependencies": { "bar": "1.0.0" }
    });
    assert_eq!(
        parse_published_root(OfficialNpmTool::Grok, grok_platform, &root_peers).unwrap_err(),
        GrokNpmPlanError::UnsupportedDependency
    );
    assert_eq!(
        parse_published_root(
            OfficialNpmTool::Grok,
            grok_platform,
            &serde_json::json!({
                "name": "@xai-official/grok",
                "version": "1.0.25",
                "dist": { "integrity": hash, "unpackedSize": 18363 },
                "peerDependencies": ["bar"]
            })
        )
        .unwrap_err(),
        GrokNpmPlanError::UnsupportedDependency
    );
}

#[test]
fn published_child_graph_rejects_nonempty_or_malformed_maps() {
    assert_eq!(reject_published_child_graph(&serde_json::json!({})), Ok(()));
    assert_eq!(
        reject_published_child_graph(&serde_json::json!({
            "dependencies": {},
            "optionalDependencies": {},
            "peerDependencies": {}
        })),
        Ok(())
    );
    assert_eq!(
        reject_published_child_graph(&serde_json::json!({
            "name": "child-package",
            "dependencies": { "node-addon-api": "8.0.0" }
        })),
        Err(GrokNpmPlanError::UnsupportedDependency)
    );
    assert_eq!(
        reject_published_child_graph(&serde_json::json!({
            "name": "@iarna/toml",
            "version": "3.0.0",
            "dependencies": {},
            "optionalDependencies": { "foo": "1.0.0" },
            "peerDependencies": { "bar": "1.0.0" }
        })),
        Err(GrokNpmPlanError::UnsupportedDependency)
    );
    assert_eq!(
        reject_published_child_graph(&serde_json::json!({
            "optionalDependencies": ["foo"]
        })),
        Err(GrokNpmPlanError::UnsupportedDependency)
    );
}

#[test]
fn parse_manifest_rejects_transitive_dependencies_and_invalid_size() {
    let hash = fixture_sha512();
    let platform = current_platform_package().expect("platform");
    // Non-empty transitive dependencies
    let with_transitive = format!(
        r#"{{"channel":"stable","package":"@xai-official/grok","version":"1.2.3","root_size":18363,"platform_size":29292216,"dependencies":[{{"name":"@iarna/toml","version":"3.0.0","integrity":"{hash}","unpacked_size":99960,"dependencies":{{"foo":"1.0.0"}}}}],"integrity":{{"@xai-official/grok":"{hash}","{platform}":"{hash}"}}}}"#
    );
    assert_eq!(
        parse_manifest(&with_transitive).unwrap_err(),
        GrokNpmPlanError::UnsupportedDependency
    );
    // Malformed transitive dependencies (e.g. array)
    let malformed_transitive = format!(
        r#"{{"channel":"stable","package":"@xai-official/grok","version":"1.2.3","root_size":18363,"platform_size":29292216,"dependencies":[{{"name":"@iarna/toml","version":"3.0.0","integrity":"{hash}","unpacked_size":99960,"dependencies":["foo"]}}],"integrity":{{"@xai-official/grok":"{hash}","{platform}":"{hash}"}}}}"#
    );
    assert_eq!(
        parse_manifest(&malformed_transitive).unwrap_err(),
        GrokNpmPlanError::UnsupportedDependency
    );
    // Zero unpacked_size in dependency
    let zero_size = format!(
        r#"{{"channel":"stable","package":"@xai-official/grok","version":"1.2.3","root_size":18363,"platform_size":29292216,"dependencies":[{{"name":"@iarna/toml","version":"3.0.0","integrity":"{hash}","unpacked_size":0}}],"integrity":{{"@xai-official/grok":"{hash}","{platform}":"{hash}"}}}}"#
    );
    assert_eq!(
        parse_manifest(&zero_size).unwrap_err(),
        GrokNpmPlanError::InvalidSize
    );
}

#[test]
fn parse_manifest_accepts_current_platform_fixture() {
    let manifest = parse_manifest(&grok_fixture_json()).expect("fixture");
    assert_eq!(manifest.version(), "1.2.3");
    assert_ne!(manifest.version(), "latest");
    let platform = current_platform_package().expect("current platform");
    assert!(manifest.package_integrity().unwrap().starts_with("sha512-"));
    assert!(manifest
        .platform_integrity(platform)
        .unwrap()
        .starts_with("sha512-"));
}

#[test]
fn default_install_command_uses_exact_version_and_tencent() {
    let command = default_install_command().expect("default command");
    assert!(command.contains("@xai-official/grok@1.2.3"));
    assert!(command.contains("--registry=https://mirrors.tencent.com/npm/"));
    assert!(!command.contains("@latest"));
    assert!(!command.contains("npm config"));
    assert!(!command.contains("dangerously-allow-all"));
}

#[test]
fn command_for_plan_uses_the_resolved_version() {
    let plan =
        GrokNpmInstallPlan::for_execution("1.0.25", GrokNpmRegistry::Npmjs, false).expect("plan");
    let command = command_for_plan(&plan);
    assert!(command.contains("@xai-official/grok@1.0.25"), "{command}");
    assert!(!command.contains("@xai-official/grok@1.2.3"), "{command}");
    assert!(command.contains("registry.npmjs.org"), "{command}");
    assert!(!command.contains("@latest"), "{command}");
}

#[test]
fn command_with_script_policy_adds_flag_only_for_npm_12() {
    let command = "npm i -g @xai-official/grok@1.0.25 --registry=https://registry.npmjs.org/";
    let with_flag = command_with_script_policy(command, Some(12));
    assert!(
        with_flag.contains("--allow-scripts=@xai-official/grok"),
        "{with_flag}"
    );
    assert!(!command_with_script_policy(command, Some(11)).contains("--allow-scripts="));
    assert!(!command_with_script_policy(command, None).contains("--allow-scripts="));
    let already = format!("{command} --allow-scripts=@xai-official/grok");
    assert_eq!(command_with_script_policy(&already, Some(12)), already);
    assert_eq!(exact_install_version(&with_flag), Some("1.0.25"));
}

#[test]
fn hash_mismatch_skips_to_the_next_registry_without_downgrade() {
    let expected = "sha512-expected";
    let selected = matching_registries_in_order(
        &[
            (GrokNpmRegistry::Tencent, Some("sha512-wrong")),
            (GrokNpmRegistry::Huawei, Some(expected)),
            (GrokNpmRegistry::Npmmirror, Some(expected)),
            (GrokNpmRegistry::Npmjs, None),
        ],
        expected,
    );
    assert_eq!(
        selected,
        [GrokNpmRegistry::Huawei, GrokNpmRegistry::Npmmirror]
    );
    assert_eq!(
        first_matching_registry(
            &[
                (GrokNpmRegistry::Tencent, Some("sha512-wrong")),
                (GrokNpmRegistry::Huawei, Some(expected)),
            ],
            expected
        ),
        Some(GrokNpmRegistry::Huawei)
    );
    assert_eq!(
        first_matching_registry(
            &[(GrokNpmRegistry::Tencent, Some("sha512-wrong"))],
            expected
        ),
        None
    );
}

#[test]
fn parse_manifest_rejects_latest_and_missing_platform() {
    assert!(parse_manifest(
        r#"{"channel":"stable","package":"@xai-official/grok","version":"latest","integrity":{}}"#
    )
    .is_err());
    assert!(parse_manifest("{}").is_err());
}

#[test]
fn metadata_url_can_resolve_latest_tag_but_install_uses_exact_version() {
    let latest = metadata_url(GrokNpmRegistry::Npmjs, GROK_NPM_PACKAGE, "latest").expect("url");
    assert!(latest.as_str().ends_with("/latest"));
    let exact = metadata_url(GrokNpmRegistry::Tencent, GROK_NPM_PACKAGE, "1.2.3").expect("url");
    assert!(exact.as_str().contains("1.2.3"));
    assert!(!exact.as_str().contains("latest"));
    assert_eq!(exact.scheme(), "https");
}

#[test]
fn version_authority_is_official_only_for_npmjs() {
    assert_eq!(
        NpmVersionAuthority::for_registry(GrokNpmRegistry::Npmjs),
        NpmVersionAuthority::Official
    );
    for mirror in [
        GrokNpmRegistry::Tencent,
        GrokNpmRegistry::Huawei,
        GrokNpmRegistry::Npmmirror,
    ] {
        assert_eq!(
            NpmVersionAuthority::for_registry(mirror),
            NpmVersionAuthority::MirrorFallback
        );
    }
    assert_eq!(NpmVersionAuthority::Official.wire(), "official");
    assert_eq!(
        NpmVersionAuthority::MirrorFallback.wire(),
        "mirror_fallback"
    );
    assert_eq!(VERSION_AUTHORITY[0], GrokNpmRegistry::Npmjs);
}

#[test]
fn mirror_fallback_manifest_keeps_exact_version_argv_and_integrity_checks() {
    let json = format!(
        r#"{{"channel":"stable","package":"@xai-official/grok","version":"1.0.43","integrity":{{"@xai-official/grok":"{sha}","{platform}":"{sha}"}}}}"#,
        sha = fixture_sha512(),
        platform = current_platform_package().expect("platform")
    );
    let mut manifest = parse_manifest(&json).expect("manifest");
    manifest.authority = NpmVersionAuthority::MirrorFallback;
    let plan = plan_for_registry(&manifest, GrokNpmRegistry::Tencent, false).expect("plan");
    let argv = plan.npm_argv_for(OfficialNpmTool::Grok);
    assert!(argv.contains(&"@xai-official/grok@1.0.43".to_string()));
    assert!(!argv.iter().any(|arg| arg.contains("@latest")));
    assert!(manifest.package_integrity().is_some());
    assert_eq!(
        manifest.confirmation_version_label(),
        "1.0.43（镜像版本，官方最新未确认）"
    );
    manifest.authority = NpmVersionAuthority::Official;
    assert_eq!(manifest.confirmation_version_label(), "1.0.43");
}

#[test]
fn manifest_calculates_total_unpacked_size_and_3x_reserve() {
    let hash = fixture_sha512();
    let platform = current_platform_package().expect("platform");
    let json = format!(
        r#"{{"channel":"stable","package":"@xai-official/grok","version":"1.2.3","root_size":18363,"platform_size":29292216,"dependencies":[{{"name":"@iarna/toml","version":"3.0.0","integrity":"{hash}","unpacked_size":99960}}],"integrity":{{"@xai-official/grok":"{hash}","{platform}":"{hash}","@iarna/toml":"{hash}"}}}}"#
    );
    let manifest = parse_manifest(&json).expect("manifest");
    assert_eq!(manifest.root_size(), 18363);
    assert_eq!(manifest.platform_size(), 29292216);
    assert_eq!(manifest.dependencies().len(), 1);
    assert_eq!(manifest.dependencies()[0].name, "@iarna/toml");
    assert_eq!(manifest.dependencies()[0].version, "3.0.0");
    assert_eq!(manifest.dependencies()[0].unpacked_size, 99960);
    let expected_total = 18363 + 29292216 + 99960;
    assert_eq!(manifest.total_unpacked_size(), expected_total);
    assert_eq!(manifest.required_reserve_bytes(), Some(expected_total * 3));
}

#[test]
fn parse_manifest_rejects_arithmetic_overflow() {
    let hash = fixture_sha512();
    let platform = current_platform_package().expect("platform");
    let json = format!(
        r#"{{"channel":"stable","package":"@xai-official/grok","version":"1.2.3","root_size":{},"platform_size":100,"integrity":{{"@xai-official/grok":"{hash}","{platform}":"{hash}"}}}}"#,
        u64::MAX
    );
    assert_eq!(
        parse_manifest(&json).unwrap_err(),
        GrokNpmPlanError::ArithmeticOverflow
    );
}

#[test]
fn plan_for_registry_carries_confirmed_toml_dependency_and_claude_omits_it() {
    let hash = fixture_sha512();
    let platform = current_platform_package().expect("platform");
    let json = format!(
        r#"{{"channel":"stable","package":"@xai-official/grok","version":"1.2.3","root_size":100,"platform_size":200,"dependencies":[{{"name":"@iarna/toml","version":"3.0.0","integrity":"{hash}","unpacked_size":300}}],"integrity":{{"@xai-official/grok":"{hash}","{platform}":"{hash}","@iarna/toml":"{hash}"}}}}"#
    );
    let grok_manifest = parse_manifest(&json).expect("manifest");
    let grok_plan =
        plan_for_registry(&grok_manifest, GrokNpmRegistry::Npmjs, false).expect("grok plan");
    let grok_argv = grok_plan.npm_argv_for(OfficialNpmTool::Grok);
    assert!(grok_argv.contains(&"@xai-official/grok@1.2.3".to_string()));
    assert!(grok_argv.contains(&"@iarna/toml@3.0.0".to_string()));
    assert!(grok_argv.contains(&"--@iarna:registry=https://registry.npmjs.org/".to_string()));
    assert!(!grok_argv.iter().any(|arg| arg.contains("@latest")));
    assert_eq!(grok_plan.reserve_budget_bytes(), Some(600 * 3));

    let claude_manifest = GrokNpmManifest {
        tool: OfficialNpmTool::Claude,
        version: "2.1.261".to_string(),
        platform_version: "2.1.261".to_string(),
        integrity: std::collections::BTreeMap::new(),
        root_size: 1000,
        platform_size: 2000,
        dependencies: Vec::new(),
        total_unpacked_size: 3000,
        authority: NpmVersionAuthority::MirrorFallback,
    };
    let claude_plan =
        plan_for_registry(&claude_manifest, GrokNpmRegistry::Tencent, false).expect("claude plan");
    let claude_argv = claude_plan.npm_argv_for(OfficialNpmTool::Claude);
    assert!(claude_argv.contains(&"@anthropic-ai/claude-code@2.1.261".to_string()));
    assert!(!claude_argv.iter().any(|arg| arg.contains("toml")));
    assert_eq!(claude_plan.reserve_budget_bytes(), Some(3000 * 3));
}
