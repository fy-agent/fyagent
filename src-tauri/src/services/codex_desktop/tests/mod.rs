#![cfg(test)]
use std::{
    collections::VecDeque,
    path::Path,
    sync::{
        atomic::{AtomicBool, AtomicUsize, Ordering},
        Arc,
    },
    time::Duration,
};

use bytes::Bytes;

use futures::future::BoxFuture;

use tokio::sync::Notify;

use super::*;

use crate::codex_desktop::{
    cancellation::Cancellation,
    download::{TransportError, TransportFuture, TransportResponse},
    error::SuggestedAction,
    platform::{
        PlatformInstallPlan, PreparedInstallPackage, RestartCandidateInspection,
        TrustedInstallationCandidate, WINDOWS_CODEX_STABLE_IDENTITY,
    },
    types::{LaunchTarget, PlatformVersion, TrustedDownloadEndpoint},
    verify::{DiskSpaceProbeError, VolumeKey},
};

#[derive(Default)]
struct FixedClock;

impl InstallerClock for FixedClock {
    fn now_rfc3339(&self) -> String {
        "2026-07-29T00:00:00Z".to_owned()
    }
}

#[derive(Default)]
struct RecordingSink {
    snapshots: Mutex<Vec<JobSnapshot>>,
}

impl RecordingSink {
    fn snapshots(&self) -> Vec<JobSnapshot> {
        recover_lock(&self.snapshots).clone()
    }
}

impl JobEventSink for RecordingSink {
    fn emit_snapshot(&self, snapshot: JobSnapshot) {
        recover_lock(&self.snapshots).push(snapshot);
    }
}

#[derive(Clone)]
struct FixtureSource {
    checked: ReleaseDescriptor,
    forced: Arc<Mutex<ReleaseDescriptor>>,
    forced_queue: Arc<Mutex<VecDeque<ReleaseDescriptor>>>,
    calls: Arc<Mutex<Vec<CacheMode>>>,
    force_gate: Option<Arc<Notify>>,
    panic_on_forced_refresh: Arc<AtomicBool>,
}

impl FixtureSource {
    fn new(checked: ReleaseDescriptor) -> Self {
        Self {
            forced: Arc::new(Mutex::new(checked.clone())),
            forced_queue: Arc::new(Mutex::new(VecDeque::new())),
            checked,
            calls: Arc::new(Mutex::new(Vec::new())),
            force_gate: None,
            panic_on_forced_refresh: Arc::new(AtomicBool::new(false)),
        }
    }

    fn with_force_gate(checked: ReleaseDescriptor, force_gate: Arc<Notify>) -> Self {
        Self {
            force_gate: Some(force_gate),
            ..Self::new(checked)
        }
    }

    fn set_forced_release(&self, release: ReleaseDescriptor) {
        *recover_lock(&self.forced) = release;
    }

    fn queue_forced_releases(&self, releases: impl IntoIterator<Item = ReleaseDescriptor>) {
        recover_lock(&self.forced_queue).extend(releases);
    }

    fn release_force_gate(&self) {
        if let Some(gate) = self.force_gate.as_ref() {
            gate.notify_one();
        }
    }

    fn set_panic_on_forced_refresh(&self, enabled: bool) {
        self.panic_on_forced_refresh
            .store(enabled, Ordering::SeqCst);
    }
}

impl ReleaseSource for FixtureSource {
    fn resolve_latest<'a>(
        &'a self,
        _platform: DesktopPlatform,
        _architecture: CpuArchitecture,
        cache_mode: CacheMode,
        cancellation: &'a dyn Cancellation,
    ) -> BoxFuture<'a, Result<ReleaseDescriptor, InstallerError>> {
        recover_lock(&self.calls).push(cache_mode);
        let checked = self.checked.clone();
        let forced = self.forced.clone();
        let forced_queue = self.forced_queue.clone();
        let force_gate = self.force_gate.clone();
        let panic_on_forced_refresh = self.panic_on_forced_refresh.clone();
        Box::pin(async move {
            if cache_mode == CacheMode::ForceRefresh {
                if let Some(gate) = force_gate {
                    gate.notified().await;
                }
                if cancellation.is_cancelled() {
                    return Err(cancellation_error());
                }
                if panic_on_forced_refresh.load(Ordering::SeqCst) {
                    panic!("fixture source forced refresh panic");
                }
                return Ok(recover_lock(&forced_queue)
                    .pop_front()
                    .unwrap_or_else(|| recover_lock(&forced).clone()));
            }
            Ok(checked)
        })
    }
}

