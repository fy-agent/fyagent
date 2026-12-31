//! Windows x64 and ARM64 current-user MSIX adapter.
//!
//! The normal adapter has no install scope, no arbitrary URL/path input, and
//! no elevation capability. It accepts only core-owned `PreparedInstallPackage`
//! evidence, delegates current-user deployment to the installed unelevated
//! helper, then relies on the common service to re-query the registered package.

mod deployment;
#[cfg(target_os = "windows")]
mod helper;
#[cfg(target_os = "windows")]
mod package_bridge;

use std::{path::Path, sync::Arc, time::Duration};

use futures::future::BoxFuture;

use self::deployment::{
    deployment_error, launch_error, verify_context_evidence, WindowsPackageManager,
    WindowsPackageRecord,
};

#[cfg(test)]
use self::deployment::{
    WindowsPackageInventory, WindowsUserContextEvidence, WindowsUserOperationReceipt,
};

#[cfg(test)]
use self::deployment::WindowsNativeError;
#[cfg(target_os = "windows")]
mod runtime;
use super::{
    installed_application_has_operational_shape, CodexDesktopPlatform, PlatformInstallPlan,
    PlatformProgressSink, PreparedInstallPackage, RestartCandidateInspection,
    RestartInstallationScope, RuntimeInspection, TrustedInstallationCandidate,
    TrustedRuntimeInstance, WINDOWS_CODEX_STABLE_IDENTITY,
};
use crate::codex_desktop::{
    download::DownloadedArtifact,
    error::{InstallerError, InstallerErrorCode},
    types::{
        CpuArchitecture, DesktopPlatform, InstalledApplication, InstalledApplicationSummary,
        LaunchTarget, LocalInstallStatus, PlatformVersion, ReleaseDescriptor, UnsupportedReason,
    },
};
use crate::windows_runtime::InteractiveUserContext;

#[cfg(target_os = "windows")]
#[cfg_attr(test, allow(unused_imports))]
pub use deployment::SystemWindowsDiskSpaceProbe;
#[cfg(target_os = "windows")]
pub use deployment::SystemWindowsPackageManager;
#[cfg(target_os = "windows")]
#[cfg_attr(test, allow(unused_imports))]
pub(crate) use helper::{
    run_claude_tool_operation, run_grok_tool_operation, run_verified_agent_exe_installer,
};

trait WindowsVerifiedFilePin: Send {
    fn recheck(&self) -> Result<(), InstallerError>;
    fn identity(&self) -> WindowsPackageFileIdentity;
    fn expected_size(&self) -> u64;
    fn expected_sha256(&self) -> &str;
    fn duplicate_source_file(&self) -> Result<std::fs::File, InstallerError>;
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct WindowsPackageFileIdentity {
    volume_serial: u64,
    file_index: u64,
    size: u64,
}

trait WindowsFilePinFactory: Send + Sync {
    fn open(
        &self,
        package: &PreparedInstallPackage,
    ) -> Result<Box<dyn WindowsVerifiedFilePin>, InstallerError>;
}

trait WindowsUserHelperRunner: Send + Sync {
    fn run(
        &self,
        context: &InteractiveUserContext,
        job_id: &str,
        pin: Box<dyn WindowsVerifiedFilePin>,
        progress: PlatformProgressSink,
        deadlines: WindowsHelperDeadlines,
    ) -> Result<(), InstallerError>;
}

trait WindowsContextRevalidator: Send + Sync {
    fn is_current(&self, context: &InteractiveUserContext) -> bool;
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct WindowsHelperDeadlines {
    connect: Duration,
    operation: Duration,
    terminal_close: Duration,
}

impl WindowsHelperDeadlines {
    const PRODUCTION: Self = Self {
        connect: Duration::from_secs(30),
        operation: Duration::from_secs(10 * 60),
        terminal_close: Duration::from_secs(5),
    };

    const AGENT_EXE_INSTALL: Self = Self {
        connect: Duration::from_secs(30),
        operation: Duration::from_secs(5 * 60),
        terminal_close: Duration::from_secs(5),
    };

