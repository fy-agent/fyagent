#![cfg(test)]
use super::*;
use futures::{future, stream};
use std::collections::VecDeque;
use std::sync::{
    atomic::{AtomicBool, AtomicUsize, Ordering as AtomicOrdering},
    Arc, Mutex,
};
use uuid::Uuid;

struct FakeTransport {
    responses: Mutex<VecDeque<TransportResponse>>,
    request_count: AtomicUsize,
}

impl FakeTransport {
    fn new(responses: impl IntoIterator<Item = TransportResponse>) -> Self {
        Self {
            responses: Mutex::new(responses.into_iter().collect()),
            request_count: AtomicUsize::new(0),
        }
    }

    fn request_count(&self) -> usize {
        self.request_count.load(AtomicOrdering::SeqCst)
    }
}

impl HttpTransport for FakeTransport {
    fn get(&self, _url: Url) -> TransportFuture<'_> {
        self.request_count.fetch_add(1, AtomicOrdering::SeqCst);
        let response = self
            .responses
            .lock()
            .unwrap()
            .pop_front()
            .ok_or_else(|| TransportError::non_retryable("unexpected request"));
        Box::pin(async move { response })
    }
}

struct PendingTransport;

impl HttpTransport for PendingTransport {
    fn get(&self, _url: Url) -> TransportFuture<'_> {
        Box::pin(future::pending())
    }
}

fn response(status: u16, location: Option<&str>) -> TransportResponse {
    TransportResponse {
        status,
        location: location.map(str::to_owned),
        content_length: None,
        retry_after: None,
        body: Box::pin(stream::empty()),
    }
}

fn body_response<I>(status: u16, content_length: Option<u64>, chunks: I) -> TransportResponse
where
    I: IntoIterator<Item = Result<Bytes, TransportError>>,
    I::IntoIter: Send + 'static,
{
    TransportResponse {
        status,
        location: None,
        content_length,
        retry_after: None,
        body: Box::pin(stream::iter(chunks)),
    }
}

fn fixture_release(expected_bytes: &[u8]) -> ReleaseDescriptor {
    ReleaseDescriptor::new(
        super::super::types::DesktopPlatform::Windows,
        super::super::types::CpuArchitecture::X86_64,
        "1.2.3.4",
        super::super::types::PlatformVersion::parse_windows_msix("1.2.3.4").unwrap(),
        Some(expected_bytes.len() as u64),
        TrustedDownloadEndpoint::WinX64,
    )
    .unwrap()
}

fn assert_no_artifact_files(directory: &Path) {
    assert!(!directory.join("installer.msix.part").exists());
    assert!(!directory.join("installer.msix").exists());
    assert!(!directory.join("installer.dmg.part").exists());
    assert!(!directory.join("installer.dmg").exists());
}

fn test_job_directory(root: &tempfile::TempDir) -> JobTempDir {
    JobTempDir::create(root.path(), &Uuid::new_v4().hyphenated().to_string()).unwrap()
}

struct SharedCancellation(Arc<AtomicBool>);

impl Cancellation for SharedCancellation {
    fn is_cancelled(&self) -> bool {
        self.0.load(AtomicOrdering::Acquire)
    }
}

#[test]
fn allows_at_most_five_https_redirects() {
    let mut current = Url::parse("https://mirror.example.test/latest/win-x64").unwrap();

    for followed in 0..MAX_REDIRECTS {
        current = resolve_redirect(&current, "/redirect", followed).unwrap();
    }

    assert_eq!(
        resolve_redirect(&current, "/sixth", MAX_REDIRECTS),
        Err(RedirectPolicyError::TooManyRedirects)
    );
}

#[test]
fn resolves_relative_location_but_rejects_insecure_or_userinfo_targets() {
    let current = Url::parse("https://mirror.example.test/latest/win-x64").unwrap();

    assert_eq!(
        resolve_redirect(&current, "../artifact", 0)
            .unwrap()
            .as_str(),
        "https://mirror.example.test/artifact"
    );
    assert_eq!(
        resolve_redirect(&current, "http://cdn.example.test/package", 0),
        Err(RedirectPolicyError::InsecureScheme)
    );
    assert_eq!(
        resolve_redirect(&current, "https://token@cdn.example.test/package", 0),
        Err(RedirectPolicyError::UserInfo)
    );
}