struct FixtureTransport {
    artifact: Mutex<Option<Vec<u8>>>,
}

impl FixtureTransport {
    fn new(artifact: Vec<u8>) -> Self {
        Self {
            artifact: Mutex::new(Some(artifact)),
        }
    }
}

impl HttpTransport for FixtureTransport {
    fn get(&self, _url: url::Url) -> TransportFuture<'_> {
        let artifact = recover_lock(&self.artifact).take();
        Box::pin(async move {
            let artifact = artifact.ok_or_else(|| {
                TransportError::non_retryable("fixture artifact was requested more than once")
            })?;
            Ok(TransportResponse {
                status: 200,
                location: None,
                content_length: Some(artifact.len() as u64),
                retry_after: None,
                body: Box::pin(futures::stream::iter(vec![Ok::<Bytes, TransportError>(
                    Bytes::from(artifact),
                )])),
            })
        })
    }
}

struct FixtureDiskProbe {
    paths: Mutex<Vec<PathBuf>>,
    volume_available: bool,
    available_bytes: u64,
}

impl Default for FixtureDiskProbe {
    fn default() -> Self {
        Self {
            paths: Mutex::new(Vec::new()),
            volume_available: true,
            available_bytes: 16 * 1024 * 1024,
        }
    }
}

impl FixtureDiskProbe {
    fn unavailable() -> Self {
        Self {
            volume_available: false,
            ..Self::default()
        }
    }

    fn insufficient() -> Self {
        Self {
            available_bytes: 0,
            ..Self::default()
        }
    }

    fn paths(&self) -> Vec<PathBuf> {
        recover_lock(&self.paths).clone()
    }
}

impl DiskSpaceProbe for FixtureDiskProbe {
    fn volume_key(&self, path: &Path) -> Result<VolumeKey, DiskSpaceProbeError> {
        recover_lock(&self.paths).push(path.to_path_buf());
        if !self.volume_available {
            return Err(DiskSpaceProbeError::Unavailable);
        }
        VolumeKey::new("fixture-volume")
    }

    fn available_bytes(&self, _volume: &VolumeKey) -> Result<u64, DiskSpaceProbeError> {
        Ok(self.available_bytes)
    }
}

#[derive(Clone)]
struct FixturePlatform {
    release: ReleaseDescriptor,
    initial_local_status: Arc<Mutex<LocalInstallStatus>>,
    post_install_local_status: Arc<Mutex<Option<LocalInstallStatus>>>,
    preflight_calls: Arc<AtomicUsize>,
    install_calls: Arc<AtomicUsize>,
    launch_calls: Arc<AtomicUsize>,
    panic_on_preflight: Arc<AtomicBool>,
}

impl FixturePlatform {
    fn new(release: ReleaseDescriptor) -> Self {
        Self {
            initial_local_status: Arc::new(Mutex::new(LocalInstallStatus::NotInstalled {
                platform: release.platform,
                architecture: release.architecture,
            })),
            post_install_local_status: Arc::new(Mutex::new(None)),
            release,
            preflight_calls: Arc::new(AtomicUsize::new(0)),
            install_calls: Arc::new(AtomicUsize::new(0)),
            launch_calls: Arc::new(AtomicUsize::new(0)),
            panic_on_preflight: Arc::new(AtomicBool::new(false)),
        }
    }

    fn installed_application(&self) -> InstalledApplication {
        Self::application_for(&self.release)
    }

    fn application_for(release: &ReleaseDescriptor) -> InstalledApplication {
        InstalledApplication {
            stable_identity: WINDOWS_CODEX_STABLE_IDENTITY.to_owned(),
            display_name: Some("Codex".to_owned()),
            display_version: Some(release.display_version.clone()),
            platform_version: release.platform_version.clone(),
            architecture: release.architecture,
            location: Some("C:\\redacted".to_owned()),
            launch_target: LaunchTarget::WindowsAumid("fixture.app".to_owned()),
        }
    }

    fn set_initial_local_status(&self, status: LocalInstallStatus) {
        *recover_lock(&self.initial_local_status) = status;
    }

    fn set_post_install_local_status(&self, status: LocalInstallStatus) {
        *recover_lock(&self.post_install_local_status) = Some(status);
    }

