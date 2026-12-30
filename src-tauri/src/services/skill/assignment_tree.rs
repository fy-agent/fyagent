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
    pub(super) fn capture(path: &Path, source: &Path) -> Result<Self> {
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
                Ok(Self::ProjectionAlias(target))
            };
        }
        ensure!(metadata.is_dir(), "Skill 快照只接受目录");
        let scan = SkillService::scan_vendor_tree(path)?;
        ensure!(
            scan.total_bytes <= 32 * 1024 * 1024,
            "Skill 快照目录超过 32 MiB"
        );
        let mut entries = Vec::with_capacity(scan.entries.len());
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
        self.install_staged(path, source, expected, scratch, &new)
    }

    fn install_staged(
        &self,
        path: &Path,
        source: &Path,
        expected: &Tree,
        scratch: tempfile::TempDir,
        new: &Path,
    ) -> Result<()> {
        let old = scratch.path().join("old");
        if *expected != Self::Missing {
            fs::rename(path, &old)?;
        }
        let installed = (|| -> Result<()> {
            if *self != Self::Missing {
                fs::rename(new, path)?;
            }
            ensure!(
                Self::capture(path, source)? == *self,
                "Skill 目录恢复后已变更"
            );
            Ok(())
        })();
        if let Err(error) = installed {
            if *expected != Self::Missing {
                // A failed readback may be an external edit. Never displace it.
                if !matches!(fs::symlink_metadata(path), Err(e) if e.kind() == ErrorKind::NotFound)
                    || fs::rename(&old, path).is_err()
                {
                    let _ = scratch.keep();
                    return Err(anyhow!("{error}，原目录保存在 {}", old.display()));
                }
            }
            return Err(error);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[serial_test::parallel]
    fn failed_skill_install_readback_preserves_original_and_external_edit() {
        for unreadable in [false, true] {
            let temp = tempfile::tempdir().unwrap();
            let root = temp.path().canonicalize().unwrap();
            let source = root.join("source");
            let path = root.join("projection");
            fs::create_dir(&path).unwrap();
            fs::write(path.join("SKILL.md"), b"original").unwrap();
            let original = Tree::capture(&path, &source).unwrap();
            let scratch = tempfile::tempdir_in(&root).unwrap();
            let new = scratch.path().join("new");
            let old = scratch.path().join("old");
            original.materialize(&new, &source).unwrap();
            let desired = Tree::capture(&new, &source).unwrap();
            // Change the staged entry after validation, before the final rename.
            if unreadable {
                fs::remove_dir_all(&new).unwrap();
                fs::write(&new, b"external").unwrap();
            } else {
                fs::write(new.join("SKILL.md"), b"external").unwrap();
            }
            let error = desired
                .install_staged(&path, &source, &original, scratch, &new)
                .unwrap_err();
            assert!(error.to_string().contains(&old.display().to_string()));
            assert_eq!(fs::read(old.join("SKILL.md")).unwrap(), b"original");
            let edited = if unreadable {
                path
            } else {
                path.join("SKILL.md")
            };
            assert_eq!(fs::read(edited).unwrap(), b"external");
        }
    }
}