#[test]
fn diagnostics_never_include_query_fragment_or_userinfo() {
    let url =
        Url::parse("https://secret@cdn.example.test:8443/file?token=hidden#fragment").unwrap();

    assert_eq!(diagnostic_url(&url), "https://cdn.example.test:8443/file");
}

#[test]
fn finalize_failure_preserves_the_platform_error_code() {
    let source = InstallerError::new(InstallerErrorCode::InternalError)
        .with_platform_error_code("NTSTATUS 0xC000000D");

    let failure = finalize_download_error(source);
    let dto = failure.error.to_dto();

    assert_eq!(dto.code, InstallerErrorCode::DownloadFailed);
    assert_eq!(
        dto.details.platform_error_code.as_deref(),
        Some("NTSTATUS 0xC000000D")
    );
}

#[test]
fn only_transient_statuses_are_retried() {
    assert_eq!(retry_disposition_for_status(408), RetryDisposition::Retry);
    assert_eq!(retry_disposition_for_status(429), RetryDisposition::Retry);
    assert_eq!(retry_disposition_for_status(503), RetryDisposition::Retry);
    assert_eq!(
        retry_disposition_for_status(404),
        RetryDisposition::DoNotRetry
    );
    assert_eq!(
        retry_disposition_for_status(400),
        RetryDisposition::DoNotRetry
    );
}

#[test]
fn bounds_retry_after_to_keep_the_job_responsive() {
    assert_eq!(bounded_retry_after(Some("2")), Some(Duration::from_secs(2)));
    assert_eq!(bounded_retry_after(Some("0")), None);
    assert_eq!(bounded_retry_after(Some("31")), None);
    assert_eq!(bounded_retry_after(Some("invalid")), None);
}

#[tokio::test]
async fn follows_five_redirects_and_returns_the_terminal_response() {
    let transport = FakeTransport::new([
        response(302, Some("/one")),
        response(302, Some("/two")),
        response(302, Some("/three")),
        response(302, Some("/four")),
        response(302, Some("/five")),
        response(200, None),
    ]);
    let cancellation = super::super::cancellation::NeverCancelled;

    let terminal = get_with_redirects(
        &transport,
        Url::parse("https://mirror.example.test/latest/win-x64").unwrap(),
        &cancellation,
    )
    .await
    .unwrap();

    assert_eq!(terminal.status, 200);
}

#[tokio::test]
async fn rejects_a_sixth_redirect_or_missing_location() {
    let transport = FakeTransport::new([
        response(302, Some("/one")),
        response(302, Some("/two")),
        response(302, Some("/three")),
        response(302, Some("/four")),
        response(302, Some("/five")),
        response(302, Some("/six")),
    ]);
    let cancellation = super::super::cancellation::NeverCancelled;

    assert!(matches!(
        get_with_redirects(
            &transport,
            Url::parse("https://mirror.example.test/latest/win-x64").unwrap(),
            &cancellation,
        )
        .await,
        Err(RedirectRequestError::Redirect(
            RedirectPolicyError::TooManyRedirects
        ))
    ));

    let missing = FakeTransport::new([response(302, None)]);
    assert!(matches!(
        get_with_redirects(
            &missing,
            Url::parse("https://mirror.example.test/latest/win-x64").unwrap(),
            &cancellation,
        )
        .await,
        Err(RedirectRequestError::Redirect(
            RedirectPolicyError::InvalidLocation
        ))
    ));
}

#[test]
fn timeout_transport_errors_keep_the_timeout_code_and_are_retryable() {
    let error = transport_attempt_error(TransportError::timeout("read timed out"));

    assert!(error.retryable);
    assert_eq!(error.error.code(), InstallerErrorCode::DownloadTimeout);
}

