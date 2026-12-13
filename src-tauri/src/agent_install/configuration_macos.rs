//! Static evidence for configuration writes. Never run a shell, a discovered
//! binary or an updater while holding an application or snapshot writer lock.
use super::{desktop, AgentCatalogId as Agent};
use std::{
    collections::HashSet,
    fs,
    io::Read,
    os::unix::fs::{MetadataExt, OpenOptionsExt},
    path::{Component, Path, PathBuf},
};

fn regular(path: &Path, executable: bool) -> Option<fs::File> {
    let info = path.symlink_metadata().ok()?;
    if !info.is_file()
        || info.len() == 0
        || info.mode() & 0o002 != 0
        || (executable && info.mode() & 0o111 == 0)
    {
        return None;
    }
    let file = fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)
        .ok()?;
    let opened = file.metadata().ok()?;
    (opened.is_file() && opened.dev() == info.dev() && opened.ino() == info.ino()).then_some(file)
}

fn metadata(path: &Path) -> Option<Vec<u8>> {
    const LIMIT: u64 = 1024 * 1024;
    let mut bytes = vec![];
    regular(path, false)?
        .take(LIMIT + 1)
        .read_to_end(&mut bytes)
        .ok()?;
    (bytes.len() <= LIMIT as usize).then_some(bytes)
}

fn mach_executable(path: &Path) -> bool {
    let Some(mut file) = regular(path, true) else {
        return false;
    };
    let mut head = [0; 32];
    file.read_exact(&mut head).is_ok()
        && matches!(
            u32::from_be_bytes(head[..4].try_into().unwrap()),
            0xcffaedfe | 0xfeedfacf | 0xcafebabe | 0xcafebabf
        )
}

fn bundle_matches(app: &Path, id: &str) -> Option<PathBuf> {
    if app.extension()? != "app" || !app.symlink_metadata().ok()?.is_dir() {
        return None;
    }
    let root = app.canonicalize().ok()?;
    let contents = root.join("Contents");
    let macos = contents.join("MacOS");
    if !contents.symlink_metadata().ok()?.is_dir() || !macos.symlink_metadata().ok()?.is_dir() {
        return None;
    }
    let bytes = metadata(&contents.join("Info.plist"))?;
    let manifest: plist::Value = plist::from_bytes(&bytes).ok()?;
    let dict = manifest.as_dictionary()?;
    if dict.get("CFBundleIdentifier")?.as_string()? != id {
        return None;
    }
    let executable = dict.get("CFBundleExecutable")?.as_string()?;
    let mut parts = Path::new(executable).components();
    if !matches!(parts.next(),Some(Component::Normal(name)) if name == executable)
        || parts.next().is_some()
    {
        return None;
    }
    mach_executable(&macos.join(executable)).then_some(root)
}

pub(super) fn desktop_installed(agent: Agent) -> bool {
    let id = match agent {
        Agent::Codex => crate::codex_desktop::platform::macos::stable_bundle_id(),
        _ => match desktop::macos_bundle_id_for(agent) {
            Some(id) => id,
            None => return false,
        },
    };
    desktop_at(id, desktop::macos_application_roots())
}

fn desktop_at(id: &str, roots: Vec<PathBuf>) -> bool {
    let mut found = HashSet::new();
    for root in roots {
        let Ok(entries) = fs::read_dir(root) else {
            continue;
        };
        for entry in entries.flatten() {
            if let Some(app) = bundle_matches(&entry.path(), id) {
                found.insert(app);
                if found.len() > 1 {
                    return false;
                }
            }
        }
    }
    found.len() == 1
}

fn package_matches(path: &Path, name: &str, tool: &str) -> bool {
    for root in path.ancestors().skip(1).take(5) {
        let Some(bytes) = metadata(&root.join("package.json")) else {
            continue;
        };
        let Ok(package) = serde_json::from_slice::<serde_json::Value>(&bytes) else {
            return false;
        };
        if package["name"].as_str() != Some(name)
            || package["version"]
                .as_str()
                .is_none_or(|v| v.trim().is_empty())
        {
            return false;
        }
        let Some(bin) = package["bin"][tool]
            .as_str()
            .or_else(|| package["bin"].as_str())
        else {
            return false;
        };
        if !Path::new(bin)
            .components()
            .all(|part| matches!(part, Component::Normal(_) | Component::CurDir))
        {
            return false;
        }
        return root
            .join(bin)
            .canonicalize()
            .is_ok_and(|entry| entry == path);
    }
    false
}

pub(crate) fn cli_installed(agent: Agent) -> bool {
    cli_in(agent, crate::config::get_home_dir(), true)
}

