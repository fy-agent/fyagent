#![cfg(test)]
use super::*;
use crate::codex_desktop::error::{InstallerError, InstallerErrorCode};
use fyagent_user_helper::GrokToolAction;

pub(in crate::services::tooling) fn probe_failure(
    error: InstallerError,
) -> super::super::ToolVersion {
    super::super::ToolVersion::failed_windows_probe(
        "grok",
        map_grok_helper_error(GrokToolAction::Observe, error),
    )
}

#[test]
fn registry_retry_preserves_the_first_non_execution_failure() {
    for code in [
        "helper_launch_pending",
        "helper_pipe_interrupted",
        "helper_quarantined",
        "grok_tool_timed_out",
        "agent_installer_user_cancelled",
        "insufficient_disk_space",
        "tool_target_changed",
        "grok_tool_owner_mismatch",
        "tool_permission_denied",
    ] {
        let mut attempts = [
            "grok_tool_execution_failed",
            code,
            "helper_launch_not_invoked",
        ]
        .into_iter()
        .map(|reason| {
            Err(
                InstallerError::new(InstallerErrorCode::WindowsDeploymentFailed)
                    .with_platform_error_code(reason),
            )
        });
        let error = run_grok_registry_attempts(&mut attempts).unwrap_err();
        assert_eq!(
            error.to_dto().details.platform_error_code.as_deref(),
            Some(code)
        );
        assert_eq!(attempts.len(), 1);
    }
}

#[test]
fn registry_retry_stops_after_success() {
    let execution_failure = InstallerError::new(InstallerErrorCode::WindowsDeploymentFailed)
        .with_platform_error_code("grok_tool_execution_failed");
    let mut attempts = [Err(execution_failure), Ok(()), Ok(())].into_iter();
    run_grok_registry_attempts(&mut attempts).unwrap();
    assert_eq!(attempts.len(), 1);
}

#[test]
fn timed_out_observation_is_not_a_failed_install() {
    let error = InstallerError::new(InstallerErrorCode::WindowsDeploymentFailed)
        .with_platform_error_code("grok_tool_timed_out");
    assert_eq!(
        probe_failure(error).error(),
        Some(super::super::WINDOWS_HELPER_UNCONFIRMED_MESSAGE)
    );
}

#[test]
fn interrupted_write_keeps_lifecycle_failure() {
    for code in [
        "helper_launch_pending",
        "helper_pipe_interrupted",
        "helper_handshake_interrupted",
        "helper_quarantined",
        "grok_tool_timed_out",
    ] {
        for action in [GrokToolAction::Install, GrokToolAction::Update] {
            let error = InstallerError::new(InstallerErrorCode::WindowsDeploymentFailed)
                .with_platform_error_code(code);
            assert_ne!(
                map_grok_helper_error(action, error),
                super::super::WINDOWS_HELPER_UNCONFIRMED_MESSAGE
            );
        }
    }
}

fn install(path: &str, real: &str, source: &str, is_default: bool) -> ToolInstallation {
    ToolInstallation {
        path: path.to_string(),
        version: Some("1.0.5".to_string()),
        runnable: true,
        error: None,
        source: source.to_string(),
        is_path_default: is_default,
        real: PathBuf::from(real),
    }
}

#[test]
fn characterization_native_layout_is_internal_owner() {
    let installs = [install(
        "/Users/me/.grok/bin/grok",
        "/Users/me/.grok/downloads/grok-macos-aarch64",
        "system",
        true,
    )];
    assert_eq!(
        observe_grok_owner(&installs, Some("[cli]\ninstaller = \"internal\"\n")),
        GrokOwnerObservation::NativeInternal
    );
}

#[test]
fn npm_layout_is_official_npm_owner() {
    let installs = [install(
        "/Users/me/.nvm/versions/node/v22.14.0/bin/grok",
        "/Users/me/.nvm/versions/node/v22.14.0/lib/node_modules/@xai-official/grok/bin/grok",
        "nvm",
        true,
    )];
    assert_eq!(
        observe_grok_owner(&installs, None),
        GrokOwnerObservation::OfficialNpm
    );
}

#[test]
fn native_layout_with_npm_installer_config_stays_npm_owner() {
    let installs = [install(
        "/Users/me/.grok/bin/grok",
        "/Users/me/.grok/bin/grok",
        "system",
        true,
    )];
    assert_eq!(
        observe_grok_owner(&installs, Some("[cli]\ninstaller = \"npm\"\n")),
        GrokOwnerObservation::OfficialNpm
    );
}

