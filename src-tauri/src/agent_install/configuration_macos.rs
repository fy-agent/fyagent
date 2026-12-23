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

// Snapshot the mount list without requesting fresh statistics from any mount.
// Reject remote/autofs prefixes *before* metadata, even for symlink targets.
struct LocalPaths(Vec<PathBuf>);

impl LocalPaths {
    fn capture() -> Option<Self> {
        use std::os::unix::ffi::OsStringExt;
        // SAFETY: A null buffer with zero size returns only the record count.
        let count = unsafe { libc::getfsstat(std::ptr::null_mut(), 0, libc::MNT_NOWAIT) };
        if !(1..=4096).contains(&count) {
            return None;
        }
        let mut mounts = vec![std::mem::MaybeUninit::<libc::statfs>::uninit(); count as usize + 8];
        let bytes = std::mem::size_of_val(mounts.as_slice()).try_into().ok()?;
        // SAFETY: The allocation has room for exactly 'bytes' bytes of statfs
        // records. Only the initialized prefix is accessed below.
        let count = unsafe { libc::getfsstat(mounts.as_mut_ptr().cast(), bytes, libc::MNT_NOWAIT) };
        if count <= 0 || count as usize >= mounts.len() {
            return None;
        }
        let mut blocked = vec![];
        for record in mounts.into_iter().take(count as usize) {
            // SAFETY: getfsstat initialized the returned records.
            let m = unsafe { record.assume_init() };
            let flags = m.f_flags as i32;
            if flags & libc::MNT_LOCAL != 0 && flags & libc::MNT_AUTOMOUNTED == 0 {
                continue;
            }
            let len = m.f_mntonname.iter().position(|c| *c == 0)?;
            let raw = m.f_mntonname[..len].iter().map(|c| *c as u8).collect();
            let path = PathBuf::from(std::ffi::OsString::from_vec(raw));
            if !path.is_absolute() {
                return None;
            }
            blocked.push(PathBuf::from(path.to_str()?.to_lowercase()));
        }
        Some(Self(blocked))
    }

    fn allows(&self, path: &Path) -> bool {
        let Some(value) = path.to_str() else {
            return false;
        };
        let lower = value.to_lowercase();
        let path = Path::new(&lower);
        ![
            "/volumes",
            "/network",
            "/net",
            "/home",
            "/automount",
            "/system/volumes",
            "/dev",
        ]
        .iter()
        .any(|p| path.starts_with(p))
            && !lower.contains("/library/cloudstorage")
            && !lower.contains("/library/mobile documents")
            && !self.0.iter().any(|prefix| path.starts_with(prefix))
    }

    fn resolve(&self, path: &Path, links: u8) -> Option<PathBuf> {
        use std::os::macos::fs::MetadataExt as MacMetadata;
        if !path.is_absolute() {
            return None;
        }
        let mut parts = path.components();
        let mut current = PathBuf::from("/");
        while let Some(part) = parts.next() {
            match part {
                Component::Normal(name) => current.push(name),
                Component::CurDir | Component::RootDir => continue,
                Component::ParentDir => {
                    if !current.pop() {
                        return None;
                    }
                    continue;
                }
                _ => return None,
            }
            if !self.allows(&current) {
                return None;
            }
            let info = current.symlink_metadata().ok()?;
            // SF_DATALESS files can initiate an iCloud download on open.
            if info.st_flags() & 0x4000_0000 != 0 {
                return None;
            }
            if info.is_symlink() {
                let remaining = links.checked_sub(1)?;
                let next = current
                    .parent()?
                    .join(fs::read_link(&current).ok()?)
                    .join(parts.as_path());
                return self.resolve(&next, remaining);
            }
        }
        Some(current)
    }
}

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
        .custom_flags(libc::O_NOFOLLOW_ANY | libc::O_NONBLOCK)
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

fn bundle_matches(local: &LocalPaths, app: &Path, id: &str) -> Option<PathBuf> {
    let root = local.resolve(app, 0)?;
    if app.extension()? != "app" || !app.symlink_metadata().ok()?.is_dir() {
        return None;
    }

    let contents = root.join("Contents");
    let macos = contents.join("MacOS");
    local.resolve(&macos, 0)?;
    if !contents.symlink_metadata().ok()?.is_dir() || !macos.symlink_metadata().ok()?.is_dir() {
        return None;
    }
    let bytes = metadata(&local.resolve(&contents.join("Info.plist"), 0)?)?;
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
    mach_executable(&local.resolve(&macos.join(executable), 0)?).then_some(root)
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
    let Some(local) = LocalPaths::capture() else {
        return false;
    };
    let mut found = HashSet::new();
    for root in roots {
        if local.resolve(&root, 0).is_none() {
            continue;
        }
        let Ok(entries) = fs::read_dir(root) else {
            continue;
        };
        for entry in entries.flatten() {
            if let Some(app) = bundle_matches(&local, &entry.path(), id) {
                found.insert(app);
                if found.len() > 1 {
                    return false;
                }
            }
        }
    }
    found.len() == 1
}