    const GROK_TOOL: Self = Self {
        connect: Duration::from_secs(30),
        // Shared by Claude and Grok: allow serial host, destination and
        // version probes around the five-minute npm operation, plus handshake.
        operation: Duration::from_secs(10 * 60),
        terminal_close: Duration::from_secs(5),
    };
}

#[derive(Clone)]
struct WindowsInstallDependencies {
    context_revalidator: Arc<dyn WindowsContextRevalidator>,
    pin_factory: Arc<dyn WindowsFilePinFactory>,
    helper_runner: Arc<dyn WindowsUserHelperRunner>,
    deadlines: WindowsHelperDeadlines,
}

/// Host facts are injected for fake-based tests. Free-space admission covers
/// both the job staging volume and the ProgramData bridge volume discovered
/// from the Windows known-folder API; no system-drive letter is guessed.
#[derive(Debug, Clone)]
pub struct WindowsHost {
    architecture: CpuArchitecture,
}

impl WindowsHost {
    pub fn new(architecture: CpuArchitecture, _os_version: &str) -> Result<Self, InstallerError> {
        Ok(Self { architecture })
    }

    #[cfg(target_os = "windows")]
    pub fn for_current_host() -> Result<Self, InstallerError> {
        let version = windows_version::OsVersion::current();
        let revision = windows_version::revision();
        let version_text = format!(
            "{}.{}.{}.{}",
            version.major, version.minor, version.build, revision
        );
        Self::new(native_host::architecture(), &version_text)
    }

    pub(crate) fn architecture(&self) -> CpuArchitecture {
        self.architecture
    }
}

/// Windows installer adapter with injectable PackageManager facts. The public
/// construction boundary is side-effect-free, so tests never query, deploy,
/// or activate a real system package. The production facade calls
/// `revalidate_interactive_user_context` before and after native operations;
/// this adapter independently verifies every returned context stamp.
pub(crate) struct WindowsPlatformAdapter {
    package_manager: Arc<dyn WindowsPackageManager>,
    user_context: Arc<InteractiveUserContext>,
    host: WindowsHost,
    install_dependencies: WindowsInstallDependencies,
}

impl WindowsPlatformAdapter {
    fn new(
        package_manager: Arc<dyn WindowsPackageManager>,
        user_context: Arc<InteractiveUserContext>,
        host: WindowsHost,
        install_dependencies: WindowsInstallDependencies,
    ) -> Self {
        Self {
            package_manager,
            user_context,
            host,
            install_dependencies,
        }
    }

    #[cfg(target_os = "windows")]
    pub(crate) fn for_current_host(
        user_context: Arc<InteractiveUserContext>,
    ) -> Result<Self, InstallerError> {
        Ok(Self::new(
            Arc::new(SystemWindowsPackageManager),
            user_context,
            WindowsHost::for_current_host()?,
            WindowsInstallDependencies {
                context_revalidator: Arc::new(helper::SystemWindowsContextRevalidator),
                pin_factory: Arc::new(helper::SystemWindowsFilePinFactory),
                helper_runner: Arc::new(helper::SystemWindowsUserHelperRunner),
                deadlines: WindowsHelperDeadlines::PRODUCTION,
            },
        ))
    }

    fn host_support_error(&self) -> Option<InstallerError> {
        match self.host.architecture() {
            CpuArchitecture::X86_64 | CpuArchitecture::Aarch64 => None,
            architecture => Some(
                InstallerError::new(InstallerErrorCode::ArchitectureUnsupported)
                    .with_context("architecture", architecture.as_str())
                    .with_diagnostic_message("Windows V1 supports x64 and ARM64 only"),
            ),
        }
    }
}

impl CodexDesktopPlatform for WindowsPlatformAdapter {
    fn platform(&self) -> Option<DesktopPlatform> {
        Some(DesktopPlatform::Windows)
    }

    fn architecture(&self) -> CpuArchitecture {
        self.host.architecture()
    }

    fn inspect_local(&self) -> BoxFuture<'_, Result<LocalInstallStatus, InstallerError>> {
        let package_manager = self.package_manager.clone();
        let user_context = self.user_context.clone();
        let host = self.host.clone();
        let host_error = self.host_support_error();
        Box::pin(async move {
            if host.architecture() != CpuArchitecture::X86_64
                && host.architecture() != CpuArchitecture::Aarch64
            {
                return Ok(LocalInstallStatus::Unsupported {
                    reason: UnsupportedReason::Architecture,
                });
            }
            if let Some(error) = host_error {
                return Err(error);
            }
            run_blocking(move || inspect_local(package_manager.as_ref(), &user_context, &host))
                .await
        })
    }

