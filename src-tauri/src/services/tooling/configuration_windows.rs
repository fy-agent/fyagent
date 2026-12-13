//! Read-only configuration evidence. No PATH discovery, subprocess, registry
//! update or launch authority. Keep every file open while checking its peers.
use std::{
    fs::{File, OpenOptions},
    io::{self, Read},
    os::windows::{fs::OpenOptionsExt, io::AsRawHandle},
    path::Path,
};

use crate::{services::external_agents::AgentCatalogId, windows_runtime};
use fyagent_user_helper::grok_npm::{GrokNpmRegistry, OfficialNpmTool};
use windows::{
    core::{Owned, PCWSTR},
    Win32::{
        Foundation::{HANDLE, HLOCAL},
        Security::{
            Authorization::{ConvertStringSidToSidW, GetSecurityInfo, SE_FILE_OBJECT},
            EqualSid, OWNER_SECURITY_INFORMATION, PSECURITY_DESCRIPTOR, PSID,
        },
        Storage::FileSystem::{
            GetFileInformationByHandle, GetFileType, QueryDosDeviceW, BY_HANDLE_FILE_INFORMATION,
            FILE_ATTRIBUTE_OFFLINE, FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS,
            FILE_ATTRIBUTE_RECALL_ON_OPEN, FILE_ATTRIBUTE_REPARSE_POINT,
            FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_NO_RECALL, FILE_FLAG_OPEN_REPARSE_POINT,
            FILE_LIST_DIRECTORY, FILE_READ_ATTRIBUTES, FILE_SHARE_READ, FILE_TYPE_DISK,
        },
    },
};

pub(crate) fn with_shell_user(
    probe: impl FnOnce(&windows_runtime::WindowsInteractiveUserContext) -> bool,
) -> bool {
    let Some(context) = windows_runtime::interactive_user_context() else {
        return false;
    };
    // Verify the frozen session/SID before and after the synchronous read.
    // Resolving known folders again could follow a redirected profile.
    windows_runtime::with_snapshot_user(|| (), || Ok(probe(context))).unwrap_or(false)
        && windows_runtime::with_snapshot_user(|| (), || Ok(())).is_ok()
}

fn ordinary_component(component: &str) -> bool {
    let stem = component
        .split('.')
        .next()
        .unwrap_or_default()
        .trim_end()
        .to_ascii_uppercase();
    !component.is_empty()
        && !component.ends_with(['.', ' '])
        && !component.contains([':', '"', '*', '?', '|', '<', '>', '%'])
        && !component.chars().any(char::is_control)
        && !matches!(
            stem.as_str(),
            "CON" | "AUX" | "PRN" | "NUL" | "CONIN$" | "CONOUT$"
        )
        && !["LPT", "COM"].iter().any(|prefix| {
            stem.strip_prefix(*prefix).is_some_and(|suffix| {
                suffix.chars().count() == 1 && "0123456789¹²³".contains(suffix)
            })
        })
}

pub(crate) fn local_path(path: &Path) -> bool {
    let Some(text) = path.to_str() else {
        return false;
    };
    let bytes = text.as_bytes();
    if bytes.len() <= 3
        || !bytes[0].is_ascii_alphabetic()
        || bytes[1] != b':'
        || !matches!(bytes[2], b'\\' | b'/')
        || !text[3..].split(['/', '\\']).all(ordinary_component)
    {
        return false;
    }
    // Reject mapped and SUBST drives before resolving any path on the drive.
    let drive = [u16::from(bytes[0]), b':' as u16, 0];
    let mut target = [0u16; 512];
    if unsafe { QueryDosDeviceW(PCWSTR(drive.as_ptr()), Some(&mut target)) } == 0 {
        return false;
    }
    let end = target.iter().position(|c| *c == 0).unwrap_or(target.len());
    String::from_utf16_lossy(&target[..end])
        .strip_prefix(r"\Device\HarddiskVolume")
        .is_some_and(|suffix| !suffix.is_empty() && suffix.bytes().all(|c| c.is_ascii_digit()))
        && windows_runtime::is_local_command_path(path)
}