#[test]
fn production_transport_is_only_constructed_from_the_clean_builder() {
    let download_client = build_installer_http_client(InstallerHttpClientOptions::for_download(
        None,
        "fyagent-test",
    ));
    let metadata_client = build_installer_http_client(InstallerHttpClientOptions::for_metadata(
        None,
        "fyagent-test",
    ));

    assert!(download_client.is_ok());
    assert!(metadata_client.is_ok());
    assert!(
        ReqwestInstallerTransport::new(InstallerHttpClientOptions::for_download(
            None,
            "fyagent-test"
        ))
        .is_ok()
    );
}

#[tokio::test]
async fn partial_file_create_failure_stops_before_the_transport_request() {
    let expected_bytes = b"validated installer bytes";
    let release = fixture_release(expected_bytes);
    let transport = FakeTransport::new([body_response(
        200,
        Some(expected_bytes.len() as u64),
        [Ok(Bytes::from_static(expected_bytes))],
    )]);
    let directory = tempfile::tempdir().unwrap();
    let job_directory = test_job_directory(&directory);
    let part_path = job_directory.part_path(ArtifactKind::Msix);
    let injected_create_failure = AtomicBool::new(false);
    let progress = |_| {
        if !injected_create_failure.swap(true, AtomicOrdering::SeqCst) {
            std::fs::create_dir(&part_path).unwrap();
        }
    };

    let error = download_release(
        &transport,
        &release,
        &job_directory,
        &AtomicBool::new(false),
        &progress,
    )
    .await
    .unwrap_err();

    assert_eq!(error.code(), InstallerErrorCode::DownloadFailed);
    assert_eq!(error.to_dto().details.attempt, Some(1));
    assert_eq!(transport.request_count(), 0);
    assert!(part_path.is_dir());
}

#[tokio::test]
async fn downloads_to_a_fixed_local_name_and_emits_bounded_progress() {
    let expected_bytes = b"validated installer bytes";
    let release = fixture_release(expected_bytes);
    let transport = FakeTransport::new([body_response(
        200,
        Some(expected_bytes.len() as u64),
        [
            Ok(Bytes::from_static(b"validated ")),
            Ok(Bytes::from_static(b"installer bytes")),
        ],
    )]);
    let directory = tempfile::tempdir().unwrap();
    let job_directory = test_job_directory(&directory);
    let cancellation = AtomicBool::new(false);
    let updates = Mutex::new(Vec::new());
    let progress = |update| updates.lock().unwrap().push(update);

    let artifact = download_release(
        &transport,
        &release,
        &job_directory,
        &cancellation,
        &progress,
    )
    .await
    .unwrap();

    assert_eq!(artifact.path(), job_directory.path().join("installer.msix"));
    assert_eq!(artifact.size, expected_bytes.len() as u64);
    assert_eq!(std::fs::read(artifact.path()).unwrap(), expected_bytes);
    assert!(!job_directory.path().join("installer.msix.part").exists());
    assert_eq!(transport.request_count(), 1);
    let updates = updates.lock().unwrap();
    assert_eq!(updates.first().unwrap().completed_bytes, 0);
    assert_eq!(
        updates.last().unwrap().completed_bytes,
        expected_bytes.len() as u64
    );
    assert!(updates.iter().all(|update| {
        update.total_bytes == expected_bytes.len() as u64
            && update.completed_bytes <= expected_bytes.len() as u64
    }));
    assert!(updates
        .iter()
        .all(|update| update.phase == ProgressPhase::Download));
}

#[tokio::test]
async fn revalidation_reopens_the_fixed_job_artifact_without_a_sha256_reread() {
    let trusted_bytes = b"trusted";
    let release = fixture_release(trusted_bytes);
    let transport = FakeTransport::new([body_response(
        200,
        Some(trusted_bytes.len() as u64),
        [Ok(Bytes::from_static(trusted_bytes))],
    )]);
    let root = tempfile::tempdir().unwrap();
    let job_directory = test_job_directory(&root);
    let cancellation = AtomicBool::new(false);
    let artifact = download_release(&transport, &release, &job_directory, &cancellation, &|_| {})
        .await
        .unwrap();

    std::fs::write(artifact.path(), b"mutated").unwrap();
    artifact
        .revalidate()
        .expect("same-path content drift is not a package-hash admission gate");
}

