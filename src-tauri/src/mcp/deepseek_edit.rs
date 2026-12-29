//! DeepSeek Harness desktop 0.3.0-rc.4, deepseek-ai/deepseek-harness
//! 9e7a0955611d0ce6ad198b8b750cbb90ee1d120b (MIT), packages/mcp/mcp-manager.
//! Only ConfigEditor.insert(row) / remove(profileRow(id)) are in scope. The
//! caller owns the native desktop binding, approval, file identity and I/O.
use super::{
    deepseek_harness::{
        is_valid_server_name, matches_tool_name, verify, Identity, Op, Origin, Patch, Probe,
        Snapshot, Target, Verdict,
    },
    json_document::project_server_spec,
    validation::source_server_is_enabled,
};
use crate::services::workspace_pack::mcp_secret_scan;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::collections::HashSet;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DshMcpEditError {
    UnconfirmedDesktop,
    WholeTableForbidden,
    InvalidSpec,
    Changed,
    Protected(Origin),
    UnverifiedOrigin,
}

/// Only an independently verified insertion can mint this native proof.
pub struct ManagedRow {
    instance: String,
    server: String,
    digest: String,
    revision: String,
}

fn valid(value: &str) -> bool {
    !value.is_empty() && value.trim() == value && !value.chars().any(char::is_control)
}

fn desktop(identity: Identity<'_>) -> Result<&str, DshMcpEditError> {
    match identity {
        Identity::Desktop(id, "0.3.0-rc.4") if valid(id) => Ok(id),
        _ => Err(DshMcpEditError::UnconfirmedDesktop),
    }
}

fn row_id(name: &str) -> String {
    format!("mcp-server-{name}")
}

fn row(server: &str, spec: &Value) -> Result<Value, DshMcpEditError> {
    use DshMcpEditError::InvalidSpec;
    if !is_valid_server_name(server)
        || !source_server_is_enabled(spec)
        || spec.get("enabled").is_some_and(|v| !v.is_boolean())
    {
        return Err(InvalidSpec);
    }
    let projected = project_server_spec(spec).map_err(|_| InvalidSpec)?;
    let fields = projected.as_object().ok_or(InvalidSpec)?;
    if mcp_secret_scan::scan(&projected).contains_secret() {
        return Err(InvalidSpec);
    }
    // The native adapter cannot transfer credentials or grant approvals.
    // Reject settings it cannot preserve rather than dropping them.
    let mut config = match projected.get("type").and_then(Value::as_str) {
        None | Some("stdio") => {
            if fields
                .keys()
                .any(|name| !matches!(name.as_str(), "type" | "command" | "args" | "cwd"))
            {
                return Err(InvalidSpec);
            }
            let command = projected["command"].as_str().ok_or(InvalidSpec)?;
            let executable = command
                .rsplit(['/', '\\'])
                .next()
                .unwrap_or_default()
                .to_ascii_lowercase();
            if !valid(command)
                || executable.is_empty()
                || executable.contains(char::is_whitespace)
                || command.contains([';', '|', '&', '$', '`', '<', '>', '"', '\''])
                || matches!(
                    executable.trim_end_matches(".exe"),
                    "sh" | "zsh" | "bash" | "dash" | "cmd" | "pwsh" | "powershell" | "env"
                )
            {
                return Err(InvalidSpec);
            }
            let args = projected.get("args").cloned().unwrap_or_else(|| json!([]));
            if !args.as_array().is_some_and(|items| {
                items.iter().all(|arg| {
                    arg.as_str()
                        .is_some_and(|s| !s.chars().any(char::is_control) && !s.contains("${"))
                })
            }) {
                return Err(InvalidSpec);
            }
            let mut config = json!({"transport":"stdio","command":command,"args":args});
            if let Some(cwd) = projected.get("cwd") {
                config["cwd"] = cwd
                    .as_str()
                    .filter(|v| valid(v) && !v.contains("${"))
                    .ok_or(InvalidSpec)?
                    .into();
            }
            config
        }
        Some("http") => {
            let raw = projected["url"].as_str().ok_or(InvalidSpec)?;
            let url = url::Url::parse(raw).map_err(|_| InvalidSpec)?;
            if fields
                .keys()
                .any(|name| !matches!(name.as_str(), "type" | "url"))
                || !valid(raw)
                || raw.contains("${")
                || !matches!(url.scheme(), "https" | "http")
                || url.host().is_none()
                || !url.username().is_empty()
                || url.password().is_some()
            {
                return Err(InvalidSpec);
            }
            json!({"transport":"streamable-http","url":raw})
        }
        _ => return Err(InvalidSpec),
    };
    config["serverName"] = server.into();
    Ok(json!({"id":row_id(server),"name":"@deepseek-ai/dsh-mcp-manager/server","config":config}))
}