pub(crate) struct LocalFile {
    file: File,
    _parents: Vec<File>,
}

impl LocalFile {
    pub(crate) fn open(path: &Path) -> io::Result<Self> {
        if !local_path(path) {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        let mut parents = Vec::new();
        let ancestors = path.ancestors().skip(1).collect::<Vec<_>>();
        for parent in ancestors.into_iter().rev() {
            parents.push(open_component(parent, true)?);
        }
        Ok(Self {
            file: open_component(path, false)?,
            _parents: parents,
        })
    }

    fn if_present(path: &Path) -> io::Result<Option<Self>> {
        match Self::open(path) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
            result => result.map(Some),
        }
    }

    fn for_user(path: &Path, sid: &str) -> Option<Self> {
        let file = Self::open(path).ok()?;
        file.is_owned_by(sid).then_some(file)
    }

    fn is_owned_by(&self, sid: &str) -> bool {
        let mut owner = PSID::default();
        let mut descriptor = PSECURITY_DESCRIPTOR::default();
        let status = unsafe {
            GetSecurityInfo(
                HANDLE(self.file.as_raw_handle()),
                SE_FILE_OBJECT,
                OWNER_SECURITY_INFORMATION,
                Some(&mut owner),
                None,
                None,
                None,
                Some(&mut descriptor),
            )
        };
        if status.0 != 0 || descriptor.0.is_null() {
            return false;
        }
        let _descriptor = unsafe { Owned::new(HLOCAL(descriptor.0)) };
        let sid = sid.encode_utf16().chain(Some(0)).collect::<Vec<_>>();
        let mut expected = PSID::default();
        if unsafe { ConvertStringSidToSidW(PCWSTR(sid.as_ptr()), &mut expected) }.is_err() {
            return false;
        }
        let _sid = unsafe { Owned::new(HLOCAL(expected.0)) };
        !owner.0.is_null() && unsafe { EqualSid(owner, expected) }.is_ok()
    }

    fn read_prefix(&self, max: u64) -> Option<Vec<u8>> {
        let mut bytes = Vec::new();
        (&self.file).take(max).read_to_end(&mut bytes).ok()?;
        Some(bytes)
    }
}

fn open_component(path: &Path, directory: bool) -> io::Result<File> {
    let mut options = OpenOptions::new();
    let flags = FILE_FLAG_OPEN_NO_RECALL | FILE_FLAG_OPEN_REPARSE_POINT;
    if directory {
        // Data access is intentional: metadata-only opens do not participate
        // fully in Windows share checks. Deny replacement during traversal.
        options
            .access_mode((FILE_READ_ATTRIBUTES | FILE_LIST_DIRECTORY).0)
            .custom_flags((FILE_FLAG_BACKUP_SEMANTICS | flags).0);
    } else {
        options.read(true).custom_flags(flags.0);
    }
    let file = options.share_mode(FILE_SHARE_READ.0).open(path)?;
    let handle = HANDLE(file.as_raw_handle());
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    let unsafe_attributes = FILE_ATTRIBUTE_REPARSE_POINT
        | FILE_ATTRIBUTE_OFFLINE
        | FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS
        | FILE_ATTRIBUTE_RECALL_ON_OPEN;
    if unsafe { GetFileType(handle) } != FILE_TYPE_DISK
        || unsafe { GetFileInformationByHandle(handle, &mut info) }.is_err()
        || info.dwFileAttributes & unsafe_attributes.0 != 0
        || file.metadata()?.is_dir() != directory
        || (!directory && info.nNumberOfLinks != 1)
    {
        return Err(io::ErrorKind::InvalidData.into());
    }
    Ok(file)
}

pub(super) fn installed(agent: AgentCatalogId) -> bool {
    with_shell_user(|context| {
        let prefix = context.user_roaming_app_data().join("npm");
        installed_for(
            agent,
            context.user_profile(),
            context.user_local_app_data(),
            &prefix,
            context.canonical_sid(),
        )
    })
}

