#![cfg(test)]
use std::{
    collections::HashMap,
    fs,
    sync::{
        atomic::{AtomicBool, AtomicUsize, Ordering},
        Arc, Mutex,
    },
};

use super::*;

use crate::codex_desktop::{
    download::DownloadedArtifact,
    error::{InstallerErrorCode, SuggestedAction},
    temp::JobTempDir,
    types::{JobProgress, PlatformVersion, ProgressPhase, TrustedDownloadEndpoint},
    verify::ArtifactKind,
};

use uuid::Uuid;

const PUBLISHER: &str = "CN=fixture publisher";

const FAMILY_NAME: &str = "OpenAI.Codex_fixture";

const USER_SID: &str = "S-1-5-21-1000";

const OTHER_USER_SID: &str = "S-1-5-21-2000";

#[derive(Clone)]
enum FakeEvidence {
    Bound,
    Missing,
    Override(WindowsUserContextEvidence),
}

impl FakeEvidence {
    fn for_context(&self, context: &InteractiveUserContext) -> Option<WindowsUserContextEvidence> {
        match self {
            Self::Bound => Some(WindowsUserContextEvidence::for_test(context)),
            Self::Missing => None,
            Self::Override(evidence) => Some(evidence.clone()),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum FakePackageOperation {
    InventoryMain {
        canonical_sid: String,
    },
    Launch {
        canonical_sid: String,
        aumid: String,
    },
}

#[derive(Default)]
struct FakeContextRevalidator {
    current: AtomicBool,
    calls: AtomicUsize,
}

impl FakeContextRevalidator {
    fn current() -> Self {
        Self {
            current: AtomicBool::new(true),
            calls: AtomicUsize::new(0),
        }
    }

    fn set_current(&self, current: bool) {
        self.current.store(current, Ordering::Release);
    }
}

impl WindowsContextRevalidator for FakeContextRevalidator {
    fn is_current(&self, _context: &InteractiveUserContext) -> bool {
        self.calls.fetch_add(1, Ordering::AcqRel);
        self.current.load(Ordering::Acquire)
    }
}

#[derive(Default)]
struct FakePinState {
    opened: AtomicUsize,
    rechecked: AtomicUsize,
    dropped: AtomicUsize,
}

struct FakePin {
    state: Arc<FakePinState>,
}

impl WindowsVerifiedFilePin for FakePin {
    fn recheck(&self) -> Result<(), InstallerError> {
        self.state.rechecked.fetch_add(1, Ordering::AcqRel);
        Ok(())
    }

    fn identity(&self) -> WindowsPackageFileIdentity {
        WindowsPackageFileIdentity {
            volume_serial: 7,
            file_index: 11,
            size: 13,
        }
    }

    fn expected_size(&self) -> u64 {
        13
    }

    fn expected_sha256(&self) -> &str {
        "0000000000000000000000000000000000000000000000000000000000000000"
    }

    fn duplicate_source_file(&self) -> Result<std::fs::File, InstallerError> {
        Err(InstallerError::new(
            InstallerErrorCode::PackageIdentityMismatch,
        ))
    }
}

impl Drop for FakePin {
    fn drop(&mut self) {
        self.state.dropped.fetch_add(1, Ordering::AcqRel);
    }
}

struct FakePinFactory {
    state: Arc<FakePinState>,
}

impl WindowsFilePinFactory for FakePinFactory {
    fn open(
        &self,
        _package: &PreparedInstallPackage,
    ) -> Result<Box<dyn WindowsVerifiedFilePin>, InstallerError> {
        self.state.opened.fetch_add(1, Ordering::AcqRel);
        Ok(Box::new(FakePin {
            state: self.state.clone(),
        }))
    }
}

#[derive(Default)]
struct FakeHelperState {
    calls: AtomicUsize,
    job_ids: Mutex<Vec<String>>,
    deadlines: Mutex<Vec<WindowsHelperDeadlines>>,
    error: Mutex<Option<InstallerErrorCode>>,
    retain_pin: AtomicBool,
    retained_pin: Mutex<Option<Box<dyn WindowsVerifiedFilePin>>>,
}

struct FakeHelperRunner {
    state: Arc<FakeHelperState>,
    pin_state: Arc<FakePinState>,
    context: Arc<FakeContextRevalidator>,
    drift_after_run: AtomicBool,
    after_run: Mutex<Option<Arc<dyn Fn() + Send + Sync>>>,
}

impl FakeHelperRunner {
    fn set_error(&self, error: Option<InstallerErrorCode>) {
        *self
            .state
            .error
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = error;
    }

    fn retain_pin(&self, retain: bool) {
        self.state.retain_pin.store(retain, Ordering::Release);
    }

    fn drift_after_run(&self, drift: bool) {
        self.drift_after_run.store(drift, Ordering::Release);
    }

    fn after_run(&self, callback: Arc<dyn Fn() + Send + Sync>) {
        *self
            .after_run
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(callback);
    }
}

impl WindowsUserHelperRunner for FakeHelperRunner {
    fn run(
        &self,
        _context: &InteractiveUserContext,
        job_id: &str,
        pin: Box<dyn WindowsVerifiedFilePin>,
        progress: PlatformProgressSink,
        deadlines: WindowsHelperDeadlines,
    ) -> Result<(), InstallerError> {
        assert_eq!(self.pin_state.rechecked.load(Ordering::Acquire), 1);
        assert_eq!(self.pin_state.dropped.load(Ordering::Acquire), 0);
        assert_eq!(pin.expected_size(), pin.identity().size);
        assert_eq!(pin.expected_sha256().len(), 64);
        assert!(pin
            .expected_sha256()
            .bytes()
            .all(|byte| byte.is_ascii_hexdigit() && !byte.is_ascii_uppercase()));
        self.state.calls.fetch_add(1, Ordering::AcqRel);
        self.state
            .job_ids
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .push(job_id.to_owned());
        self.state
            .deadlines
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .push(deadlines);
        for completed in [0, 35, 80, 100] {
            progress.report_progress(JobProgress::new(
                ProgressPhase::Installation,
                Some(completed),
                Some(100),
            ));
        }
        if self.state.retain_pin.load(Ordering::Acquire) {
            *self
                .state
                .retained_pin
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(pin);
        } else {
            drop(pin);
        }
        if self.drift_after_run.load(Ordering::Acquire) {
            self.context.set_current(false);
        }
        if let Some(callback) = self
            .after_run
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .as_ref()
        {
            callback();
        }
        match *self
            .state
            .error
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
        {
            Some(code) => Err(InstallerError::new(code)
                .with_diagnostic_message("fake helper reported a bounded failure")),
            None => Ok(()),
        }
    }
}

struct FakeInstallHarness {
    context: Arc<FakeContextRevalidator>,
    pin_state: Arc<FakePinState>,
    helper_state: Arc<FakeHelperState>,
    helper: Arc<FakeHelperRunner>,
}

impl FakeInstallHarness {
    fn new() -> Self {
        let context = Arc::new(FakeContextRevalidator::current());
        let pin_state = Arc::new(FakePinState::default());
        let helper_state = Arc::new(FakeHelperState::default());
        let helper = Arc::new(FakeHelperRunner {
            state: helper_state.clone(),
            pin_state: pin_state.clone(),
            context: context.clone(),
            drift_after_run: AtomicBool::new(false),
            after_run: Mutex::new(None),
        });
        Self {
            context,
            pin_state,
            helper_state,
            helper,
        }
    }

    fn dependencies(&self) -> WindowsInstallDependencies {
        WindowsInstallDependencies {
            context_revalidator: self.context.clone(),
            pin_factory: Arc::new(FakePinFactory {
                state: self.pin_state.clone(),
            }),
            helper_runner: self.helper.clone(),
            deadlines: WindowsHelperDeadlines::PRODUCTION,
        }
    }
}

struct FakePackageManager {
    records_by_sid: Mutex<HashMap<String, Vec<WindowsPackageRecord>>>,
    context_is_current: AtomicBool,
    inventory_evidence: Mutex<FakeEvidence>,
    launch_evidence: Mutex<FakeEvidence>,
    launched_aumids: Mutex<Vec<String>>,
    launch_result: Mutex<Result<(), WindowsNativeError>>,
    operations: Mutex<Vec<FakePackageOperation>>,
}

impl FakePackageManager {
    fn with_records(records: Vec<WindowsPackageRecord>) -> Self {
        Self::with_user_records([(USER_SID, records)])
    }

    fn with_user_records(
        records: impl IntoIterator<Item = (&'static str, Vec<WindowsPackageRecord>)>,
    ) -> Self {
        Self {
            records_by_sid: Mutex::new(
                records
                    .into_iter()
                    .map(|(sid, records)| (sid.to_owned(), records))
                    .collect(),
            ),
            context_is_current: AtomicBool::new(true),
            inventory_evidence: Mutex::new(FakeEvidence::Bound),
            launch_evidence: Mutex::new(FakeEvidence::Bound),
            launched_aumids: Mutex::new(Vec::new()),
            launch_result: Mutex::new(Ok(())),
            operations: Mutex::new(Vec::new()),
        }
    }

    fn set_user_records(&self, sid: &str, records: Vec<WindowsPackageRecord>) {
        self.records_by_sid
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .insert(sid.to_owned(), records);
    }

    fn set_context_is_current(&self, value: bool) {
        self.context_is_current.store(value, Ordering::Release);
    }

    fn set_inventory_evidence(&self, evidence: FakeEvidence) {
        *self
            .inventory_evidence
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = evidence;
    }

    fn set_launch_evidence(&self, evidence: FakeEvidence) {
        *self
            .launch_evidence
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = evidence;
    }

    fn set_launch_result(&self, result: Result<(), WindowsNativeError>) {
        *self
            .launch_result
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = result;
    }

    fn operations(&self) -> Vec<FakePackageOperation> {
        self.operations
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
    }
}

impl Default for FakePackageManager {
    fn default() -> Self {
        Self::with_records(Vec::new())
    }
}

impl WindowsPackageManager for FakePackageManager {
    fn packages_for_user(
        &self,
        context: &InteractiveUserContext,
    ) -> Result<WindowsPackageInventory, WindowsNativeError> {
        self.operations
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .push(FakePackageOperation::InventoryMain {
                canonical_sid: context.canonical_sid().to_owned(),
            });
        if !self.context_is_current.load(Ordering::Acquire) {
            return Err(WindowsNativeError::context_mismatch());
        }
        let records = self
            .records_by_sid
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .get(context.canonical_sid())
            .cloned()
            .unwrap_or_default();
        let evidence = self
            .inventory_evidence
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .for_context(context);
        Ok(WindowsPackageInventory::for_test(evidence, records))
    }

    fn launch_aumid(
        &self,
        context: &InteractiveUserContext,
        aumid: &str,
    ) -> Result<WindowsUserOperationReceipt, WindowsNativeError> {
        if !self.context_is_current.load(Ordering::Acquire) {
            return Err(WindowsNativeError::context_mismatch());
        }
        self.launched_aumids
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .push(aumid.to_owned());
        self.operations
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .push(FakePackageOperation::Launch {
                canonical_sid: context.canonical_sid().to_owned(),
                aumid: aumid.to_owned(),
            });
        (*self
            .launch_result
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()))?;
        let evidence = self
            .launch_evidence
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .for_context(context);
        Ok(WindowsUserOperationReceipt::for_test(evidence))
    }
}

fn host(architecture: CpuArchitecture, version: &str) -> WindowsHost {
    WindowsHost::new(architecture, version).unwrap()
}

fn user_context(sid: &str) -> Arc<InteractiveUserContext> {
    Arc::new(InteractiveUserContext::for_test(sid, 1))
}

fn release(architecture: CpuArchitecture, _minimum_os_version: Option<&str>) -> ReleaseDescriptor {
    ReleaseDescriptor::new(
        DesktopPlatform::Windows,
        architecture,
        "1.2.3.4",
        PlatformVersion::parse_windows_msix("1.2.3.4").unwrap(),
        Some(1024),
        match architecture {
            CpuArchitecture::X86_64 => TrustedDownloadEndpoint::WinX64,
            CpuArchitecture::Aarch64 => TrustedDownloadEndpoint::WinArm64,
            _ => panic!("fixture release architecture must be supported"),
        },
    )
    .unwrap()
}

fn record(
    identity_name: &str,
    publisher: &str,
    architecture: CpuArchitecture,
    application_ids: Vec<&str>,
) -> WindowsPackageRecord {
    WindowsPackageRecord::new(
        identity_name,
        publisher,
        FAMILY_NAME,
        PlatformVersion::parse_windows_msix("1.2.3.4").unwrap(),
        architecture,
        Some("Codex".to_owned()),
        application_ids.into_iter().map(str::to_owned).collect(),
    )
}

fn adapter(manager: Arc<dyn WindowsPackageManager>) -> WindowsPlatformAdapter {
    let harness = FakeInstallHarness::new();
    adapter_with_harness(manager, &harness)
}

fn adapter_with_harness(
    manager: Arc<dyn WindowsPackageManager>,
    harness: &FakeInstallHarness,
) -> WindowsPlatformAdapter {
    WindowsPlatformAdapter::new(
        manager,
        user_context(USER_SID),
        host(CpuArchitecture::X86_64, "10.0.22631.0"),
        harness.dependencies(),
    )
}

fn release_for_artifact(bytes: &[u8]) -> ReleaseDescriptor {
    ReleaseDescriptor::new(
        DesktopPlatform::Windows,
        CpuArchitecture::X86_64,
        "1.2.3.4",
        PlatformVersion::parse_windows_msix("1.2.3.4").unwrap(),
        Some(bytes.len() as u64),
        TrustedDownloadEndpoint::WinX64,
    )
    .unwrap()
}

fn downloaded_artifact_for(
    release: &ReleaseDescriptor,
    bytes: &[u8],
) -> (tempfile::TempDir, DownloadedArtifact) {
    let root = tempfile::tempdir().unwrap();
    let directory =
        JobTempDir::create(root.path(), &Uuid::new_v4().hyphenated().to_string()).unwrap();
    fs::write(directory.final_path(ArtifactKind::Msix), bytes).unwrap();
    let artifact = DownloadedArtifact::from_test_file(&directory, release).unwrap();
    (root, artifact)
}

fn verified_msix_artifact() -> (tempfile::TempDir, ReleaseDescriptor, DownloadedArtifact) {
    let root = tempfile::tempdir().unwrap();
    let directory =
        JobTempDir::create(root.path(), &Uuid::new_v4().hyphenated().to_string()).unwrap();
    let path = directory.final_path(ArtifactKind::Msix);
    fs::write(&path, b"opaque msix bytes for local handoff").unwrap();

    let bytes = fs::read(&path).unwrap();
    let release = ReleaseDescriptor::new(
        DesktopPlatform::Windows,
        CpuArchitecture::X86_64,
        "26.721.4979",
        PlatformVersion::parse_windows_msix("26.721.4979.0").unwrap(),
        Some(bytes.len() as u64),
        TrustedDownloadEndpoint::WinX64,
    )
    .unwrap();
    let artifact = DownloadedArtifact::from_test_file(&directory, &release).unwrap();
    (root, release, artifact)
}

mod launch;
