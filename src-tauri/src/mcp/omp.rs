//! Read-only single-item OMP 19.8.0 MCP readback judgment adapter.
//! Reuses repository duplicate-key and MCP spec checks without FS I/O.
use crate::omp_config::profile::is_valid_profile;
use serde_json::Value;
use sha2::{Digest, Sha256};

use super::validation::{
    server_specs_are_equivalent, source_server_is_enabled, validate_server_spec,
};
use crate::session_manager::migrate::package::reject_duplicate_keys;

#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Target<'a> {
    pub profile: &'a str,
    pub other_profile: &'a str,
    /// Both paths and the response digest are independently pinned by the
    /// native verifier before the query; neither comes from the report.
    pub agent_dir: &'a str,
    pub other_agent_dir: &'a str,
    pub expected_text_sha256: [u8; 32],
    pub server_id: &'a str,
    pub tool_name: &'a str,
    pub spec_json: &'a str,
    pub expected_alpha_rev: &'a str,
    pub base_beta_rev: &'a str,
    pub base_project_rev: &'a str,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Observed<'a> {
    pub current_profile: &'a str,
    pub alpha_mcp: Option<&'a str>,
    pub beta_mcp: Option<&'a str>,
    pub project_mcp: Option<&'a str>,
    pub upstream_readback: Option<&'a str>,
    pub other_readback: Option<&'a str>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stage {
    Absent,
    ConfigSaved,
    Loaded,
    Queried,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stop {
    InvalidInput,
    MalformedConfig,
    Switched,
    ManualEdit,
    CrossedProfile,
    ProjectMutated,
    ShadowedByProject,
    SuppressedInProfile,
    UntrustedUpstream,
}

pub fn content_rev(raw: Option<&str>) -> String {
    raw.map_or_else(
        || "missing".into(),
        |s| format!("{:x}", Sha256::digest(s.as_bytes())),
    )
}

pub fn mint_mcp_tool_name(server: &str, tool: &str) -> String {
    let clean = |s: &str, fb: &str| {
        let mut out = String::new();
        for c in s.chars().map(|c| c.to_ascii_lowercase()) {
            if c.is_ascii_lowercase() || c.is_ascii_digit() {
                out.push(c);
            } else if !out.is_empty() && !out.ends_with('_') {
                out.push('_');
            }
        }
        let t = out.trim_end_matches('_');
        if t.is_empty() {
            fb.to_string()
        } else {
            t.to_string()
        }
    };
    let (srv, tl) = (clean(server, "server"), clean(tool, "tool"));
    format!(
        "mcp__{srv}_{}",
        tl.strip_prefix(&format!("{srv}_")).unwrap_or(&tl)
    )
}

fn json_obj(raw: &str) -> Option<Value> {
    (raw.len() <= 1024 * 1024 && !raw.trim().is_empty() && reject_duplicate_keys(raw).is_ok())
        .then(|| serde_json::from_str(raw).ok())
        .flatten()
        .filter(Value::is_object)
}

fn mcp_doc(raw: Option<&str>) -> Result<Option<Value>, Stop> {
    let Some(text) = raw else {
        return Ok(None);
    };
    let v = json_obj(text).ok_or(Stop::MalformedConfig)?;
    let ok = v.get("mcpServers").is_none_or(|m| {
        m.as_object()
            .is_some_and(|o| o.values().all(Value::is_object))
    }) && ["disabledServers", "enabledServers"].iter().all(|k| {
        v.get(k).is_none_or(|a| {
            a.as_array()
                .is_some_and(|xs| xs.iter().all(Value::is_string))
        })
    });
    ok.then_some(Some(v)).ok_or(Stop::MalformedConfig)
}

// Only the structured evidence from the pinned client is in scope. A tool
// description, a log line or a partial/truncated tool name is not a receipt.
fn check_upstream(
    t: &Target<'_>,
    raw: &str,
    prof: &str,
    wrong_prof: Stop,
) -> Result<(bool, Stage), Stop> {
    let doc = json_obj(raw).ok_or(Stop::UntrustedUpstream)?;
    let dir = if prof == t.profile {
        t.agent_dir
    } else {
        t.other_agent_dir
    };
    if doc["version"] != "19.8.0" || !doc["errors"].as_array().is_some_and(Vec::is_empty) {
        return Err(Stop::UntrustedUpstream);
    }
    if doc["profile"] != prof || doc["agentDir"] != dir {
        return Err(wrong_prof);
    }
    let minted = mint_mcp_tool_name(t.server_id, t.tool_name);
    if minted.len() > 64 {
        return Err(Stop::UntrustedUpstream);
    }
    let conns = doc["connectedServers"]
        .as_array()
        .ok_or(Stop::UntrustedUpstream)?;
    if !conns.iter().all(Value::is_string) {
        return Err(Stop::UntrustedUpstream);
    }
    let connected = conns.iter().any(|s| s == t.server_id);
    let mut seen = connected;
    let mut loaded = false;
    for tool in doc["tools"].as_array().ok_or(Stop::UntrustedUpstream)? {
        let server = tool["server"].as_str().ok_or(Stop::UntrustedUpstream)?;
        let name = tool["name"].as_str().ok_or(Stop::UntrustedUpstream)?;
        let native = tool["mcpTool"].as_str().ok_or(Stop::UntrustedUpstream)?;
        seen |= server.eq_ignore_ascii_case(t.server_id);
        if name == minted || (server == t.server_id && native == t.tool_name) {
            if loaded
                || name != minted
                || server != t.server_id
                || native != t.tool_name
                || tool["readOnlyHint"] != true
                || tool["source"] != format!("mcp:{server} via OMP")
            {
                return Err(Stop::UntrustedUpstream);
            }
            loaded = true;
        }
    }
    let active = connected && loaded;
    let call = &doc["call"];
    let stage = match call["status"].as_str() {
        None if doc.get("call").is_none() => {
            if active {
                Stage::Loaded
            } else {
                Stage::ConfigSaved
            }
        }
        Some("skipped" | "error") => {
            if active {
                Stage::Loaded
            } else {
                Stage::ConfigSaved
            }
        }
        Some("not_found") if !active && call["toolName"] == minted => Stage::ConfigSaved,
        Some("ok") if active && call["isError"] == false && call["toolName"] == minted => {
            let meta = &call["details"];
            let parts = call["content"].as_array().ok_or(Stop::UntrustedUpstream)?;
            let text = call["content"][0]["text"]
                .as_str()
                .ok_or(Stop::UntrustedUpstream)?;
            if meta["serverName"] != t.server_id
                || meta["mcpToolName"] != t.tool_name
                || meta["provider"] != "native"
                || parts.len() != 1
                || parts[0]["type"] != "text"
                || text.trim().is_empty()
                || <[u8; 32]>::from(Sha256::digest(text)) != t.expected_text_sha256
                || meta
                    .get("rawContent")
                    .is_some_and(|raw| raw != &call["content"])
            {
                return Err(Stop::UntrustedUpstream);
            }
            Stage::Queried
        }
        _ => return Err(Stop::UntrustedUpstream),
    };
    Ok((seen, stage))
}

pub fn judge_readback(t: &Target<'_>, o: &Observed<'_>) -> Result<Stage, Stop> {
    let valid_id = !t.server_id.is_empty()
        && t.server_id.len() <= 100
        && t.server_id.trim() == t.server_id
        && !t.server_id.contains("  ")
        && t.server_id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.' | b':' | b'-' | b' '));
    let spec = json_obj(t.spec_json)
        .filter(|v| {
            validate_server_spec(v).is_ok()
                && source_server_is_enabled(v)
                && (v
                    .get("command")
                    .and_then(Value::as_str)
                    .is_some_and(|x| !x.trim().is_empty())
                    ^ v.get("url")
                        .and_then(Value::as_str)
                        .is_some_and(|x| !x.trim().is_empty()))
        })
        .filter(|_| {
            is_valid_profile(t.profile)
                && is_valid_profile(t.other_profile)
                && t.profile != t.other_profile
                && !t.agent_dir.is_empty()
                && !t.other_agent_dir.is_empty()
                && t.agent_dir != t.other_agent_dir
                && valid_id
                && !t.tool_name.is_empty()
                && t.tool_name.trim() == t.tool_name
                && !t.expected_alpha_rev.is_empty()
                && !t.base_beta_rev.is_empty()
                && !t.base_project_rev.is_empty()
        })
        .ok_or(Stop::InvalidInput)?;
    if o.current_profile != t.profile {
        return Err(Stop::Switched);
    }
    let (alpha_doc, _, proj_doc) = (
        mcp_doc(o.alpha_mcp)?,
        mcp_doc(o.beta_mcp)?,
        mcp_doc(o.project_mcp)?,
    );
    if content_rev(o.project_mcp) != t.base_project_rev {
        return Err(Stop::ProjectMutated);
    }
    if content_rev(o.beta_mcp) != t.base_beta_rev {
        return Err(Stop::CrossedProfile);
    }
    if content_rev(o.alpha_mcp) != t.expected_alpha_rev {
        return Err(Stop::ManualEdit);
    }
    if let Some(other) = o.other_readback {
        let (seen, st) = check_upstream(t, other, t.other_profile, Stop::CrossedProfile)?;
        if seen || matches!(st, Stage::Loaded | Stage::Queried) {
            return Err(Stop::CrossedProfile);
        }
    }
    if let Some(p) = proj_doc
        .as_ref()
        .and_then(|d| d.get("mcpServers"))
        .and_then(Value::as_object)
    {
        if p.contains_key(t.server_id)
            || p.values()
                .any(|v| source_server_is_enabled(v) && server_specs_are_equivalent(v, &spec))
        {
            return Err(Stop::ShadowedByProject);
        }
    }
    let alpha_srv = alpha_doc
        .as_ref()
        .and_then(|d| d.get("mcpServers"))
        .and_then(Value::as_object);
    if alpha_srv.is_some_and(|m| {
        m.keys()
            .any(|k| k != t.server_id && k.eq_ignore_ascii_case(t.server_id))
    }) {
        return Err(Stop::ManualEdit);
    }
    let Some(entry) = alpha_srv.and_then(|m| m.get(t.server_id)) else {
        if let Some(up) = o.upstream_readback {
            let (seen, st) = check_upstream(t, up, t.profile, Stop::Switched)?;
            if seen || matches!(st, Stage::Loaded | Stage::Queried) {
                return Err(Stop::UntrustedUpstream);
            }
        }
        return Ok(Stage::Absent);
    };
    if !server_specs_are_equivalent(entry, &spec) {
        return Err(Stop::ManualEdit);
    }
    let list_has = |k| {
        alpha_doc
            .as_ref()
            .and_then(|d| d.get(k))
            .and_then(Value::as_array)
            .is_some_and(|xs| xs.iter().any(|x| x.as_str() == Some(t.server_id)))
    };
    if list_has("disabledServers")
        || (!source_server_is_enabled(entry) && !list_has("enabledServers"))
    {
        return Err(Stop::SuppressedInProfile);
    }
    let Some(up) = o.upstream_readback else {
        return Ok(Stage::ConfigSaved);
    };
    let (_, stage) = check_upstream(t, up, t.profile, Stop::Switched)?;
    if o.other_readback.is_none() && matches!(stage, Stage::Loaded | Stage::Queried) {
        return Err(Stop::UntrustedUpstream);
    }
    Ok(stage)
}