fn installed_for(
    agent: AgentCatalogId,
    profile: &Path,
    local: &Path,
    prefix: &Path,
    sid: &str,
) -> bool {
    if agent == AgentCatalogId::GrokBuild {
        return grok_installed(profile, local, prefix, sid).unwrap_or(false);
    }
    npm_installation(agent, prefix, sid).is_some()
}

// The Windows native installer copies the download to the default launcher.
// Inspect only the known entry points, never PATH or the download history.
fn grok_installed(profile: &Path, local: &Path, prefix: &Path, sid: &str) -> io::Result<bool> {
    use fyagent_user_helper::grok::{
        grok_windows_executable_names, GROK_LOCAL_APP_DATA_BIN_SEGMENTS, GROK_PROFILE_BIN_SEGMENTS,
    };
    let root = profile.join(".grok");
    let launcher = root.join("bin").join("grok.exe");
    let native = LocalFile::if_present(&launcher)?;
    if native.is_none() && npm_installation(AgentCatalogId::GrokBuild, prefix, sid).is_none() {
        return Ok(false);
    }

    // npm supplies both grok.cmd and grok at the same prefix. A different
    // entry point, including one we cannot safely inspect, is ambiguous.
    let directories = [
        (profile, GROK_PROFILE_BIN_SEGMENTS),
        (local, GROK_LOCAL_APP_DATA_BIN_SEGMENTS),
    ]
    .into_iter()
    .flat_map(|(base, roots)| {
        roots
            .iter()
            .map(move |parts| base.join(parts.iter().collect::<std::path::PathBuf>()))
    })
    .chain(std::iter::once(prefix.to_owned()));
    for dir in directories {
        for &name in grok_windows_executable_names() {
            let path = dir.join(name);
            if path == launcher || (native.is_none() && dir == prefix && name != "grok.exe") {
                continue;
            }
            if LocalFile::if_present(&path)?.is_some() {
                return Ok(false);
            }
        }
    }

    let config = LocalFile::if_present(&root.join("config.toml"))?;
    if !grok_owner_matches(config.as_ref(), sid, native.is_some()) {
        return Ok(false);
    }
    let Some(binary) = native else {
        return Ok(true);
    };
    if !binary.is_owned_by(sid) {
        return Ok(false);
    }
    let asset = match std::env::consts::ARCH {
        "x86_64" => "grok-windows-x64",
        "aarch64" => "grok-windows-arm64",
        _ => return Ok(false),
    };
    let path = root.join("downloads").join(asset);
    let original = match (
        LocalFile::if_present(&path)?,
        LocalFile::if_present(&path.with_extension("exe"))?,
    ) {
        (Some(file), None) | (None, Some(file)) => file,
        _ => return Ok(false),
    };
    if !original.is_owned_by(sid) {
        return Ok(false);
    }
    same_grok_image(&binary.file, &original.file)
}

fn grok_owner_matches(config: Option<&LocalFile>, sid: &str, native: bool) -> bool {
    use fyagent_user_helper::{grok::owner_from_installer_value, GrokOwner};
    const MAX_CONFIG_BYTES: u64 = 256 * 1024;
    let Some(config) = config else { return !native };
    if !config.is_owned_by(sid) {
        return false;
    }
    let Some(bytes) = config.read_prefix(MAX_CONFIG_BYTES + 1) else {
        return false;
    };
    if bytes.len() > MAX_CONFIG_BYTES as usize {
        return false;
    }
    let Some(document) = std::str::from_utf8(&bytes)
        .ok()
        .and_then(|s| s.parse::<toml::Value>().ok())
    else {
        return false;
    };
    let Some(value) = document.get("cli").and_then(|cli| cli.get("installer")) else {
        return !native;
    };
    let expected = if native {
        GrokOwner::Native
    } else {
        GrokOwner::Npm
    };
    value.as_str().and_then(owner_from_installer_value) == Some(expected)
}

