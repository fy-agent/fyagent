//! Oh My Pi (`omp`) persona destination resolver.
//!
//! Resolves the authoritative text instruction target (`AGENTS.md`), stable
//! non-path instance identifier, and missing CLI dependency list without
//! writing files or invoking external commands.

use crate::error::AppError;
use crate::omp_config::context::{resolve_omp_persona, OmpPersonaTarget};
use std::path::Path;

pub(super) fn resolve(project: Option<&Path>) -> Result<super::Destination, AppError> {
    let resolved = resolve_omp_persona(project)?;
    Ok(into_destination(resolved))
}

fn into_destination(target: OmpPersonaTarget) -> super::Destination {
    super::Destination {
        path: target.path,
        instance: target.instance,
        missing: target.missing,
    }
}

#[cfg(test)]
mod tests {
    use super::into_destination;
    use crate::omp_config::context::{
        resolve_omp_persona_with_env, OmpPersonaEnv, OMP_CLI_DEPENDENCY_NAME,
    };
    use std::fs;
    use std::path::{Path, PathBuf};

    struct PersonaOmpHarness {
        _dir: tempfile::TempDir,
        home: PathBuf,
        project: PathBuf,
    }

    impl PersonaOmpHarness {
        fn new() -> Self {
            let dir = tempfile::tempdir().expect("create isolated omp tempdir");
            let root = dir.path().canonicalize().expect("canonical tempdir");
            let home = root.join("home");
            let project = root.join("project");
            fs::create_dir_all(&home).expect("create home");
            fs::create_dir_all(&project).expect("create project");
            Self {
                _dir: dir,
                home,
                project,
            }
        }

        fn env(&self) -> OmpPersonaEnv {
            OmpPersonaEnv {
                home: self.home.clone(),
                cwd: Some(self.project.clone()),
                omp_profile: None,
                pi_profile: None,
                pi_config_dir: None,
                pi_coding_agent_dir: None,
                pi_config_files: None,
                pi_install_dir: None,
                local_app_data: Some(self.home.join("AppData").join("Local")),
                path_dirs: Vec::new(),
                is_windows: false,
                include_system_bins: false,
            }
        }

        fn install_cli(&self) {
            let bin = self.home.join(".local").join("bin").join("omp");
            fs::create_dir_all(bin.parent().expect("bin dir")).expect("create bin dir");
            fs::write(&bin, "#!/bin/sh\necho omp/19.8.2\n").expect("write stub cli");
            #[cfg(target_os = "macos")]
            {
                use std::os::unix::fs::PermissionsExt;
                fs::set_permissions(&bin, fs::Permissions::from_mode(0o755))
                    .expect("mark stub executable");
            }
        }

        fn resolve_dest(
            &self,
            env: &OmpPersonaEnv,
            project: Option<&Path>,
        ) -> Result<super::super::Destination, crate::error::AppError> {
            resolve_omp_persona_with_env(env, project).map(into_destination)
        }
    }

    #[test]
    fn personal_and_project_destinations_distinguish_software_from_config_files() {
        let harness = PersonaOmpHarness::new();
        let env = harness.env();

        // Config directory alone is never treated as installed software.
        let agent_dir = harness.home.join(".omp").join("agent");
        fs::create_dir_all(&agent_dir).unwrap();
        fs::write(agent_dir.join("AGENTS.md"), "# existing\n").unwrap();
        let absent = harness.resolve_dest(&env, None).unwrap();
        assert_eq!(absent.path, agent_dir.join("AGENTS.md"));
        assert_eq!(absent.instance, "default");
        assert_eq!(absent.missing, vec![OMP_CLI_DEPENDENCY_NAME]);

        // Installed CLI with a clean project still resolves without creating files.
        harness.install_cli();
        let project = harness.resolve_dest(&env, Some(&harness.project)).unwrap();
        assert_eq!(project.path, harness.project.join(".omp").join("AGENTS.md"));
        assert_eq!(project.instance, "default");
        assert!(project.missing.is_empty());
        assert!(!harness.project.join(".omp").exists());
    }

    #[test]
    fn profile_and_project_precedence_match_native_omp_rules() {
        let harness = PersonaOmpHarness::new();
        harness.install_cli();

        let mut profile_env = harness.env();
        profile_env.omp_profile = Some("team-1".into());
        profile_env.pi_coding_agent_dir = Some("~/ignored-by-profile".into());
        let personal = harness.resolve_dest(&profile_env, None).unwrap();
        assert_eq!(
            personal.path,
            harness
                .home
                .join(".omp")
                .join("profiles")
                .join("team-1")
                .join("agent")
                .join("AGENTS.md")
        );
        assert_eq!(personal.instance, "team-1");
        assert!(personal.missing.is_empty());

        // Existing standalone AGENTS.md is kept unless shadowed by a higher-priority file.
        fs::write(harness.project.join("AGENTS.md"), "# repo\n").unwrap();
        let standalone = harness
            .resolve_dest(&profile_env, Some(&harness.project))
            .unwrap();
        assert_eq!(standalone.path, harness.project.join("AGENTS.md"));
        assert_eq!(standalone.instance, "team-1");

        // Native .omp/AGENTS.md takes precedence over standalone AGENTS.md.
        fs::create_dir_all(harness.project.join(".omp")).unwrap();
        fs::write(harness.project.join(".omp").join("AGENTS.md"), "# omp\n").unwrap();
        let native = harness
            .resolve_dest(&profile_env, Some(&harness.project))
            .unwrap();
        assert_eq!(native.path, harness.project.join(".omp").join("AGENTS.md"));
    }
}
