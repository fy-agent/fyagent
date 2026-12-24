use super::{bulk_assignment, skill_state_read_guard, SkillService};
use crate::app_config::{AppType, InstalledSkill, SkillTargetId};
use crate::database::Database;
use anyhow::Result;
use std::collections::HashMap;
use std::fs;
use std::sync::Arc;

pub(super) fn toggle_app(db: &Arc<Database>, id: &str, app: &AppType, enabled: bool) -> Result<()> {
    let target = SkillTargetId::try_from(app)?;
    toggle_target(db, id, &target, enabled)
}

pub(super) fn toggle_target(
    db: &Arc<Database>,
    id: &str,
    app: &SkillTargetId,
    enabled: bool,
) -> Result<()> {
    bulk_assignment::apply_operations(
        db,
        &[crate::services::batch_toggle::BatchToggleOperation {
            id: id.into(),
            target: app.as_str().into(),
            enabled,
            expected_identity: None,
        }],
    )
    .map(|_| ())
}

pub(super) fn toggle_unlocked_with_readback(
    db: &Arc<Database>,
    id: &str,
    app: &SkillTargetId,
    enabled: bool,
    cache_repos: bool,
    sync_method: super::SyncMethod,
    readback: impl FnOnce() -> Result<()>,
) -> Result<()> {
    // Reject before adoption can create SSOT/SQLite state.
    let (directory, previously_enabled) = if let Some(skill) = db.get_installed_skill(id)? {
        let previously_enabled = skill.apps.is_enabled_for_target(app);
        (skill.directory, previously_enabled)
    } else {
        let observed = SkillService::scan_unmanaged_unlocked(db)?
            .into_iter()
            .find(|item| SkillService::observed_skill_id(&item.directory) == id)
            .ok_or_else(|| anyhow::anyhow!("Skill not found: {id}"))?
            .directory;
        if !enabled {
            SkillService::require_writable_skill_resources(&observed)?;
            anyhow::bail!("无法停用未受管的 Skill {id}，已保留原目录");
        }
        (observed, false)
    };
    if enabled {
        SkillService::require_available_skill_projection(&directory, app, previously_enabled)?;
    } else {
        SkillService::require_writable_skill_target(&directory, app)?;
    }
    let skill = SkillService::adopt_observed(db, id, cache_repos)?;
    let previous = skill.apps.is_enabled_for_target(app);

    if enabled {
        SkillService::sync_skill_projection_inner(
            &skill.directory,
            app,
            previously_enabled,
            !app.requires_copy(),
            sync_method,
        )?;
    } else {
        SkillService::remove_from_target(&skill.directory, app)?;
    }

    readback()?;
    db.change_skill_assignment_flag(id, *app, previous, enabled)?;
    log::info!("Skill {} 的 {:?} 状态已更新为 {}", skill.name, app, enabled);
    Ok(())
}

pub(super) fn sync_to_target(db: &Arc<Database>, app: &SkillTargetId) -> Result<()> {
    let _state_guard = skill_state_read_guard();
    sync_to_target_unlocked(db, app)
}

// A background refresh can add new managed files, but cannot prove ownership
// of an edited or foreign file. Only an explicit update may replace those.
fn refresh_projection(directory: &str, app: &SkillTargetId) -> Result<()> {
    let directory = SkillService::require_valid_directory(directory)?;
    let source = SkillService::get_ssot_dir()?.join(&directory);
    let dest = SkillService::get_target_skills_dir(app)?.join(&directory);
    if fs::symlink_metadata(&dest).is_ok_and(|m| m.is_dir() && !super::skill_metadata_is_link(&m)) {
        SkillService::require_writable_skill_path(&source)?;
        let baseline = SkillService::scan_vendor_tree(&source)?;
        let existing = SkillService::scan_vendor_tree(&dest)?;
        for entry in existing.entries {
            let same = baseline
                .entries
                .binary_search_by(|item| item.relative.cmp(&entry.relative))
                .is_ok_and(|i| {
                    baseline.entries[i].kind == entry.kind
                        && baseline.entries[i].content_hash == entry.content_hash
                });
            if !same {
                return Err(SkillService::skill_projection_conflict(&dest));
            }
        }
    }
    SkillService::sync_skill_projection(&directory, app, true)
}