    fn set_panic_on_preflight(&self, enabled: bool) {
        self.panic_on_preflight.store(enabled, Ordering::SeqCst);
    }
}

impl CodexDesktopPlatform for FixturePlatform {
    fn platform(&self) -> Option<DesktopPlatform> {
        Some(DesktopPlatform::Windows)
    }

    fn architecture(&self) -> CpuArchitecture {
        CpuArchitecture::X86_64
    }

    fn inspect_local(&self) -> BoxFuture<'_, Result<LocalInstallStatus, InstallerError>> {
        let status = if self.install_calls.load(Ordering::SeqCst) > 0 {
            recover_lock(&self.post_install_local_status)
                .clone()
                .unwrap_or_else(|| LocalInstallStatus::Installed {
                    application: self.installed_application(),
                })
        } else {
            recover_lock(&self.initial_local_status).clone()
        };
        Box::pin(async move { Ok(status) })
    }

    fn preflight<'a>(
        &'a self,
        _release: &'a ReleaseDescriptor,
        _temp_root: &'a Path,
    ) -> BoxFuture<'a, Result<PlatformInstallPlan, InstallerError>> {
        self.preflight_calls.fetch_add(1, Ordering::SeqCst);
        let panic_on_preflight = self.panic_on_preflight.clone();
        Box::pin(async move {
            if panic_on_preflight.load(Ordering::SeqCst) {
                panic!("fixture platform preflight panic");
            }
            Ok(PlatformInstallPlan::new(vec![PathBuf::from(
                "fixture-install-target",
            )]))
        })
    }

    fn prepare_install_package<'a>(
        &'a self,
        release: &'a ReleaseDescriptor,
        _artifact: &'a crate::codex_desktop::download::DownloadedArtifact,
    ) -> BoxFuture<'a, Result<PreparedInstallPackage, InstallerError>> {
        Box::pin(async move { Ok(PreparedInstallPackage::for_test(release)) })
    }

    fn install_current_user<'a>(
        &'a self,
        _package: &'a PreparedInstallPackage,
        progress: PlatformProgressSink,
    ) -> BoxFuture<'a, Result<Option<InstalledApplication>, InstallerError>> {
        self.install_calls.fetch_add(1, Ordering::SeqCst);
        Box::pin(async move {
            progress.report_progress(JobProgress::new(
                ProgressPhase::Installation,
                Some(0),
                Some(1),
            ));
            progress.report_progress(JobProgress::new(
                ProgressPhase::Installation,
                Some(1),
                Some(1),
            ));
            Ok(None)
        })
    }

    fn launch<'a>(
        &'a self,
        _installed: &'a InstalledApplication,
    ) -> BoxFuture<'a, Result<(), InstallerError>> {
        self.launch_calls.fetch_add(1, Ordering::SeqCst);
        Box::pin(async { Ok(()) })
    }
}

#[derive(Clone)]
struct RestartFixturePlatform {
    fallback_candidate_inspection: Arc<Mutex<RestartCandidateInspection>>,
    candidate_inspections: Arc<Mutex<VecDeque<RestartCandidateInspection>>>,
    runtime_inspections: Arc<Mutex<VecDeque<RuntimeInspection>>>,
    fallback_runtime: Arc<Mutex<RuntimeInspection>>,
    liveness: Arc<Mutex<VecDeque<bool>>>,
    fallback_liveness: Arc<AtomicBool>,
    force_results: Arc<Mutex<VecDeque<bool>>>,
    force_calls: Arc<AtomicUsize>,
    launch_calls: Arc<AtomicUsize>,
    force_targets: Arc<Mutex<Vec<Vec<TrustedRuntimeInstance>>>>,
    liveness_targets: Arc<Mutex<Vec<Vec<TrustedRuntimeInstance>>>>,
    launch_targets: Arc<Mutex<Vec<InstalledApplication>>>,
}

impl RestartFixturePlatform {
    fn new(installed: InstalledApplication) -> Self {
        Self {
            fallback_candidate_inspection: Arc::new(Mutex::new(
                RestartCandidateInspection::Trusted(vec![restart_candidate(installed)]),
            )),
            candidate_inspections: Arc::new(Mutex::new(VecDeque::new())),
            runtime_inspections: Arc::new(Mutex::new(VecDeque::new())),
            fallback_runtime: Arc::new(Mutex::new(RuntimeInspection::NotRunning)),
            liveness: Arc::new(Mutex::new(VecDeque::new())),
            fallback_liveness: Arc::new(AtomicBool::new(false)),
            force_results: Arc::new(Mutex::new(VecDeque::new())),
            force_calls: Arc::new(AtomicUsize::new(0)),
            launch_calls: Arc::new(AtomicUsize::new(0)),
            force_targets: Arc::new(Mutex::new(Vec::new())),
            liveness_targets: Arc::new(Mutex::new(Vec::new())),
            launch_targets: Arc::new(Mutex::new(Vec::new())),
        }
    }