fn cli_in(agent: Agent, home: PathBuf, extra_roots: bool) -> bool {
    let (tool, package, native) = match agent {
        Agent::ClaudeCode => (
            "claude",
            "@anthropic-ai/claude-code",
            ".local/share/claude/versions",
        ),
        Agent::GrokBuild => ("grok", "@xai-official/grok", ".grok/bin"),
        Agent::Omp => ("omp", "@oh-my-pi/pi-coding-agent", ".omp/bin"),
        _ => return false,
    };
    let mut roots = vec![
        home.join(".local/bin"),
        home.join(".bun/bin"),
        home.join(native),
    ];
    if extra_roots {
        if let Some(path) = std::env::var_os("PATH") {
            roots.extend(std::env::split_paths(&path));
        }
        if agent == Agent::GrokBuild {
            roots.extend(std::env::var_os("GROK_BIN_DIR").map(PathBuf::from));
        }
        roots.extend([
            PathBuf::from("/usr/local/bin"),
            PathBuf::from("/opt/homebrew/bin"),
        ]);
    }
    let mut seen = HashSet::new();
    for dir in roots {
        if !dir.is_absolute() || dir.starts_with("/Volumes") || dir.starts_with("/Network") {
            continue;
        }
        let Ok(entry) = dir.join(tool).canonicalize() else {
            continue;
        };
        if entry.starts_with("/Volumes")
            || entry.starts_with("/Network")
            || regular(&entry, true).is_none()
        {
            continue;
        }
        if (entry.parent() == Some(home.join(native).as_path()) && mach_executable(&entry))
            || package_matches(&entry, package, tool)
        {
            seen.insert(entry);
        } else {
            return false;
        }
    }
    seen.len() == 1
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    #[test]
    fn review499_bundle_metadata_without_a_main_executable_is_not_installation_evidence() {
        let root = tempfile::tempdir().unwrap();
        let app = root.path().join("Fixture.app");
        let bin = app.join("Contents/MacOS/Fixture");
        fs::create_dir_all(bin.parent().unwrap()).unwrap();
        let info = app.join("Contents/Info.plist");
        let write_info = |entry: &str| {
            fs::write(&info,format!(r#"<plist version="1.0"><dict><key>CFBundleIdentifier</key><string>demo</string><key>CFBundleExecutable</key><string>{entry}</string></dict></plist>"#)).unwrap()
        };
        write_info("Fixture");
        assert!(bundle_matches(&app, "demo").is_none());
        fs::write(&bin, b"placeholder").unwrap();
        fs::set_permissions(&bin, fs::Permissions::from_mode(0o755)).unwrap();
        assert!(bundle_matches(&app, "demo").is_none());
        fs::copy("/usr/bin/true", &bin).unwrap();
        assert!(bundle_matches(&app, "demo").is_some());
        assert!(bundle_matches(&app, "other").is_none());
        write_info("../MacOS/Fixture");
        assert!(bundle_matches(&app, "demo").is_none());
    }

    #[test]
    fn review499_grok_internal_link_must_reach_an_official_native_layout() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().canonicalize().unwrap();
        let link = home.join(".grok/bin/grok");
        let download = home.join(".grok/downloads/grok-macos-aarch64");
        fs::create_dir_all(link.parent().unwrap()).unwrap();
        fs::create_dir_all(download.parent().unwrap()).unwrap();
        fs::copy("/usr/bin/true", &download).unwrap();
        std::os::unix::fs::symlink(&download, &link).unwrap();
        assert!(cli_in(Agent::GrokBuild, home.clone(), false));
        fs::remove_file(&link).unwrap();
        let foreign = download.with_file_name("unrelated");
        fs::rename(download, &foreign).unwrap();
        std::os::unix::fs::symlink(foreign, link).unwrap();
        assert!(!cli_in(Agent::GrokBuild, home, false));
    }

    #[test]
    fn review499_no_desktop_install_from_a_redirected_root() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let foreign = root.join("share");
        let link = root.join("Applications");
        let contents = foreign.join("Fixture.app/Contents");
        fs::create_dir_all(contents.join("MacOS")).unwrap();
        fs::copy("/usr/bin/true", contents.join("MacOS/Fixture")).unwrap();
        fs::write(contents.join("Info.plist"),r#"<plist version="1.0"><dict><key>CFBundleIdentifier</key><string>demo</string><key>CFBundleExecutable</key><string>Fixture</string></dict></plist>"#).unwrap();
        std::os::unix::fs::symlink(&foreign, &link).unwrap();
        assert!(desktop_at("demo", vec![foreign]));
        assert!(!desktop_at("demo", vec![link]));
    }
}