    fn inspect_restart_candidates(
        &self,
    ) -> BoxFuture<'_, Result<RestartCandidateInspection, InstallerError>> {
        let package_manager = self.package_manager.clone();
        let user_context = self.user_context.clone();
        let host = self.host.clone();
        let host_error = self.host_support_error();
        Box::pin(async move {
            if host.architecture() != CpuArchitecture::X86_64
                && host.architecture() != CpuArchitecture::Aarch64
            {
                return Ok(RestartCandidateInspection::Unsupported(
                    UnsupportedReason::Architecture,
                ));
            }
            if let Some(error) = host_error {
                return Err(error);
            }
            run_blocking(move || {
                inspect_restart_candidates(package_manager.as_ref(), &user_context, &host)
            })
            .await
        })
    }

    fn preflight<'a>(
        &'a self,
        release: &'a ReleaseDescriptor,
        temp_root: &'a Path,
    ) -> BoxFuture<'a, Result<PlatformInstallPlan, InstallerError>> {
        let host = self.host.clone();
        let release = release.clone();
        let temp_root = temp_root.to_path_buf();
        let host_error = self.host_support_error();
        Box::pin(async move {
            if let Some(error) = host_error {
                return Err(error);
            }
            run_blocking(move || preflight(&host, &release, &temp_root)).await
        })
    }

    fn prepare_install_package<'a>(
        &'a self,
        release: &'a ReleaseDescriptor,
        artifact: &'a DownloadedArtifact,
    ) -> BoxFuture<'a, Result<PreparedInstallPackage, InstallerError>> {
        let host = self.host.clone();
        let release = release.clone();
        let artifact = artifact.clone();
        let host_error = self.host_support_error();
        Box::pin(async move {
            if let Some(error) = host_error {
                return Err(error);
            }
            run_blocking(move || {
                validate_release_for_host(&host, &release)?;
                PreparedInstallPackage::from_prepared_artifact(&release, artifact)
            })
            .await
        })
    }

    fn install_current_user<'a>(
        &'a self,
        package: &'a PreparedInstallPackage,
        progress: PlatformProgressSink,
    ) -> BoxFuture<'a, Result<Option<InstalledApplication>, InstallerError>> {
        let package_manager = self.package_manager.clone();
        let install_dependencies = self.install_dependencies.clone();
        let user_context = self.user_context.clone();
        let host = self.host.clone();
        let package = package.clone();
        let host_error = self.host_support_error();
        Box::pin(async move {
            if let Some(error) = host_error {
                return Err(error);
            }
            run_blocking(move || {
                install_current_user(
                    package_manager.as_ref(),
                    &install_dependencies,
                    &user_context,
                    &host,
                    &package,
                    progress,
                )
            })
            .await
        })
    }

    fn launch<'a>(
        &'a self,
        installed: &'a InstalledApplication,
    ) -> BoxFuture<'a, Result<(), InstallerError>> {
        let package_manager = self.package_manager.clone();
        let user_context = self.user_context.clone();
        let host = self.host.clone();
        let installed = installed.clone();
        let host_error = self.host_support_error();
        Box::pin(async move {
            if let Some(error) = host_error {
                return Err(error);
            }
            run_blocking(move || launch(package_manager.as_ref(), &user_context, &host, &installed))
                .await
        })
    }

    fn inspect_runtime<'a>(
        &'a self,
        installed: &'a InstalledApplication,
    ) -> BoxFuture<'a, Result<RuntimeInspection, InstallerError>> {
        let user_context = self.user_context.clone();
        let installed = installed.clone();
        let host_error = self.host_support_error();
        Box::pin(async move {
            if let Some(error) = host_error {
                return Err(error);
            }
            run_blocking(move || runtime::inspect(&user_context, &installed)).await
        })
    }

    fn force_shutdown<'a>(
        &'a self,
        installed: &'a InstalledApplication,
        instances: &'a [TrustedRuntimeInstance],
    ) -> BoxFuture<'a, Result<(), InstallerError>> {
        let user_context = self.user_context.clone();
        let installed = installed.clone();
        let instances = instances.to_vec();
        let host_error = self.host_support_error();
        Box::pin(async move {
            if let Some(error) = host_error {
                return Err(error);
            }
            run_blocking(move || runtime::force_shutdown(&user_context, &installed, &instances))
                .await
        })
    }

    fn is_runtime_instance_running<'a>(
        &'a self,
        installed: &'a InstalledApplication,
        instances: &'a [TrustedRuntimeInstance],
    ) -> BoxFuture<'a, Result<bool, InstallerError>> {
        let user_context = self.user_context.clone();
        let installed = installed.clone();
        let instances = instances.to_vec();
        let host_error = self.host_support_error();
        Box::pin(async move {
            if let Some(error) = host_error {
                return Err(error);
            }
            run_blocking(move || {
                runtime::is_instance_running(&user_context, &installed, &instances)
            })
            .await
        })
    }
}