#[tokio::test]
async fn retries_transient_stream_and_http_failures_then_restarts_from_zero() {
    let expected_bytes = b"second attempt is complete";
    let release = fixture_release(expected_bytes);
    let mut retryable_http_failure = response(503, None);
    retryable_http_failure.retry_after = Some("1".to_owned());
    let mut transient_stream_failure = body_response(
        200,
        None,
        [
            Ok(Bytes::from_static(b"stale-prefix")),
            Err(TransportError::retryable("connection reset")),
        ],
    );
    transient_stream_failure.retry_after = Some("1".to_owned());
    let transport = FakeTransport::new([
        transient_stream_failure,
        retryable_http_failure,
        body_response(
            200,
            Some(expected_bytes.len() as u64),
            [Ok(Bytes::from_static(b"second attempt is complete"))],
        ),
    ]);
    let directory = tempfile::tempdir().unwrap();
    let job_directory = test_job_directory(&directory);
    let cancellation = AtomicBool::new(false);
    let updates = Mutex::new(Vec::new());
    let progress = |update| updates.lock().unwrap().push(update);

    let artifact = download_release(
        &transport,
        &release,
        &job_directory,
        &cancellation,
        &progress,
    )
    .await
    .unwrap();

    assert_eq!(artifact.size, expected_bytes.len() as u64);
    assert_eq!(transport.request_count(), MAX_DOWNLOAD_ATTEMPTS as usize);
    assert_eq!(
        updates
            .lock()
            .unwrap()
            .iter()
            .filter(|update| update.completed_bytes == 0)
            .map(|update| update.attempt)
            .collect::<Vec<_>>(),
        vec![1, 2, 3]
    );
    assert!(!job_directory.path().join("installer.msix.part").exists());
}

#[tokio::test]
async fn content_length_is_only_a_progress_hint() {
    let release = fixture_release(b"expected");
    let transport = FakeTransport::new([body_response(
        200,
        Some(999),
        [Ok(Bytes::from_static(b"expected"))],
    )]);
    let directory = tempfile::tempdir().unwrap();
    let job_directory = test_job_directory(&directory);
    let cancellation = AtomicBool::new(false);
    let progress = |_| {};

    let artifact = download_release(
        &transport,
        &release,
        &job_directory,
        &cancellation,
        &progress,
    )
    .await
    .unwrap();

    assert_eq!(artifact.actual_size(), b"expected".len() as u64);
    assert_eq!(transport.request_count(), 1);
    assert_eq!(std::fs::read(artifact.path()).unwrap(), b"expected");
}

#[tokio::test]
async fn remote_checksum_drift_does_not_block_the_download() {
    let release = fixture_release(b"good");
    let transport = FakeTransport::new([body_response(
        200,
        Some(4),
        [Ok(Bytes::from_static(b"evil"))],
    )]);
    let directory = tempfile::tempdir().unwrap();
    let job_directory = test_job_directory(&directory);
    let cancellation = AtomicBool::new(false);
    let progress = |_| {};

    let artifact = download_release(
        &transport,
        &release,
        &job_directory,
        &cancellation,
        &progress,
    )
    .await
    .unwrap();

    assert_eq!(std::fs::read(artifact.path()).unwrap(), b"evil");
    assert_eq!(transport.request_count(), 1);
}

#[tokio::test]
async fn metadata_size_drift_does_not_block_nonempty_bounded_bodies() {
    for body in [Bytes::from_static(b"abc"), Bytes::from_static(b"abcdefg")] {
        let release = fixture_release(b"abcdef");
        let transport = FakeTransport::new([body_response(200, None, [Ok(body)])]);
        let directory = tempfile::tempdir().unwrap();
        let job_directory = test_job_directory(&directory);
        let cancellation = AtomicBool::new(false);
        let progress = |_| {};

        let artifact = download_release(
            &transport,
            &release,
            &job_directory,
            &cancellation,
            &progress,
        )
        .await
        .unwrap();

        assert!(artifact.actual_size() > 0);
        assert_eq!(transport.request_count(), 1);
    }
}

