use super::*;
use axum::{
    extract::State,
    http::{HeaderMap, Response},
    routing::get,
    Router,
};
use std::sync::{
    atomic::{AtomicUsize, Ordering},
    Arc,
};

fn fixture() -> serde_json::Value {
    let assets:Vec<_>=[("macOS.dmg","macos","universal"),("Windows-x64-setup.exe","windows","x64"),("Windows-arm64-setup.exe","windows","arm64")]
        .into_iter()
        .map(|(suffix,platform,architecture)| {
            let name=format!("FyAgent-1.2.3-{suffix}");
            serde_json::json!({"name":name,"platform":platform,"architecture":architecture,"sizeBytes":3,
                "sha256":"a".repeat(64),"url":format!("https://github.com/fy-agent/fyagent/releases/download/v1.2.3/{name}")})
        })
        .collect();
    serde_json::json!({
        "schema":"fyagent-download-manifest/v3","product":"FyAgent","version":"1.2.3","tag":"v1.2.3",
        "publishedAt":"2026-01-01T00:00:00.000Z","assets":assets
    })
}

#[test]
fn manifest_prefers_official_with_only_the_selected_fallback() {
    for (mode, fallback) in [
        (UpdateSourceMode::Auto, Some(UpdateChannel::GhProxy)),
        (UpdateSourceMode::Custom, Some(UpdateChannel::CustomMirror)),
        (UpdateSourceMode::Official, None),
    ] {
        let sources = manifest_sources(mode, Some("https://mirror.example.com")).unwrap();
        assert_eq!(sources[0], (UpdateChannel::GithubOfficial, OFFICIAL.into()));
        assert_eq!(sources.len(), 1 + usize::from(fallback.is_some()));
        assert_eq!(sources.get(1).map(|(channel, _)| *channel), fallback);
    }
}

#[tokio::test]
async fn custom_manifest_falls_back_only_when_official_is_unavailable() {
    for unavailable in [false, true] {
        let sources =
            manifest_sources(UpdateSourceMode::Custom, Some("https://mirror.example.com")).unwrap();
        let mut attempted = Vec::new();
        let result = check_sources(sources, |channel, _| {
            attempted.push(channel);
            std::future::ready(Err(
                if channel == UpdateChannel::GithubOfficial && unavailable {
                    ManifestError::Unavailable("unavailable".into())
                } else {
                    ManifestError::Invalid("invalid".into())
                },
            ))
        })
        .await;
        assert_eq!(result.err().as_deref(), Some("invalid"));
        let mut expected = vec![UpdateChannel::GithubOfficial];
        if unavailable {
            expected.push(UpdateChannel::CustomMirror);
        }
        assert_eq!(attempted, expected);
    }
}

#[test]
fn release_contract_admits_exact_target_and_rejects_corrupt_assets() {
    let value = fixture();
    let manifest: Manifest = serde_json::from_value(value.clone()).unwrap();
    for (os, arch) in [
        ("windows", "x64"),
        ("windows", "arm64"),
        ("macos", "universal"),
    ] {
        let asset = manifest.select(os, arch).unwrap();
        assert_eq!(asset.platform, os);
        assert_eq!(asset.architecture, arch);
    }
    assert!(manifest.select("macos", "arm64").is_err());
    for (pointer, invalid) in [
        ("/schema", "legacy".into()),
        ("/product", "other".into()),
        ("/version", "1..0".into()),
        ("/tag", "../v1.2.3".into()),
        ("/assets/0/sizeBytes", 0.into()),
        ("/assets/0/sha256", "A".repeat(64).into()),
        (
            "/assets/0/url",
            "https://github.com.evil.example/pkg".into(),
        ),
        ("/assets/0/name", "../../package".into()),
    ] {
        let mut v = value.clone();
        *v.pointer_mut(pointer).unwrap() = invalid;
        let m: Manifest = serde_json::from_value(v).unwrap();
        assert!(m.select("windows", "x64").is_err(), "{pointer}");
    }
}

#[tokio::test]
async fn conditional_request_304_uses_persisted_manifest_and_notes() {
    type Counts = Arc<[AtomicUsize; 2]>;
    async fn manifest(State(counts): State<Counts>, headers: HeaderMap) -> Response<String> {
        let count = counts[0].fetch_add(1, Ordering::Relaxed);
        if count > 0 {
            assert_eq!(headers[header::IF_NONE_MATCH], "\"v1\"");
            assert_eq!(
                headers[header::IF_MODIFIED_SINCE],
                "Mon, 01 Jun 2026 12:00:00 GMT"
            );
            return Response::builder().status(304).body(String::new()).unwrap();
        }
        Response::builder()
            .header(header::ETAG, "\"v1\"")
            .header(header::LAST_MODIFIED, "Mon, 01 Jun 2026 12:00:00 GMT")
            .body(fixture().to_string())
            .unwrap()
    }
    let counts: Counts = Arc::new(Default::default());
    let app = Router::new()
        .route("/manifest", get(manifest))
        .route(
            "/manifest/notes/v1.2.3",
            get(|State(s): State<Counts>| async move {
                s[1].fetch_add(1, Ordering::Relaxed);
                axum::Json(serde_json::json!({"body":"Added A\u{202e}\u{0000}\nB"}))
            }),
        )
        .with_state(counts.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/manifest", listener.local_addr().unwrap());
    let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let temp = tempfile::tempdir().unwrap();
    let cache = Cache::new(temp.path().canonicalize().unwrap());
    let fresh = check_test(&cache, &url, "macos", "universal")
        .await
        .unwrap();
    assert!(!fresh.not_modified);
    assert_eq!(fresh.notes.as_deref(), Some("Added A\nB"));
    cache.write_etag(&fresh.cache).unwrap();
    let hit = check_test(&cache, &url, "macos", "universal")
        .await
        .unwrap();
    assert!(hit.not_modified);
    assert_eq!(hit.asset.name, fresh.asset.name);
    assert_eq!(hit.notes, fresh.notes);
    assert_eq!(counts[0].load(Ordering::Relaxed), 2);
    assert_eq!(counts[1].load(Ordering::Relaxed), 1);
    server.abort();
}

#[tokio::test]
async fn manifest_http_failure_and_unconditional_304_are_errors() {
    let app = Router::new()
        .route(
            "/offline",
            get(|| async { StatusCode::INTERNAL_SERVER_ERROR }),
        )
        .route("/unchanged", get(|| async { StatusCode::NOT_MODIFIED }));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let temp = tempfile::tempdir().unwrap();
    let cache = Cache::new(temp.path().canonicalize().unwrap());
    for (path, expected) in [("offline", "500"), ("unchanged", "304")] {
        let error = check_test(&cache, &format!("{base}/{path}"), "windows", "x64")
            .await
            .err()
            .unwrap();
        assert!(error.contains(expected), "{error}");
    }
    server.abort();
}
