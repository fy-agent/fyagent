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
        if previous.is_some_and(|row| row.directory != skill.directory)
            || rows.values().any(|row| {
                row.id != skill.id && row.directory.eq_ignore_ascii_case(&skill.directory)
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
        Self::require_writable_skill_path(&app_dir)?;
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
        // If a disabled target still holds a managed symlink to the current SSOT
        // directory, unlink only the symlink (never follow it or touch SSOT bytes)
        // so the disabled target does not keep exposing newly imported content.
        if super::skill_metadata_is_link(&metadata)
            && is_symlink_to_exact_ssot(&dest, &root.join(&skill.directory))
        {
            return remove_link_only(&dest, &metadata)
                .with_context(|| format!("移除已禁用目标的受管符号链接失败: {}", dest.display()));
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
        let dest = app_dir.join(directory);
        let ssot_entry = root.join(directory);
        match fs::symlink_metadata(&dest) {
            Ok(metadata) => {
                if super::skill_metadata_is_link(&metadata) {
                    if is_symlink_to_exact_ssot(&dest, &ssot_entry) {
                        // A live link to this exact SSOT already sees the published bytes,
                        // except for targets that require independent copies.
                        if !target.requires_copy() {
                            return Ok(());
                        }
                        Self::validate_sync_source_dir(&ssot_entry, directory)?;
                        remove_link_only(&dest, &metadata).with_context(|| {
                            format!("移除 copy-only 目标的旧符号链接失败: {}", dest.display())
                        })?;
                        return Self::sync_skill_projection(directory, target, false);
                    }
                    // Symlink does not point to the current SSOT directory: fail closed.
                    Self::require_writable_skill_path(&dest)?;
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
}

fn is_symlink_to_exact_ssot(dest: &Path, ssot_entry: &Path) -> bool {
    match (dest.canonicalize(), ssot_entry.canonicalize()) {
        (Ok(dest_target), Ok(ssot_canonical)) => dest_target == ssot_canonical,
        _ => false,
    }
}

fn remove_link_only(path: &Path, metadata: &fs::Metadata) -> io::Result<()> {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        const FILE_ATTRIBUTE_DIRECTORY: u32 = 0x10;
        if metadata.file_attributes() & FILE_ATTRIBUTE_DIRECTORY != 0 {
            fs::remove_dir(path)
        } else {
            fs::remove_file(path)
        }
    }
    #[cfg(target_os = "macos")]
    {
        let _ = metadata;
        fs::remove_file(path)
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

    #[cfg(target_os = "windows")]
    fn create_dir_junction(source: &Path, link: &Path) {
        let output = std::process::Command::new("powershell.exe")
            .args([
                "-NoProfile",
                "-NonInteractive",
                "-Command",
                "New-Item -ItemType Junction -Path $env:I489_LINK -Target $env:I489_SOURCE -ErrorAction Stop | Out-Null",
            ])
            .env("I489_LINK", link)
            .env("I489_SOURCE", source)
            .output()
            .expect("junction helper");
        assert!(
            output.status.success(),
            "junction creation failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
    }

    #[cfg(target_os = "macos")]
    fn create_dir_junction(source: &Path, link: &Path) {
        std::os::unix::fs::symlink(source, link).unwrap();
    }

    struct PackHomeGuard {
        previous_home: Option<std::ffi::OsString>,
        previous_settings: crate::settings::AppSettings,
    }

    impl PackHomeGuard {
        fn set(home: &Path) -> Self {
            let previous_home = std::env::var_os("FYAGENT_TEST_HOME");
            std::env::set_var("FYAGENT_TEST_HOME", home);
            let previous_settings = crate::settings::get_settings();
            crate::settings::update_settings(crate::settings::AppSettings {
                skill_sync_method: crate::services::skill::SyncMethod::Symlink,
                skill_storage_location: crate::services::skill::SkillStorageLocation::FyAgent,
                ..crate::settings::AppSettings::default()
            })
            .expect("isolated settings");
            Self {
                previous_home,
                previous_settings,
            }
        }
    }

    impl Drop for PackHomeGuard {
        fn drop(&mut self) {
            crate::settings::replace_settings_in_memory_for_test(self.previous_settings.clone());
            match self.previous_home.take() {
                Some(v) => std::env::set_var("FYAGENT_TEST_HOME", v),
                None => std::env::remove_var("FYAGENT_TEST_HOME"),
            }
        }
    }

    #[test]
    #[serial_test::serial]
    fn pack_import_replaces_managed_symlink_on_copy_only_target_and_unlinks_disabled_target() {
        let temp = tempfile::tempdir().unwrap();
        // macOS temp dirs live under `/var` (-> `/private/var`), which triggers the ancestor symlink guard.
        #[cfg(target_os = "macos")]
        let home = temp.path().canonicalize().unwrap();
        #[cfg(target_os = "windows")]
        let home = temp.path().to_path_buf();
        let _home = PackHomeGuard::set(&home);
        let db = crate::database::Database::memory().unwrap();
        let root = SkillService::get_ssot_dir().unwrap();
        let directory = "pack-link-skill";
        let ssot_skill = root.join(directory);
        fs::create_dir_all(&ssot_skill).unwrap();
        fs::write(ssot_skill.join("SKILL.md"), "---\nname: old\n---\nold\n").unwrap();
        let old_hash = SkillService::compute_dir_hash(&ssot_skill).unwrap();

        let mut prev_apps = crate::app_config::SkillApps::default();
        prev_apps.set_enabled_for_target(&SkillTargetId::WorkBuddy, true);
        prev_apps.set_enabled_for_target(&SkillTargetId::Claude, true);
        let prev = InstalledSkill {
            id: format!("local:{directory}"),
            name: "pack-link-skill".into(),
            description: None,
            directory: directory.into(),
            repo_owner: None,
            repo_name: None,
            repo_branch: None,
            readme_url: None,
            apps: prev_apps,
            installed_at: 1,
            content_hash: Some(old_hash),
            updated_at: 0,
            path: None,
        };
        db.save_skill(&prev).unwrap();

        let workbuddy_dir = SkillService::get_target_skills_dir(&SkillTargetId::WorkBuddy).unwrap();
        let claude_dir = SkillService::get_target_skills_dir(&SkillTargetId::Claude).unwrap();
        fs::create_dir_all(&workbuddy_dir).unwrap();
        fs::create_dir_all(&claude_dir).unwrap();
        let workbuddy_dest = workbuddy_dir.join(directory);
        let claude_dest = claude_dir.join(directory);
        create_dir_junction(&ssot_skill, &workbuddy_dest);
        create_dir_junction(&ssot_skill, &claude_dest);

        // External symlink on Codex must be preserved (fail closed).
        let external = temp.path().join("external-skill");
        fs::create_dir_all(&external).unwrap();
        fs::write(external.join("SKILL.md"), "---\nname: ext\n---\next\n").unwrap();
        let codex_dir = SkillService::get_target_skills_dir(&SkillTargetId::Codex).unwrap();
        fs::create_dir_all(&codex_dir).unwrap();
        let codex_dest = codex_dir.join(directory);
        create_dir_junction(&external, &codex_dest);

        // Re-import: keep WorkBuddy enabled (copy-only), disable Claude, enable Codex (external link).
        let mut new_apps = crate::app_config::SkillApps::default();
        new_apps.set_enabled_for_target(&SkillTargetId::WorkBuddy, true);
        new_apps.set_enabled_for_target(&SkillTargetId::Codex, true);
        let next = InstalledSkill {
            apps: new_apps,
            ..prev
        };
        let warnings = SkillService::import_pack_skill(&db, next, 0, true, |staged| {
            fs::write(staged.join("SKILL.md"), "---\nname: new\n---\nnew\n")?;
            Ok(())
        })
        .unwrap();

        // WorkBuddy (requires_copy) must now be an independent real directory copy, NOT a link.
        let wb_meta = fs::symlink_metadata(&workbuddy_dest).unwrap();
        assert!(!super::super::skill_metadata_is_link(&wb_meta));
        assert!(fs::read_to_string(workbuddy_dest.join("SKILL.md"))
            .unwrap()
            .contains("new"));

        // Claude (disabled) must have had its managed symlink unlinked without deleting SSOT bytes.
        assert!(fs::symlink_metadata(&claude_dest).is_err());
        assert!(fs::read_to_string(ssot_skill.join("SKILL.md"))
            .unwrap()
            .contains("new"));

        // Codex (unmanaged external link) must remain untouched and emit a warning.
        assert!(super::super::skill_metadata_is_link(
            &fs::symlink_metadata(&codex_dest).unwrap()
        ));
        assert!(fs::read_to_string(external.join("SKILL.md"))
            .unwrap()
            .contains("ext"));
        assert!(
            warnings.iter().any(|w| w.contains("codex")),
            "expected warning for unmanaged codex symlink, got {warnings:?}"
        );
    }
}
