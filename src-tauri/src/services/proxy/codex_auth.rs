use super::Value;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct CodexAuthFileSnapshot {
    contents: Option<Vec<u8>>,
}

impl CodexAuthFileSnapshot {
    pub(super) fn capture() -> Result<Self, String> {
        let path = crate::codex_config::get_codex_auth_path();
        match std::fs::read(&path) {
            Ok(contents) => Ok(Self {
                contents: Some(contents),
            }),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                Ok(Self { contents: None })
            }
            Err(error) => Err(format!(
                "读取 Codex auth 失败 ({}): {error}",
                path.display()
            )),
        }
    }

    pub(super) fn value(&self) -> Result<Option<Value>, String> {
        self.contents
            .as_deref()
            .map(serde_json::from_slice)
            .transpose()
            .map_err(|error| format!("读取 Codex auth 失败: {error}"))
    }
}

/// Owns the exact auth.json generation observed at restore start.
///
/// A plain compare-then-write is unsafe because Codex can replace auth.json
/// between those two operations. We instead atomically move the current path
/// aside, compare the moved bytes, and only install a replacement if the path
/// is still vacant. A newer Codex login therefore always wins.
pub(super) struct CodexAuthFileTransaction {
    path: std::path::PathBuf,
    quarantined: Option<std::path::PathBuf>,
    installed: Option<Vec<u8>>,
    finished: bool,
}

impl CodexAuthFileTransaction {
    pub(super) fn begin(expected: &CodexAuthFileSnapshot) -> Result<Self, String> {
        let path = crate::codex_config::get_codex_auth_path();
        let mut transaction = Self {
            path: path.clone(),
            quarantined: None,
            installed: None,
            finished: false,
        };

        let Some(expected_contents) = expected.contents.as_deref() else {
            return match std::fs::read(&path) {
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(transaction),
                Ok(_) => Err(Self::changed_error()),
                Err(error) => Err(format!(
                    "读取 Codex auth 失败 ({}): {error}",
                    path.display()
                )),
            };
        };

        // The no-clobber install/rollback protocol below requires hard links.
        // Probe before moving the live credentials so unsupported custom Codex
        // directories fail closed with auth.json still in place.
        let probe = Self::unique_sibling_path(&path, "restore-probe")?;
        match std::fs::hard_link(&path, &probe) {
            Ok(()) => {
                std::fs::remove_file(&probe).map_err(|error| {
                    format!(
                        "清理 Codex auth 事务能力探针失败 ({}): {error}",
                        probe.display()
                    )
                })?;
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                return Err(Self::changed_error());
            }
            Err(error) => {
                return Err(format!(
                    "Codex auth 所在文件系统不支持安全恢复，原凭据未修改 ({}): {error}",
                    path.display()
                ));
            }
        }

        let quarantine = Self::unique_sibling_path(&path, "restore-backup")?;
        match std::fs::rename(&path, &quarantine) {
            Ok(()) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                return Err(Self::changed_error());
            }
            Err(error) => {
                return Err(format!(
                    "认领 Codex auth 失败 ({}): {error}",
                    path.display()
                ));
            }
        }
        transaction.quarantined = Some(quarantine.clone());

        let actual = std::fs::read(&quarantine).map_err(|error| {
            format!(
                "读取已认领的 Codex auth 失败 ({}): {error}",
                quarantine.display()
            )
        })?;
        if actual != expected_contents {
            let restore_result = transaction.restore_quarantined_if_vacant();
            transaction.finished = true;
            return match restore_result {
                Ok(()) => Err(Self::changed_error()),
                Err(restore_error) => Err(format!(
                    "{}; 恢复较新的 Codex auth 失败: {restore_error}",
                    Self::changed_error()
                )),
            };
        }

