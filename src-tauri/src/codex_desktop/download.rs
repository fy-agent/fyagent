//! 下载器的无副作用安全策略。
//!
//! 真正的 HTTP 与文件系统实现通过可注入 adapter 接入。这里先把不能因
//! adapter 差异而改变的 redirect、重试和诊断规则集中起来，避免 source、
//! downloader 与平台层各自解释 URL。

use std::{
    fmt,
    future::Future,
    io::Write,
    path::{Path, PathBuf},
    pin::Pin,
    time::{Duration, Instant},
};

use bytes::Bytes;
use futures::{Stream, StreamExt};
use sha2::{Digest, Sha256};
use thiserror::Error;
use url::Url;

use super::{
    cancellation::{cancellation_error, race_with_cancellation, Cancellation},
    error::{InstallerError, InstallerErrorCode},
    temp::JobTempDir,
    types::{ProgressPhase, ReleaseDescriptor, TrustedDownloadEndpoint},
    verify::ArtifactKind,
};

pub const MAX_REDIRECTS: usize = 5;
pub const MAX_DOWNLOAD_ATTEMPTS: u8 = 3;
const MAX_ARTIFACT_BYTES: u64 = 8 * 1024 * 1024 * 1024;
const MAX_RETRY_AFTER_SECS: u64 = 30;
const INSTALLER_CONNECT_TIMEOUT: Duration = Duration::from_secs(30);
const INSTALLER_READ_IDLE_TIMEOUT: Duration = Duration::from_secs(60);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TransportErrorKind {
    Other,
    Timeout,
    RedirectRejected,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RetryDisposition {
    Retry,
    DoNotRetry,
}

/// A transport error is deliberately narrower than an installer error. The
/// downloader decides whether it is retryable and maps it to the stable IPC
/// error only after attempts have been exhausted.
#[derive(Debug, Clone, Error, PartialEq, Eq)]
#[error("installer transport error")]
pub struct TransportError {
    retryable: bool,
    kind: TransportErrorKind,
    diagnostic: String,
}

impl TransportError {
    pub fn retryable(diagnostic: impl Into<String>) -> Self {
        Self {
            retryable: true,
            kind: TransportErrorKind::Other,
            diagnostic: diagnostic.into(),
        }
    }

    pub fn timeout(diagnostic: impl Into<String>) -> Self {
        Self {
            retryable: true,
            kind: TransportErrorKind::Timeout,
            diagnostic: diagnostic.into(),
        }
    }

    pub fn non_retryable(diagnostic: impl Into<String>) -> Self {
        Self {
            retryable: false,
            kind: TransportErrorKind::Other,
            diagnostic: diagnostic.into(),
        }
    }

    /// Preserve a local redirect-policy rejection across the narrow transport
    /// boundary so metadata resolution can keep its stable installer error.
    /// It is deliberately non-retryable: retrying cannot make an insecure or
    /// malformed redirect acceptable.
    pub(crate) fn redirect_rejected(diagnostic: impl Into<String>) -> Self {
        Self {
            retryable: false,
            kind: TransportErrorKind::RedirectRejected,
            diagnostic: diagnostic.into(),
        }
    }

    pub fn is_retryable(&self) -> bool {
        self.retryable
    }

    pub fn is_timeout(&self) -> bool {
        self.kind == TransportErrorKind::Timeout
    }

    pub(crate) fn is_redirect_rejected(&self) -> bool {
        self.kind == TransportErrorKind::RedirectRejected
    }

    /// This is for bounded internal diagnostics only. It is never an IPC
    /// message, because a transport implementation may include network text.
    pub(crate) fn diagnostic(&self) -> &str {
        &self.diagnostic
    }
}

pub type BodyStream = Pin<Box<dyn Stream<Item = Result<Bytes, TransportError>> + Send>>;
pub type TransportFuture<'a> =
    Pin<Box<dyn Future<Output = Result<TransportResponse, TransportError>> + Send + 'a>>;

pub struct TransportResponse {
    pub status: u16,
    pub location: Option<String>,
    pub content_length: Option<u64>,
    pub retry_after: Option<String>,
    pub body: BodyStream,
}

/// A client with automatic redirect disabled. Keeping this object-safe makes
/// the service testable without an HTTP server or a production package.
pub trait HttpTransport: Send + Sync {
    fn get(&self, url: Url) -> TransportFuture<'_>;
}

/// Parameters copied from the existing proxy configuration into a fresh,
/// credential-free installer client. The actual global Client is intentionally
/// not accepted here, because it can have automatic redirects or default
/// credential headers that would bypass the installer trust boundary.
pub(crate) struct InstallerHttpClientOptions {
    proxy_url: Option<Url>,
    user_agent: String,
    total_timeout: Option<Duration>,
    use_system_proxy: bool,
}

impl InstallerHttpClientOptions {
    pub(crate) fn for_download(proxy_url: Option<Url>, user_agent: impl Into<String>) -> Self {
        Self {
            proxy_url,
            user_agent: user_agent.into(),
            total_timeout: None,
            use_system_proxy: true,
        }
    }

    pub(crate) fn for_metadata(proxy_url: Option<Url>, user_agent: impl Into<String>) -> Self {
        Self {
            proxy_url,
            user_agent: user_agent.into(),
            total_timeout: Some(Duration::from_secs(30)),
            use_system_proxy: true,
        }
    }

    /// Avoids a known self-referential system proxy while preserving explicit
    /// proxy support for the scoped installer client.
    pub(crate) fn without_system_proxy(mut self) -> Self {
        self.use_system_proxy = false;
        self
    }
}

/// Build the sole production HTTP client shape permitted for installer
/// traffic. It has no injected default headers, disables all automatic content
/// decoding, and leaves redirects to the local manual redirect policy.
pub(crate) fn build_installer_http_client(
    options: InstallerHttpClientOptions,
) -> Result<reqwest::Client, InstallerError> {
    let mut builder = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .connect_timeout(INSTALLER_CONNECT_TIMEOUT)
        .read_timeout(INSTALLER_READ_IDLE_TIMEOUT)
        .no_gzip()
        .no_brotli()
        .no_deflate()
        .user_agent(options.user_agent);
    if let Some(proxy_url) = options.proxy_url {
        let proxy = reqwest::Proxy::all(proxy_url.as_str()).map_err(|_| {
            InstallerError::new(InstallerErrorCode::SourceUnavailable)
                .with_diagnostic_message("installer proxy configuration is invalid")
        })?;
        builder = builder.proxy(proxy);
    }
    if !options.use_system_proxy {
        builder = builder.no_proxy();
    }
    if let Some(timeout) = options.total_timeout {
        builder = builder.timeout(timeout);
    }
    builder.build().map_err(|_| {
        InstallerError::new(InstallerErrorCode::SourceUnavailable)
            .with_diagnostic_message("installer HTTP client could not be created")
    })
}

/// Production adapter backed only by the installer client builder above.
pub struct ReqwestInstallerTransport {
    client: reqwest::Client,
}

impl ReqwestInstallerTransport {
    pub(crate) fn new(options: InstallerHttpClientOptions) -> Result<Self, InstallerError> {
        Ok(Self {
            client: build_installer_http_client(options)?,
        })
    }
}

impl HttpTransport for ReqwestInstallerTransport {
    fn get(&self, url: Url) -> TransportFuture<'_> {
        let client = self.client.clone();
        Box::pin(async move {
            let response = client
                .get(url)
                .header(reqwest::header::ACCEPT_ENCODING, "identity")
                .send()
                .await
                .map_err(transport_error_from_reqwest)?;

            let status = response.status().as_u16();
            let headers = response.headers();
            let location = headers
                .get(reqwest::header::LOCATION)
                .and_then(|value| value.to_str().ok())
                .map(str::to_owned);
            let content_length = response.content_length();
            let retry_after = headers
                .get(reqwest::header::RETRY_AFTER)
                .and_then(|value| value.to_str().ok())
                .map(str::to_owned);
            let body = Box::pin(
                response
                    .bytes_stream()
                    .map(|result| result.map_err(transport_error_from_reqwest)),
            );

            Ok(TransportResponse {
                status,
                location,
                content_length,
                retry_after,
                body,
            })
        })
    }
}