fn same_grok_image(mut binary: &File, mut original: &File) -> io::Result<bool> {
    const MAX_IMAGE_BYTES: u64 = 256 * 1024 * 1024;
    let size = binary.metadata()?.len();
    if size == 0 || size > MAX_IMAGE_BYTES || original.metadata()?.len() != size {
        return Ok(false);
    }
    let mut first = vec![0; 64 * 1024];
    let mut second = vec![0; first.len()];
    let mut remaining = size as usize;
    while remaining > 0 {
        let count = remaining.min(first.len());
        binary.read_exact(&mut first[..count])?;
        original.read_exact(&mut second[..count])?;
        if first[..count] != second[..count]
            || (remaining == size as usize && executable_image(&first[..count], size).is_none())
        {
            return Ok(false);
        }
        remaining -= count;
    }
    Ok(true)
}

// This is evidence for configuration only. Never pass the observed files to
// an installer or command runner. Custom prefixes and standalone binaries with
// no reviewed publisher are deliberately unknown.
fn npm_installation(agent: AgentCatalogId, prefix: &Path, sid: &str) -> Option<()> {
    let (package, command) = match agent {
        AgentCatalogId::ClaudeCode => (
            OfficialNpmTool::Claude.package(),
            OfficialNpmTool::Claude.executable(),
        ),
        AgentCatalogId::GrokBuild => (
            OfficialNpmTool::Grok.package(),
            OfficialNpmTool::Grok.executable(),
        ),
        AgentCatalogId::Omp => ("@oh-my-pi/pi-coding-agent", "omp"),
        _ => return None,
    };
    let dir = prefix.join("node_modules").join(package);
    let manifest = LocalFile::for_user(&dir.join("package.json"), sid)?;
    let bytes = manifest.read_prefix(1024 * 1024 + 1)?;
    if bytes.len() > 1024 * 1024 {
        return None;
    }
    let data: serde_json::Value = serde_json::from_slice(&bytes).ok()?;
    let version = data["version"].as_str()?;
    semver::Version::parse(version).ok()?;
    if data["name"].as_str()? != package {
        return None;
    }
    if let Some(source) = data.get("_resolved") {
        let source = source.as_str()?;
        let (_, basename) = package.split_once('/')?;
        let tarball = format!("{package}/-/{basename}-{version}.tgz");
        if !GrokNpmRegistry::ALL
            .iter()
            .any(|registry| source.strip_prefix(registry.as_str()) == Some(tarball.as_str()))
        {
            return None;
        }
    }

    let entry = data["bin"][command].as_str()?;
    let entry = entry.strip_prefix("./").unwrap_or(entry);
    if !entry.split(['/', '\\']).all(ordinary_component) || entry.contains(['&', '!', '^']) {
        return None;
    }
    let shim = LocalFile::for_user(&prefix.join(format!("{command}.cmd")), sid)?;
    let bytes = shim.read_prefix(65537)?;
    let text = std::str::from_utf8(&bytes).ok()?;
    let invocation = text.trim_end().lines().next_back()?.trim();
    let target = format!(r#""%dp0%\node_modules\{package}\{entry}" %*"#).replace('/', "\\");
    let runner = invocation.strip_suffix(&target)?.trim_end();
    if bytes.len() > 65536
        || !matches!(
            runner,
            "" | r#""%_prog%""#
                | r#"endLocal & goto #_undefined_# 2>NUL || title %COMSPEC% & "%_prog%""#
        )
    {
        return None;
    }

    let binary = LocalFile::for_user(&dir.join(entry), sid)?;
    let bytes = binary.read_prefix(64 * 1024)?;
    if bytes.starts_with(b"MZ") {
        return executable_image(&bytes, binary.file.metadata().ok()?.len());
    }
    let source = match std::str::from_utf8(&bytes) {
        Ok(source) => source,
        // The bounded read may stop partway through a UTF-8 code point.
        Err(err) if err.error_len().is_none() && bytes.len() == 64 * 1024 => {
            std::str::from_utf8(&bytes[..err.valid_up_to()]).ok()?
        }
        Err(_) => return None,
    };
    let shebang = source.lines().next()?;
    let runtime = shebang
        .strip_prefix("#!/usr/bin/env ")?
        .split_whitespace()
        .next()?;
    (matches!(runtime, "node" | "bun")
        && !entry.to_ascii_lowercase().ends_with(".exe")
        && ["import ", "import(", "require("]
            .iter()
            .any(|keyword| source.contains(*keyword)))
    .then_some(())
}

fn executable_image(bytes: &[u8], len: u64) -> Option<()> {
    let int = |offset: usize| {
        Some(u32::from_le_bytes(
            bytes.get(offset..offset + 4)?.try_into().ok()?,
        ))
    };
    let short = |offset: usize| {
        Some(u16::from_le_bytes(
            bytes.get(offset..offset + 2)?.try_into().ok()?,
        ))
    };
    let pe = int(0x3c)? as usize;
    if !bytes.starts_with(b"MZ") || !(0x40..bytes.len()).contains(&pe) {
        return None;
    }
    let machine = match std::env::consts::ARCH {
        "x86_64" => 0x8664,
        "aarch64" => 0xaa64,
        _ => return None,
    };
    let count = usize::from(short(pe + 6)?);
    let header_size = usize::from(short(pe + 20)?);
    let entry_point = int(pe + 40)?;
    if bytes.get(pe..pe + 4)? != b"PE\0\0"
        || short(pe + 4)? != machine
        || !(1..=96).contains(&count)
        || header_size < 112
        || short(pe + 22)? & 0x2002 != 2
        || short(pe + 24)? != 0x20b
        || entry_point == 0
    {
        return None;
    }
    for i in 0..count {
        let section = pe + 24 + header_size + i * 40;
        let rva = int(section + 12)?;
        let size = int(section + 16)?;
        let offset = int(section + 20)?;
        if int(section + 36)? & 0x20000000 != 0
            && entry_point >= rva
            && entry_point - rva < size
            && offset > 0
            && u64::from(offset) + u64::from(size) <= len
        {
            return Some(());
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn native_grok_fixture(profile: &Path) -> (std::path::PathBuf, std::path::PathBuf) {
        let root = profile.join(".grok");
        fs::create_dir_all(root.join("bin")).unwrap();
        fs::create_dir_all(root.join("downloads")).unwrap();
        let (machine, asset) = match std::env::consts::ARCH {
            "x86_64" => (0x8664_u16, "grok-windows-x64"),
            "aarch64" => (0xaa64_u16, "grok-windows-arm64"),
            _ => unreachable!(),
        };
        // Synthetic section headers for the static reader, with no machine code.
        // The final byte is deliberately beyond the first read window.
        let mut image = vec![0u8; 64 * 1024 + 1];
        image[..2].copy_from_slice(b"MZ");
        image[0x3c] = 0x80;
        image[0x80..0x84].copy_from_slice(b"PE\0\0");
        image[0x84..0x86].copy_from_slice(&machine.to_le_bytes());
        image[0x86] = 1;
        image[0x94] = 240;
        image[0x96] = 2;
        image[0x98..0x9a].copy_from_slice(&0x20b_u16.to_le_bytes());
        image[0xa8..0xac].copy_from_slice(&4096_u32.to_le_bytes());
        let section = 0x80 + 24 + 240;
        image[section + 12..section + 16].copy_from_slice(&4096_u32.to_le_bytes());
        image[section + 16..section + 20].copy_from_slice(&512_u32.to_le_bytes());
        image[section + 20..section + 24].copy_from_slice(&512_u32.to_le_bytes());
        image[section + 39] = 0x20;
        let launcher = root.join("bin/grok.exe");
        let original = root.join("downloads").join(asset);
        fs::write(&launcher, &image).unwrap();
        fs::write(&original, image).unwrap();
        fs::write(root.join("config.toml"), "[cli]\ninstaller = 'internal'\n").unwrap();
        (launcher, original)
    }

    #[test]
    fn configuration_windows_grok_native_needs_the_same_user_and_matching_download() {
        let temp = tempfile::tempdir().unwrap();
        let profile = temp.path();
        let (_, owner) = windows_runtime::test_snapshot_sids().unwrap();
        let probe = |sid: &str| {
            installed_for(
                AgentCatalogId::GrokBuild,
                profile,
                &profile.join("AppData/Local"),
                &profile.join("AppData/Roaming/npm"),
                sid,
            )
        };
        let (launcher, original) = native_grok_fixture(profile);
        assert!(probe(&owner), "confirmed native install ignored");
        assert!(!probe("S-1-0-0"));
        let config = profile.join(".grok/config.toml");
        fs::remove_file(&config).unwrap();
        assert!(!probe(&owner));
        for value in ["npm", "unknown"] {
            fs::write(&config, format!("[cli]\ninstaller = '{value}'\n")).unwrap();
            assert!(!probe(&owner));
        }
        fs::write(&config, "[cli]\ninstaller = 'gh-release'\n").unwrap();
        assert!(probe(&owner));
        let other = profile.join(".local/bin/grok.exe");
        fs::create_dir_all(other.parent().unwrap()).unwrap();
        fs::write(&other, "unrelated").unwrap();
        assert!(!probe(&owner));
        fs::remove_file(other).unwrap();
        let alternative = original.with_extension("exe");
        fs::copy(&original, &alternative).unwrap();
        assert!(!probe(&owner), "ambiguous download");
        fs::remove_file(&original).unwrap();
        assert!(probe(&owner));
        fs::rename(&alternative, &original).unwrap();
        let mut changed = fs::read(&launcher).unwrap();
        *changed.last_mut().unwrap() = 1;
        fs::write(&launcher, changed).unwrap();
        assert!(!probe(&owner));
        fs::write(&launcher, "MZ").unwrap();
        fs::write(&original, "MZ").unwrap();
        assert!(!probe(&owner));
        fs::remove_file(&original).unwrap();
        assert!(!probe(&owner));
    }

    #[test]
    fn configuration_windows_grok_cannot_choose_between_native_and_npm() {
        let temp = tempfile::tempdir().unwrap();
        let profile = temp.path();
        let (_, owner) = windows_runtime::test_snapshot_sids().unwrap();
        let prefix = profile.join("AppData/Roaming/npm");
        let dir = prefix.join("node_modules/@xai-official/grok");
        fs::create_dir_all(&dir).unwrap();
        fs::write(
            dir.join("package.json"),
            r#"{"name":"@xai-official/grok","version":"1.2.3","bin":{"grok":"cli.js"}}"#,
        )
        .unwrap();
        fs::write(
            dir.join("cli.js"),
            "#!/usr/bin/env node\nimport { main } from './main.js';\nmain();",
        )
        .unwrap();
        fs::write(
            prefix.join("grok.cmd"),
            r#""%_prog%" "%dp0%\node_modules\@xai-official\grok\cli.js" %*"#,
        )
        .unwrap();
        let probe = || {
            installed_for(
                AgentCatalogId::GrokBuild,
                profile,
                &profile.join("AppData/Local"),
                &prefix,
                &owner,
            )
        };
        assert!(probe());
        let (launcher, _) = native_grok_fixture(profile);
        assert!(!probe(), "mixed-owner installations must be rechecked");
        fs::remove_file(launcher).unwrap();
        assert!(!probe(), "native installer hint conflicts with npm");
        fs::write(
            profile.join(".grok/config.toml"),
            "[cli]\ninstaller = 'npm'\n",
        )
        .unwrap();
        assert!(probe());
    }

    #[test]
    fn configuration_windows_requires_a_coherent_user_npm_package_for_each_cli() {
        let temp = tempfile::tempdir().unwrap();
        let (_, owner) = windows_runtime::test_snapshot_sids().unwrap();
        let prefix = temp.path().join("npm");
        for (agent, package, command, entry) in [
            (
                AgentCatalogId::ClaudeCode,
                "@anthropic-ai/claude-code",
                "claude",
                "cli.js",
            ),
            (
                AgentCatalogId::GrokBuild,
                "@xai-official/grok",
                "grok",
                "bin/grok",
            ),
            (
                AgentCatalogId::Omp,
                "@oh-my-pi/pi-coding-agent",
                "omp",
                "src/cli.ts",
            ),
        ] {
            let dir = prefix.join("node_modules").join(package);
            let manifest = dir.join("package.json");
            let binary = dir.join(entry);
            let shim = prefix.join(format!("{command}.cmd"));
            fs::create_dir_all(binary.parent().unwrap()).unwrap();
            let installed = || npm_installation(agent, &prefix, &owner).is_some();
            let original =
                serde_json::json!({"name": package, "version":"1.2.3", "bin":{(command):entry}});
            fs::write(&manifest, original.to_string()).unwrap();
            fs::write(
                &shim,
                format!(r#""%_prog%" "%dp0%\node_modules\{package}\{entry}" %*"#)
                    .replace('/', "\\"),
            )
            .unwrap();
            for empty in ["", "MZ", "#!/usr/bin/env node\nprocess.exit(0)"] {
                fs::write(&binary, empty).unwrap();
                assert!(!installed());
            }
            fs::write(
                &binary,
                "#!/usr/bin/env bun\nimport { main } from './index.js';\nmain();",
            )
            .unwrap();
            assert!(installed(), "{command}");
            assert!(npm_installation(agent, &prefix, "S-1-0-0").is_none());
            for (field, value) in [
                ("name", serde_json::json!("@other/unrelated")),
                ("version", serde_json::json!("latest")),
                ("bin", serde_json::json!({(command):"../escape.js"})),
                (
                    "_resolved",
                    serde_json::json!("https://example.invalid/elsewhere.tgz"),
                ),
            ] {
                let mut altered = original.clone();
                altered[field] = value;
                fs::write(&manifest, altered.to_string()).unwrap();
                assert!(!installed(), "{field}");
            }
            fs::write(&manifest, original.to_string()).unwrap();
            fs::write(&shim, "@echo off").unwrap();
            assert!(!installed());
        }
    }

    #[test]
    fn configuration_windows_rejects_ambiguous_file_ownership_and_device_aliases() {
        let temp = tempfile::tempdir().unwrap();
        let binary = temp.path().join("cli.js");
        fs::write(&binary, "stub").unwrap();
        assert!(LocalFile::open(&binary).is_ok());
        fs::hard_link(&binary, temp.path().join("alias")).unwrap();
        assert!(LocalFile::open(&binary).is_err());
        for component in [
            "CON", "aux.exe", "LPT1.txt", ".", "..", "file.", "a:b", "cmd ", "COM²",
        ] {
            assert!(!ordinary_component(component));
        }
    }

    #[test]
    fn configuration_windows_rejects_an_ancestor_junction_before_reading_the_leaf() {
        use std::os::windows::process::CommandExt;
        let temp = tempfile::tempdir().unwrap();
        fs::create_dir(temp.path().join("real")).unwrap();
        fs::write(temp.path().join("real/cli.js"), "fixture").unwrap();
        // Fixture setup only, using the OS-resolved command processor without
        // AutoRun or PATH search. Neither path points outside the temporary root.
        let result = std::process::Command::new(windows_runtime::system_command_path().unwrap())
            .creation_flags(0x08000000)
            .current_dir(temp.path())
            .args(["/d", "/c", "mklink", "/J", "alias", "real"])
            .output()
            .unwrap();
        assert!(result.status.success());
        assert!(LocalFile::open(&temp.path().join("real/cli.js")).is_ok());
        assert!(LocalFile::open(&temp.path().join("alias/cli.js")).is_err());
    }

    // Invoking the existing observation helper in this test could run user PATH
    // programs. Keep this call boundary executable-free even in test builds.
    #[test]
    fn configuration_windows_never_uses_cli_lifecycle_observation() {
        let configuration = include_str!("../tooling.rs")
            .split_once("pub(crate) async fn configuration_cli_installed(")
            .unwrap()
            .1
            .split_once("\n}")
            .unwrap()
            .0;
        let claude = include_str!("claude.rs")
            .split_once("pub(super) async fn locally_installed(")
            .unwrap()
            .1
            .split_once("\n}")
            .unwrap()
            .0;
        assert!(!configuration.contains("observe_windows_grok_via_helper"));
        assert!(!claude.contains("windows_operation("));
    }
}