        Ok(transaction)
    }

    pub(super) fn install(&mut self, replacement: Option<Vec<u8>>) -> Result<(), String> {
        let Some(contents) = replacement else {
            return Ok(());
        };

        if let Some(parent) = self.path.parent() {
            std::fs::create_dir_all(parent).map_err(|error| {
                format!("创建 Codex auth 目录失败 ({}): {error}", parent.display())
            })?;
        }
        let temporary = Self::unique_sibling_path(&self.path, "restore-new")?;
        let write_result = (|| -> Result<(), String> {
            let mut options = std::fs::OpenOptions::new();
            options.write(true).create_new(true);
            #[cfg(target_os = "macos")]
            {
                use std::os::unix::fs::OpenOptionsExt;
                options.mode(0o600);
            }
            let mut file = options.open(&temporary).map_err(|error| {
                format!(
                    "创建 Codex auth 临时文件失败 ({}): {error}",
                    temporary.display()
                )
            })?;
            use std::io::Write;
            file.write_all(&contents)
                .and_then(|_| file.flush())
                .map_err(|error| {
                    format!(
                        "写入 Codex auth 临时文件失败 ({}): {error}",
                        temporary.display()
                    )
                })?;
            drop(file);

            match std::fs::hard_link(&temporary, &self.path) {
                Ok(()) => Ok(()),
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
                    Err(Self::changed_error())
                }
                Err(error) => Err(format!(
                    "安装 Codex auth 失败 ({}): {error}",
                    self.path.display()
                )),
            }
        })();
        let _ = std::fs::remove_file(&temporary);

        if let Err(error) = write_result {
            // If Codex created a newer path while the expected generation was
            // quarantined, never put the older generation back over it.
            if self.path.exists() {
                self.discard_quarantined();
                self.finished = true;
            }
            return Err(error);
        }

        self.installed = Some(contents);
        Ok(())
    }

    pub(super) fn commit(mut self) -> Result<(), String> {
        self.discard_quarantined();
        self.finished = true;
        Ok(())
    }

    pub(super) fn rollback(mut self) -> Result<(), String> {
        let result = self.rollback_inner();
        self.finished = true;
        result
    }

    fn rollback_inner(&mut self) -> Result<(), String> {
        if let Some(installed) = self.installed.take() {
            let replacement_quarantine = Self::unique_sibling_path(&self.path, "restore-rollback")?;
            match std::fs::rename(&self.path, &replacement_quarantine) {
                Ok(()) => {
                    let current = std::fs::read(&replacement_quarantine).map_err(|error| {
                        format!(
                            "读取待回滚 Codex auth 失败 ({}): {error}",
                            replacement_quarantine.display()
                        )
                    })?;
                    if current == installed {
                        std::fs::remove_file(&replacement_quarantine).map_err(|error| {
                            format!(
                                "删除待回滚 Codex auth 失败 ({}): {error}",
                                replacement_quarantine.display()
                            )
                        })?;
                    } else {
                        // Codex replaced our installed generation. Restore that
                        // newer file if the path is still vacant and discard the
                        // old expected generation.
                        Self::restore_file_if_vacant(&replacement_quarantine, &self.path)?;
                        self.discard_quarantined();
                        return Ok(());
                    }
                }
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                    // A concurrent logout removed our generation. Missing auth
                    // is newer state too; do not resurrect the old credentials.
                    self.discard_quarantined();
                    return Ok(());
                }
                Err(error) => {
                    return Err(format!(
                        "回滚 Codex auth 失败 ({}): {error}",
                        self.path.display()
                    ));
                }
            }
        }

        self.restore_quarantined_if_vacant()
    }

    fn restore_quarantined_if_vacant(&mut self) -> Result<(), String> {
        let Some(quarantined) = self.quarantined.take() else {
            return Ok(());
        };
        Self::restore_file_if_vacant(&quarantined, &self.path)
    }

    fn restore_file_if_vacant(
        source: &std::path::Path,
        destination: &std::path::Path,
    ) -> Result<(), String> {
        match std::fs::hard_link(source, destination) {
            Ok(()) => {
                std::fs::remove_file(source).map_err(|error| {
                    format!(
                        "清理 Codex auth 事务文件失败 ({}): {error}",
                        source.display()
                    )
                })?;
                Ok(())
            }
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
                // The destination was recreated by Codex and is newer than the
                // quarantined generation.
                std::fs::remove_file(source).map_err(|remove_error| {
                    format!(
                        "清理旧 Codex auth 事务文件失败 ({}): {remove_error}",
                        source.display()
                    )
                })?;
                Ok(())
            }
            Err(error) => Err(format!(
                "恢复 Codex auth 事务文件失败 ({} -> {}): {error}",
                source.display(),
                destination.display()
            )),
        }
    }

    fn discard_quarantined(&mut self) {
        if let Some(path) = self.quarantined.take() {
            if let Err(error) = std::fs::remove_file(&path) {
                log::warn!(
                    "清理旧 Codex auth 事务文件失败 ({}): {error}",
                    path.display()
                );
            }
        }
    }

    fn unique_sibling_path(
        path: &std::path::Path,
        label: &str,
    ) -> Result<std::path::PathBuf, String> {
        let parent = path
            .parent()
            .ok_or_else(|| format!("无效的 Codex auth 路径: {}", path.display()))?;
        let file_name = path
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or("auth.json");
        Ok(parent.join(format!(
            ".{file_name}.cc-switch-{label}-{}",
            uuid::Uuid::new_v4()
        )))
    }

    fn changed_error() -> String {
        "Codex auth 在恢复期间发生变化；为避免覆盖新凭据，本次恢复已取消，请重试".to_string()
    }
}

impl Drop for CodexAuthFileTransaction {
    fn drop(&mut self) {
        if !self.finished {
            if let Err(error) = self.rollback_inner() {
                log::error!("Codex auth 事务自动回滚失败: {error}");
            }
        }
    }
}
