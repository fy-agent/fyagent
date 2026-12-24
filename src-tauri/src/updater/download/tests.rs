use super::*;
use axum::{extract::State, http::HeaderMap, routing::get, Router};
use sha2::{Digest, Sha256};
use std::{
    io::Read,
    path::Path,
    sync::{
        atomic::{AtomicUsize, Ordering},
        Arc,
    },
};

struct Signer(bool);
impl CodeSignatureVerifier for Signer {
    fn verify(&self, _path: &Path, version: &str) -> Result<(), String> {
        (self.0 && version == "1.2.3")
            .then_some(())
            .ok_or_else(|| "签名不匹配".into())
    }
}

fn asset() -> Asset {
    Asset {
        name: "FyAgent-1.2.3-macOS.dmg".into(),
        platform: "macos".into(),
        architecture: "universal".into(),
        size_bytes: 4,
        sha256: format!("{:x}", Sha256::digest(b"good")),
        url: String::new(),
    }
}

use axum::http::Response;
fn reply(status: u16, data: &str) -> Response<String> {
    Response::builder()
        .status(status)
        .body(data.into())
        .unwrap()
}
async fn server(app: Router) -> (String, tokio::task::JoinHandle<()>) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    (
        url,
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() }),
    )
}

#[tokio::test]
async fn complete_part_verifies_before_connecting_to_any_source() {
    let temp = tempfile::tempdir().unwrap();
    let cache = Cache::new(temp.path().canonicalize().unwrap());
    let pkg = asset();
    cache
        .open_part(&format!("{}.part", pkg.name), false)
        .unwrap()
        .write_all(b"good")
        .unwrap();
    let source = UpdateChannel::GithubOfficial;
    let result = run(
        &cache,
        Target {
            asset: &pkg,
            version: "1.2.3",
        },
        vec![(source, "invalid URL".into())],
        &CancellationToken::new(),
        Arc::new(Signer(true)),
        |_| {},
        None,
    )
    .await;
    assert_eq!(result.unwrap(), source);
}

#[tokio::test]
async fn corrupt_complete_part_restarts_at_zero_on_the_first_source() {
    let requests = Arc::new(AtomicUsize::new(0));
    let app = Router::new()
        .route(
            "/",
            get(
                |State(n): State<Arc<AtomicUsize>>, headers: HeaderMap| async move {
                    assert!(!headers.contains_key(header::RANGE));
                    n.fetch_add(1, Ordering::Relaxed);
                    "good"
                },
            ),
        )
        .with_state(requests.clone());
    let (url, server) = server(app).await;
    let temp = tempfile::tempdir().unwrap();
    let cache = Cache::new(temp.path().canonicalize().unwrap());
    let pkg = asset();
    cache
        .open_part(&format!("{}.part", pkg.name), false)
        .unwrap()
        .write_all(b"evil")
        .unwrap();
    download_test(
        &cache,
        Target {
            asset: &pkg,
            version: "1.2.3",
        },
        &url,
        &CancellationToken::new(),
        Arc::new(Signer(true)),
        |_| {},
    )
    .await
    .unwrap();
    assert_eq!(requests.load(Ordering::Relaxed), 1);
    server.abort();
}