#[test]
fn mixed_installs_follow_path_default() {
    let installs = [
        install(
            "/Users/me/.grok/bin/grok",
            "/Users/me/.grok/downloads/grok-macos-aarch64",
            "system",
            true,
        ),
        install(
            "/Users/me/.nvm/versions/node/v22.14.0/bin/grok",
            "/Users/me/.nvm/versions/node/v22.14.0/lib/node_modules/@xai-official/grok/bin/grok",
            "nvm",
            false,
        ),
    ];
    assert_eq!(
        observe_grok_owner(&installs, Some("[cli]\ninstaller = \"internal\"\n")),
        GrokOwnerObservation::NativeInternal
    );
}

#[test]
fn mixed_installs_without_path_default_are_ambiguous() {
    let installs = [
        install(
            "/Users/me/.grok/bin/grok",
            "/Users/me/.grok/downloads/grok-macos-aarch64",
            "system",
            false,
        ),
        install(
            "/Users/me/.nvm/versions/node/v22.14.0/bin/grok",
            "/Users/me/.nvm/versions/node/v22.14.0/lib/node_modules/@xai-official/grok/bin/grok",
            "nvm",
            false,
        ),
    ];
    assert_eq!(
        observe_grok_owner(&installs, Some("[cli]\ninstaller = \"internal\"\n")),
        GrokOwnerObservation::Ambiguous
    );
}

#[test]
fn native_failure_plan_does_not_switch_to_npm() {
    let installs = [install(
        "/Users/me/.grok/bin/grok",
        "/Users/me/.grok/downloads/grok-macos-aarch64",
        "system",
        true,
    )];
    let plan = grok_plan_from_installs(
        ToolLifecycleAction::Update,
        &installs,
        Some("[cli]\ninstaller = \"internal\"\n"),
    )
    .expect("native update plan");
    assert_eq!(
        plan,
        GrokPlan::NativeUpdate {
            bin_path: "/Users/me/.grok/bin/grok".to_string()
        }
    );
    assert!(
        grok_plan_from_installs(
            ToolLifecycleAction::InstallOfficialNpm,
            &installs,
            Some("[cli]\ninstaller = \"internal\"\n"),
        )
        .is_ok(),
        "explicit npm remains a separate action"
    );
}

#[test]
fn default_absent_install_uses_official_npm() {
    let plan =
        grok_plan_from_installs(ToolLifecycleAction::Install, &[], None).expect("default install");
    assert_eq!(plan, GrokPlan::OfficialNpm { bin_path: None });
    let native = grok_plan_from_installs(ToolLifecycleAction::InstallNative, &[], None)
        .expect("explicit native");
    assert_eq!(plan_kind_name(&native), "native");
}

fn plan_kind_name(plan: &GrokPlan) -> &'static str {
    match plan {
        GrokPlan::NativeFresh => "native",
        GrokPlan::NativeUpdate { .. } => "native-update",
        GrokPlan::OfficialNpm { .. } => "npm",
    }
}

#[test]
fn default_install_does_not_convert_existing_npm() {
    let installs = [install(
        "/Users/me/.nvm/versions/node/v22.14.0/bin/grok",
        "/Users/me/.nvm/versions/node/v22.14.0/lib/node_modules/@xai-official/grok/bin/grok",
        "nvm",
        true,
    )];
    let error = grok_plan_from_installs(ToolLifecycleAction::Install, &installs, None)
        .expect_err("must not convert npm to native");
    assert_eq!(error.reason, "distribution_owner_mismatch");
}

#[test]
fn update_without_install_does_not_silently_install_npm() {
    let error = grok_plan_from_installs(ToolLifecycleAction::Update, &[], None)
        .expect_err("update must not invent an npm install");
    assert_eq!(error.reason, "post_install_not_observed");
}

#[test]
fn parse_update_check_freezes_newer_version() {
    let parsed =
        parse_grok_update_check("Update available: 1.0.6 (current 1.0.5)\n", Some("1.0.5"))
            .expect("parse");
    assert_eq!(
        parsed,
        GrokCheckResult::UpdateAvailable {
            version: "1.0.6".to_string()
        }
    );
}