/// Caller must hold a Skills state read or write guard.
pub(super) fn sync_to_target_unlocked(db: &Arc<Database>, app: &SkillTargetId) -> Result<()> {
    let skills = db.get_all_installed_skills()?;
    let ssot_dir = SkillService::get_ssot_dir()?;
    let app_dir = SkillService::get_distinct_app_skills_dir(&ssot_dir, app)?;
    SkillService::require_writable_skill_path(&app_dir)?;
    // A saved preference is not evidence that this application exists. This
    // path is also used by storage migration and provider synchronization.
    if !app_dir.parent().is_some_and(|root| {
        fs::symlink_metadata(root).is_ok_and(|m| m.is_dir() && !super::skill_metadata_is_link(&m))
    }) {
        return Ok(());
    }

    if app.requires_copy() {
        for skill in skills.values() {
            if skill.apps.is_enabled_for_target(app) {
                if let Err(err) = refresh_projection(&skill.directory, app) {
                    log::warn!(
                        "同步 skill {} 到 {app:?} 失败，跳过该条: {err}",
                        skill.directory
                    );
                }
            } else if let Err(err) = SkillService::remove_from_target(&skill.directory, app) {
                log::warn!(
                    "从 {app:?} 安全移除 skill {} 失败，跳过该条: {err}",
                    skill.directory
                );
            }
        }
        return Ok(());
    }

    let indexed_skills: HashMap<String, &InstalledSkill> = skills
        .values()
        .map(|skill| (skill.directory.to_lowercase(), skill))
        .collect();

    if app_dir.exists() {
        for entry in fs::read_dir(&app_dir)? {
            let entry = entry?;
            let path = entry.path();
            let dir_name = entry.file_name().to_string_lossy().to_string();

            if dir_name.starts_with('.') {
                continue;
            }

            if let Some(skill) = indexed_skills.get(&dir_name.to_lowercase()) {
                if !skill.apps.is_enabled_for_target(app) {
                    if entry.file_name() != std::ffi::OsStr::new(&skill.directory) {
                        log::warn!("Skill {dir_name} 与受管目录名称仅大小写相近，保留 {path:?}");
                    } else {
                        SkillService::remove_from_target(&skill.directory, app)?;
                    }
                }
                continue;
            }

            if SkillService::is_symlink_to_ssot(&path, &ssot_dir) {
                SkillService::remove_path(&path)?;
            }
        }
    }

    for skill in skills.values() {
        if skill.apps.is_enabled_for_target(app) {
            if let Err(err) = refresh_projection(&skill.directory, app) {
                log::warn!(
                    "同步 skill {} 到 {app:?} 失败，跳过该条: {err}",
                    skill.directory
                );
            }
        }
    }

    Ok(())
}

pub(super) fn sync_to_app(db: &Arc<Database>, app: &AppType) -> Result<()> {
    let Ok(target) = SkillTargetId::try_from(app) else {
        return Ok(());
    };
    sync_to_target(db, &target)
}

#[cfg(all(test, target_os = "macos"))]
mod tests {
    use super::*;
    use std::path::Path;

    struct HomeGuard(Option<std::ffi::OsString>);
    impl HomeGuard {
        fn set(home: &Path) -> Self {
            let guard = Self(std::env::var_os("FYAGENT_TEST_HOME"));
            std::env::set_var("FYAGENT_TEST_HOME", home);
            crate::settings::reload_settings().unwrap();
            guard
        }
    }
    impl Drop for HomeGuard {
        fn drop(&mut self) {
            match self.0.take() {
                Some(value) => std::env::set_var("FYAGENT_TEST_HOME", value),
                None => std::env::remove_var("FYAGENT_TEST_HOME"),
            }
            crate::settings::reload_settings().unwrap();
        }
    }

    #[test]
    #[serial_test::serial]
    fn disabling_unmanaged_skill_under_linked_parent_is_read_only() {
        let temp = tempfile::tempdir_in(std::env::temp_dir().canonicalize().unwrap()).unwrap();
        let _home = HomeGuard::set(temp.path());
        let outside = temp.path().join("external");
        let skill_dir = outside.join("linked-skill");
        fs::create_dir_all(&skill_dir).unwrap();
        fs::write(
            skill_dir.join("SKILL.md"),
            "---\nname: Linked Skill\n---\nfixture body\n",
        )
        .unwrap();
        let parent = SkillService::get_target_skills_dir(&SkillTargetId::Claude).unwrap();
        assert!(parent.starts_with(temp.path()));
        fs::create_dir_all(parent.parent().unwrap()).unwrap();
        std::os::unix::fs::symlink(&outside, &parent).unwrap();
        let db = Arc::new(Database::memory().unwrap());
        let before = SkillService::scan_vendor_tree(&outside).unwrap();
        let id = SkillService::observed_skill_id("linked-skill");
        for target in [SkillTargetId::Claude, SkillTargetId::Codex] {
            let error = SkillService::toggle_target(&db, &id, &target, false).unwrap_err();
            assert!(
                error.to_string().contains("SKILL_LINK_READ_ONLY"),
                "{error:#}"
            );
        }
        assert!(db.get_all_installed_skills().unwrap().is_empty());
        assert!(!SkillService::get_ssot_dir().unwrap().exists());
        assert_eq!(fs::read_link(&parent).unwrap(), outside);
        assert_eq!(SkillService::scan_vendor_tree(&outside).unwrap(), before);
    }
}
