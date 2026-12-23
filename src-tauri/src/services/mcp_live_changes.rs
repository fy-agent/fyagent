//! Compensation for a locked MCP upsert or toggle, including its final SQLite write.

use super::McpService;
use crate::app_config::{McpServer, McpTargetId};
use crate::{config, error::AppError, mcp};
use sha2::{Digest, Sha256};
use std::path::PathBuf;
use zeroize::Zeroizing;

struct LiveChange {
    target: McpTargetId,
    enabled: bool,
    path: PathBuf,
    before: Zeroizing<Option<Vec<u8>>>,
}

impl LiveChange {
    fn capture(target: McpTargetId, enabled: bool) -> Result<Self, AppError> {
        let path = mcp::live_config_path(target)?;
        let before = Zeroizing::new(config::read_user_file(&path)?);
        Ok(Self {
            target,
            enabled,
            path,
            before,
        })
    }

    fn restore(&self, postimage: Option<&str>) -> Result<(), AppError> {
        config::validate_user_file_path(&self.path)?;
        config::restore_file_preimage_if_owned(&self.path, self.before.as_deref(), postimage)
    }
}

pub(super) fn apply_and_commit(
    server: &McpServer,
    targets: impl IntoIterator<Item = (McpTargetId, bool)>,
    preserve_existing_live: bool,
    draft: Option<&super::SnapshotDraft>,
    commit: impl FnOnce() -> Result<(), AppError>,
) -> Result<bool, AppError> {
    // Capture every file before invoking even the first vendor adapter.
    let changes = targets
        .into_iter()
        .map(|(target, enabled)| {
            LiveChange::capture(target, enabled).map_err(|err| match err {
                AppError::Config(code)
                    if matches!(
                        code.as_str(),
                        "config_file_not_regular"
                            | "config_directory_not_regular"
                            | "config_file_path_invalid"
                            | "config_file_size_or_type_invalid"
                    ) =>
                {
                    AppError::Config(code)
                }
                _ => AppError::Message(format!(
                    "无法读取 {} 的现有 MCP 配置，本次未修改配置",
                    target.as_str()
                )),
            })
        })
        .collect::<Result<Vec<_>, _>>()?;

    if preserve_existing_live {
        for change in changes.iter().filter(|change| change.enabled) {
            if mcp::live_config_contains_id(
                change.target,
                &change.path,
                change.before.as_deref(),
                &server.id,
            )? {
                return Ok(false);
            }
        }
    }
    let mut written = Vec::new();
    let result = (|| {
        for change in changes {
            let target = change.target;
            config::validate_user_file_path(&change.path)?;
            let initial = change
                .before
                .as_deref()
                .map(|bytes| format!("{:x}", Sha256::digest(bytes)));
            if draft.is_some_and(|d| d.preimage_hash(&change.path).as_ref() != Some(&initial)) {
                return Err(AppError::Conflict(config::display_user_path(&change.path)));
            }
            let scope = config::file_restore_scope(vec![(change.path.clone(), initial.clone())])?;
            let result = if change.enabled {
                McpService::sync_server_to_target(server, &target)
            } else {
                McpService::remove_server_from_target(&server.id, &target)
            };

            // The writer advances the scoped hash only after a verified write.
            // Sampling the live file here could claim an external edit as ours.
            let after = scope.expected_hash(&change.path).ok_or_else(|| {
                AppError::Message(format!(
                    "无法确认 {} 的写入状态，回滚未完成",
                    target.as_str()
                ))
            })?;
            if initial != after {
                written.push((change, after));
            }
            result.map_err(|err| match err {
                AppError::Config(code) if code == "config_external_change" => {
                    AppError::Conflict(format!(
                        "{} 的 MCP 配置已被外部修改，本次写入已停止",
                        target.as_str()
                    ))
                }
                AppError::Config(code) if code == "config_recovery_required" => AppError::Message(
                    format!("{} 的 MCP 无法确认配置归属，回滚未完成", target.as_str()),
                ),
                _ => AppError::Message(format!("{} 的 MCP 配置更新失败", target.as_str())),
            })?;
        }
        commit()
    })();

    result.map(|()| true).map_err(|error| {
        let mut failures = Vec::new();
        for (change, postimage) in written.iter().rev() {
            if let Err(reason) = change.restore(postimage.as_deref()) {
                let detail = match &reason {
                    AppError::Config(code) if code == "config_external_change" => "已保留外部修改",
                    AppError::Config(code)
                        if matches!(
                            code.as_str(),
                            "config_file_not_regular" | "config_directory_not_regular"
                        ) =>
                    {
                        "文件或父目录已被外部替换，已保留当前状态"
                    }
                    _ => "无法恢复原配置",
                };
                failures.push(format!("{}（{detail}）", change.target.as_str()));
            }
        }
        if failures.is_empty() {
            error
        } else {
            AppError::Message(format!(
                "{error}；以下目标回滚未完成：{}",
                failures.join("、")
            ))
        }
    })
}