fn transport_error_from_reqwest(error: reqwest::Error) -> TransportError {
    let diagnostic = error.to_string();
    if error.is_timeout() {
        TransportError::timeout(diagnostic)
    } else if error.is_connect() || error.is_request() || error.is_body() {
        TransportError::retryable(diagnostic)
    } else {
        TransportError::non_retryable(diagnostic)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DownloadProgressUpdate {
    pub phase: ProgressPhase,
    pub attempt: u8,
    pub max_attempts: u8,
    pub completed_bytes: u64,
    pub total_bytes: u64,
}

pub trait DownloadProgressSink: Send + Sync {
    fn emit(&self, update: DownloadProgressUpdate);
}

impl<F> DownloadProgressSink for F
where
    F: Fn(DownloadProgressUpdate) + Send + Sync,
{
    fn emit(&self, update: DownloadProgressUpdate) {
        self(update);
    }
}

/// Opaque evidence that one fixed job artifact completed the downloader's
/// integrity checks.
///
/// The cloneable job-directory capability is retained with the final path. On
/// Windows it owns the directory handles used for every relative reopen, so a
/// later parser or pin never starts again from a mutable full path.
#[derive(Clone)]
pub struct DownloadedArtifact {
    path: PathBuf,
    size: u64,
    sha256: String,
    job_directory: JobTempDir,
    job_id: String,
    artifact_kind: ArtifactKind,
}

impl PartialEq for DownloadedArtifact {
    fn eq(&self, other: &Self) -> bool {
        self.path == other.path
            && self.size == other.size
            && self.sha256 == other.sha256
            && self.job_id == other.job_id
            && self.artifact_kind == other.artifact_kind
    }
}

impl Eq for DownloadedArtifact {}

impl fmt::Debug for DownloadedArtifact {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("DownloadedArtifact")
            .field("path", &"<downloaded-artifact>")
            .field("size", &self.size)
            .finish()
    }
}

impl DownloadedArtifact {
    pub(crate) fn path(&self) -> &Path {
        &self.path
    }

    #[cfg_attr(target_os = "macos", allow(dead_code))]
    pub(crate) fn actual_size(&self) -> u64 {
        self.size
    }

    #[cfg_attr(target_os = "macos", allow(dead_code))]
    pub(crate) fn local_sha256(&self) -> &str {
        &self.sha256
    }

    #[cfg_attr(target_os = "macos", allow(dead_code))]
    pub(crate) fn job_id(&self) -> &str {
        &self.job_id
    }

    /// Reopens the fixed file through the retained directory capability and
    /// repeats the path/capability identity gates immediately before
    /// consumption. This does not reread the artifact for SHA-256.
    pub(crate) fn revalidate(&self) -> Result<(), InstallerError> {
        let _file = self.open_for_read()?;
        Ok(())
    }

    #[cfg_attr(target_os = "macos", allow(dead_code))]
    pub(crate) fn open_for_read(&self) -> Result<std::fs::File, InstallerError> {
        if self.job_directory.final_path(self.artifact_kind) != self.path {
            return Err(InstallerError::new(InstallerErrorCode::DownloadFailed)
                .with_platform_error_code("downloaded_file_moved")
                .with_diagnostic_message(
                    "downloaded artifact path no longer matches the retained job capability",
                ));
        }
        self.job_directory
            .open_final_artifact_for_read(self.artifact_kind)
    }

    pub(crate) fn from_completed_download_for_kind(
        job_directory: &JobTempDir,
        artifact_kind: ArtifactKind,
        size: u64,
        sha256: String,
    ) -> Result<Self, InstallerError> {
        let path = job_directory.final_path(artifact_kind);
        job_directory.validate_existing_artifact(&path)?;
        let job_id = job_directory
            .path()
            .file_name()
            .and_then(|value| value.to_str())
            .ok_or_else(|| {
                InstallerError::new(InstallerErrorCode::InternalError)
                    .with_diagnostic_message("installer job directory has no canonical identifier")
            })?;

        Ok(Self {
            path,
            size,
            sha256,
            job_directory: job_directory.clone(),
            job_id: job_id.to_owned(),
            artifact_kind,
        })
    }

    #[cfg(test)]
    pub(crate) fn from_test_file(
        job_directory: &JobTempDir,
        release: &ReleaseDescriptor,
    ) -> Result<Self, InstallerError> {
        let artifact_kind = artifact_kind_for_endpoint(release.download_endpoint)?;
        let path = job_directory.final_path(artifact_kind);
        let size = std::fs::metadata(&path)
            .map_err(|_| {
                InstallerError::new(InstallerErrorCode::InternalError)
                    .with_diagnostic_message("test installer artifact could not be inspected")
            })?
            .len();
        let file = job_directory.open_final_artifact_for_read(artifact_kind)?;
        let sha256 = super::verify::fingerprint_reader(file)?.sha256;
        let artifact =
            Self::from_completed_download_for_kind(job_directory, artifact_kind, size, sha256)?;
        artifact.revalidate()?;
        Ok(artifact)
    }
}

#[derive(Debug)]
struct DownloadAttemptError {
    error: InstallerError,
    retryable: bool,
    retry_after: Option<Duration>,
}

#[derive(Debug)]
pub(crate) enum PersistDownloadError {
    Cancelled,
    Transport(TransportError),
    Installer(InstallerError),
}

impl DownloadAttemptError {
    fn retryable(error: InstallerError, retry_after: Option<Duration>) -> Self {
        Self {
            error,
            retryable: true,
            retry_after,
        }
    }

    fn terminal(error: InstallerError) -> Self {
        Self {
            error,
            retryable: false,
            retry_after: None,
        }
    }
}

/// Download one already-validated descriptor into a job-specific directory.
///
/// The directory comes from the service's UUID-derived temporary root. The
/// remote artifact name is validated by source but is never joined into this
/// path; only fixed local names from ArtifactKind are used.
pub(crate) async fn download_release(
    transport: &dyn HttpTransport,
    release: &ReleaseDescriptor,
    job_directory: &JobTempDir,
    cancellation: &dyn Cancellation,
    progress: &dyn DownloadProgressSink,
) -> Result<DownloadedArtifact, InstallerError> {
    let endpoint = release.download_endpoint;
    let initial_url = Url::parse(endpoint.url()).map_err(|_| {
        InstallerError::new(InstallerErrorCode::InternalError)
            .with_diagnostic_message("built-in download endpoint is invalid")
            .with_endpoint_kind(endpoint.kind())
    })?;
    let artifact_kind = artifact_kind_for_endpoint(endpoint)?;
    let part_path = job_directory.part_path(artifact_kind);
    let final_path = job_directory.final_path(artifact_kind);
    job_directory
        .validate_artifact_path(&part_path)
        .and_then(|_| job_directory.validate_artifact_path(&final_path))
        .and_then(|_| job_directory.ensure_final_artifact_absent(artifact_kind))
        .map_err(|error| error.with_endpoint_kind(endpoint.kind()))?;

    for attempt in 1..=MAX_DOWNLOAD_ATTEMPTS {
        if cancellation.is_cancelled() {
            remove_file_if_exists(job_directory, &part_path);
            return Err(cancelled_error()
                .with_endpoint_kind(endpoint.kind())
                .with_attempt(attempt, MAX_DOWNLOAD_ATTEMPTS));
        }

        progress.emit(DownloadProgressUpdate {
            phase: ProgressPhase::Download,
            attempt,
            max_attempts: MAX_DOWNLOAD_ATTEMPTS,
            completed_bytes: 0,
            total_bytes: release.download_size_hint.unwrap_or(0),
        });

        match download_attempt(
            transport,
            &initial_url,
            release,
            job_directory,
            &part_path,
            cancellation,
            progress,
            attempt,
        )
        .await
        {
            Ok(artifact) => return Ok(artifact),
            Err(attempt_error) if attempt_error.retryable && attempt < MAX_DOWNLOAD_ATTEMPTS => {
                remove_file_if_exists(job_directory, &part_path);
                remove_file_if_exists(job_directory, &final_path);
                let delay = attempt_error
                    .retry_after
                    .unwrap_or_else(|| retry_delay_after(attempt));
                if let Err(error) = sleep_with_cancellation(delay, cancellation).await {
                    remove_file_if_exists(job_directory, &part_path);
                    remove_file_if_exists(job_directory, &final_path);
                    return Err(error
                        .with_endpoint_kind(endpoint.kind())
                        .with_attempt(attempt, MAX_DOWNLOAD_ATTEMPTS));
                }
            }
            Err(attempt_error) => {
                remove_file_if_exists(job_directory, &part_path);
                remove_file_if_exists(job_directory, &final_path);
                return Err(attempt_error
                    .error
                    .with_endpoint_kind(endpoint.kind())
                    .with_attempt(attempt, MAX_DOWNLOAD_ATTEMPTS));
            }
        }
    }

    Err(InstallerError::new(InstallerErrorCode::InternalError)
        .with_diagnostic_message("download retry loop exited unexpectedly")
        .with_endpoint_kind(endpoint.kind()))
}

#[allow(clippy::too_many_arguments)]
async fn download_attempt(
    transport: &dyn HttpTransport,
    initial_url: &Url,
    release: &ReleaseDescriptor,
    job_directory: &JobTempDir,
    part_path: &Path,
    cancellation: &dyn Cancellation,
    progress: &dyn DownloadProgressSink,
    attempt: u8,
) -> Result<DownloadedArtifact, DownloadAttemptError> {
    let artifact_kind = artifact_kind_for_endpoint(release.download_endpoint)
        .map_err(DownloadAttemptError::terminal)?;
    if cancellation.is_cancelled() {
        return Err(DownloadAttemptError::terminal(cancelled_error()));
    }
    job_directory
        .validate_artifact_path(part_path)
        .map_err(DownloadAttemptError::terminal)?;
    let output = prepare_transport_download(job_directory, artifact_kind)
        .map_err(DownloadAttemptError::terminal)?;

    let response = match get_with_redirects(transport, initial_url.clone(), cancellation).await {
        Ok(response) => response,
        Err(RedirectRequestError::Cancelled) => {
            return Err(DownloadAttemptError::terminal(cancelled_error()));
        }
        Err(RedirectRequestError::Redirect(_)) => {
            return Err(DownloadAttemptError::terminal(
                InstallerError::new(InstallerErrorCode::RedirectRejected)
                    .with_diagnostic_message("download redirect did not meet the installer policy"),
            ));
        }
        Err(RedirectRequestError::Transport(error)) => {
            return Err(transport_attempt_error(error));
        }
    };

    if !(200..=299).contains(&response.status) {
        let retry_after = bounded_retry_after(response.retry_after.as_deref());
        let error = InstallerError::new(InstallerErrorCode::DownloadFailed)
            .with_http_status(response.status)
            .with_diagnostic_message("download endpoint returned a non-success response");
        return match retry_disposition_for_status(response.status) {
            RetryDisposition::Retry => Err(DownloadAttemptError::retryable(error, retry_after)),
            RetryDisposition::DoNotRetry => Err(DownloadAttemptError::terminal(error)),
        };
    }

    persist_transport_response(
        response,
        output,
        job_directory,
        artifact_kind,
        MAX_ARTIFACT_BYTES,
        cancellation,
        progress,
        attempt,
        MAX_DOWNLOAD_ATTEMPTS,
        release.download_size_hint,
    )
    .await
    .map_err(|error| match error {
        PersistDownloadError::Cancelled => DownloadAttemptError::terminal(cancelled_error()),
        PersistDownloadError::Transport(error) => transport_attempt_error(error),
        PersistDownloadError::Installer(error) => DownloadAttemptError::terminal(error),
    })
}

pub(crate) fn prepare_transport_download(
    job_directory: &JobTempDir,
    artifact_kind: ArtifactKind,
) -> Result<std::fs::File, InstallerError> {
    let part_path = job_directory.part_path(artifact_kind);
    let final_path = job_directory.final_path(artifact_kind);
    job_directory
        .validate_artifact_path(&part_path)
        .and_then(|_| job_directory.validate_artifact_path(&final_path))
        .and_then(|_| job_directory.ensure_final_artifact_absent(artifact_kind))?;
    job_directory.create_part_file(artifact_kind).map_err(|_| {
        InstallerError::new(InstallerErrorCode::DownloadFailed)
            .with_diagnostic_message("installer partial file could not be created")
    })
}

#[allow(clippy::too_many_arguments)]
pub(crate) async fn persist_transport_response(
    response: TransportResponse,
    mut output: std::fs::File,
    job_directory: &JobTempDir,
    artifact_kind: ArtifactKind,
    max_artifact_bytes: u64,
    cancellation: &dyn Cancellation,
    progress: &dyn DownloadProgressSink,
    attempt: u8,
    max_attempts: u8,
    size_hint: Option<u64>,
) -> Result<DownloadedArtifact, PersistDownloadError> {
    if cancellation.is_cancelled() {
        return Err(PersistDownloadError::Cancelled);
    }
    if max_artifact_bytes == 0 {
        return Err(PersistDownloadError::Installer(
            InstallerError::new(InstallerErrorCode::InternalError)
                .with_diagnostic_message("installer artifact limit was invalid"),
        ));
    }
    let part_path = job_directory.part_path(artifact_kind);
    let final_path = job_directory.final_path(artifact_kind);
    job_directory
        .validate_artifact_path(&part_path)
        .and_then(|_| job_directory.validate_artifact_path(&final_path))
        .map_err(PersistDownloadError::Installer)?;

    let progress_total = response.content_length.or(size_hint).unwrap_or(0);
    let mut body = response.body;
    let mut completed_bytes = 0_u64;
    let mut hasher = Sha256::new();
    let mut last_progress_emit = Instant::now();
    let mut last_progress_bytes = 0_u64;

    loop {
        let chunk = match race_with_cancellation(body.next(), cancellation).await {
            Ok(Some(chunk)) => chunk,
            Ok(None) => break,
            Err(_) => return Err(PersistDownloadError::Cancelled),
        };
        let chunk = chunk.map_err(PersistDownloadError::Transport)?;
        completed_bytes = completed_bytes
            .checked_add(chunk.len() as u64)
            .ok_or_else(|| {
                PersistDownloadError::Installer(
                    InstallerError::new(InstallerErrorCode::DownloadFailed)
                        .with_diagnostic_message("download exceeded supported size range"),
                )
            })?;
        if completed_bytes > max_artifact_bytes {
            return Err(PersistDownloadError::Installer(
                InstallerError::new(InstallerErrorCode::DownloadFailed)
                    .with_diagnostic_message("download exceeded the installer safety limit"),
            ));
        }

        output.write_all(&chunk).map_err(|error| {
            PersistDownloadError::Installer(super::error::artifact_io_error(
                &error,
                "installer partial file could not be written",
            ))
        })?;
        hasher.update(&chunk);

        let now = Instant::now();
        if progress_total > 0 && completed_bytes == progress_total
            || completed_bytes.saturating_sub(last_progress_bytes) >= 1024 * 1024
            || now.duration_since(last_progress_emit) >= Duration::from_millis(100)
        {
            progress.emit(DownloadProgressUpdate {
                phase: ProgressPhase::Download,
                attempt,
                max_attempts,
                completed_bytes,
                total_bytes: progress_total,
            });
            last_progress_emit = now;
            last_progress_bytes = completed_bytes;
        }
    }

    if cancellation.is_cancelled() {
        return Err(PersistDownloadError::Cancelled);
    }
    if completed_bytes == 0 {
        return Err(PersistDownloadError::Installer(
            InstallerError::new(InstallerErrorCode::DownloadFailed)
                .with_diagnostic_message("download endpoint returned an empty artifact"),
        ));
    }

    output.flush().map_err(|error| {
        PersistDownloadError::Installer(super::error::artifact_io_error(
            &error,
            "installer partial file could not be flushed",
        ))
    })?;
    output.sync_all().map_err(|error| {
        PersistDownloadError::Installer(super::error::artifact_io_error(
            &error,
            "installer partial file could not be synchronized",
        ))
    })?;
    job_directory
        .validate_artifact_path(&part_path)
        .and_then(|_| job_directory.validate_artifact_path(&final_path))
        .map_err(PersistDownloadError::Installer)?;
    job_directory
        .finalize_part_file(artifact_kind, output)
        .map_err(finalize_download_installer_error)
        .map_err(PersistDownloadError::Installer)?;

    if cancellation.is_cancelled() {
        return Err(PersistDownloadError::Cancelled);
    }
    // Streaming SHA-256 is the local identity for PackageBridge hash-while-copy.
    // Installers must not reread the finished artifact to compare SHA-256.
    let sha256 = format!("{:x}", hasher.finalize());
    DownloadedArtifact::from_completed_download_for_kind(
        job_directory,
        artifact_kind,
        completed_bytes,
        sha256,
    )
    .map_err(PersistDownloadError::Installer)
}

#[cfg(test)]
fn finalize_download_error(source: InstallerError) -> DownloadAttemptError {
    DownloadAttemptError::terminal(finalize_download_installer_error(source))
}

fn finalize_download_installer_error(source: InstallerError) -> InstallerError {
    let platform_error_code = source.to_dto().details.platform_error_code;
    let mut error = InstallerError::new(InstallerErrorCode::DownloadFailed)
        .with_diagnostic_message("installer partial file could not be finalized");
    if let Some(platform_error_code) = platform_error_code {
        error = error.with_platform_error_code(platform_error_code);
    }
    error
}

fn artifact_kind_for_endpoint(
    endpoint: TrustedDownloadEndpoint,
) -> Result<ArtifactKind, InstallerError> {
    match endpoint {
        TrustedDownloadEndpoint::WinX64 | TrustedDownloadEndpoint::WinArm64 => {
            Ok(ArtifactKind::Msix)
        }
        TrustedDownloadEndpoint::MacArm64 => Ok(ArtifactKind::Dmg),
        TrustedDownloadEndpoint::Manifest => {
            Err(InstallerError::new(InstallerErrorCode::InternalError)
                .with_diagnostic_message("metadata endpoint cannot download an installer artifact"))
        }
    }
}

fn transport_attempt_error(error: TransportError) -> DownloadAttemptError {
    let code = if error.is_timeout() {
        InstallerErrorCode::DownloadTimeout
    } else {
        InstallerErrorCode::DownloadFailed
    };
    let installer_error = InstallerError::new(code).with_diagnostic_message(error.diagnostic());
    if error.is_retryable() {
        DownloadAttemptError::retryable(installer_error, None)
    } else {
        DownloadAttemptError::terminal(installer_error)
    }
}

fn retry_delay_after(failed_attempt: u8) -> Duration {
    match failed_attempt {
        1 => Duration::from_secs(1),
        _ => Duration::from_secs(3),
    }
}

async fn sleep_with_cancellation(
    delay: Duration,
    cancellation: &dyn Cancellation,
) -> Result<(), InstallerError> {
    match race_with_cancellation(tokio::time::sleep(delay), cancellation).await {
        Ok(()) => Ok(()),
        Err(_) => Err(cancelled_error()),
    }
}

fn remove_file_if_exists(job_directory: &JobTempDir, path: &Path) {
    let _ = job_directory.remove_artifact_if_present(path);
}

fn cancelled_error() -> InstallerError {
    cancellation_error()
}

#[derive(Debug, Error)]
pub enum RedirectRequestError {
    #[error("installer request was cancelled")]
    Cancelled,
    #[error(transparent)]
    Redirect(#[from] RedirectPolicyError),
    #[error("installer transport request failed")]
    Transport(TransportError),
}

/// Request an endpoint with the only redirect behavior permitted to the
/// installer. The returned body remains unread so a caller can stream it to a
/// job-local `.part` file and account for every byte.
pub async fn get_with_redirects(
    transport: &dyn HttpTransport,
    initial: Url,
    cancellation: &dyn Cancellation,
) -> Result<TransportResponse, RedirectRequestError> {
    validate_initial_endpoint(&initial)?;

    let mut current = initial;
    let mut followed_redirects = 0;

    loop {
        let response = race_with_cancellation(transport.get(current.clone()), cancellation)
            .await
            .map_err(|_| RedirectRequestError::Cancelled)?
            .map_err(RedirectRequestError::Transport)?;

        if !(300..=399).contains(&response.status) {
            return Ok(response);
        }

        let location = response
            .location
            .clone()
            .ok_or(RedirectPolicyError::InvalidLocation)?;
        drop(response);

        current = resolve_redirect(&current, &location, followed_redirects)?;
        followed_redirects += 1;
    }
}

#[derive(Debug, Error, PartialEq, Eq)]
pub enum RedirectPolicyError {
    #[error("redirect count exceeds the installer policy")]
    TooManyRedirects,
    #[error("redirect URL must use HTTPS")]
    InsecureScheme,
    #[error("redirect URL must not include user information")]
    UserInfo,
    #[error("redirect URL is invalid")]
    InvalidLocation,
}

/// Validate the initial fixed endpoint before an HTTP adapter sees it.
pub fn validate_initial_endpoint(url: &Url) -> Result<(), RedirectPolicyError> {
    validate_https_url(url)
}

/// Resolve one redirect without carrying any ambient request state.
///
/// The caller owns the count of already-followed redirects. Five redirects are
/// allowed; a sixth location is rejected before it can become a request.
pub fn resolve_redirect(
    current: &Url,
    location: &str,
    followed_redirects: usize,
) -> Result<Url, RedirectPolicyError> {
    if followed_redirects >= MAX_REDIRECTS {
        return Err(RedirectPolicyError::TooManyRedirects);
    }

    let next = current
        .join(location)
        .map_err(|_| RedirectPolicyError::InvalidLocation)?;
    validate_https_url(&next)?;
    Ok(next)
}

/// Return a URL representation that is safe to place in installer diagnostics.
/// Query, fragment and user information are deliberately omitted.
pub fn diagnostic_url(url: &Url) -> String {
    let host = url.host_str().unwrap_or("?");
    let port = url
        .port()
        .map(|value| format!(":{value}"))
        .unwrap_or_default();
    format!("{}://{host}{port}{}", url.scheme(), url.path())
}

/// Retry only network/transient HTTP categories. Integrity, policy and caller
/// cancellation failures must never be retried by the downloader.
pub fn retry_disposition_for_status(status: u16) -> RetryDisposition {
    match status {
        408 | 429 | 500..=599 => RetryDisposition::Retry,
        _ => RetryDisposition::DoNotRetry,
    }
}

/// Honor a server retry hint only when it is a small, positive delta-seconds
/// value. HTTP-date parsing would make tests clock-dependent and is not needed
/// for the bounded installer retry contract.
pub fn bounded_retry_after(value: Option<&str>) -> Option<Duration> {
    let seconds = value?.trim().parse::<u64>().ok()?;
    (seconds > 0 && seconds <= MAX_RETRY_AFTER_SECS).then(|| Duration::from_secs(seconds))
}

fn validate_https_url(url: &Url) -> Result<(), RedirectPolicyError> {
    if url.scheme() != "https" || url.host_str().is_none() {
        return Err(RedirectPolicyError::InsecureScheme);
    }

    if !url.username().is_empty() || url.password().is_some() {
        return Err(RedirectPolicyError::UserInfo);
    }

    Ok(())
}

#[cfg(test)]
mod tests;