#[test]
fn parse_update_check_already_current() {
    let parsed =
        parse_grok_update_check("grok 1.0.5 is up to date\n", Some("1.0.5")).expect("parse");
    assert_eq!(
        parsed,
        GrokCheckResult::AlreadyCurrent {
            version: "1.0.5".to_string()
        }
    );
}

#[test]
fn parse_update_check_rejects_empty() {
    assert_eq!(
        parse_grok_update_check("   ", None),
        Err("official_source_unreachable")
    );
}

#[test]
fn installer_url_allows_only_https_xai() {
    assert!(grok_installer_url_is_allowed(
        &url::Url::parse("https://x.ai/cli/install.sh").expect("url")
    ));
    assert!(!grok_installer_url_is_allowed(
        &url::Url::parse("http://x.ai/cli/install.sh").expect("url")
    ));
    assert!(!grok_installer_url_is_allowed(
        &url::Url::parse("https://storage.googleapis.com/grok-build-public-artifacts/install.sh")
            .expect("url")
    ));
    assert!(!grok_installer_url_is_allowed(
        &url::Url::parse("https://example.com/install.sh").expect("url")
    ));
}

#[tokio::test]
async fn installer_resolves_relative_hops_at_the_last_allowed_host() {
    let script = download_installer_script(|url| {
        let response = match url.as_str() {
            GROK_INSTALL_SCRIPT_URL => http::Response::builder()
                .status(301)
                .header(
                    http::header::LOCATION,
                    "https://cdn.x.ai:443/releases/current",
                )
                .body(""),
            "https://cdn.x.ai/releases/current" => http::Response::builder()
                .status(302)
                .header(http::header::LOCATION, "install.sh")
                .body(""),
            "https://cdn.x.ai/releases/install.sh" => http::Response::builder().body("#!/bin/sh\n"),
            _ => panic!("unexpected installer destination"),
        };
        std::future::ready(Ok(response.unwrap().into()))
    })
    .await;
    assert_eq!(script.unwrap(), b"#!/bin/sh\n");
}

#[tokio::test]
async fn installer_rejects_unsafe_intermediate_redirects_before_sending() {
    for location in [
        "http://x.ai/install.sh",
        "https://x.ai:8443/install.sh",
        "https://x.ai.example.org/",
        "https://user@cdn.x.ai/",
    ] {
        let mut calls = 0;
        let script = download_installer_script(|_| {
            calls += 1;
            let target = match calls {
                1 => "https://cdn.x.ai:443/scripts/first",
                2 => location,
                _ => panic!("attempted a forbidden redirect"),
            };
            let response = http::Response::builder()
                .status(302)
                .header(http::header::LOCATION, target)
                .body("")
                .unwrap();
            std::future::ready(Ok(response.into()))
        })
        .await;
        assert!(script.is_none());
        assert_eq!(calls, 2);
    }
}

#[tokio::test]
async fn installer_bounds_relative_redirect_loops() {
    let mut calls = 0;
    let script = download_installer_script(|_| {
        calls += 1;
        assert!(calls <= GROK_INSTALL_SCRIPT_MAX_REDIRECTS + 1);
        let response = http::Response::builder()
            .status(307)
            .header(http::header::LOCATION, "install.sh")
            .body("")
            .unwrap();
        std::future::ready(Ok(response.into()))
    })
    .await;
    assert!(script.is_none());
    assert_eq!(calls, GROK_INSTALL_SCRIPT_MAX_REDIRECTS + 1);
}

#[tokio::test]
async fn installer_stops_polling_on_the_first_oversize_chunk() {
    for extra in [0, 1] {
        let script = download_installer_script(|_| {
            let chunks = [
                b"#!".to_vec(),
                vec![b'x'; GROK_INSTALL_SCRIPT_MAX_BYTES - 2 + extra],
            ]
            .into_iter()
            .map(Ok::<_, std::io::Error>)
            .chain(std::iter::from_fn(move || {
                assert_eq!(extra, 0, "read past the size limit");
                None
            }));
            let body = reqwest::Body::wrap_stream(futures::stream::iter(chunks));
            std::future::ready(Ok(http::Response::new(body).into()))
        })
        .await;
        assert_eq!(
            script.map(|s| s.len()),
            (extra == 0).then_some(GROK_INSTALL_SCRIPT_MAX_BYTES)
        );
    }
}

