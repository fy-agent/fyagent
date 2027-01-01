//! OMP 19.8.0 personal mcp.json, verified against can1357/oh-my-pi v19.8.0
//! (MIT). The native owner checks installation, file identity and authority.
//! This module only constructs a one-member change, never reads or writes files.
use super::{
    json_document::project_server_spec,
    omp::{content_rev, judge_readback, mint_mcp_tool_name, Observed, Stage, Stop, Target},
    validation::{server_specs_are_equivalent, source_server_is_enabled},
};
use crate::{
    services::workspace_pack::mcp_secret_scan,
    session_manager::migrate::package::reject_duplicate_keys,
};
use serde::de::IgnoredAny;
use serde_json::{Deserializer, Value};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OmpMcpEditError {
    UnsupportedVersion,
    InvalidSpec,
    ProtectedSpec,
    Readback(Stop),
    Occupied,
    InvalidDocument,
    Changed,
    UnverifiedOrigin,
}

/// A verified absence is distinct from not having captured the original.
#[derive(Clone, Copy)]
pub enum OmpMcpOriginal<'a> {
    Absent,
    Present(&'a str),
}

fn project(version: &str, target: &Target<'_>) -> Result<String, OmpMcpEditError> {
    use OmpMcpEditError::*;
    if version != "19.8.0" {
        return Err(UnsupportedVersion);
    }
    if !target.server_id.bytes().any(|b| b.is_ascii_alphanumeric())
        || target.spec_json.len() > 1024 * 1024
        || reject_duplicate_keys(target.spec_json).is_err()
    {
        return Err(InvalidSpec);
    }
    let spec: Value = serde_json::from_str(target.spec_json).map_err(|_| InvalidSpec)?;
    if !source_server_is_enabled(&spec)
        || spec.get("enabled").is_some_and(|v| !v.is_boolean())
        || spec.get("command").is_some() == spec.get("url").is_some()
        || spec.get("cwd").is_some_and(|v| !v.is_string())
    {
        return Err(InvalidSpec);
    }
    let projected = project_server_spec(&spec).map_err(|_| InvalidSpec)?;
    // This path cannot transfer credentials or grant the new server approvals.
    if mcp_secret_scan::scan(&projected).contains_secret()
        || [
            "alwaysAllow",
            "autoApprove",
            "bearer_token_env_var",
            "env_http_headers",
        ]
        .iter()
        .any(|key| projected.get(key).is_some())
    {
        return Err(ProtectedSpec);
    }
    serde_json::to_string(&projected).map_err(|_| InvalidSpec)
}

// The readback adapter has validated the whole document and rejected duplicate
// keys. Use Serde's byte offsets rather than looking for literal braces or a
// literal key spelling. Escaped keys and nested names are both legal JSON.
fn server_span(raw: &str) -> Option<(usize, &str)> {
    let mut tail = raw.trim_start().strip_prefix('{')?;
    loop {
        let mut names = Deserializer::from_str(tail).into_iter::<String>();
        let name = names.next()?.ok()?;
        tail = tail
            .get(names.byte_offset()..)?
            .trim_start()
            .strip_prefix(':')?
            .trim_start();
        let mut values = Deserializer::from_str(tail).into_iter::<IgnoredAny>();
        values.next()?.ok()?;
        let (value, rest) = tail.split_at(values.byte_offset());
        if name == "mcpServers" {
            return Some((raw.len() - tail.len(), value));
        }
        tail = rest.trim_start().strip_prefix(',')?;
    }
}

fn check_conflicts(doc: &Value, target: &Target<'_>, spec: &Value) -> Result<(), OmpMcpEditError> {
    let minted = mint_mcp_tool_name(target.server_id, target.tool_name);
    let collides = |id: &str| {
        id.eq_ignore_ascii_case(target.server_id)
            || mint_mcp_tool_name(id, target.tool_name) == minted
    };
    let occupied = doc
        .get("mcpServers")
        .and_then(Value::as_object)
        .is_some_and(|servers| {
            servers.iter().any(|(id, existing)| {
                collides(id)
                    || (source_server_is_enabled(existing)
                        && server_specs_are_equivalent(existing, spec))
            })
        });
    let referenced = ["disabledServers", "enabledServers"].iter().any(|list| {
        doc.get(list)
            .and_then(Value::as_array)
            .is_some_and(|ids| ids.iter().filter_map(Value::as_str).any(collides))
    });
    if occupied || referenced {
        return Err(OmpMcpEditError::Occupied);
    }
    Ok(())
}