fn inspect_local(
    package_manager: &dyn WindowsPackageManager,
    user_context: &InteractiveUserContext,
    host: &WindowsHost,
) -> Result<LocalInstallStatus, InstallerError> {
    let records = inventory_records(package_manager, user_context)?;
    let stable_records = records
        .iter()
        .filter(|record| record.identity_name == WINDOWS_CODEX_STABLE_IDENTITY)
        .collect::<Vec<_>>();
    if stable_records.is_empty() {
        return Ok(LocalInstallStatus::NotInstalled {
            platform: DesktopPlatform::Windows,
            architecture: host.architecture(),
        });
    }

    let applications = stable_records
        .into_iter()
        .map(|record| installed_application_from_record(record, host))
        .collect::<Result<Vec<_>, _>>()?;
    match applications.as_slice() {
        [application] => Ok(LocalInstallStatus::Installed {
            application: application.clone(),
        }),
        _ => Ok(LocalInstallStatus::Ambiguous {
            candidates: applications
                .iter()
                .map(InstalledApplicationSummary::from)
                .collect(),
            error: InstallerError::new(InstallerErrorCode::MultipleInstallations)
                .with_diagnostic_message(
                    "multiple Stable Windows packages prevent a safe update or launch",
                )
                .to_dto(),
        }),
    }
}

/// Produces the one current-user exact PFN-bound installation candidate for
/// the restart planner, or explicit ambiguity when more than one survives.
/// `family_name` is obtained from PackageManager and validated while forming
/// the verified AUMID; display name, executable name, window title, and package
/// path never participate in candidate discovery or ordering.
fn inspect_restart_candidates(
    package_manager: &dyn WindowsPackageManager,
    user_context: &InteractiveUserContext,
    host: &WindowsHost,
) -> Result<RestartCandidateInspection, InstallerError> {
    let records = inventory_records(package_manager, user_context)?;
    let stable_records = records
        .iter()
        .filter(|record| record.identity_name == WINDOWS_CODEX_STABLE_IDENTITY)
        .collect::<Vec<_>>();
    if stable_records.is_empty() {
        return Ok(RestartCandidateInspection::NotInstalled);
    }

    let candidates = stable_records
        .into_iter()
        .map(|record| {
            let application = installed_application_from_record(record, host)?;
            Ok(TrustedInstallationCandidate {
                // The Package Family Name is the exact Windows lifecycle
                // identity. It stays private to the planner/token record and
                // never crosses IPC or appears in ordinary diagnostics.
                stable_key: format!("windows-pfn:{}", record.family_name),
                application,
                scope: RestartInstallationScope::CurrentUser,
            })
        })
        .collect::<Result<Vec<_>, InstallerError>>()?;
    match candidates.as_slice() {
        [candidate] => Ok(RestartCandidateInspection::Trusted(vec![candidate.clone()])),
        _ => Ok(RestartCandidateInspection::AmbiguousInstallations),
    }
}

fn inventory_records(
    package_manager: &dyn WindowsPackageManager,
    user_context: &InteractiveUserContext,
) -> Result<Vec<WindowsPackageRecord>, InstallerError> {
    let inventory = package_manager
        .packages_for_user(user_context)
        .map_err(deployment_error)?;
    verify_context_evidence(user_context, inventory.context_evidence())?;
    Ok(inventory.records().to_vec())
}

