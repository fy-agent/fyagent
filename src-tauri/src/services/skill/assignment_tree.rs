//! A Skill projection is a directory (including empty subdirectories) or an owned leaf link.
//! Read no tree through a link or linked ancestor, even for a forced restore.
use super::{
    skill_metadata_is_link, vendor_open_directory, vendor_open_regular_file, SkillService,
    VendorTreeEntryKind,
};
use anyhow::{anyhow, ensure, Result};
use base64::{engine::general_purpose::STANDARD, Engine};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::{ErrorKind, Read},
    path::{Path, PathBuf},
};

#[derive(Debug, thiserror::Error)]
#[error("SKILL_LINK_READ_ONLY")]
pub(super) struct UnownedProjectionLink;

#[derive(Debug, thiserror::Error)]
#[error("{0}")]
pub(super) struct SnapshotLimitExceeded(pub(super) &'static str);

pub(super) const MAX_SINGLE_TREE_BYTES: u64 = 32 * 1024 * 1024;
pub(super) const MAX_BATCH_SNAPSHOT_BYTES: usize = 64 * 1024 * 1024;

#[cfg(test)]
static TEST_BATCH_SNAPSHOT_LIMIT: std::sync::atomic::AtomicUsize =
    std::sync::atomic::AtomicUsize::new(0);

pub(super) fn batch_snapshot_limit() -> usize {
    #[cfg(test)]
    {
        let limit = TEST_BATCH_SNAPSHOT_LIMIT.load(std::sync::atomic::Ordering::SeqCst);
        if limit > 0 {
            return limit;
        }
    }
    MAX_BATCH_SNAPSHOT_BYTES
}

#[cfg(test)]
pub(super) struct TestBatchLimitGuard(usize);

#[cfg(test)]
impl TestBatchLimitGuard {
    pub(super) fn set(limit: usize) -> Self {
        let prev = TEST_BATCH_SNAPSHOT_LIMIT.swap(limit, std::sync::atomic::Ordering::SeqCst);
        Self(prev)
    }
}

#[cfg(test)]
impl Drop for TestBatchLimitGuard {
    fn drop(&mut self) {
        TEST_BATCH_SNAPSHOT_LIMIT.store(self.0, std::sync::atomic::Ordering::SeqCst);
    }
}

#[cfg(test)]
type ReplaceReadbackHook = Box<dyn FnOnce(&Path) -> Result<()> + Send>;

#[cfg(test)]
static TEST_REPLACE_READBACK_HOOK: std::sync::Mutex<Option<ReplaceReadbackHook>> =
    std::sync::Mutex::new(None);

#[cfg(test)]
pub(super) fn set_replace_readback_hook_for_test(hook: Option<ReplaceReadbackHook>) {
    *TEST_REPLACE_READBACK_HOOK
        .lock()
        .unwrap_or_else(|e| e.into_inner()) = hook;
}

#[cfg(test)]
fn run_replace_readback_hook(path: &Path) -> Result<()> {
    let hook = TEST_REPLACE_READBACK_HOOK
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .take();
    if let Some(hook) = hook {
        hook(path)?;
    }
    Ok(())
}

fn estimated_entry_stored_size(relative: &Path, file_bytes: Option<u64>) -> usize {
    let encoded_len = file_bytes.map_or(0, |size| {
        usize::try_from(size.div_ceil(3).saturating_mul(4)).unwrap_or(usize::MAX)
    });
    relative
        .as_os_str()
        .len()
        .saturating_add(encoded_len)
        .saturating_add(64)
}

#[derive(Clone, Serialize, Deserialize, PartialEq, Eq)]
pub(super) enum Tree {
    Missing,
    // Only a leaf pointing to the exact SSOT entry is representable.
    ProjectionLink,
    // Keep the link text of an equivalent pre-existing link for drift detection.
    ProjectionAlias(PathBuf),
    Directory(Vec<Entry>),
}

#[derive(Clone, Serialize, Deserialize, PartialEq, Eq)]
pub(super) struct Entry {
    relative: PathBuf,
    mode: u32,
    bytes: Option<String>,
}

#[cfg(target_os = "macos")]
fn mode(metadata: &fs::Metadata) -> u32 {
    use std::os::unix::fs::PermissionsExt;
    metadata.permissions().mode() & 0o777
}
#[cfg(target_os = "windows")]
fn mode(metadata: &fs::Metadata) -> u32 {
    u32::from(metadata.permissions().readonly())
}

fn set_mode(path: &Path, mode: u32) -> Result<()> {
    let mut permissions = fs::metadata(path)?.permissions();
    #[cfg(target_os = "macos")]
    {
        use std::os::unix::fs::PermissionsExt;
        permissions.set_mode(mode & 0o777);
    }
    #[cfg(target_os = "windows")]
    permissions.set_readonly(mode != 0);
    fs::set_permissions(path, permissions)?;
    Ok(())
}

fn normalize_projection_link_target(path: &Path) -> PathBuf {
    #[cfg(target_os = "windows")]
    if let Some(raw) = path.to_str() {
        if let Some(unc) = raw.strip_prefix(r"\\?\UNC\") {
            return PathBuf::from(format!(r"\\{unc}"));
        }
        if let Some(stripped) = raw.strip_prefix(r"\\?\") {
            return PathBuf::from(stripped);
        }
    }
    path.to_path_buf()
}

impl Tree {
    /// Lightweight preflight size estimator matching `Tree::stored_size` without
    /// reading file contents or allocating Base64 buffers.
    pub(super) fn estimate_stored_size(path: &Path, source: &Path) -> Result<usize> {
        SkillService::require_writable_skill_path(
            path.parent().ok_or_else(|| anyhow!("无效的 Skill 路径"))?,
        )?;
        let metadata = match fs::symlink_metadata(path) {
            Ok(meta) => meta,
            Err(err) if err.kind() == ErrorKind::NotFound => return Ok(0),
            Err(err) => return Err(err.into()),
        };
        if skill_metadata_is_link(&metadata) {
            let target = fs::read_link(path)?;
            ensure!(
                SkillService::is_current_skill_projection_link(path, source, &metadata),
                UnownedProjectionLink
            );
            return if normalize_projection_link_target(&target)
                == normalize_projection_link_target(source)
            {
                Ok(0)
            } else {
                Ok(target.as_os_str().len().saturating_add(64))
            };
        }
        ensure!(metadata.is_dir(), "Skill 快照只接受目录");
        let scan = SkillService::scan_vendor_tree(path)?;
        if scan.total_bytes > MAX_SINGLE_TREE_BYTES {
            return Err(SnapshotLimitExceeded("Skill 快照目录超过 32 MiB").into());
        }
        Ok(scan.entries.iter().fold(0usize, |acc, entry| {
            let bytes = (entry.kind == VendorTreeEntryKind::File).then_some(entry.identity.size);
            acc.saturating_add(estimated_entry_stored_size(&entry.relative, bytes))
        }))
    }

    pub(super) fn capture(path: &Path, source: &Path) -> Result<Self> {
        Self::capture_within_budget(path, source, usize::MAX)
    }

    pub(super) fn capture_within_budget(
        path: &Path,
        source: &Path,
        remaining_budget: usize,
    ) -> Result<Self> {
        SkillService::require_writable_skill_path(
            path.parent().ok_or_else(|| anyhow!("无效的 Skill 路径"))?,
        )?;
        let metadata = match fs::symlink_metadata(path) {
            Ok(meta) => meta,
            Err(err) if err.kind() == ErrorKind::NotFound => return Ok(Self::Missing),
            Err(err) => return Err(err.into()),
        };
        if skill_metadata_is_link(&metadata) {
            let target = fs::read_link(path)?;
            ensure!(
                SkillService::is_current_skill_projection_link(path, source, &metadata),
                UnownedProjectionLink
            );
            ensure!(fs::read_link(path)? == target, "Skill 链接已变更");
            return if normalize_projection_link_target(&target)
                == normalize_projection_link_target(source)
            {
                Ok(Self::ProjectionLink)
            } else {
                let alias_size = target.as_os_str().len().saturating_add(64);
                if alias_size > remaining_budget {
                    return Err(SnapshotLimitExceeded("Skill 批量快照超过 64 MiB").into());
                }
                Ok(Self::ProjectionAlias(target))
            };
        }
        ensure!(metadata.is_dir(), "Skill 快照只接受目录");
        let scan = SkillService::scan_vendor_tree(path)?;
        if scan.total_bytes > MAX_SINGLE_TREE_BYTES {
            return Err(SnapshotLimitExceeded("Skill 快照目录超过 32 MiB").into());
        }
        let estimated = scan.entries.iter().fold(0usize, |acc, entry| {
            let bytes = (entry.kind == VendorTreeEntryKind::File).then_some(entry.identity.size);
            acc.saturating_add(estimated_entry_stored_size(&entry.relative, bytes))
        });
        if estimated > remaining_budget {
            return Err(SnapshotLimitExceeded("Skill 批量快照超过 64 MiB").into());
        }
        let mut entries = Vec::with_capacity(scan.entries.len());
        let mut accumulated = 0usize;
        for entry in &scan.entries {
            let item = path.join(&entry.relative);
            let metadata = fs::symlink_metadata(&item)?;
            let bytes = if entry.kind == VendorTreeEntryKind::File {
                let (file, identity) = vendor_open_regular_file(&item)?;
                ensure!(identity == entry.identity, "Skill 文件已变更");
                let mut bytes = Vec::new();
                file.take(identity.size + 1).read_to_end(&mut bytes)?;
                let digest: [u8; 32] = Sha256::digest(&bytes).into();
                ensure!(Some(digest) == entry.content_hash, "Skill 文件已变更");
                Some(STANDARD.encode(bytes))
            } else {
                None
            };
            accumulated = accumulated.saturating_add(
                entry
                    .relative
                    .as_os_str()
                    .len()
                    .saturating_add(bytes.as_ref().map_or(0, String::len))
                    .saturating_add(64),
            );
            if accumulated > remaining_budget {
                return Err(SnapshotLimitExceeded("Skill 批量快照超过 64 MiB").into());
            }
            entries.push(Entry {
                relative: entry.relative.clone(),
                mode: mode(&metadata),
                bytes,
            });
        }
        ensure!(
            scan == SkillService::scan_vendor_tree(path)?,
            "Skill 目录已变更"
        );
        Ok(Self::Directory(entries))
    }

    pub(super) fn stored_size(&self) -> usize {
        match self {
            Self::ProjectionAlias(target) => target.as_os_str().len() + 64,
            Self::Directory(entries) => entries
                .iter()
                .map(|entry| {
                    entry.relative.as_os_str().len()
                        + entry.bytes.as_ref().map_or(0, String::len)
                        + 64
                })
                .sum(),
            _ => 0,
        }
    }

    pub(super) fn is_projection_link(&self) -> bool {
        matches!(self, Self::ProjectionLink | Self::ProjectionAlias(_))
    }

    /// Projection writers recreate ordinary files with destination permissions.
    pub(super) fn content_digest(&self) -> Result<Option<String>> {
        let Tree::Directory(entries) = self else {
            return Ok(None);
        };
        let mut hash = Sha256::new();
        for entry in entries {
            let encoded = serde_json::to_vec(&(&entry.relative, &entry.bytes))?;
            hash.update((encoded.len() as u64).to_be_bytes());
            hash.update(encoded);
        }
        Ok(Some(format!("{:x}", hash.finalize())))
    }

    pub(super) fn digest(&self) -> Result<String> {
        Ok(format!("{:x}", Sha256::digest(serde_json::to_vec(self)?)))
    }

    fn materialize(&self, path: &Path, source: &Path) -> Result<()> {
        match self {
            Self::Missing => {}
            Self::ProjectionLink => SkillService::create_symlink(source, path)?,
            Self::ProjectionAlias(_) => return Err(anyhow!("SKILL_LINK_READ_ONLY")),
            Self::Directory(entries) => {
                fs::create_dir(path)?;
                for entry in entries {
                    SkillService::validate_vendor_relative_path(&entry.relative)?;
                    if entry.relative.as_os_str().is_empty() {
                        continue;
                    }
                    let item = path.join(&entry.relative);
                    if let Some(bytes) = &entry.bytes {
                        let mut out = fs::OpenOptions::new()
                            .write(true)
                            .create_new(true)
                            .open(&item)?;
                        std::io::Write::write_all(&mut out, &STANDARD.decode(bytes)?)?;
                        out.sync_all()?;
                    } else {
                        fs::create_dir(&item)?;
                    }
                }
                for entry in entries.iter().rev() {
                    set_mode(&path.join(&entry.relative), entry.mode)?;
                }
            }
        }
        Ok(())
    }

    pub(super) fn replace(&self, path: &Path, source: &Path, expected: &Tree) -> Result<()> {
        ensure!(
            Self::capture(path, source)? == *expected,
            "Skill 目录已变更"
        );
        if self == expected {
            return Ok(());
        }
        // Existing equivalent links are observed only. No assignment writes them,
        // so a rollback must not reconstruct or move them.
        ensure!(
            !matches!(expected, Self::ProjectionAlias(_)),
            "SKILL_LINK_READ_ONLY"
        );
        let parent = path.parent().ok_or_else(|| anyhow!("无效 Skill 路径"))?;
        fs::create_dir_all(parent)?;
        let (_parent_handle, parent_id) = vendor_open_directory(parent)?;
        let scratch = tempfile::Builder::new()
            .prefix(".fyagent-undo-")
            .tempdir_in(parent)?;
        let new = scratch.path().join("new");
        let old = scratch.path().join("old");
        self.materialize(&new, source)?;
        ensure!(
            Self::capture(&new, source)? == *self,
            "Skill 暂存目录校验失败"
        );
        ensure!(
            Self::capture(path, source)? == *expected,
            "Skill 目录已变更"
        );
        ensure!(
            vendor_open_directory(parent)?.1.same_object(parent_id),
            "Skill 目标父目录已变更"
        );
        if *expected != Self::Missing {
            fs::rename(path, &old)?;
        }
        if *self != Self::Missing {
            if let Err(error) = fs::rename(&new, path) {
                if *expected != Self::Missing {
                    if let Err(restore) = fs::rename(&old, path) {
                        let retained = scratch.keep();
                        return Err(anyhow!(
                            "{error}，原目录保存在 {}：{restore}",
                            retained.display()
                        ));
                    }
                }
                return Err(error.into());
            }
        }
        let readback = (|| -> Result<()> {
            #[cfg(test)]
            run_replace_readback_hook(path)?;
            ensure!(
                Self::capture(path, source)? == *self,
                "Skill 目录恢复后已变更"
            );
            Ok(())
        })();
        if let Err(error) = readback {
            let parent_ok =
                vendor_open_directory(parent).is_ok_and(|(_, id)| id.same_object(parent_id));
            if *expected != Self::Missing {
                // Never drop `scratch` while `old` still holds the user's original
                // tree. Move back to `path` if safe; otherwise keep `scratch/old`.
                if !parent_ok {
                    let retained = scratch.keep();
                    return Err(anyhow!(
                        "{error}，原目录保存在 {}",
                        retained.join("old").display()
                    ));
                }
                let failed_new = scratch.path().join("failed");
                let cleared = if *self == Self::Missing {
                    match fs::symlink_metadata(path) {
                        Err(e) if e.kind() == ErrorKind::NotFound => Ok(()),
                        _ => Err(std::io::Error::new(
                            ErrorKind::AlreadyExists,
                            "目标路径已被新建内容占用",
                        )),
                    }
                } else {
                    fs::rename(path, &failed_new)
                };
                match cleared {
                    Ok(()) => {
                        if let Err(restore_err) = fs::rename(&old, path) {
                            let retained = scratch.keep();
                            return Err(anyhow!(
                                "{error}，原目录保存在 {}：{restore_err}",
                                retained.join("old").display()
                            ));
                        }
                        let restored_ok =
                            Self::capture(path, source).is_ok_and(|observed| observed == *expected);
                        if !restored_ok {
                            let retained = scratch.keep();
                            return Err(anyhow!(
                                "{error}，已尝试恢复原目录但校验失败，暂存目录位于 {}",
                                retained.display()
                            ));
                        }
                        let had_foreign_write = *self != Self::Missing
                            && fs::symlink_metadata(&failed_new).is_ok()
                            && Self::capture(&failed_new, source)
                                .map_or(true, |observed| observed != *self);
                        if had_foreign_write {
                            let retained = scratch.keep();
                            return Err(anyhow!(
                                "{error}，已恢复原目录，冲突内容保留在 {}",
                                retained.join("failed").display()
                            ));
                        }
                    }
                    Err(clear_err) => {
                        let retained = scratch.keep();
                        return Err(anyhow!(
                            "{error}，原目录保存在 {}：{clear_err}",
                            retained.join("old").display()
                        ));
                    }
                }
            } else if *self != Self::Missing
                && parent_ok
                && Self::capture(path, source).is_ok_and(|observed| observed == *self)
            {
                let failed_new = scratch.path().join("failed");
                let _ = fs::rename(path, &failed_new);
            }
            return Err(error);
        }
        Ok(())
    }
}
