//! One-shot MCP catalogue for host-approved loopback or pinned HTTPS endpoints.
//! No process launch, editor environment, auth headers or tool calls.
use crate::app_config::McpServer;
use serde::Serialize;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, HashSet},
    future::Future,
    io,
    net::SocketAddr,
    time::Duration,
};
use tokio::io::{AsyncRead, AsyncWrite};

mod https;
#[cfg(test)]
mod tests;
mod wire;

pub(super) const ESTIMATOR_VERSION: &str = "mcp-utf8-byte-upper-v1";
const VERSION: &str = "2025-11-25";
const DEADLINE: Duration = Duration::from_secs(8);
const BODY_LIMIT: usize = 64 * 1024;
const TOTAL_LIMIT: usize = 256 * 1024;
const PAGE_LIMIT: usize = 32;
const TOOL_LIMIT: usize = 512;
const CURSOR_LIMIT: usize = 1024;

#[derive(Debug, Clone, Copy, Serialize, serde::Deserialize, Eq, PartialEq)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub(crate) enum UnknownReason {
    ApprovalRequired,
    ApprovalChanged,
    UnsupportedSource,
    Unavailable,
    Timeout,
    LimitExceeded,
    InvalidResponse,
    RepeatedCursor,
}
use UnknownReason::*;
type Result<T> = std::result::Result<T, UnknownReason>;

#[derive(Debug, Clone, Copy, Serialize, Eq, PartialEq)]
#[serde(rename_all = "snake_case")]
pub(crate) enum SourceKind {
    Stdio,
    Http,
    Sse,
    Unknown,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Preflight {
    pub(crate) source_kind: SourceKind,
    pub(crate) supports_catalog: bool,
    pub(crate) source_digest: String,
    pub(crate) unknown_reason: Option<UnknownReason>,
}

/// Native evidence. Never accept a renderer-supplied report for budgeting or grants.
#[derive(Debug, Clone, Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct ProbeReport {
    pub(crate) target_id: String,
    pub(crate) source_digest: String,
    pub(crate) tool_names_digest: Option<String>,
    pub(crate) tool_count: Option<u32>,
    pub(crate) pagination_complete: bool,
    pub(crate) schema_digest: Option<String>,
    pub(crate) estimated_tokens: Option<u32>,
    pub(crate) schema_bytes: Option<u32>,
    pub(crate) estimator_version: String,
    pub(crate) verified_at: i64,
    pub(crate) unknown_reason: Option<UnknownReason>,
}

/// Native-only probe output. Only the report may cross the renderer boundary.
pub(crate) struct Observation {
    pub report: ProbeReport,
    pub captured: Option<Captured>,
}

pub(crate) struct Captured {
    pub version: String,
    pub tools: Vec<Value>,
}

struct Catalog {
    captured: Captured,
    count: u32,
    names_digest: String,
    digest: String,
    bytes: u32,
}

impl Observation {
    fn from_result(server: &McpServer, result: Result<Catalog>) -> Self {
        let catalog = result.as_ref().ok();
        let report = ProbeReport {
            target_id: server.id.clone(),
            source_digest: source_digest(server),
            tool_names_digest: catalog.map(|c| c.names_digest.clone()),
            tool_count: catalog.map(|c| c.count),
            pagination_complete: catalog.is_some(),
            schema_digest: catalog.map(|c| c.digest.clone()),
            // Conservative byte-token upper bound, not a particular model's tokenizer.
            // An empty catalogue contributes no tool descriptions to the prompt.
            estimated_tokens: catalog.map(|c| if c.count == 0 { 0 } else { c.bytes }),
            schema_bytes: catalog.map(|c| c.bytes),
            estimator_version: ESTIMATOR_VERSION.into(),
            verified_at: chrono::Utc::now().timestamp_millis(),
            unknown_reason: result.as_ref().err().copied(),
        };
        Self {
            report,
            captured: result.ok().map(|c| c.captured),
        }
    }
}

impl ProbeReport {
    /// Validate the accounting invariants of a previously authenticated complete report.
    pub(super) fn verified_cost(&self) -> Option<u64> {
        let count = self.tool_count? as usize;
        let bytes = self.schema_bytes? as usize;
        let tokens = self.estimated_tokens? as usize;
        let names = self.tool_names_digest.as_deref()?;
        if !self.pagination_complete
            || self.unknown_reason.is_some()
            || self.estimator_version != ESTIMATOR_VERSION
            || count > TOOL_LIMIT
            || bytes > TOTAL_LIMIT
            || ![&self.source_digest, names, self.schema_digest.as_deref()?]
                .iter()
                .all(|h| {
                    h.len() == 64
                        && h.bytes()
                            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
                })
        {
            return None;
        }
        if count == 0 {
            return (bytes == 2 && tokens == 0 && names == names_digest(&[])).then_some(0);
        }
        // Each tool needs a comma or closing bracket in addition to the opening '['.
        const MIN_TOOL_WITH_DELIMITER: usize =
            r#"{"name":"a","inputSchema":{"type":"object"}},"#.len();
        (bytes > count * MIN_TOOL_WITH_DELIMITER && bytes == tokens && names != names_digest(&[]))
            .then_some(tokens as u64)
    }
}

