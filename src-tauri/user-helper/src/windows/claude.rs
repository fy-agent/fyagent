//! Ordinary-user Claude execution, composed from the shared authenticated
//! helper session, closed discovery and bounded process/registry plan owners.

use super::*;
use fyagent_user_helper::claude::{installation_owner, ClaudeOwner, CLAUDE_MIN_NODE_MAJOR};
use fyagent_user_helper::grok_npm::OfficialNpmTool;

#[derive(Debug, PartialEq, Eq)]
struct Candidate {
    entry: PathBuf,
    binary: PathBuf,
    owner: ClaudeOwner,
}

fn observe_candidate(
    cancel: &OwnedKernelHandle,
    npm: Option<&Path>,
) -> Result<Option<Candidate>, HelperErrorCode> {
    let mut selected: Option<Candidate> = None;
    let mut paths = discover_tool_paths(OfficialNpmTool::Claude)?;
    if let Some(npm) = npm {
        if let Some(prefix) = optional_probe(npm_prefix(cancel, npm))? {
            let entry = prefix.join("claude.cmd");
            if entry.is_file() {
                paths.push(entry);
            }
        }
    }
    for entry in paths {
        let directory = entry.parent().ok_or(HelperErrorCode::ToolOwnerMismatch)?;
        let npm_binary = directory
            .join("node_modules")
            .join("@anthropic-ai")
            .join("claude-code")
            .join("bin")
            .join("claude.exe");
        let binary = if npm_binary.is_file() {
            npm_binary
        } else {
            entry.clone()
        };
        let binary =
            std::fs::canonicalize(&binary).map_err(|_| HelperErrorCode::ToolOwnerMismatch)?;
        let path_text = entry.to_string_lossy();
        let owner = installation_owner(
            &path_text,
            &binary.to_string_lossy(),
            infer_source_marker(&path_text),
        );
        if owner == ClaudeOwner::External {
            return Err(HelperErrorCode::ToolOwnerMismatch);
        }
        if let Some(previous) = &selected {
            if previous.binary != binary || previous.owner != owner {
                return Err(HelperErrorCode::ToolOwnerMismatch);
            }
        } else {
            selected = Some(Candidate {
                entry,
                binary,
                owner,
            });
        }
    }
    Ok(selected)
}

fn version(cancel: &OwnedKernelHandle, candidate: &Candidate) -> Result<String, HelperErrorCode> {
    let (output, _) = run_grok_binary(
        cancel,
        &candidate.binary,
        &["--version"],
        grok_version_timeout(),
    )?;
    parse_normalized_version(&output).ok_or(HelperErrorCode::ToolNotDetected)
}

fn observed_version(
    cancel: &OwnedKernelHandle,
    candidate: Option<&Candidate>,
) -> Result<Option<String>, HelperErrorCode> {
    match candidate {
        Some(item) => optional_probe(version(cancel, item)),
        None => Ok(None),
    }
}

pub(super) fn npm_prefix(
    cancel: &OwnedKernelHandle,
    npm: &Path,
) -> Result<PathBuf, HelperErrorCode> {
    let (output, _) = run_grok_binary(cancel, npm, &["prefix", "-g"], grok_version_timeout())?;
    let text = output.trim();
    if text.is_empty() || text.chars().any(char::is_control) {
        return Err(HelperErrorCode::ToolHostMissing);
    }
    let path = PathBuf::from(text);
    validate_ordinary_dos_path(&path).map_err(|_| HelperErrorCode::ToolOwnerMismatch)?;
    Ok(path)
}

pub(super) fn npm_cache(
    cancel: &OwnedKernelHandle,
    npm: &Path,
) -> Result<PathBuf, HelperErrorCode> {
    let (output, _) = run_grok_binary(
        cancel,
        npm,
        &["config", "get", "cache"],
        grok_version_timeout(),
    )?;
    let text = output.trim();
    if text.is_empty() || text.chars().any(char::is_control) {
        return Err(HelperErrorCode::ToolHostMissing);
    }
    let path = PathBuf::from(text);
    validate_ordinary_dos_path(&path).map_err(|_| HelperErrorCode::ToolOwnerMismatch)?;
    Ok(path)
}

pub(super) fn execute(
    cancel: &OwnedKernelHandle,
    action: GrokToolAction,
    plan: Option<GrokNpmInstallPlan>,
) -> Result<ToolOperationResult, HelperErrorCode> {
    let npm = find_path_program(&["npm.cmd", "npm.exe"]);
    let before = observe_candidate(cancel, npm.as_deref())?;
    execute_inner(cancel, action, plan, before, npm.as_deref())
}