fn installed_application_from_record(
    record: &WindowsPackageRecord,
    host: &WindowsHost,
) -> Result<InstalledApplication, InstallerError> {
    if record.identity_name != WINDOWS_CODEX_STABLE_IDENTITY {
        return Err(
            InstallerError::new(InstallerErrorCode::PackageIdentityMismatch)
                .with_diagnostic_message("PackageManager record does not have the Stable identity"),
        );
    }
    if record.architecture != host.architecture() {
        return Err(
            InstallerError::new(InstallerErrorCode::PackageArchitectureMismatch)
                .with_context("architecture", record.architecture.as_str())
                .with_diagnostic_message(
                    "installed Stable package architecture does not match this host",
                ),
        );
    }
    if !matches!(&record.version, PlatformVersion::WindowsMsix { .. }) {
        return Err(InstallerError::new(InstallerErrorCode::PackageParseFailed)
            .with_diagnostic_message("PackageManager returned a non-Windows package version"));
    }
    let application_id = single_application_id(record)?;
    let aumid = verified_aumid(&record.family_name, application_id)?;
    Ok(InstalledApplication {
        stable_identity: WINDOWS_CODEX_STABLE_IDENTITY.to_owned(),
        display_name: record.display_name.clone(),
        display_version: Some(windows_version_text(&record.version)?),
        platform_version: record.version.clone(),
        architecture: record.architecture,
        location: None,
        launch_target: LaunchTarget::WindowsAumid(aumid),
    })
}

fn installed_application_from_dynamic_record(
    record: &WindowsPackageRecord,
) -> Result<InstalledApplication, InstallerError> {
    if record.identity_name.is_empty() || record.publisher.is_empty() {
        return Err(
            InstallerError::new(InstallerErrorCode::InstallationVerifyFailed)
                .with_diagnostic_message("installed package result has no operational identity"),
        );
    }
    if !matches!(&record.version, PlatformVersion::WindowsMsix { .. }) {
        return Err(
            InstallerError::new(InstallerErrorCode::InstallationVerifyFailed)
                .with_diagnostic_message("installed package result has no Windows version"),
        );
    }
    let application_id = single_application_id(record)?;
    let aumid = verified_aumid(&record.family_name, application_id)?;
    Ok(InstalledApplication {
        stable_identity: record.identity_name.clone(),
        display_name: record.display_name.clone(),
        display_version: Some(windows_version_text(&record.version)?),
        platform_version: record.version.clone(),
        architecture: record.architecture,
        location: None,
        launch_target: LaunchTarget::WindowsAumid(aumid),
    })
}

fn preflight(
    host: &WindowsHost,
    release: &ReleaseDescriptor,
    temp_root: &Path,
) -> Result<PlatformInstallPlan, InstallerError> {
    validate_release_for_host(host, release)?;
    if !temp_root.is_dir() {
        return Err(InstallerError::new(InstallerErrorCode::InternalError)
            .with_diagnostic_message("installer temporary root is not an available directory"));
    }
    #[cfg(target_os = "windows")]
    {
        Ok(PlatformInstallPlan::new(vec![
            package_bridge::program_data_bridge_probe_path()?,
        ]))
    }

    #[cfg(target_os = "macos")]
    Ok(PlatformInstallPlan::default())
}

