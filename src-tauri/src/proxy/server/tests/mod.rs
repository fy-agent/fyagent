#![cfg(test)]
use super::*;

use crate::provider::{Provider, ProviderMeta};

use crate::AppError;

use axum::http::{header, HeaderMap, StatusCode};

use serde_json::{json, Value};

use tokio::sync::Mutex;

async fn lan_test_request(
    proxy: &ProxyServer,
    path: &str,
    peer: &str,
    auth: Option<(&str, &str)>,
) -> axum::http::StatusCode {
    let mut request =
        axum::http::Request::builder()
            .uri(path)
            .extension(axum::extract::ConnectInfo(
                peer.parse::<SocketAddr>().unwrap(),
            ));
    if let Some((name, value)) = auth {
        request = request.header(name, value);
    }
    let request = request.body(axum::body::Body::empty()).unwrap();
    let mut app = proxy.build_router(32);
    use tower::Service;
    app.call(request).await.unwrap().status()
}

struct AuthTestLogger(std::sync::Mutex<Option<(std::thread::ThreadId, Vec<String>)>>);

static AUTH_TEST_LOGGER: AuthTestLogger = AuthTestLogger(std::sync::Mutex::new(None));

static INIT_LOGGER: std::sync::Once = std::sync::Once::new();

impl log::Log for AuthTestLogger {
    fn enabled(&self, _: &log::Metadata<'_>) -> bool {
        true
    }
    fn log(&self, record: &log::Record<'_>) {
        if let Some((thread, records)) = self.0.lock().unwrap().as_mut() {
            if *thread == std::thread::current().id() {
                records.push(record.args().to_string());
            }
        }
    }
    fn flush(&self) {}
}

#[derive(Debug)]
struct CapturedRequest {
    path_and_query: String,
    authorization: Option<String>,
    body: Value,
}

mod codex;
mod codex_cases;
mod lan;
mod lan_cases;