// Preserve every original byte. Insert before trailing whitespace, reusing
// the local newline and first member's indentation for a multiline object.
fn insert(raw: &str, offset: usize, object: &str, member: &str) -> Result<String, OmpMcpEditError> {
    let prefix = object
        .strip_suffix('}')
        .ok_or(OmpMcpEditError::InvalidDocument)?
        .trim_end();
    let empty = prefix == "{";
    let mut addition = if empty { String::new() } else { ",".into() };
    let leading = object
        .strip_prefix('{')
        .ok_or(OmpMcpEditError::InvalidDocument)?;
    let indent = &leading[..leading.len() - leading.trim_start().len()];
    if let Some((_, spaces)) = indent.rsplit_once('\n') {
        addition.push_str(if indent.contains("\r\n") {
            "\r\n"
        } else {
            "\n"
        });
        addition.push_str(spaces);
        if empty {
            addition.push_str(if spaces.starts_with('\t') { "\t" } else { "  " });
        }
    }
    addition.push_str(member);
    let mut result = raw.to_owned();
    result.insert_str(offset + prefix.len(), &addition);
    Ok(result)
}

/// Return the exact proposed UTF-8 document. The caller must retain the
/// preimage and independently check the destination again when publishing.
pub fn plan_add_server(
    version: &str,
    target: &Target<'_>,
    observed: &Observed<'_>,
) -> Result<String, OmpMcpEditError> {
    use OmpMcpEditError::*;
    let spec_json = project(version, target)?;
    let target = Target {
        spec_json: &spec_json,
        ..*target
    };
    if judge_readback(&target, observed).map_err(Readback)? != Stage::Absent {
        return Err(Occupied);
    }
    let raw = observed.alpha_mcp.unwrap_or("{}");
    let doc: Value = serde_json::from_str(raw).map_err(|_| InvalidDocument)?;
    let spec: Value = serde_json::from_str(&spec_json).map_err(|_| InvalidSpec)?;
    check_conflicts(&doc, &target, &spec)?;
    if let Some(project) = observed.project_mcp {
        let doc = serde_json::from_str(project).map_err(|_| InvalidDocument)?;
        check_conflicts(&doc, &target, &spec)?;
    }

    let name = serde_json::to_string(target.server_id).map_err(|_| InvalidSpec)?;
    // Keep the three preimages distinguishable on replay: a new file, a
    // pre-existing empty root and a pre-existing empty server map must never
    // authorize one another's inverse. Only a new file gets pretty-printed.
    let proposed = if observed.alpha_mcp.is_none() {
        let new = serde_json::json!({"mcpServers":{(target.server_id):spec}});
        serde_json::to_string_pretty(&new).map_err(|_| InvalidSpec)? + "\n"
    } else if doc.get("mcpServers").is_some() {
        let (start, servers) = server_span(raw).ok_or(InvalidDocument)?;
        insert(raw, start, servers, &format!("{name}:{spec_json}"))?
    } else {
        let start = raw.len() - raw.trim_start().len();
        insert(
            raw,
            start,
            raw.trim(),
            &format!("\"mcpServers\":{{{name}: {spec_json}}}"),
        )?
    };
    // Validate the exact resulting text using the same rules as readback.
    // Nothing here proves the tool has run or even loaded.
    let rev = content_rev(Some(&proposed));
    let candidate = Target {
        expected_alpha_rev: &rev,
        ..target
    };
    let saved = Observed {
        alpha_mcp: Some(&proposed),
        upstream_readback: None,
        ..*observed
    };
    if judge_readback(&candidate, &saved).map_err(Readback)? != Stage::ConfigSaved {
        return Err(InvalidDocument);
    }
    Ok(proposed)
}

/// Only the guarded assignment owner may publish this plan. None restores an
/// originally absent file. An absent proof is never treated as an absent file.
pub fn plan_remove_server<'a>(
    version: &str,
    target: &Target<'_>,
    observed: &Observed<'_>,
    original: OmpMcpOriginal<'a>,
    written: &str,
) -> Result<Option<&'a str>, OmpMcpEditError> {
    use OmpMcpEditError::*;
    if observed.alpha_mcp != Some(written) {
        return Err(Changed);
    }
    let spec_json = project(version, target)?;
    let current = Target {
        spec_json: &spec_json,
        ..*target
    };
    if judge_readback(&current, observed).map_err(Readback)? == Stage::Absent {
        return Err(UnverifiedOrigin);
    }
    let before = match original {
        OmpMcpOriginal::Absent => None,
        OmpMcpOriginal::Present(text) => Some(text),
    };
    let revision = content_rev(before);
    let previous = Target {
        expected_alpha_rev: &revision,
        ..current
    };
    let snapshot = Observed {
        alpha_mcp: before,
        upstream_readback: None,
        ..*observed
    };
    if plan_add_server(version, &previous, &snapshot)? != written {
        return Err(UnverifiedOrigin);
    }
    Ok(before)
}

#[cfg(test)]
mod tests;