#[tokio::test]
async fn mirror_bad_gateway_bad_size_hash_or_signature_falls_back_and_reports_real_channel() {
    struct FirstSignatureFails(AtomicUsize);
    impl CodeSignatureVerifier for FirstSignatureFails {
        fn verify(&self, _: &Path, version: &str) -> Result<(), String> {
            assert_eq!(version, "1.2.3");
            if self.0.fetch_add(1, Ordering::Relaxed) == 0 {
                Err("签名不符".into())
            } else {
                Ok(())
            }
        }
    }
    let app = Router::new()
        .route("/bad-gateway", get(|| async { reply(502, "") }))
        .route(
            "/timeout",
            get(|| async { std::future::pending::<String>().await }),
        )
        .route("/bad-size", get(|| async { "longer" }))
        .route("/bad-hash", get(|| async { "evil" }))
        .route("/good", get(|| async { "good" }));
    let (base, server) = server(app).await;
    let pkg = asset();
    let client = Client::builder()
        .no_proxy()
        .read_timeout(Duration::from_millis(500))
        .build()
        .unwrap();
    for first in ["timeout", "bad-gateway", "bad-size", "bad-hash", "good"] {
        let temp = tempfile::tempdir().unwrap();
        let cache = Cache::new(temp.path().canonicalize().unwrap());
        let one_failure = Arc::new(FirstSignatureFails(AtomicUsize::new(0)));
        let signer: Arc<dyn CodeSignatureVerifier> = if first == "good" {
            one_failure
        } else {
            Arc::new(Signer(true))
        };
        let sources = vec![
            (UpdateChannel::GhProxy, format!("{base}/{first}")),
            (UpdateChannel::GithubOfficial, format!("{base}/good")),
        ];
        let result = run(
            &cache,
            Target {
                asset: &pkg,
                version: "1.2.3",
            },
            sources,
            &CancellationToken::new(),
            signer,
            |_| {},
            Some(&client),
        )
        .await
        .unwrap();
        assert!(matches!(result, UpdateChannel::GithubOfficial), "{first}");
        let mut data = Vec::new();
        cache
            .open_download(&format!("{}.part", pkg.name))
            .unwrap()
            .read_to_end(&mut data)
            .unwrap();
        assert_eq!(data, b"good");
    }
    server.abort();
}

#[tokio::test]
async fn all_sources_rejected_leave_no_bad_installer() {
    let app = Router::new().route("/", get(|| async { "good" }));
    let (url, server) = server(app).await;
    let temp = tempfile::tempdir().unwrap();
    let cache = Cache::new(temp.path().canonicalize().unwrap());
    let pkg = asset();
    let sources = vec![
        (UpdateChannel::GhProxy, url.clone()),
        (UpdateChannel::GithubOfficial, url),
    ];
    let client = Client::builder().no_proxy().build().unwrap();
    let result = run(
        &cache,
        Target {
            asset: &pkg,
            version: "1.2.3",
        },
        sources,
        &CancellationToken::new(),
        Arc::new(Signer(false)),
        |_| {},
        Some(&client),
    )
    .await;
    assert!(matches!(result, Err((UpdaterErrorStage::Verify, _))));
    assert!(!cache.info().unwrap().has_partial_download);
    server.abort();
}

#[tokio::test]
async fn range_resumes_206_restarts_200_and_retries_416_once() {
    let counter = Arc::new(AtomicUsize::new(0));
    let app = Router::new()
        .route(
            "/206",
            get(|headers: HeaderMap| async move {
                assert_eq!(headers[header::RANGE], "bytes=2-");
                Response::builder()
                    .status(206)
                    .header(header::CONTENT_RANGE, "bytes 2-3/4")
                    .body(String::from("od"))
                    .unwrap()
            }),
        )
        .route("/200", get(|| async { reply(200, "good") }))
        .route(
            "/416",
            get(
                |State(n): State<Arc<AtomicUsize>>, headers: HeaderMap| async move {
                    if n.fetch_add(1, Ordering::Relaxed) == 0 {
                        assert_eq!(headers[header::RANGE], "bytes=2-");
                        reply(416, "")
                    } else {
                        assert!(!headers.contains_key(header::RANGE));
                        reply(200, "good")
                    }
                },
            ),
        )
        .with_state(counter.clone());
    let (base, server) = server(app).await;
    let client = Client::builder().no_proxy().build().unwrap();
    for code in [206, 200, 416] {
        let temp = tempfile::tempdir().unwrap();
        let cache = Cache::new(temp.path().canonicalize().unwrap());
        let pkg = asset();
        let part = format!("{}.part", pkg.name);
        cache
            .open_part(&part, false)
            .unwrap()
            .write_all(b"go")
            .unwrap();
        let sources = vec![(UpdateChannel::GithubOfficial, format!("{base}/{code}"))];
        run(
            &cache,
            Target {
                asset: &pkg,
                version: "1.2.3",
            },
            sources,
            &CancellationToken::new(),
            Arc::new(Signer(true)),
            |_| {},
            Some(&client),
        )
        .await
        .unwrap();
    }
    assert_eq!(counter.load(Ordering::Relaxed), 2);
    server.abort();
}