    fn queue_candidates(&self, values: impl IntoIterator<Item = RestartCandidateInspection>) {
        recover_lock(&self.candidate_inspections).extend(values);
    }

    fn queue_runtime(&self, values: impl IntoIterator<Item = RuntimeInspection>) {
        recover_lock(&self.runtime_inspections).extend(values);
    }

    fn queue_liveness(&self, values: impl IntoIterator<Item = bool>) {
        recover_lock(&self.liveness).extend(values);
    }

    fn queue_force_results(&self, values: impl IntoIterator<Item = bool>) {
        recover_lock(&self.force_results).extend(values);
    }

    fn next_candidates(&self) -> RestartCandidateInspection {
        recover_lock(&self.candidate_inspections)
            .pop_front()
            .unwrap_or_else(|| recover_lock(&self.fallback_candidate_inspection).clone())
    }

    fn next_runtime(&self) -> RuntimeInspection {
        recover_lock(&self.runtime_inspections)
            .pop_front()
            .unwrap_or_else(|| recover_lock(&self.fallback_runtime).clone())
    }

    fn next_liveness(&self) -> bool {
        recover_lock(&self.liveness)
            .pop_front()
            .unwrap_or_else(|| self.fallback_liveness.load(Ordering::SeqCst))
    }

    fn next_force_result(&self) -> bool {
        recover_lock(&self.force_results)
            .pop_front()
            .unwrap_or(true)
    }
}

impl CodexDesktopPlatform for RestartFixturePlatform {
    fn platform(&self) -> Option<DesktopPlatform> {
        Some(DesktopPlatform::Windows)
    }

    fn architecture(&self) -> CpuArchitecture {
        CpuArchitecture::X86_64
    }

