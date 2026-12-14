//! Local, fixed-name file checks only. No shell, process, or package lookup.
use std::path::PathBuf;
#[derive(Debug, serde::Serialize, PartialEq)]
pub(crate) struct Availability {
    node: bool,
    npx: bool,
}

pub(crate) fn probe() -> Availability {
    inspect(&super::build_tool_search_paths_from("node", None))
}

fn inspect(paths: &[PathBuf]) -> Availability {
    let exists = |tool: &str| {
        paths
            .iter()
            .filter(|dir| dir.is_absolute())
            .take(256)
            .any(|dir| {
                #[cfg(target_os = "windows")]
                if !crate::windows_runtime::is_local_command_path(dir) {
                    return false;
                }
                super::tool_executable_candidates(tool, dir)
                    .iter()
                    .any(|path| {
                        #[cfg(target_os = "windows")]
                        if !matches!(
                            path.extension().and_then(|e| e.to_str()),
                            Some("exe" | "cmd")
                        ) {
                            return false;
                        }
                        path.is_file() && super::is_executable_file(path)
                    })
            })
    };
    Availability {
        node: exists("node"),
        npx: exists("npx"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn fixed_mcp_runtime_probe_only_reads_executable_metadata() {
        let dir = tempfile::tempdir().unwrap();
        let paths = vec![dir.path().to_owned()];
        assert_eq!(
            inspect(&paths),
            Availability {
                node: false,
                npx: false
            }
        );
        let node = dir
            .path()
            .join(if cfg!(windows) { "node.exe" } else { "node" });
        let npx = dir
            .path()
            .join(if cfg!(windows) { "npx.cmd" } else { "npx" });
        std::fs::create_dir(&node).unwrap();
        let marker = dir.path().join("unexpected");
        std::fs::write(
            &npx,
            format!("#!/bin/sh\necho ran > \"{}\"\n", marker.display()),
        )
        .unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&npx, std::fs::Permissions::from_mode(0o644)).unwrap();
            assert!(!inspect(&paths).npx);
            std::fs::set_permissions(&npx, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        assert_eq!(
            inspect(&paths),
            Availability {
                node: false,
                npx: true
            }
        );
        assert!(!marker.exists());
    }
}
