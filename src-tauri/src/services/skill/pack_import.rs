//! Install one portable Skill without adopting an existing directory by name.
use super::{skill_state_write_guard, update, SkillService, VendorTreeSnapshot};
use crate::app_config::{InstalledSkill, SkillTargetId};
use crate::database::Database;
use anyhow::{anyhow, bail, Context, Result};
use std::{fs, io, path::Path};

impl SkillService {
    pub(crate) fn import_pack_skill(
        db: &Database,
        mut skill: InstalledSkill,
        omitted_large_files: usize,
        completeness_verified: bool,
        write_staged: impl FnOnce(&Path) -> Result<()>,
    ) -> Result<Vec<String>> {
        let _guard = skill_state_write_guard();
        let root = Self::get_ssot_dir()?;
        let dest = root.join(Self::require_valid_directory(&skill.directory)?);
        Self::require_writable_skill_path(&dest)?;
        fs::create_dir_all(&root)?;
        let stage = tempfile::Builder::new()
            .prefix(".fyagent-import-staging-")
            .tempdir_in(&root)?;
        let incoming = stage.path().join("new");
        let backup = root.join(format!(".fyagent-import-backup-{}", uuid::Uuid::new_v4()));
        fs::create_dir(&incoming)?;
        write_staged(&incoming)?;
        Self::validate_sync_source_dir(&incoming, &skill.directory)?;
        let after = Self::scan_vendor_tree(&incoming)?;
        // Pack projection may have omitted binaries and large files. Record
        // the local installation, never the exporting machine's discovery hash.
        skill.content_hash = Some(Self::compute_dir_hash(&incoming)?);

        let rows = db.get_all_installed_skills()?;
        let previous = rows.get(&skill.id);
        let skill_dir_key = Self::directory_collision_key(&skill.directory);
        if previous.is_some_and(|row| row.directory != skill.directory)
            || rows.values().any(|row| {
                row.id != skill.id && Self::directory_collision_key(&row.directory) == skill_dir_key
            })
        {
            bail!("目录或安装 ID 已归属其他 Skill，已保留原记录和目录");
        }
        if update::is_pending(&skill.id)? {
            bail!("此 Skill 有尚未完成的更新，已保留原记录和目录");
        }

        let before = match fs::symlink_metadata(&dest) {
            Ok(_) if omitted_large_files > 0 => {
                bail!("导入冲突：迁移包省略了 {omitted_large_files} 个文件，已保留现有 Skill 安装、应用副本和数据库记录");
            }
            Ok(_) if !completeness_verified => {
                bail!(
                    "导入冲突：无法确认迁移包中的 Skill 文件是否完整，已保留现有安装、应用副本和数据库记录"
                );
            }
            Ok(_) => {
                let baseline = previous
                    .ok_or_else(|| anyhow!("同名目录未受 FyAgent 管理，已保留"))?
                    .content_hash
                    .as_ref()
                    .ok_or_else(|| anyhow!("受管记录缺少内容摘要，无法确认目录未被修改，已保留"))?;
                let snapshot = Self::scan_vendor_tree(&dest)?;
                if !covered_by_discovery_hash(&snapshot)
                    || Self::compute_dir_hash(&dest)? != *baseline
                {
                    bail!("目录包含外部修改或原摘要未覆盖的内容，已保留");
                }
                Some(snapshot)
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => None,
            Err(error) => return Err(error.into()),
        };

        Self::require_writable_skill_path(&dest)?;
        if before.is_some() {
            rename_new_directory(&dest, &backup).context("暂存原 Skill 目录失败")?;
        }
        let mut published = false;
        let commit = (|| -> Result<()> {
            if let Some(old) = &before {
                if !old.has_same_content(&Self::scan_vendor_tree(&backup)?) {
                    bail!("原 Skill 在导入期间发生变化");
                }
            }
            rename_new_directory(&incoming, &dest).context("发布已校验的 Skill 目录失败")?;
            published = true;
            if !after.has_same_content(&Self::scan_vendor_tree(&dest)?) {
                bail!("发布后的 Skill 内容发生变化");
            }
            db.save_skill(&skill).context("注册 Skill 失败")?;
            Ok(())
        })();

        if let Err(error) = commit {
            let restore = (|| -> Result<()> {
                if published {
                    if !after.has_same_content(&Self::scan_vendor_tree(&dest)?) {
                        bail!("发布目录已有外部修改");
                    }
                    fs::rename(&dest, &incoming)?;
                }
                if before.is_some() {
                    rename_new_directory(&backup, &dest)?;
                }
                Ok(())
            })();
            if let Err(restore) = restore {
                if before.is_some() {
                    bail!(
                        "{error:#}；恢复未完成：{restore:#}；原目录备份保留于 {}",
                        backup.display()
                    );
                }
                bail!(
                    "{error:#}；恢复未完成：{restore:#}；请检查 {}",
                    dest.display()
                );
            }
            return Err(error);
        }

        let mut warnings = Vec::new();
        if let Some(old) = &before {
            let cleanup = (|| -> Result<()> {
                Self::require_writable_skill_path(&backup)?;
                if !old.has_same_content(&Self::scan_vendor_tree(&backup)?) {
                    bail!("原目录在替换后又被修改");
                }
                Ok(fs::remove_dir_all(&backup)?)
            })();
            if let Err(error) = cleanup {
                warnings.push(format!(
                    "Skill 已导入，原目录备份清理失败：{}：{error:#}",
                    backup.display()
                ));
            }
        }
        for target in skill.apps.enabled_targets() {
            let old_copy = before
                .as_ref()
                .filter(|_| previous.is_some_and(|row| row.apps.is_enabled_for_target(&target)));
            if let Err(error) =
                Self::project_imported_skill(&root, &skill.directory, &target, old_copy, &after)
            {
                warnings.push(format!(
                    "同步 Skill「{}」到 {} 失败：{error:#}",
                    skill.name,
                    target.as_str()
                ));
            }
        }
        if let Some(previous) = previous {
            for target in previous.apps.enabled_targets() {
                if skill.apps.is_enabled_for_target(&target) {
                    continue;
                }
                if let Err(error) =
                    Self::remove_pre_import_copy(&root, &skill, &target, before.as_ref())
                {
                    warnings.push(format!(
                        "清理 Skill「{}」在 {} 的旧副本失败：{error:#}",
                        skill.name,
                        target.as_str()
                    ));
                }
            }
        }
        if let Err(error) = stage.close() {
            warnings.push(format!(
                "Skill「{}」已导入，暂存目录清理失败：{error}",
                skill.name
            ));
        }
        Ok(warnings)
    }

    fn remove_pre_import_copy(
        root: &Path,
        skill: &InstalledSkill,
        target: &SkillTargetId,
        before: Option<&VendorTreeSnapshot>,
    ) -> Result<()> {
        let app_dir = Self::get_distinct_app_skills_dir(root, target)?;
        let dest = app_dir.join(&skill.directory);
        let metadata = match fs::symlink_metadata(&dest) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
            Err(error) => return Err(error.into()),
            Ok(metadata) => metadata,
        };
        // Different apps may share a custom skills root.
        for enabled in skill.apps.enabled_targets() {
            if Self::paths_alias(&app_dir, &Self::get_target_skills_dir(&enabled)?) {
                return Ok(());
            }
        }
        Self::require_writable_skill_path(&app_dir)?;
        let source = root.join(&skill.directory);
        if super::skill_metadata_is_link(&metadata) {
            return Self::unlink_ssot_projection_link(&dest, &source);
        }
        Self::require_writable_skill_path(&dest)?;
        let old = before.ok_or_else(|| anyhow!("缺少原 Skill 目录，已保留应用副本"))?;
        if !old.has_same_content(&Self::scan_vendor_tree(&dest)?) {
            bail!("应用副本已有外部修改，已保留原目录");
        }
        if target.requires_copy() {
            Self::remove_vendor_dest(&crate::config::get_home_dir(), &dest)
        } else {
            Self::remove_path(&dest)
        }
    }