#[tokio::test]
async fn empty_and_absolutely_oversized_artifacts_remain_rejected() {
    for response in [
        body_response(200, Some(0), std::iter::empty()),
        body_response(200, Some(MAX_ARTIFACT_BYTES + 1), std::iter::empty()),
    ] {
        let release = fixture_release(b"hint only");
        let transport = FakeTransport::new([response]);
        let directory = tempfile::tempdir().unwrap();
        let job_directory = test_job_directory(&directory);
        let error = download_release(
            &transport,
            &release,
            &job_directory,
            &AtomicBool::new(false),
            &|_| {},
        )
        .await
        .unwrap_err();

        assert_eq!(error.code(), InstallerErrorCode::DownloadFailed);
        assert_no_artifact_files(job_directory.path());
    }
}

#[tokio::test]
async fn cancellation_during_a_stream_removes_the_partial_file_and_never_retries() {
    let release = fixture_release(b"ab");
    let cancelled = Arc::new(AtomicBool::new(false));
    let cancellation = SharedCancellation(Arc::clone(&cancelled));
    let cancellation_for_stream = Arc::clone(&cancelled);
    let body = stream::iter([Ok(Bytes::from_static(b"a")), Ok(Bytes::from_static(b"b"))])
        .enumerate()
        .map(move |(index, chunk)| {
            if index == 1 {
                cancellation_for_stream.store(true, AtomicOrdering::Release);
            }
            chunk
        });
    let transport = FakeTransport::new([TransportResponse {
        status: 200,
        location: None,
        content_length: Some(2),
        retry_after: None,
        body: Box::pin(body),
    }]);
    let directory = tempfile::tempdir().unwrap();
    let job_directory = test_job_directory(&directory);
    let progress = |_| {};

    let error = download_release(
        &transport,
        &release,
        &job_directory,
        &cancellation,
        &progress,
    )
    .await
    .unwrap_err();

    assert_eq!(error.code(), InstallerErrorCode::DownloadCancelled);
    assert_eq!(transport.request_count(), 1);
    assert_no_artifact_files(job_directory.path());
}

#[tokio::test]
async fn cancellation_aborts_a_pending_request_and_cleans_the_reserved_partial_file() {
    let release = fixture_release(b"ab");
    let directory = tempfile::tempdir().unwrap();
    let job_directory = test_job_directory(&directory);
    let cancellation = Arc::new(AtomicBool::new(false));
    let cancellation_for_task = Arc::clone(&cancellation);
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(10)).await;
        cancellation_for_task.store(true, AtomicOrdering::Release);
    });
    let progress = |_| {};

    let error = download_release(
        &PendingTransport,
        &release,
        &job_directory,
        cancellation.as_ref(),
        &progress,
    )
    .await
    .unwrap_err();

    assert_eq!(error.code(), InstallerErrorCode::DownloadCancelled);
    assert_no_artifact_files(job_directory.path());
}

#[tokio::test]
async fn cancellation_aborts_a_pending_body_and_cleans_the_reserved_partial_file() {
    let release = fixture_release(b"ab");
    let transport = FakeTransport::new([TransportResponse {
        status: 200,
        location: None,
        content_length: Some(2),
        retry_after: None,
        body: Box::pin(stream::pending()),
    }]);
    let directory = tempfile::tempdir().unwrap();
    let job_directory = test_job_directory(&directory);
    let cancellation = Arc::new(AtomicBool::new(false));
    let cancellation_for_task = Arc::clone(&cancellation);
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(10)).await;
        cancellation_for_task.store(true, AtomicOrdering::Release);
    });

    let error = download_release(
        &transport,
        &release,
        &job_directory,
        cancellation.as_ref(),
        &|_| {},
    )
    .await
    .unwrap_err();

    assert_eq!(error.code(), InstallerErrorCode::DownloadCancelled);
    assert_eq!(transport.request_count(), 1);
    assert_no_artifact_files(job_directory.path());
}