fn execute_inner(
    cancel: &OwnedKernelHandle,
    action: GrokToolAction,
    plan: Option<GrokNpmInstallPlan>,
    before: Option<Candidate>,
    npm: Option<&Path>,
) -> Result<ToolOperationResult, HelperErrorCode> {
    let preflight = action == GrokToolAction::Preflight;
    if preflight
        && before
            .as_ref()
            .is_some_and(|item| item.owner == ClaudeOwner::Native)
    {
        // The host rejects conversion of a Native installation. No npm
        // destination, Node runtime or runnable version is required for that.
        return Ok(ToolOperationResult::observed(
            true,
            Some(GrokOwner::Native),
            None,
        ));
    }
    if action == GrokToolAction::Observe {
        return Ok(ToolOperationResult::observed(
            before.is_some(),
            before.as_ref().map(|item| match item.owner {
                ClaudeOwner::Npm => GrokOwner::Npm,
                ClaudeOwner::Native | ClaudeOwner::External => GrokOwner::Native,
            }),
            observed_version(cancel, before.as_ref())?,
        ));
    }
    if !preflight {
        match (action, before.as_ref()) {
            (GrokToolAction::Install, None) => {}
            (GrokToolAction::Update, Some(item)) if item.owner == ClaudeOwner::Npm => {
                let local = optional_probe(version(cancel, item))?;
                if let Some(local) = local.filter(|local| {
                    plan.as_ref()
                        .is_some_and(|plan| version_is_at_least(local, plan.version()))
                }) {
                    let mut result =
                        ToolOperationResult::observed(true, Some(GrokOwner::Npm), Some(local));
                    result.outcome = fyagent_user_helper::GrokOutcome::NoChange;
                    return Ok(result);
                }
            }
            (GrokToolAction::Update, None) => return Err(HelperErrorCode::ToolNotDetected),
            _ => {
                return Err(HelperErrorCode::ToolOwnerMismatch);
            }
        }
    }
    let npm = npm.ok_or(HelperErrorCode::ToolHostMissing)?;
    let node = npm
        .parent()
        .map(|directory| directory.join("node.exe"))
        .filter(|path| path.is_file())
        .or_else(|| find_path_program(&["node.exe"]))
        .ok_or(HelperErrorCode::ToolHostMissing)?;
    let (node_version, _) = run_grok_binary(cancel, &node, &["--version"], grok_version_timeout())?;
    if parse_npm_major(node_version.trim().trim_start_matches('v'))
        .is_none_or(|major| major < CLAUDE_MIN_NODE_MAJOR)
    {
        return Err(HelperErrorCode::ToolHostMissing);
    }
    let (node_arch, _) = run_grok_binary(
        cancel,
        &node,
        &["-p", "process.arch"],
        grok_version_timeout(),
    )?;
    let expected_arch = match std::env::consts::ARCH {
        "aarch64" => "arm64",
        "x86_64" => "x64",
        _ => return Err(HelperErrorCode::ToolHostMissing),
    };
    if node_arch.trim() != expected_arch {
        return Err(HelperErrorCode::ToolHostMissing);
    }
    let prefix = npm_prefix(cancel, npm)?;
    ensure_install_directory_writable(&prefix)?;
    if let Some(before) = &before {
        let actual =
            std::fs::canonicalize(&prefix).map_err(|_| HelperErrorCode::ToolOwnerMismatch)?;
        let expected = before
            .entry
            .parent()
            .and_then(|directory| std::fs::canonicalize(directory).ok())
            .ok_or(HelperErrorCode::ToolOwnerMismatch)?;
        if actual != expected {
            return Err(HelperErrorCode::ToolOwnerMismatch);
        }
    }
    if observe_candidate(cancel, Some(npm))? != before {
        return Err(HelperErrorCode::ToolOwnerMismatch);
    }
    if preflight {
        let destination =
            inspect_npm_destination(cancel, npm, plan.as_ref(), OfficialNpmTool::Claude)?;
        return Ok(ToolOperationResult::observed(
            before.is_some(),
            before.as_ref().map(|_| GrokOwner::Npm),
            observed_version(cancel, before.as_ref())?,
        )
        .with_npm_destination(destination));
    }
    let plan = plan.ok_or(HelperErrorCode::ToolExecutionFailed)?;
    execute_npm_plan(cancel, npm, OfficialNpmTool::Claude, &plan)?;
    // Inspect the admitted npm prefix even when a newly installed launcher has
    // not yet appeared on a reopened terminal's PATH.
    let binary = prefix
        .join("node_modules")
        .join("@anthropic-ai")
        .join("claude-code")
        .join("bin")
        .join("claude.exe");
    let after = Candidate {
        entry: prefix.join("claude.cmd"),
        binary,
        owner: ClaudeOwner::Npm,
    };
    let actual = version(cancel, &after)?;
    if actual != plan.version() {
        return Err(HelperErrorCode::ToolExecutionFailed);
    }
    let mut result = ToolOperationResult::observed(true, Some(GrokOwner::Npm), Some(actual));
    result.outcome = if action == GrokToolAction::Install {
        fyagent_user_helper::GrokOutcome::Installed
    } else {
        fyagent_user_helper::GrokOutcome::Updated
    };
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn native_preflight_reports_ownership_without_npm_or_node() {
        let cancel = LocalSignal::new().unwrap();
        let entry = PathBuf::from(r"C:\Users\Alice\.local\bin\claude.exe");
        let native = Candidate {
            binary: entry.clone(),
            entry,
            owner: ClaudeOwner::Native,
        };
        let result = execute_inner(
            &cancel.0,
            GrokToolAction::Preflight,
            None,
            Some(native),
            None,
        )
        .unwrap();
        let frame = encode_frame(&HelperMessage::ToolResult(result)).unwrap();
        assert_eq!(
            fyagent_user_helper::decode_frame(&frame).unwrap(),
            HelperMessage::ToolResult(ToolOperationResult::observed(
                true,
                Some(GrokOwner::Native),
                None
            ))
        );
        assert_eq!(
            execute_inner(&cancel.0, GrokToolAction::Preflight, None, None, None),
            Err(HelperErrorCode::ToolHostMissing)
        );
    }
}