fn names_digest(sorted: &[&String]) -> String {
    let payload = json!(["fyagent.mcp.names.v1", sorted]);
    format!("{:x}", Sha256::digest(payload.to_string()))
}

/// Keep this binding in the native approval record. Names and assignment flags
/// are presentation state. Identity and all transport fields are authoritative.
pub(crate) fn source_digest(server: &McpServer) -> String {
    let mut source = json!(["fyagent.mcp.probe.v1", server.id, server.server]);
    source.sort_all_objects();
    format!("{:x}", Sha256::digest(source.to_string()))
}

/// A local structural check only. Even a matching digest never initiates a probe.
pub(crate) fn preflight(server: &McpServer, approved_digest: Option<&str>) -> Preflight {
    let spec = &server.server;
    let source_kind = match spec.get("type").and_then(Value::as_str) {
        Some("stdio") => SourceKind::Stdio,
        None if spec.get("command").is_some_and(Value::is_string) => SourceKind::Stdio,
        Some("http" | "streamable-http") => SourceKind::Http,
        Some("sse") => SourceKind::Sse,
        _ => SourceKind::Unknown,
    };
    let source_digest = source_digest(server);
    let route = catalog_route(server);
    let supports_catalog = route.is_ok();
    let unknown_reason = match binding(&source_digest, approved_digest) {
        Err(ApprovalChanged) => Some(ApprovalChanged),
        _ if !supports_catalog => Some(UnsupportedSource),
        result => result.err(),
    };
    Preflight {
        source_kind,
        supports_catalog,
        source_digest,
        unknown_reason,
    }
}

fn binding(digest: &str, approved: Option<&str>) -> Result<()> {
    if approved.ok_or(ApprovalRequired)? != digest {
        return Err(ApprovalChanged);
    }
    Ok(())
}

#[cfg_attr(test, derive(Debug, PartialEq, Eq))]
enum Route<'a> {
    Loopback(SocketAddr),
    Https(rustls::pki_types::DnsName<'a>),
}

fn endpoint<'a>(server: &'a McpServer, approved: Option<&str>) -> Result<Route<'a>> {
    binding(&source_digest(server), approved)?;
    catalog_route(server)
}

fn catalog_route(server: &McpServer) -> Result<Route<'_>> {
    let spec = server.server.as_object().ok_or(UnsupportedSource)?;
    if spec.get("type").and_then(Value::as_str) != Some("http")
        || !spec.iter().all(|(k, v)| match k.as_str() {
            "type" | "url" => true,
            "headers" | "http_headers" => v.as_object().is_some_and(|h| h.is_empty()),
            _ => false,
        })
    {
        return Err(UnsupportedSource);
    }
    let raw = spec
        .get("url")
        .and_then(Value::as_str)
        .ok_or(UnsupportedSource)?;
    // No additional fields, even empty header maps, for an external target.
    if spec.len() == 2 && raw.starts_with("https://") {
        return https::host(raw).map(Route::Https);
    }
    // Plaintext remains restricted to exact numeric loopback addresses.
    let addr: SocketAddr = raw
        .strip_prefix("http://")
        .and_then(|s| s.strip_suffix("/mcp"))
        .and_then(|s| s.parse().ok())
        .ok_or(UnsupportedSource)?;
    if !matches!(
        addr.ip(),
        std::net::IpAddr::V4(std::net::Ipv4Addr::LOCALHOST)
            | std::net::IpAddr::V6(std::net::Ipv6Addr::LOCALHOST)
    ) || addr.port() < 1024
        || raw != format!("http://{}/mcp", SocketAddr::new(addr.ip(), addr.port()))
    {
        return Err(UnsupportedSource);
    }
    Ok(Route::Loopback(addr))
}

/// The caller checks the explicit probe gesture and policy, fetches the saved row
/// and supplies its previously approved native binding. Renderer input is never a grant.
pub(crate) async fn probe_saved(server: &McpServer, approved_digest: Option<&str>) -> Observation {
    probe_via(
        server,
        approved_digest,
        https::lookup,
        |pinned| async move {
            // Numeric socket only. No second resolution, proxy, retry or redirect.
            let stream = tokio::net::TcpStream::connect(pinned).await?;
            let peer = stream.peer_addr()?;
            Ok((stream, peer))
        },
        https::roots,
    )
    .await
}