    fn inspect_local(&self) -> BoxFuture<'_, Result<LocalInstallStatus, InstallerError>> {
        let inspection = self.next_candidates();
        Box::pin(async move {
            Ok(match inspection {
                RestartCandidateInspection::Trusted(mut candidates) if candidates.len() == 1 => {
                    LocalInstallStatus::Installed {
                        application: candidates.remove(0).application,
                    }
                }
                RestartCandidateInspection::NotInstalled => LocalInstallStatus::NotInstalled {
                    platform: DesktopPlatform::Windows,
                    architecture: CpuArchitecture::X86_64,
                },
                RestartCandidateInspection::Unsupported(reason) => {
                    LocalInstallStatus::Unsupported { reason }
                }
                RestartCandidateInspection::Trusted(candidates) => LocalInstallStatus::Ambiguous {
                    candidates: candidates
                        .iter()
                        .map(|candidate| {
                            crate::codex_desktop::types::InstalledApplicationSummary::from(
                                &candidate.application,
                            )
                        })
                        .collect(),
                    error: InstallerError::new(InstallerErrorCode::MultipleInstallations).to_dto(),
                },
                RestartCandidateInspection::AmbiguousInstallations => {
                    LocalInstallStatus::Ambiguous {
                        candidates: Vec::new(),
                        error: InstallerError::new(InstallerErrorCode::MultipleInstallations)
                            .to_dto(),
                    }
                }
                RestartCandidateInspection::UntrustedTarget => LocalInstallStatus::Ambiguous {
                    candidates: Vec::new(),
                    error: InstallerError::new(InstallerErrorCode::PackageIdentityMismatch)
                        .to_dto(),
                },
            })
        })
    }

    fn inspect_restart_candidates(
        &self,
    ) -> BoxFuture<'_, Result<RestartCandidateInspection, InstallerError>> {
        let inspection = self.next_candidates();
        Box::pin(async move { Ok(inspection) })
    }

    fn preflight<'a>(
        &'a self,
        _release: &'a ReleaseDescriptor,
        _temp_root: &'a Path,
    ) -> BoxFuture<'a, Result<PlatformInstallPlan, InstallerError>> {
        Box::pin(async { Ok(PlatformInstallPlan::default()) })
    }

    fn prepare_install_package<'a>(
        &'a self,
        release: &'a ReleaseDescriptor,
        _artifact: &'a crate::codex_desktop::download::DownloadedArtifact,
    ) -> BoxFuture<'a, Result<PreparedInstallPackage, InstallerError>> {
        Box::pin(async move { Ok(PreparedInstallPackage::for_test(release)) })
    }

    fn install_current_user<'a>(
        &'a self,
        _package: &'a PreparedInstallPackage,
        _progress: PlatformProgressSink,
    ) -> BoxFuture<'a, Result<Option<InstalledApplication>, InstallerError>> {
        Box::pin(async { Ok(None) })
    }

    fn launch<'a>(
        &'a self,
        installed: &'a InstalledApplication,
    ) -> BoxFuture<'a, Result<(), InstallerError>> {
        self.launch_calls.fetch_add(1, Ordering::SeqCst);
        recover_lock(&self.launch_targets).push(installed.clone());
        Box::pin(async { Ok(()) })
    }

    fn inspect_runtime<'a>(
        &'a self,
        _installed: &'a InstalledApplication,
    ) -> BoxFuture<'a, Result<RuntimeInspection, InstallerError>> {
        let inspection = self.next_runtime();
        Box::pin(async move { Ok(inspection) })
    }

    fn force_shutdown<'a>(
        &'a self,
        _installed: &'a InstalledApplication,
        instances: &'a [TrustedRuntimeInstance],
    ) -> BoxFuture<'a, Result<(), InstallerError>> {
        self.force_calls.fetch_add(1, Ordering::SeqCst);
        recover_lock(&self.force_targets).push(instances.to_vec());
        let succeeds = self.next_force_result();
        Box::pin(async move {
            succeeds.then_some(()).ok_or_else(|| {
                InstallerError::new(InstallerErrorCode::LaunchFailed)
                    .with_diagnostic_message("fixture force failure")
            })
        })
    }

    fn is_runtime_instance_running<'a>(
        &'a self,
        _installed: &'a InstalledApplication,
        instances: &'a [TrustedRuntimeInstance],
    ) -> BoxFuture<'a, Result<bool, InstallerError>> {
        recover_lock(&self.liveness_targets).push(instances.to_vec());
        let running = self.next_liveness();
        Box::pin(async move { Ok(running) })
    }
}

fn restart_application(launch_id: &str) -> InstalledApplication {
    InstalledApplication {
        stable_identity: WINDOWS_CODEX_STABLE_IDENTITY.to_owned(),
        display_name: Some("Codex".to_owned()),
        display_version: Some("1.2.3.4".to_owned()),
        platform_version: PlatformVersion::parse_windows_msix("1.2.3.4").unwrap(),
        architecture: CpuArchitecture::X86_64,
        location: Some(format!("C:\\redacted\\{launch_id}")),
        launch_target: LaunchTarget::WindowsAumid(format!("fixture.{launch_id}!App")),
    }
}

fn restart_candidate(installed: InstalledApplication) -> TrustedInstallationCandidate {
    let LaunchTarget::WindowsAumid(aumid) = &installed.launch_target else {
        unreachable!("restart fixtures always use a Windows AUMID");
    };
    TrustedInstallationCandidate {
        stable_key: format!("windows-pfn:{aumid}"),
        application: installed,
        scope: crate::codex_desktop::platform::RestartInstallationScope::CurrentUser,
    }
}

fn restart_instance(process_id: u32) -> TrustedRuntimeInstance {
    TrustedRuntimeInstance::Windows {
        package_family_name: "fixture_family".to_owned(),
        process_id,
        creation_time: process_id as u64,
    }
}

fn immediate_restart_timing() -> RestartTiming {
    RestartTiming {
        close_timeout: Duration::ZERO,
        launch_verify_timeout: Duration::ZERO,
        poll_interval: Duration::ZERO,
        capability_ttl: Duration::from_secs(60),
    }
}

#[derive(Default)]
struct FixtureRestartCapabilityClock {
    now_millis: AtomicUsize,
}

impl FixtureRestartCapabilityClock {
    fn advance_millis(&self, milliseconds: usize) {
        self.now_millis.fetch_add(milliseconds, Ordering::SeqCst);
    }
}

impl RestartCapabilityClock for FixtureRestartCapabilityClock {
    fn now_millis(&self) -> u64 {
        self.now_millis.load(Ordering::SeqCst) as u64
    }
}

