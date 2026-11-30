use super::*;
use axum::{http::StatusCode, routing::get, Router};
use sha2::{Digest, Sha256};
use std::{io::Write, path::Path, sync::atomic::AtomicUsize};
use tempfile::TempDir;

const VERSION: &str = "2.1.0";
const BYTES: &[u8] = b"test installer";

struct AcceptSignature;
impl verify::CodeSignatureVerifier for AcceptSignature {
    fn verify(&self, _: &Path, expected_version: &str) -> Result<(), String> {
        (expected_version == VERSION)
            .then_some(())
            .ok_or("版本不符".into())
    }
}

struct Fixture {
    _temp: TempDir,
    service: Arc<AppUpdaterService>,
    requests: Arc<AtomicUsize>,
    events: Arc<Mutex<Vec<AppUpdateStateSnapshot>>>,
    server: tokio::task::JoinHandle<()>,
}
impl Drop for Fixture {
    fn drop(&mut self) {
        self.server.abort();
    }
}

fn record(version: &str) -> PendingUpdate {
    let (os, arch) = types::native_target();
    PendingUpdate {
        target_version: version.into(),
        asset_name: manifest::installer_name(version, os, arch).unwrap(),
        size_bytes: BYTES.len() as u64,
        sha256: format!("{:x}", Sha256::digest(BYTES)),
        verified_at: chrono::Utc::now().to_rfc3339(),
        source_channel: UpdateChannel::GithubOfficial,
    }
}

#[cfg(windows)]
#[test]
fn windows_cache_requires_the_frozen_shell_users_local_app_data() {
    let context =
        crate::windows_runtime::WindowsInteractiveUserContext::for_test("S-1-5-21-123", 1);
    let id = "com.fyagent.desktop";
    assert_eq!(
        windows_cache_dir(Some(&context), id).unwrap(),
        context.user_local_app_data().join(id)
    );
    assert!(windows_cache_dir(None, id).is_err());
}

impl Fixture {
    async fn new(response: StatusCode, asset_route: axum::routing::MethodRouter) -> Self {
        let count = Arc::new(AtomicUsize::new(0));
        let calls = count.clone();
        let manifest = move || {
            calls.fetch_add(1, Ordering::SeqCst);
            async move {
                let p = record(VERSION);
                let (os, arch) = types::native_target();
                let url = format!(
                    "https://github.com/fy-agent/fyagent/releases/download/v{VERSION}/{}",
                    p.asset_name
                );
                let body = serde_json::json!({
                    "schema": "fyagent-download-manifest/v3",
                    "product": "FyAgent",
                    "tag": format!("v{VERSION}"),
                    "version": VERSION,
                    "publishedAt": "2026-11-01T00:00:00Z",
                    "assets": [{
                        "name": p.asset_name, "platform": os, "architecture": arch,
                        "sizeBytes": p.size_bytes, "sha256": p.sha256, "url": url
                    }]
                });
                (response, axum::Json(body))
            }
        };
        let site = Router::new()
            .route("/manifest", get(manifest))
            .route("/manifest/asset", asset_route);
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/manifest", listener.local_addr().unwrap());
        let server = tokio::spawn(async move { axum::serve(listener, site).await.unwrap() });
        let temp = tempfile::tempdir().unwrap();
        let mut service = AppUpdaterService::new();
        service
            .cache
            .set(Cache::new(temp.path().canonicalize().unwrap()))
            .unwrap();
        service.manifest_url = Some(url);
        service.verifier = Arc::new(AcceptSignature);
        let events = Arc::new(Mutex::new(Vec::new()));
        let emitted = events.clone();
        assert!(service
            .events
            .set(Box::new(move |s| emitted.lock().unwrap().push(s.clone())))
            .is_ok());
        Self {
            _temp: temp,
            service: Arc::new(service),
            requests: count,
            events,
            server,
        }
    }
}

fn local_service(temp: &TempDir) -> AppUpdaterService {
    let mut service = AppUpdaterService::new();
    service
        .cache
        .set(Cache::new(temp.path().canonicalize().unwrap()))
        .unwrap();
    service.verifier = Arc::new(AcceptSignature);
    service.manifest_url = Some("invalid URL".into());
    service
}