fn digest(row: &Value) -> String {
    format!("{:x}", Sha256::digest(row.to_string().as_bytes()))
}

/// Bind the reviewed server definition, including the native row ID and
/// package. The observed row must independently match this projection.
pub fn server_digest(server: &str, spec: &Value) -> Result<String, DshMcpEditError> {
    Ok(digest(&row(server, spec)?))
}

fn check(
    target: Target<'_>,
    preview: Snapshot<'_>,
    live: Snapshot<'_>,
    op: Op,
) -> Result<Option<Origin>, DshMcpEditError> {
    use DshMcpEditError::*;
    desktop(target.reviewed_host)?;
    if preview.identity != target.reviewed_host || preview.profile != "desktop" {
        return Err(UnconfirmedDesktop);
    }
    if matches!(preview.patch, Patch::WholeTable) || matches!(live.patch, Patch::WholeTable) {
        return Err(WholeTableForbidden);
    }
    if target.op != op
        || preview != live
        || !valid(target.before_rev)
        || live.patch != Patch::Clean(target.before_rev)
    {
        return Err(Changed);
    }
    if !is_valid_server_name(target.server) || !valid(target.digest) {
        return Err(InvalidSpec);
    }
    let mut names = HashSet::new();
    let mut existing = None;
    for entry in live.entries {
        if !is_valid_server_name(entry.name)
            || !valid(entry.digest)
            || !names.insert(entry.name.to_ascii_lowercase())
        {
            return Err(Changed);
        }
        if entry.name.eq_ignore_ascii_case(target.server) {
            if op == Op::Withdraw && (entry.name != target.server || entry.digest != target.digest)
            {
                return Err(Changed);
            }
            existing = Some(entry.origin);
        }
    }
    Ok(existing)
}

/// Produce one Loader row, never a settings patch or executable command line.
pub fn plan_add_server(
    target: Target<'_>,
    preview: Snapshot<'_>,
    live: Snapshot<'_>,
    spec: &Value,
) -> Result<Value, DshMcpEditError> {
    if let Some(origin) = check(target, preview, live, Op::Apply)? {
        return Err(DshMcpEditError::Protected(origin));
    }
    if !matches_tool_name(target.expected_tool, target.server) || !valid(target.expected_answer) {
        return Err(DshMcpEditError::InvalidSpec);
    }
    let proposed = row(target.server, spec)?;
    if digest(&proposed) != target.digest {
        return Err(DshMcpEditError::Changed);
    }
    Ok(proposed)
}

pub fn verified_owner(
    target: Target<'_>,
    before: Snapshot<'_>,
    after: Snapshot<'_>,
    probe: Probe<'_>,
) -> Result<ManagedRow, DshMcpEditError> {
    let instance = desktop(target.reviewed_host)?;
    check(target, before, before, Op::Apply)?;
    let Patch::Clean(revision) = after.patch else {
        return Err(DshMcpEditError::UnverifiedOrigin);
    };
    if !valid(revision)
        || !valid(target.expected_answer)
        || !matches!(
            verify(target, before, after, probe),
            Verdict::Receipt | Verdict::Requeried
        )
    {
        return Err(DshMcpEditError::UnverifiedOrigin);
    }
    Ok(ManagedRow {
        instance: instance.into(),
        server: target.server.into(),
        digest: target.digest.into(),
        revision: revision.into(),
    })
}

/// Return an ID for profileRow lookup only. The native owner must also have a
/// current installation-bound withdrawal approval for this exact resource.
pub fn plan_remove_server(
    target: Target<'_>,
    preview: Snapshot<'_>,
    live: Snapshot<'_>,
    owner: &ManagedRow,
) -> Result<String, DshMcpEditError> {
    match check(target, preview, live, Op::Withdraw)? {
        Some(Origin::UserRow) => {}
        Some(other) => return Err(DshMcpEditError::Protected(other)),
        None => return Err(DshMcpEditError::UnverifiedOrigin),
    }
    if desktop(target.reviewed_host)? != owner.instance
        || target.server != owner.server
        || target.digest != owner.digest
        || target.before_rev != owner.revision
    {
        return Err(DshMcpEditError::UnverifiedOrigin);
    }
    Ok(row_id(target.server))
}

#[cfg(test)]
mod tests;