#[tokio::test]
async fn cancel_during_stalled_response_keeps_partial() {
    let entered = Arc::new(tokio::sync::Notify::new());
    let app = Router::new()
        .route(
            "/",
            get(
                |State(signal): State<Arc<tokio::sync::Notify>>| async move {
                    signal.notify_one();
                    std::future::pending::<String>().await
                },
            ),
        )
        .with_state(entered.clone());
    let (url, server) = server(app).await;
    let temp = tempfile::tempdir().unwrap();
    let cache = Cache::new(temp.path().canonicalize().unwrap());
    let pkg = asset();
    let part = format!("{}.part", pkg.name);
    cache
        .open_part(&part, false)
        .unwrap()
        .write_all(b"go")
        .unwrap();
    let token = CancellationToken::new();
    let client = Client::builder().no_proxy().build().unwrap();
    let download = run(
        &cache,
        Target {
            asset: &pkg,
            version: "1.2.3",
        },
        vec![(UpdateChannel::GithubOfficial, url)],
        &token,
        Arc::new(Signer(true)),
        |_| {},
        Some(&client),
    );
    let cancel = async {
        entered.notified().await;
        token.cancel()
    };
    let (result, _) = tokio::join!(download, cancel);
    assert!(result.is_err());
    let mut data = String::new();
    cache
        .open_download(&part)
        .unwrap()
        .read_to_string(&mut data)
        .unwrap();
    assert_eq!(data, "go");
    server.abort();
}

#[tokio::test]
async fn pre_transfer_cache_error_stops_without_requesting_any_source() {
    let first_hits = Arc::new(AtomicUsize::new(0));
    let second_hits = Arc::new(AtomicUsize::new(0));
    let first = first_hits.clone();
    let second = second_hits.clone();
    let app = Router::new()
        .route(
            "/first",
            get(move || {
                let first = first.clone();
                async move {
                    first.fetch_add(1, Ordering::Relaxed);
                    "good"
                }
            }),
        )
        .route(
            "/second",
            get(move || {
                let second = second.clone();
                async move {
                    second.fetch_add(1, Ordering::Relaxed);
                    "good"
                }
            }),
        );
    let (base, server) = server(app).await;
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    let cache = Cache::new(root.clone());
    let pkg = asset();
    let part = format!("{}.part", pkg.name);
    std::fs::create_dir_all(root.join("updater").join("downloads").join(&part)).unwrap();
    let client = Client::builder().no_proxy().build().unwrap();
    let result = run(
        &cache,
        Target {
            asset: &pkg,
            version: "1.2.3",
        },
        vec![
            (UpdateChannel::GhProxy, format!("{base}/first")),
            (UpdateChannel::GithubOfficial, format!("{base}/second")),
        ],
        &CancellationToken::new(),
        Arc::new(Signer(true)),
        |_| {},
        Some(&client),
    )
    .await;
    assert!(matches!(result, Err((UpdaterErrorStage::Cache, _))));
    assert_eq!(first_hits.load(Ordering::Relaxed), 0);
    assert_eq!(second_hits.load(Ordering::Relaxed), 0);
    server.abort();
}