fn package_matches(local: &LocalPaths, path: &Path, name: &str, tool: &str) -> bool {
    for root in path.ancestors().skip(1).take(5) {
        let Some(bytes) = local
            .resolve(&root.join("package.json"), 0)
            .and_then(|p| metadata(&p))
        else {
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
        return local
            .resolve(&root.join(bin), 0)
            .is_some_and(|entry| entry == path);
    }
    false
}

pub(crate) fn cli_installed(agent: Agent) -> bool {
    cli_in(agent, crate::config::get_home_dir(), true)
}

fn cli_in(agent: Agent, home: PathBuf, extra_roots: bool) -> bool {
    let Some(local) = LocalPaths::capture() else {
        return false;
    };
    let Some(home) = local.resolve(&home, 8) else {
        return false;
    };
    let (tool, package, native) = match agent {
        Agent::ClaudeCode => (
            "claude",
            "@anthropic-ai/claude-code",
            ".local/share/claude/versions",
        ),
        Agent::GrokBuild => ("grok", "@xai-official/grok", ".grok/bin"),
        Agent::Codex => ("codex", "@openai/codex", ".npm-global/bin"),
        Agent::OpenCode => ("opencode", "opencode-ai", ".opencode/bin"),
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
        if !cfg!(test) {
            roots.extend([
                PathBuf::from("/usr/local/bin"),
                PathBuf::from("/opt/homebrew/bin"),
            ]);
        }
    }
    let mut seen = HashSet::new();
    for dir in roots {
        let Some(entry) = local.resolve(&dir.join(tool), 12) else {
            continue;
        };
        if regular(&entry, true).is_none() {
            continue;
        }
        // Persona text is shared by CLI and desktop. One verified reader
        // is enough. An unrelated secondary launcher must not veto it.
        if matches!(agent, Agent::Codex | Agent::OpenCode) {
            if package_matches(&local, &entry, package, tool)
                || (entry.file_name().is_some_and(|name| name == tool) && mach_executable(&entry))
            {
                return true;
            }
            continue;
        }
        let grok_download = agent == Agent::GrokBuild
            && dir == home.join(".grok/bin")
            && entry.parent() == Some(home.join(".grok/downloads").as_path())
            && matches!(
                entry.file_name().and_then(|n| n.to_str()),
                Some("grok-macos-aarch64" | "grok-macos-x64" | "grok-macos-x86_64")
            );
        if ((entry.parent() == Some(home.join(native).as_path()) || grok_download)
            && mach_executable(&entry))
            || package_matches(&local, &entry, package, tool)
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
        let app = root.path().canonicalize().unwrap().join("Fixture.app");
        let local = LocalPaths::capture().unwrap();
        let bin = app.join("Contents/MacOS/Fixture");
        fs::create_dir_all(bin.parent().unwrap()).unwrap();
        let info = app.join("Contents/Info.plist");
        let write_info = |entry: &str| {
            fs::write(&info,format!(r#"<plist version="1.0"><dict><key>CFBundleIdentifier</key><string>demo</string><key>CFBundleExecutable</key><string>{entry}</string></dict></plist>"#)).unwrap()
        };
        write_info("Fixture");
        assert!(bundle_matches(&local, &app, "demo").is_none());
        fs::write(&bin, b"placeholder").unwrap();
        fs::set_permissions(&bin, fs::Permissions::from_mode(0o755)).unwrap();
        assert!(bundle_matches(&local, &app, "demo").is_none());
        fs::copy("/usr/bin/true", &bin).unwrap();
        assert!(bundle_matches(&local, &app, "demo").is_some());
        assert!(bundle_matches(&local, &app, "other").is_none());
        write_info("../MacOS/Fixture");
        assert!(bundle_matches(&local, &app, "demo").is_none());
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

    #[test]
    fn review499_redirected_cli_cannot_cross_a_disallowed_mount() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let remote = root.join("mount");
        fs::create_dir(&remote).unwrap();
        fs::copy("/usr/bin/true", remote.join("grok")).unwrap();
        let entry = root.join("grok");
        std::os::unix::fs::symlink("mount/grok", &entry).unwrap();
        let mut paths = LocalPaths::capture().unwrap();
        assert_eq!(paths.resolve(&entry, 8), Some(remote.join("grok")));
        paths
            .0
            .push(PathBuf::from(remote.to_str().unwrap().to_lowercase()));
        assert_eq!(paths.resolve(&entry, 8), None);
        assert_eq!(paths.resolve(&remote, 0), None);
    }
}