async fn probe_via<R, Answers, F, Fut, S>(
    server: &McpServer,
    approved: Option<&str>,
    resolve: R,
    dial: F,
    roots: fn() -> rustls::RootCertStore,
) -> Observation
where
    R: FnOnce(String) -> Answers,
    Answers: Future<Output = io::Result<Vec<SocketAddr>>>,
    F: FnOnce(SocketAddr) -> Fut,
    Fut: Future<Output = io::Result<(S, SocketAddr)>>,
    S: AsyncRead + AsyncWrite + Unpin + Send + 'static,
{
    let end = tokio::time::Instant::now() + DEADLINE;
    let run = async {
        let route = endpoint(server, approved)?;
        before(end)?;
        let addr = match &route {
            Route::Loopback(addr) => *addr,
            Route::Https(name) => {
                // Absolute DNS name avoids implicit local search domains.
                let answers = resolve(format!("{}.", name.as_ref()))
                    .await
                    .map_err(|_| Unavailable)?;
                https::pin(&answers)?
            }
        };
        before(end)?;
        let (stream, peer) = dial(addr).await.map_err(|_| Unavailable)?;
        if peer != addr {
            return Err(Unavailable);
        }
        before(end)?;
        match route {
            Route::Loopback(_) => wire::run(addr.to_string(), stream, end).await,
            Route::Https(name) => {
                let host = name.as_ref().to_owned();
                let tls = https::secure(name, stream, roots()).await?;
                wire::run(host, tls, end).await
            }
        }
    };
    let result = tokio::time::timeout_at(end, run)
        .await
        .unwrap_or(Err(Timeout));
    // An immediately ready future can finish in the same poll as the timer.
    Observation::from_result(server, before(end).and(result))
}

fn before(end: tokio::time::Instant) -> Result<()> {
    (tokio::time::Instant::now() < end)
        .then_some(())
        .ok_or(Timeout)
}

fn text(value: &Value) -> Result<&str> {
    value
        .as_str()
        .filter(|s| !s.trim().is_empty() && !s.chars().any(char::is_control))
        .ok_or(InvalidResponse)
}

fn schema_valid(schema: &Value) -> bool {
    schema["type"] == "object"
        && schema.get("properties").is_none_or(|map| {
            map.as_object()
                .is_some_and(|m| m.values().all(|v| v.is_object() || v.is_boolean()))
        })
        && schema.get("required").is_none_or(|v| {
            v.as_array().is_some_and(|a| {
                let mut names = HashSet::new();
                a.iter()
                    .all(|name| name.as_str().is_some_and(|key| names.insert(key)))
            })
        })
}

async fn collect(mut channel: wire::Channel) -> Result<Catalog> {
    let init = channel
        .request(
            1,
            json!({
                "protocolVersion":VERSION,"capabilities":{},
                "clientInfo":{"name":"FyAgent","version":env!("CARGO_PKG_VERSION")}
            }),
        )
        .await?;
    if init["protocolVersion"] != VERSION || !init["capabilities"]["tools"].is_object() {
        return Err(InvalidResponse);
    }
    let name = text(&init["serverInfo"]["name"])?;
    let version = text(&init["serverInfo"]["version"])?;
    channel.initialized().await?;
    let mut tools = BTreeMap::new();
    let mut cursors = HashSet::new();
    let mut params = json!({});
    for page in 0..PAGE_LIMIT {
        let mut reply = channel.request(2 + page as u32, params).await?;
        for tool in reply
            .get_mut("tools")
            .and_then(Value::as_array_mut)
            .ok_or(InvalidResponse)?
            .drain(..)
        {
            if tools.len() >= TOOL_LIMIT {
                return Err(LimitExceeded);
            }
            let id = text(&tool["name"])?;
            if id.len() > 128
                || !id
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.' | b'-'))
                || tool.get("annotations").is_some_and(|v| !v.is_object())
                || tool.get("title").is_some_and(|v| !v.is_string())
                || !schema_valid(&tool["inputSchema"])
                || tool.get("outputSchema").is_some_and(|v| !schema_valid(v))
                || tool.get("description").is_some_and(|v| !v.is_string())
                || tools.insert(id.to_string(), tool).is_some()
            {
                return Err(InvalidResponse);
            }
        }
        if let Some(next) = reply.get("nextCursor") {
            let cursor = text(next)?;
            if cursor.len() > CURSOR_LIMIT {
                return Err(LimitExceeded);
            }
            if !cursors.insert(cursor.to_owned()) {
                return Err(RepeatedCursor);
            }
            params = json!({"cursor":cursor});
            continue;
        }
        // Preserve every tool field (including unknown annotations), without
        // trusting any publisher-supplied hint as an execution permission.
        let count = tools.len() as u32;
        let names_digest = names_digest(&tools.keys().collect::<Vec<_>>());
        let mut catalogue = Value::Array(tools.into_values().collect());
        catalogue.sort_all_objects();
        let encoded = catalogue.to_string();
        if encoded.len() > TOTAL_LIMIT {
            return Err(LimitExceeded);
        }
        let mut digest = Sha256::new();
        digest.update(json!([VERSION, name, version]).to_string());
        digest.update(&encoded);
        let Value::Array(tools) = catalogue else {
            return Err(InvalidResponse);
        };
        return Ok(Catalog {
            captured: Captured {
                version: version.to_owned(),
                tools,
            },
            count,
            names_digest,
            digest: format!("{:x}", digest.finalize()),
            bytes: encoded.len() as u32,
        });
    }
    Err(LimitExceeded)
}
