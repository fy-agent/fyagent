//! One-shot MCP catalogue. Only an exact, host-approved loopback endpoint is
//! eligible. No process launch, editor environment, auth headers or tool calls.
use crate::app_config::McpServer;
use serde::Serialize;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, HashSet},
    future::Future,
    net::SocketAddr,
    time::Duration,
};
use tokio::io::{AsyncRead, AsyncWrite};

#[cfg(test)]
mod tests;
mod wire;

const VERSION: &str = "2025-11-25";
const DEADLINE: Duration = Duration::from_secs(8);
const BODY_LIMIT: usize = 64 * 1024;
const TOTAL_LIMIT: usize = 256 * 1024;
const PAGE_LIMIT: usize = 32;
const TOOL_LIMIT: usize = 512;
const CURSOR_LIMIT: usize = 1024;

#[derive(Debug, Clone, Copy, Serialize, Eq, PartialEq)]
#[serde(rename_all = "snake_case")]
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

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ProbeReport {
    pub(crate) target_id: String,
    pub(crate) tool_count: Option<u32>,
    pub(crate) pagination_complete: bool,
    pub(crate) schema_digest: Option<String>,
    pub(crate) estimated_tokens: Option<u32>,
    pub(crate) schema_bytes: Option<u32>,
    pub(crate) estimator_version: &'static str,
    pub(crate) verified_at: i64,
    pub(crate) unknown_reason: Option<UnknownReason>,
}

struct Catalog {
    count: u32,
    digest: String,
    bytes: u32,
}

impl ProbeReport {
    fn from_result(target_id: &str, result: Result<Catalog>) -> Self {
        let catalog = result.as_ref().ok();
        Self {
            target_id: target_id.into(),
            tool_count: catalog.map(|c| c.count),
            pagination_complete: catalog.is_some(),
            schema_digest: catalog.map(|c| c.digest.clone()),
            // Conservative byte-token upper bound, not a particular model's tokenizer.
            // An empty catalogue contributes no tool descriptions to the prompt.
            estimated_tokens: catalog.map(|c| if c.count == 0 { 0 } else { c.bytes }),
            schema_bytes: catalog.map(|c| c.bytes),
            estimator_version: "mcp-utf8-byte-upper-v1",
            verified_at: chrono::Utc::now().timestamp_millis(),
            unknown_reason: result.err(),
        }
    }
}

/// Keep this binding in the native approval record. Names and assignment flags
/// are presentation state. Identity and all transport fields are authoritative.
pub(crate) fn source_digest(server: &McpServer) -> String {
    let mut source = json!(["fyagent.mcp.probe.v1", server.id, server.server]);
    source.sort_all_objects();
    format!("{:x}", Sha256::digest(source.to_string()))
}

fn endpoint(server: &McpServer, approved: Option<&str>) -> Result<SocketAddr> {
    if approved.ok_or(ApprovalRequired)? != source_digest(server) {
        return Err(ApprovalChanged);
    }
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
    // Exact numeric address and canonical route only. Never resolve a hostname,
    // follow a redirect, consult a proxy or forward a saved credential.
    let raw = spec
        .get("url")
        .and_then(Value::as_str)
        .ok_or(UnsupportedSource)?;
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
    Ok(addr)
}

/// The caller checks the explicit probe gesture and policy, fetches the saved row
/// and supplies its previously approved native binding. Renderer input is never a grant.
pub(crate) async fn probe_saved(server: &McpServer, approved_digest: Option<&str>) -> ProbeReport {
    probe_with(server, approved_digest, tokio::net::TcpStream::connect).await
}

async fn probe_with<F, Fut, S>(server: &McpServer, approved: Option<&str>, dial: F) -> ProbeReport
where
    F: FnOnce(SocketAddr) -> Fut,
    Fut: Future<Output = std::io::Result<S>>,
    S: AsyncRead + AsyncWrite + Unpin + Send + 'static,
{
    let run = async {
        let addr = endpoint(server, approved)?;
        let stream = dial(addr).await.map_err(|_| Unavailable)?;
        wire::run(addr, stream).await
    };
    let result = tokio::time::timeout(DEADLINE, run)
        .await
        .unwrap_or(Err(Timeout));
    ProbeReport::from_result(&server.id, result)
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
        let mut catalogue = Value::Array(tools.into_values().collect());
        catalogue.sort_all_objects();
        let encoded = catalogue.to_string();
        let mut digest = Sha256::new();
        digest.update(json!([VERSION, name, version]).to_string());
        digest.update(&encoded);
        return Ok(Catalog {
            count,
            digest: format!("{:x}", digest.finalize()),
            bytes: encoded.len() as u32,
        });
    }
    Err(LimitExceeded)
}