fn save_package(cache: &Cache, version: &str) -> PendingUpdate {
    let p = record(version);
    let part = format!("{}.part", p.asset_name);
    cache
        .open_part(&part, false)
        .unwrap()
        .write_all(BYTES)
        .unwrap();
    cache.promote(&part, &p.asset_name).unwrap();
    cache.write_pending(&p).unwrap();
    p
}

fn good_asset() -> axum::routing::MethodRouter {
    get(|| async { BYTES })
}

#[tokio::test]
async fn startup_one_shot_and_settings_disabled() {
    let f = Fixture::new(StatusCode::OK, good_asset()).await;
    let flag = AtomicBool::new(false);
    for first in [true, false] {
        let admitted = claim_startup(&flag);
        assert_eq!(admitted, first);
        if admitted {
            f.service.startup().await.unwrap();
        }
    }
    assert_eq!(f.requests.load(Ordering::SeqCst), 1);
    assert_eq!(f.service.snapshot().status, AppUpdateStatus::Available);
    let disabled = Fixture::new(StatusCode::OK, good_asset()).await;
    disabled.service.lock().view.startup_check_update = false;
    disabled.service.startup().await.unwrap();
    assert_eq!(disabled.requests.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn first_boot_and_local_verified_restore_do_not_fetch() {
    let temp = tempfile::tempdir().unwrap();
    let s = local_service(&temp);
    let cache = s.cache().unwrap();
    let p = save_package(cache, &s.snapshot().current_version);
    s.startup().await.unwrap();
    assert!(!s.snapshot().has_checked);
    assert!(cache.read_pending().unwrap().is_none());
    assert!(cache.open_download(&p.asset_name).is_err());
    save_package(cache, VERSION);
    s.startup().await.unwrap();
    assert_eq!(s.snapshot().status, AppUpdateStatus::ReadyToInstall);
    assert!(s.snapshot().cache_info.has_verified_installer);
    assert!(!s.snapshot().has_checked);
    assert_eq!(s.clear().await.unwrap().file_count, 0);
    assert_eq!(s.snapshot().status, AppUpdateStatus::Idle);
}

#[tokio::test]
async fn startup_discards_cached_bytes_signed_for_another_version() {
    let temp = tempfile::tempdir().unwrap();
    let service = local_service(&temp);
    let cache = service.cache().unwrap();
    // The test verifier recognizes these bytes only for VERSION (2.1.0).
    let wrong = save_package(cache, "2.2.0");
    service.startup().await.unwrap();
    assert!(cache.read_pending().unwrap().is_none());
    assert!(cache.open_download(&wrong.asset_name).is_err());
    assert_ne!(service.snapshot().status, AppUpdateStatus::ReadyToInstall);
}

#[tokio::test]
async fn startup_skip_and_500_are_silent_manual_checks_surface_them() {
    let f = Fixture::new(StatusCode::OK, good_asset()).await;
    f.service.lock().view.skipped_version = Some(VERSION.into());
    f.service.startup().await.unwrap();
    assert_eq!(f.service.snapshot().status, AppUpdateStatus::UpToDate);
    assert_eq!(
        f.service.check(Default::default()).await.unwrap().status,
        AppUpdateStatus::Available
    );
    let failed = Fixture::new(StatusCode::INTERNAL_SERVER_ERROR, good_asset()).await;
    failed.service.startup().await.unwrap();
    assert!(failed
        .events
        .lock()
        .unwrap()
        .iter()
        .all(|s| s.error_stage.is_none()));
    let state = failed.service.check(Default::default()).await.unwrap();
    assert_eq!(state.status, AppUpdateStatus::Error);
    assert_eq!(state.error_stage, Some(UpdaterErrorStage::Check));
    assert!(state.error_message.unwrap().contains("500"));
}

#[tokio::test]
async fn verified_download_then_tampered_apply_rejects_and_removes_installer() {
    let f = Fixture::new(StatusCode::OK, good_asset()).await;
    let s = &f.service;
    s.check(Default::default()).await.unwrap();
    let ready = s.download(Default::default()).await.unwrap();
    assert_eq!(
        ready.status,
        AppUpdateStatus::ReadyToInstall,
        "{:?}",
        ready.error_message
    );
    let events = f
        .events
        .lock()
        .unwrap()
        .iter()
        .map(|e| e.status)
        .collect::<Vec<_>>();
    assert!(
        events.contains(&AppUpdateStatus::Downloading)
            && events.contains(&AppUpdateStatus::Verifying)
    );
    let path = ready.verified_file_path.as_ref().unwrap();
    std::fs::remove_file(path).unwrap();
    std::fs::write(path, b"evil installer").unwrap();
    let apply = s.clone();
    let result = tokio::task::spawn_blocking(move || {
        apply.apply_with(&Default::default(), |cache, pending, _, v| {
            handoff::with_verified_installer(cache, pending, v, |_, _| {
                panic!("tampered bytes reached launch")
            })
        })
    })
    .await
    .unwrap();
    assert!(result.unwrap_err().starts_with("toctou_mismatch:"));
    let rejected = s.snapshot();
    assert_eq!(rejected.error_code.as_deref(), Some("toctou_mismatch"));
    assert_eq!(rejected.status, AppUpdateStatus::Error);
    assert!(s
        .cache()
        .unwrap()
        .open_download(ready.asset_name.as_ref().unwrap())
        .is_err());
    assert!(s.cache().unwrap().read_pending().unwrap().is_none());
}

#[tokio::test]
async fn cancel_invalidates_writer_before_clear_or_source_change() {
    let started = Arc::new(tokio::sync::Notify::new());
    let signal = started.clone();
    let f = Fixture::new(
        StatusCode::OK,
        get(move || {
            signal.notify_one();
            std::future::pending::<String>()
        }),
    )
    .await;
    let s = &f.service;
    s.check(Default::default()).await.unwrap();
    let running = s.clone();
    let task = tokio::spawn(async move { running.download(Default::default()).await.unwrap() });
    tokio::time::timeout(std::time::Duration::from_secs(4), started.notified())
        .await
        .unwrap();
    assert!(s.clear().await.is_err());
    let old = s.snapshot().request_revision;
    let cancelled = s.cancel().unwrap();
    assert_eq!(cancelled.status, AppUpdateStatus::Available);
    assert!(cancelled.request_revision > old);
    assert_eq!(task.await.unwrap().status, AppUpdateStatus::Available);
    assert!(s.cache_info().unwrap().has_partial_download);
    let prefs = crate::AppSettings {
        update_source_mode: UpdateSourceMode::Official,
        ..Default::default()
    };
    s.sync_preferences(&mut s.lock(), &prefs);
    let current = s.snapshot();
    assert!(current.request_revision > cancelled.request_revision);
    assert!(s
        .check(CheckAppUpdateOptions {
            request_revision: Some(old),
            ..Default::default()
        })
        .await
        .is_err());
    assert_eq!(s.clear().await.unwrap().file_count, 0);
}

#[tokio::test]
async fn failed_download_publishes_error_stage_and_cleans_part() {
    let f = Fixture::new(StatusCode::OK, get(|| async { "broken" })).await;
    f.service.check(Default::default()).await.unwrap();
    let state = f.service.download(Default::default()).await.unwrap();
    assert_eq!(state.status, AppUpdateStatus::Error);
    assert_eq!(state.error_stage, Some(UpdaterErrorStage::Verify));
    assert!(!state.cache_info.has_partial_download && !state.cache_info.has_verified_installer);
}

#[tokio::test]
async fn changing_source_while_fetching_does_not_promote_or_emit_stale_ready() {
    let started = Arc::new(tokio::sync::Notify::new());
    let finish = Arc::new(tokio::sync::Notify::new());
    let signal = (started.clone(), finish.clone());
    let f = Fixture::new(
        StatusCode::OK,
        get(move || {
            let (started, finish) = signal.clone();
            async move {
                started.notify_one();
                finish.notified().await;
                BYTES
            }
        }),
    )
    .await;
    let service = &f.service;
    service.check(Default::default()).await.unwrap();
    let running = service.clone();
    let task = tokio::spawn(async move { running.download(Default::default()).await.unwrap() });
    tokio::time::timeout(std::time::Duration::from_secs(4), started.notified())
        .await
        .unwrap();
    let before = service.snapshot();
    let prefs = crate::AppSettings {
        update_source_mode: UpdateSourceMode::Custom,
        custom_update_mirror_url: Some("https://mirror.example.com/".into()),
        ..Default::default()
    };
    service.sync_preferences(&mut service.lock(), &prefs);
    finish.notify_one();
    let after = task.await.unwrap();
    assert_eq!(after.status, AppUpdateStatus::Idle);
    assert!(after.request_revision > before.request_revision);
    assert!(service.cache().unwrap().read_pending().unwrap().is_none());
    assert_eq!(
        f.events.lock().unwrap().last().unwrap().request_revision,
        after.request_revision
    );
}

#[test]
fn updater_wire_contract_uses_camel_case_and_distinguishes_omitted_from_null() {
    let service = AppUpdaterService::new();
    let snapshot = serde_json::to_value(service.snapshot()).unwrap();
    assert_eq!(snapshot["status"], "idle");
    assert_eq!(snapshot["sourceMode"], "auto");
    assert!(snapshot.get("verifiedFilePath").unwrap().is_null());
    assert_eq!(snapshot["cacheInfo"]["downloadsBytes"], 0);
    let none: DownloadAppUpdateOptions = serde_json::from_value(serde_json::json!({})).unwrap();
    let clear: DownloadAppUpdateOptions =
        serde_json::from_value(serde_json::json!({"customMirrorUrl":null})).unwrap();
    assert_eq!(none.custom_mirror_url, None);
    assert_eq!(clear.custom_mirror_url, Some(None));
    assert_eq!(
        serde_json::to_value(ApplyAppUpdateOutcome::ConfirmationRequired).unwrap(),
        "confirmationRequired"
    );
}

#[test]
fn recovery_requires_strictly_newer_semver_even_if_pending_changed_after_cleanup() {
    let current = semver::Version::parse("1.0.0+build.a").unwrap();
    for target in ["0.9.0", "1.0.0-rc.1", "1.0.0+build.z"] {
        assert!(!check::eligible_pending(&record(target), &current, None));
    }
    let newer = record("1.0.1-rc.1");
    assert!(check::eligible_pending(&newer, &current, None));
    assert!(!check::eligible_pending(
        &newer,
        &current,
        Some(&newer.target_version)
    ));
}

#[test]
fn confirmation_token_is_one_use_and_failed_handoff_keeps_the_installer_ready() {
    let temp = tempfile::tempdir().unwrap();
    let service = local_service(&temp);
    let cache = service.cache().unwrap();
    let pending = save_package(cache, VERSION);
    service
        .set_ready(&mut service.lock(), pending.clone())
        .unwrap();

    let request_id = uuid::Uuid::new_v4();
    let options = ApplyAppUpdateOptions {
        request_id: Some(request_id),
        ..Default::default()
    };
    let binding = ApplyAppUpdateConfirmation {
        target_version: VERSION.into(),
        codex_job_id: Some("codex-1".into()),
        agent_job_id: Some("agent-2".into()),
    };
    let prompt = service
        .apply_with(&options, |_, _, confirmed, _| {
            assert!(confirmed.is_none());
            Ok(ApplyAppUpdateResult {
                outcome: ApplyAppUpdateOutcome::ConfirmationRequired,
                active_job_summary: Some("作业正在运行".into()),
                message: None,
                confirmation: Some(binding.clone()),
            })
        })
        .unwrap();
    // The Tauri decoder accepts this closed result shape. Job IDs stay native.
    assert_eq!(
        serde_json::to_value(prompt).unwrap(),
        serde_json::json!({
            "outcome": "confirmationRequired", "activeJobSummary": "作业正在运行"
        })
    );
    let retry = ApplyAppUpdateOptions {
        request_id: Some(uuid::Uuid::new_v4()),
        confirmation_token: Some(request_id),
        ..Default::default()
    };
    let error = service
        .apply_with(&retry, |_, _, confirmed, _| {
            assert_eq!(confirmed, Some(&binding));
            Err(handoff::ApplyError::Handoff("broken pipe".into()))
        })
        .unwrap_err();
    assert!(error.starts_with("handoff_failed"));
    assert_eq!(service.snapshot().status, AppUpdateStatus::ReadyToInstall);
    assert!(cache.open_download(&pending.asset_name).is_ok());
    assert_eq!(
        cache.read_pending().unwrap().unwrap().target_version,
        VERSION
    );
    let _ = service.apply_with(&retry, |_, _, confirmed, _| {
        assert!(
            confirmed.is_none(),
            "a consumed token authorized another cancellation"
        );
        Err(handoff::ApplyError::Handoff("stale confirmation".into()))
    });
}