#[tokio::test]
async fn open_part_failure_after_response_stops_without_falling_back() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    let cache = Cache::new(root.clone());
    let pkg = asset();
    let part = format!("{}.part", pkg.name);
    let part_path = root.join("updater").join("downloads").join(&part);
    cache.open_part(&part, false).unwrap();

    let first_hits = Arc::new(AtomicUsize::new(0));
    let second_hits = Arc::new(AtomicUsize::new(0));
    let first = first_hits.clone();
    let second = second_hits.clone();
    let target = part_path.clone();
    let app = Router::new()
        .route(
            "/first",
            get(move || {
                let first = first.clone();
                let target = target.clone();
                async move {
                    first.fetch_add(1, Ordering::Relaxed);
                    std::fs::remove_file(&target).unwrap();
                    std::fs::create_dir(&target).unwrap();
                    "good"
                }
            }),
        )
        .route(
            "/second",
            get(move || {
                let second = second.clone();
                async move {
                    second.fetch_add(1, Ordering::Relaxed);
                    "good"
                }
            }),
        );
    let (base, server) = server(app).await;
    let client = Client::builder().no_proxy().build().unwrap();
    let result = run(
        &cache,
        Target {
            asset: &pkg,
            version: "1.2.3",
        },
        vec![
            (UpdateChannel::GhProxy, format!("{base}/first")),
            (UpdateChannel::GithubOfficial, format!("{base}/second")),
        ],
        &CancellationToken::new(),
        Arc::new(Signer(true)),
        |_| {},
        Some(&client),
    )
    .await;
    assert!(matches!(result, Err((UpdaterErrorStage::Cache, _))));
    assert_eq!(first_hits.load(Ordering::Relaxed), 1);
    assert_eq!(second_hits.load(Ordering::Relaxed), 0);
    assert!(part_path.is_dir());
    server.abort();
}

#[tokio::test]
async fn part_size_drift_during_resume_stops_without_falling_back_or_deleting_part() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    let cache = Cache::new(root.clone());
    let pkg = asset();
    let part = format!("{}.part", pkg.name);
    let part_path = root.join("updater").join("downloads").join(&part);
    cache
        .open_part(&part, false)
        .unwrap()
        .write_all(b"go")
        .unwrap();

    let first_hits = Arc::new(AtomicUsize::new(0));
    let second_hits = Arc::new(AtomicUsize::new(0));
    let first = first_hits.clone();
    let second = second_hits.clone();
    let target = part_path.clone();
    let app = Router::new()
        .route(
            "/first",
            get(move |headers: HeaderMap| {
                let first = first.clone();
                let target = target.clone();
                async move {
                    assert_eq!(headers[header::RANGE], "bytes=2-");
                    first.fetch_add(1, Ordering::Relaxed);
                    std::fs::OpenOptions::new()
                        .append(true)
                        .open(&target)
                        .unwrap()
                        .write_all(b"x")
                        .unwrap();
                    Response::builder()
                        .status(206)
                        .header(header::CONTENT_RANGE, "bytes 2-3/4")
                        .body(String::from("od"))
                        .unwrap()
                }
            }),
        )
        .route(
            "/second",
            get(move || {
                let second = second.clone();
                async move {
                    second.fetch_add(1, Ordering::Relaxed);
                    "good"
                }
            }),
        );
    let (base, server) = server(app).await;
    let client = Client::builder().no_proxy().build().unwrap();
    let result = run(
        &cache,
        Target {
            asset: &pkg,
            version: "1.2.3",
        },
        vec![
            (UpdateChannel::GhProxy, format!("{base}/first")),
            (UpdateChannel::GithubOfficial, format!("{base}/second")),
        ],
        &CancellationToken::new(),
        Arc::new(Signer(true)),
        |_| {},
        Some(&client),
    )
    .await;
    assert!(matches!(result, Err((UpdaterErrorStage::Cache, _))));
    assert_eq!(first_hits.load(Ordering::Relaxed), 1);
    assert_eq!(second_hits.load(Ordering::Relaxed), 0);
    assert_eq!(std::fs::read(&part_path).unwrap(), b"gox");
    server.abort();
}

#[test]
fn write_chunk_io_error_maps_to_cache_stage() {
    struct FailingWriter;
    impl Write for FailingWriter {
        fn write(&mut self, _: &[u8]) -> std::io::Result<usize> {
            Err(std::io::Error::new(
                std::io::ErrorKind::StorageFull,
                "disk full",
            ))
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    let err = write_chunk(&mut FailingWriter, b"data").unwrap_err();
    assert_eq!(err.0, UpdaterErrorStage::Cache);
    assert!(err.1.contains("disk full"));
}