    fn project_imported_skill(
        root: &Path,
        directory: &str,
        target: &SkillTargetId,
        before: Option<&VendorTreeSnapshot>,
        after: &VendorTreeSnapshot,
    ) -> Result<()> {
        let app_dir = Self::get_distinct_app_skills_dir(root, target)?;
        Self::require_writable_skill_path(&app_dir)?;
        let source = root.join(directory);
        let dest = app_dir.join(directory);
        match fs::symlink_metadata(&dest) {
            Ok(metadata) => {
                if super::skill_metadata_is_link(&metadata) {
                    if !Self::is_exact_ssot_projection_link(&dest, &source, &metadata) {
                        return Self::require_writable_skill_path(&dest);
                    }
                    // A live link to this exact SSOT may remain only on link-capable targets.
                    if !target.requires_copy() {
                        return Ok(());
                    }
                    return Self::replace_ssot_link_with_vendor_copy(&source, &dest, directory);
                }
                Self::require_writable_skill_path(&dest)?;
                let current = Self::scan_vendor_tree(&dest)?;
                if after.has_same_content(&current) {
                    return Ok(());
                }
                if !before.is_some_and(|old| old.has_same_content(&current)) {
                    bail!("同名目标的归属或内容无法确认，已保留原目录");
                }
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(error.into()),
        }
        Self::sync_skill_projection(directory, target, before.is_some())
    }

    fn replace_ssot_link_with_vendor_copy(
        source: &Path,
        dest: &Path,
        directory: &str,
    ) -> Result<()> {
        let trusted_home = crate::config::get_home_dir();
        let parent = Self::ensure_vendor_target_parent(&trusted_home, dest)?;
        Self::require_writable_skill_path(source)?;
        let metadata = fs::symlink_metadata(dest)?;
        if !Self::is_exact_ssot_projection_link(dest, source, &metadata) {
            return Self::require_writable_skill_path(dest);
        }
        let backup_link = parent.join(format!(
            ".{}.vendor-link-old-{}",
            Self::sanitize_backup_segment(directory),
            uuid::Uuid::new_v4()
        ));
        if fs::symlink_metadata(&backup_link).is_ok() {
            bail!("Vendor Skill 临时链接备份路径冲突");
        }
        rename_new_directory(dest, &backup_link).context("暂存旧 Vendor Skill 链接失败")?;
        if let Err(error) = Self::replace_vendor_dest_with_copy(source, dest, directory, false) {
            if fs::symlink_metadata(dest).is_err() {
                let _ = rename_new_directory(&backup_link, dest);
            }
            return Err(error);
        }
        Self::unlink_ssot_projection_link(&backup_link, source)
    }
}

// Legacy DB hashes cover visible files, but do not describe dotfiles or
// empty directories. A matching hash cannot authorize deleting those entries.
fn covered_by_discovery_hash(tree: &VendorTreeSnapshot) -> bool {
    tree.entries.iter().enumerate().all(|(i, entry)| {
        !entry
            .relative
            .file_name()
            .is_some_and(|name| name.to_string_lossy().starts_with('.'))
            && (entry.content_hash.is_some()
                || tree
                    .entries
                    .get(i + 1)
                    .is_some_and(|next| next.relative.starts_with(&entry.relative)))
    })
}

// POSIX rename can silently replace an empty directory created by an
// external tool between our check and publication (or rollback).
#[cfg(target_os = "macos")]
pub(super) fn rename_new_directory(from: &Path, to: &Path) -> io::Result<()> {
    use std::{ffi::CString, os::unix::ffi::OsStrExt};
    let from = CString::new(from.as_os_str().as_bytes())?;
    let to = CString::new(to.as_os_str().as_bytes())?;
    // SAFETY: both NUL-terminated path buffers live through the call.
    if unsafe { libc::renamex_np(from.as_ptr(), to.as_ptr(), libc::RENAME_EXCL) } != 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

#[cfg(windows)]
pub(super) fn rename_new_directory(from: &Path, to: &Path) -> io::Result<()> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Storage::FileSystem::MoveFileExW;
    let wide = |path: &Path| -> io::Result<Vec<u16>> {
        let mut name: Vec<_> = path.as_os_str().encode_wide().collect();
        if name.contains(&0) {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        name.push(0);
        Ok(name)
    };
    let from = wide(from)?;
    let to = wide(to)?;
    // SAFETY: both buffers are NUL-terminated. Zero flags refuse replacement
    // and cross-volume copies; the move stays on the staging volume.
    if unsafe { MoveFileExW(from.as_ptr(), to.as_ptr(), 0) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn directory_publication_preserves_a_newly_created_empty_destination() {
        let root = tempfile::tempdir().unwrap();
        let original = root.path().join("original");
        let destination = root.path().join("destination");
        fs::create_dir(&original).unwrap();
        fs::create_dir(&destination).unwrap();
        fs::write(original.join("content"), b"staged").unwrap();
        assert!(rename_new_directory(&original, &destination).is_err());
        assert_eq!(fs::read(original.join("content")).unwrap(), b"staged");
        assert_eq!(fs::read_dir(destination).unwrap().count(), 0);
    }
}