#[tokio::test]
async fn installer_discards_a_script_when_the_stream_is_interrupted() {
    let script = download_installer_script(|_| {
        let chunks = [
            Ok(b"#!/bin/sh".as_slice()),
            Err(std::io::Error::other("interrupted")),
        ];
        let body = reqwest::Body::wrap_stream(futures::stream::iter(chunks));
        std::future::ready(Ok(http::Response::new(body).into()))
    })
    .await;
    assert!(script.is_none());
}

#[tokio::test]
async fn installer_rejects_non_script_and_partial_responses() {
    for (status, body) in [(200u16, ""), (200, "not a script"), (206, "#!/bin/sh")] {
        let script = download_installer_script(|_| {
            let response = http::Response::builder().status(status).body(body).unwrap();
            std::future::ready(Ok(response.into()))
        })
        .await;
        assert!(script.is_none());
    }
}

#[test]
fn redaction_hides_home_query_and_tokens() {
    let home = crate::config::get_home_dir();
    let raw = format!(
        "downloading https://x.ai/cli/install.sh?token=secret npm_abc123DEF from {}/.grok/bin",
        home.display()
    );
    let redacted = redact_grok_lifecycle_text(&raw);
    assert!(!redacted.contains("secret"), "{redacted}");
    assert!(!redacted.contains("npm_abc123DEF"), "{redacted}");
    assert!(
        !redacted.contains(&home.to_string_lossy().into_owned()),
        "{redacted}"
    );
    assert!(
        redacted.contains('~') || redacted.contains("<redacted>"),
        "{redacted}"
    );
}

#[test]
#[serial_test::serial]
fn renderer_facing_grok_errors_omit_registry_urls_and_npm_commands() {
    let message = fail_job(
        ToolLifecycleAction::Install,
        Some(GrokDistributionOwner::OfficialNpm),
        "source_exhausted",
        "npm i -g @xai-official/grok@1.0.13 --registry=https://mirrors.tencent.com/npm/\nERR!",
        Some(1),
        false,
        Some("official_npm"),
    );
    assert!(message.contains("官方来源都不可用"));
    assert!(!message.contains("https://"));
    assert!(!message.contains("--registry"));
    assert!(!message.contains("npm i"));
    assert!(!message.contains("mirrors.tencent.com"));
    let error = last_grok_lifecycle_error().expect("renderer error");
    assert!(!error.contains("https://"));
    assert!(!error.contains("npm i"));
    let stored = last_grok_lifecycle_snapshot().expect("snapshot");
    assert!(stored.redacted_log().contains("npm i -g"));
}

#[test]
#[serial_test::serial]
fn failed_snapshot_is_terminal_and_persists() {
    let message = fail_job(
        ToolLifecycleAction::Update,
        Some(GrokDistributionOwner::NativeInternal),
        "source_exhausted",
        "exit 1 from official updater",
        Some(1),
        false,
        Some("native_updater"),
    );
    assert!(message.contains("官方来源都不可用"));
    assert!(!message.contains("source_exhausted"));
    assert!(!message.contains("exit 1 from official updater"));
    let stored = last_grok_lifecycle_snapshot().expect("snapshot");
    assert_eq!(stored.stage(), "failed");
    assert_eq!(stored.reason(), Some("source_exhausted"));
    assert_eq!(stored.owner(), Some(GROK_DISTRIBUTION_NATIVE));
    assert!(!stored.redacted_log().is_empty());
    assert!(!stored.timed_out());
    assert!(GrokLifecycleStage::Failed.is_terminal());
    assert!(GrokLifecycleStage::Cancelled.is_terminal());
    assert_eq!(GrokLifecycleStage::Cancelled.as_str(), "cancelled");
    assert_eq!(
        last_grok_lifecycle_error().as_deref(),
        Some(message.as_str())
    );
    succeed_job(
        ToolLifecycleAction::Update,
        GrokDistributionOwner::NativeInternal,
        "updated",
        Some("native_updater"),
    );
    assert_eq!(last_grok_lifecycle_error(), None);
}

#[cfg(target_os = "macos")]
#[test]
fn anchored_grok_rejects_relative_and_wrong_names() {
    assert!(validate_anchored_grok_bin("grok").is_err());
    assert!(validate_anchored_grok_bin("/tmp/not-grok").is_err());
    assert!(validate_anchored_grok_bin("").is_err());
}