fn install_current_user(
    package_manager: &dyn WindowsPackageManager,
    install_dependencies: &WindowsInstallDependencies,
    user_context: &InteractiveUserContext,
    host: &WindowsHost,
    package: &PreparedInstallPackage,
    progress: PlatformProgressSink,
) -> Result<Option<InstalledApplication>, InstallerError> {
    if package.platform() != DesktopPlatform::Windows
        || package.architecture() != host.architecture()
    {
        return Err(InstallerError::new(InstallerErrorCode::InternalError)
            .with_diagnostic_message(
                "non-Windows prepared package reached the Windows installer",
            ));
    }
    let job_id = package.job_id().ok_or_else(|| {
        InstallerError::new(InstallerErrorCode::InternalError)
            .with_diagnostic_message("prepared Windows package has no canonical job identity")
    })?;
    let parsed_job_id = uuid::Uuid::parse_str(job_id).map_err(|_| {
        InstallerError::new(InstallerErrorCode::InternalError)
            .with_diagnostic_message("prepared Windows package job identity is invalid")
    })?;
    if parsed_job_id.hyphenated().to_string() != job_id {
        return Err(InstallerError::new(InstallerErrorCode::InternalError)
            .with_diagnostic_message("prepared Windows package job identity is not canonical"));
    }

    let context_revalidator = install_dependencies.context_revalidator.as_ref();
    require_current_context(context_revalidator, user_context)?;
    let before_records = inventory_records(package_manager, user_context)?;
    package.revalidate_artifact()?;
    let pin = install_dependencies.pin_factory.open(package)?;
    pin.recheck()?;
    require_current_context(context_revalidator, user_context)?;

    let helper_result = install_dependencies.helper_runner.run(
        user_context,
        job_id,
        pin,
        progress,
        install_dependencies.deadlines,
    );
    require_current_context(context_revalidator, user_context)?;
    helper_result?;

    let records = inventory_records(package_manager, user_context)?;
    require_current_context(context_revalidator, user_context)?;
    let changed_records = records
        .iter()
        .filter(|record| !before_records.contains(record))
        .collect::<Vec<_>>();
    let compatible_stable = records
        .iter()
        .filter(|record| record.identity_name == WINDOWS_CODEX_STABLE_IDENTITY)
        .collect::<Vec<_>>();
    let record = match changed_records.as_slice() {
        [record] => *record,
        [] if compatible_stable.len() == 1 => compatible_stable[0],
        [] => {
            return Err(
                InstallerError::new(InstallerErrorCode::InstallationVerifyFailed)
                    .with_diagnostic_message(
                        "the helper completed without one uniquely discoverable package result for the interactive user",
                    ),
            );
        }
        _ => {
            return Err(
                InstallerError::new(InstallerErrorCode::MultipleInstallations)
                    .with_diagnostic_message(
                        "multiple changed Windows packages prevent post-install result selection",
                    ),
            );
        }
    };
    let installed = installed_application_from_dynamic_record(record)?;
    if !installed_application_has_operational_shape(&installed, package.locked_release())? {
        return Err(
            InstallerError::new(InstallerErrorCode::InstallationVerifyFailed)
                .with_diagnostic_message(
                    "the current-user package does not have a usable post-install platform shape",
                ),
        );
    }
    Ok(Some(installed))
}

fn require_current_context(
    revalidator: &dyn WindowsContextRevalidator,
    context: &InteractiveUserContext,
) -> Result<(), InstallerError> {
    revalidator
        .is_current(context)
        .then_some(())
        .ok_or_else(deployment::interactive_context_error)
}

fn launch(
    package_manager: &dyn WindowsPackageManager,
    user_context: &InteractiveUserContext,
    host: &WindowsHost,
    installed: &InstalledApplication,
) -> Result<(), InstallerError> {
    if installed.stable_identity != WINDOWS_CODEX_STABLE_IDENTITY
        || installed.architecture != host.architecture()
        || !matches!(
            &installed.platform_version,
            PlatformVersion::WindowsMsix { .. }
        )
    {
        return Err(
            InstallerError::new(InstallerErrorCode::LaunchFailed).with_diagnostic_message(
                "launch request does not contain a verified Stable Windows app",
            ),
        );
    }
    let LaunchTarget::WindowsAumid(aumid) = &installed.launch_target else {
        return Err(InstallerError::new(InstallerErrorCode::LaunchFailed)
            .with_diagnostic_message("launch request does not contain a Windows AUMID"));
    };
    if !is_valid_aumid(aumid) {
        return Err(InstallerError::new(InstallerErrorCode::LaunchFailed)
            .with_diagnostic_message("launch request contains an invalid Windows AUMID"));
    }

    // A previously selected application is not itself a launch capability.
    // Re-enumerate the frozen SID/Main inventory immediately before Explorer
    // activation and require the one trusted result to be byte-for-byte the
    // same domain record.
    let records = inventory_records(package_manager, user_context)?;
    let stable_records = records
        .iter()
        .filter(|record| record.identity_name == WINDOWS_CODEX_STABLE_IDENTITY)
        .collect::<Vec<_>>();
    let record = match stable_records.as_slice() {
        [record] => *record,
        [] => {
            return Err(InstallerError::new(InstallerErrorCode::LaunchFailed)
                .with_diagnostic_message(
                    "launch requires one exact Stable package for the interactive user",
                ));
        }
        _ => {
            return Err(
                InstallerError::new(InstallerErrorCode::MultipleInstallations)
                    .with_diagnostic_message(
                        "multiple Stable Windows packages prevent a safe launch",
                    ),
            );
        }
    };
    let current = installed_application_from_record(record, host)?;
    if &current != installed {
        return Err(
            InstallerError::new(InstallerErrorCode::LaunchFailed).with_diagnostic_message(
                "the selected Stable Windows application changed before launch",
            ),
        );
    }

    let receipt = package_manager
        .launch_aumid(user_context, aumid)
        .map_err(launch_error)?;
    verify_context_evidence(user_context, receipt.context_evidence())
}