struct RestartHarness {
    service: CodexDesktopService,
    platform: Arc<RestartFixturePlatform>,
    capability_clock: Arc<FixtureRestartCapabilityClock>,
    _temporary_parent: tempfile::TempDir,
    _log_directory: tempfile::TempDir,
}

fn restart_harness(installed: InstalledApplication) -> RestartHarness {
    restart_harness_with_timing(installed, immediate_restart_timing())
}

fn restart_harness_with_timing(
    installed: InstalledApplication,
    restart_timing: RestartTiming,
) -> RestartHarness {
    let release = release_for(b"restart fixture", "1.2.3.4");
    let temporary_parent = tempfile::tempdir().unwrap();
    let log_directory = tempfile::tempdir().unwrap();
    let platform = Arc::new(RestartFixturePlatform::new(installed));
    let capability_clock = Arc::new(FixtureRestartCapabilityClock::default());
    let dependencies = CodexDesktopServiceDependencies::new(
        Arc::new(FixtureSource::new(release)),
        platform.clone(),
        Arc::new(FixtureTransport::new(Vec::new())),
        Arc::new(FixtureDiskProbe::default()),
        temporary_parent.path().join("restart-temp"),
        log_directory.path().to_path_buf(),
    );
    let service = CodexDesktopService::with_clock(dependencies, Arc::new(FixedClock))
        .with_restart_timing(restart_timing)
        .with_restart_capability_clock(capability_clock.clone());

    RestartHarness {
        service,
        platform,
        capability_clock,
        _temporary_parent: temporary_parent,
        _log_directory: log_directory,
    }
}

struct ServiceHarness {
    service: CodexDesktopService,
    source: Arc<FixtureSource>,
    platform: Arc<FixturePlatform>,
    disk_probe: Arc<FixtureDiskProbe>,
    temporary_parent: tempfile::TempDir,
    _log_directory: tempfile::TempDir,
}

fn release_for(artifact: &[u8], version: &str) -> ReleaseDescriptor {
    ReleaseDescriptor::new(
        DesktopPlatform::Windows,
        CpuArchitecture::X86_64,
        version,
        PlatformVersion::parse_windows_msix(version).unwrap(),
        Some(artifact.len() as u64),
        TrustedDownloadEndpoint::WinX64,
    )
    .unwrap()
}

fn harness(
    release: ReleaseDescriptor,
    artifact: Vec<u8>,
    force_gate: Option<Arc<Notify>>,
) -> ServiceHarness {
    let temporary_parent = tempfile::tempdir().unwrap();
    let temp_root = temporary_parent.path().join("installer-temp");
    harness_with_temp_root(
        release,
        artifact,
        force_gate,
        temporary_parent,
        temp_root,
        Arc::new(FixtureDiskProbe::default()),
    )
}

fn harness_with_temp_root(
    release: ReleaseDescriptor,
    artifact: Vec<u8>,
    force_gate: Option<Arc<Notify>>,
    temporary_parent: tempfile::TempDir,
    temp_root: PathBuf,
    disk_probe: Arc<FixtureDiskProbe>,
) -> ServiceHarness {
    let log_directory = tempfile::tempdir().unwrap();
    let source = Arc::new(match force_gate {
        Some(gate) => FixtureSource::with_force_gate(release.clone(), gate),
        None => FixtureSource::new(release.clone()),
    });
    let platform = Arc::new(FixturePlatform::new(release));
    let dependencies = CodexDesktopServiceDependencies::new(
        source.clone(),
        platform.clone(),
        Arc::new(FixtureTransport::new(artifact)),
        disk_probe.clone(),
        temp_root,
        log_directory.path().to_path_buf(),
    );
    let service = CodexDesktopService::with_clock(dependencies, Arc::new(FixedClock));
    service.attach_log_directory_opener(Arc::new(|_: &Path| Ok(())));

    ServiceHarness {
        service,
        source,
        platform,
        disk_probe,
        temporary_parent,
        _log_directory: log_directory,
    }
}

async fn wait_for_terminal(service: &CodexDesktopService, job_id: &str) -> JobSnapshot {
    for _ in 0..100 {
        let snapshot = service
            .get_job()
            .unwrap()
            .expect("the started job remains queryable");
        if snapshot.job_id == job_id && snapshot.stage.is_terminal() {
            return snapshot;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("job {job_id} did not reach a terminal stage")
}

mod confirmation;
mod launch;