fn validate_release_for_host(
    host: &WindowsHost,
    release: &ReleaseDescriptor,
) -> Result<(), InstallerError> {
    if release.platform != DesktopPlatform::Windows
        || !matches!(
            &release.platform_version,
            PlatformVersion::WindowsMsix { .. }
        )
    {
        return Err(InstallerError::new(InstallerErrorCode::PlatformUnsupported)
            .with_diagnostic_message("Windows adapter received a non-Windows release"));
    }
    if !matches!(
        release.architecture,
        CpuArchitecture::X86_64 | CpuArchitecture::Aarch64
    ) || release.architecture != host.architecture()
    {
        return Err(
            InstallerError::new(InstallerErrorCode::ArchitectureUnsupported)
                .with_context("architecture", release.architecture.as_str())
                .with_diagnostic_message("Windows release architecture does not match this host"),
        );
    }
    Ok(())
}

fn single_application_id(record: &WindowsPackageRecord) -> Result<&str, InstallerError> {
    let [application_id] = record.application_ids.as_slice() else {
        return Err(InstallerError::new(InstallerErrorCode::PackageParseFailed)
            .with_diagnostic_message(
                "installed Stable package does not have exactly one app entry",
            ));
    };
    if !is_valid_application_id(application_id) {
        return Err(InstallerError::new(InstallerErrorCode::PackageParseFailed)
            .with_diagnostic_message("installed Stable package Application Id is invalid"));
    }
    Ok(application_id)
}

fn verified_aumid(family_name: &str, application_id: &str) -> Result<String, InstallerError> {
    if family_name.is_empty()
        || family_name.len() > 512
        || family_name.contains('!')
        || family_name.bytes().any(|byte| byte.is_ascii_control())
        || !is_valid_application_id(application_id)
    {
        return Err(InstallerError::new(InstallerErrorCode::PackageParseFailed)
            .with_diagnostic_message("installed Stable package cannot form a verified AUMID"));
    }
    Ok(format!("{family_name}!{application_id}"))
}

fn is_valid_application_id(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 256
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'-'))
}

fn is_valid_aumid(value: &str) -> bool {
    let Some((family_name, application_id)) = value.split_once('!') else {
        return false;
    };
    !family_name.is_empty()
        && !family_name.contains('!')
        && family_name.len() <= 512
        && !family_name.bytes().any(|byte| byte.is_ascii_control())
        && is_valid_application_id(application_id)
}

fn windows_version_text(version: &PlatformVersion) -> Result<String, InstallerError> {
    let PlatformVersion::WindowsMsix {
        major,
        minor,
        build,
        revision,
    } = version
    else {
        return Err(InstallerError::new(InstallerErrorCode::PackageParseFailed)
            .with_diagnostic_message("installed package version is not a Windows MSIX version"));
    };
    Ok(format!("{major}.{minor}.{build}.{revision}"))
}

async fn run_blocking<T: Send + 'static>(
    operation: impl FnOnce() -> Result<T, InstallerError> + Send + 'static,
) -> Result<T, InstallerError> {
    tokio::task::spawn_blocking(operation).await.map_err(|_| {
        InstallerError::new(InstallerErrorCode::InternalError)
            .with_diagnostic_message("Windows platform worker stopped unexpectedly")
    })?
}

#[cfg(target_os = "windows")]
mod native_host {
    use windows::Win32::System::SystemInformation::{
        GetNativeSystemInfo, PROCESSOR_ARCHITECTURE_AMD64, PROCESSOR_ARCHITECTURE_ARM64,
        SYSTEM_INFO,
    };

    use crate::codex_desktop::types::CpuArchitecture;

    pub(super) fn architecture() -> CpuArchitecture {
        let mut info = SYSTEM_INFO::default();
        unsafe { GetNativeSystemInfo(&mut info) };
        let native_architecture = unsafe { info.Anonymous.Anonymous.wProcessorArchitecture };
        match native_architecture {
            PROCESSOR_ARCHITECTURE_AMD64 => CpuArchitecture::X86_64,
            PROCESSOR_ARCHITECTURE_ARM64 => CpuArchitecture::Aarch64,
            _ => CpuArchitecture::Unsupported,
        }
    }
}

#[cfg(test)]
mod tests;
