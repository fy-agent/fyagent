//! Updater-owned cache files. All I/O starts from the native app cache directory.
//! The caller serializes download, cleanup and pending-record transactions.
use super::types::{native_target, PendingUpdate, UpdaterCacheInfo};
use semver::Version;
use serde::{de::DeserializeOwned, Serialize};
use std::ffi::OsStr;
use std::fs::File;
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

#[cfg(target_os = "macos")]
#[path = "cache/macos.rs"]
mod platform;
#[cfg(target_os = "windows")]
#[path = "cache/windows.rs"]
mod platform;
use platform::Directory;

#[derive(Clone, Copy)]
enum Access {
    Read,
    Inspect,
    Append,
    Replace,
    New,
}

const ETAG: &str = "etag.json";
const PENDING: &str = "pending-update.json";
const HANDOFF: &str = "handoff.ps1";
const MAX_METADATA_BYTES: u64 = 2 * 1024 * 1024;
const PART_TTL: Duration = Duration::from_secs(7 * 24 * 60 * 60);

fn invalid(message: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}
fn describe(e: impl std::fmt::Display) -> String {
    format!("Updater cache: {e}")
}

// The same wire name must name precisely one regular file on both platforms.
// Reject alternate streams, DOS devices and Windows trailing-dot/space aliases.
fn basename(name: &str) -> Result<&OsStr, String> {
    let device = name.split('.').next().unwrap_or("").to_ascii_uppercase();
    if name.is_empty()
        || name.len() > 240
        || name.starts_with('.')
        || name.ends_with('.')
        || !name
            .bytes()
            .all(|v| v.is_ascii_alphanumeric() || matches!(v, b'-' | b'_' | b'.' | b'+'))
        || matches!(device.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        || ((device.starts_with("COM") || device.starts_with("LPT"))
            && device.len() == 4
            && device.as_bytes()[3].is_ascii_digit())
    {
        return Err(describe("invalid cached file name"));
    }
    Ok(name.as_ref())
}

fn validate_pending(pending: &PendingUpdate) -> Result<(), String> {
    let (platform, architecture) = native_target();
    let expected =
        super::manifest::installer_name(&pending.target_version, platform, architecture)?;
    if pending.asset_name != expected
        || pending.size_bytes == 0
        || pending.sha256.len() != 64
        || !pending
            .sha256
            .bytes()
            .all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c))
    {
        return Err(describe("invalid pending installer identity"));
    }
    Ok(())
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum StartupCleanup {
    Continue,
    FirstBootAfterUpdate,
}

#[derive(Clone, Debug)]
pub(super) struct Cache {
    app_cache_dir: PathBuf,
}

impl Cache {
    pub(super) fn new(app_cache_dir: PathBuf) -> Self {
        Self { app_cache_dir }
    }

    #[cfg(test)]
    fn root(&self) -> PathBuf {
        self.app_cache_dir.join("updater")
    }

    fn resolved_app_cache_dir(&self) -> Result<PathBuf, String> {
        crate::config::resolved_parent(&self.app_cache_dir)
            .map_err(|_| describe("invalid cache directory"))
    }

    fn resolved_root(&self) -> Result<PathBuf, String> {
        Ok(self.resolved_app_cache_dir()?.join("updater"))
    }

    fn directory(&self) -> Result<Directory, String> {
        #[cfg(target_os = "macos")]
        {
            let root = self.resolved_app_cache_dir()?;
            let base = Directory::at(&root).map_err(describe)?;
            base.ensure_child("updater".as_ref()).map_err(describe)
        }
        #[cfg(target_os = "windows")]
        Directory::at(&self.resolved_root()?).map_err(describe)
    }
    fn downloads(&self) -> Result<Directory, String> {
        #[cfg(target_os = "macos")]
        {
            self.directory()?
                .ensure_child("downloads".as_ref())
                .map_err(describe)
        }
        #[cfg(target_os = "windows")]
        Directory::at(&self.resolved_root()?.join("downloads")).map_err(describe)
    }

    pub(super) fn open_download(&self, name: &str) -> Result<File, String> {
        self.downloads()?
            .file(basename(name)?, Access::Read)
            .map_err(describe)
    }

    pub(super) fn open_part(&self, name: &str, append: bool) -> Result<File, String> {
        if !name.ends_with(".part") {
            return Err(describe("expected a partial download"));
        }
        self.downloads()?
            .file(
                basename(name)?,
                if append {
                    Access::Append
                } else {
                    Access::Replace
                },
            )
            .map_err(describe)
    }

    pub(super) fn download_path(&self, name: &str) -> Result<PathBuf, String> {
        self.open_download(name)?;
        Ok(self.resolved_root()?.join("downloads").join(name))
    }

    pub(super) fn remove_download(&self, name: &str) -> Result<(), String> {
        self.downloads()?.remove(basename(name)?).map_err(describe)
    }

    pub(super) fn promote(&self, part: &str, name: &str) -> Result<(), String> {
        if part.strip_suffix(".part") != Some(name) {
            return Err(describe("mismatched partial download name"));
        }
        let directory = self.downloads()?;
        let from = basename(part)?;
        let to = basename(name)?;
        let source = directory.file(from, Access::Read).map_err(describe)?;
        #[cfg(target_os = "windows")]
        drop(source); // Windows denies renames while a read handle is open.
        directory.rename(from, to).map_err(describe)?;
        #[cfg(target_os = "macos")]
        {
            Self::protect_installer(&source)?;
            self.file_reference(name, &source, &source.metadata().map_err(describe)?)?;
        }
        #[cfg(target_os = "windows")]
        directory.file(to, Access::Read).map_err(describe)?;
        Ok(())
    }

    fn read_record_bytes(
        &self,
        name: &str,
        ignore_oversized: bool,
    ) -> Result<Option<Vec<u8>>, String> {
        let directory = self.directory()?;
        let file = match directory.file(name.as_ref(), Access::Read) {
            Ok(file) => file,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(describe(e)),
        };
        let mut bytes = Vec::new();
        file.take(MAX_METADATA_BYTES + 1)
            .read_to_end(&mut bytes)
            .map_err(describe)?;
        if bytes.len() as u64 > MAX_METADATA_BYTES {
            return if ignore_oversized {
                Ok(None)
            } else {
                Err(describe("oversized cache record"))
            };
        }
        Ok(Some(bytes))
    }

    fn replace(&self, name: &str, bytes: &[u8]) -> Result<(), String> {
        let dir = self.directory()?;
        let temporary = format!("stage-{}.tmp", uuid::Uuid::new_v4().simple());
        let mut file = dir
            .file(temporary.as_ref(), Access::New)
            .map_err(describe)?;
        let result = (|| {
            file.write_all(bytes)?;
            file.sync_all()?;
            drop(file);
            dir.rename(temporary.as_ref(), name.as_ref())
        })();
        if result.is_err() {
            dir.remove(temporary.as_ref()).map_err(describe)?;
        }
        result.map_err(describe)
    }

    pub(super) fn read_etag<T: DeserializeOwned>(&self) -> Result<Option<T>, String> {
        Ok(self
            .read_record_bytes(ETAG, true)?
            .and_then(|bytes| serde_json::from_slice(&bytes).ok()))
    }
    pub(super) fn write_etag<T: Serialize>(&self, etag: &T) -> Result<(), String> {
        let bytes = serde_json::to_vec(etag).map_err(describe)?;
        if bytes.len() as u64 > MAX_METADATA_BYTES {
            return Err(describe("oversized cache record"));
        }
        self.replace(ETAG, &bytes)
    }
    pub(super) fn read_pending(&self) -> Result<Option<PendingUpdate>, String> {
        self.read_record_bytes(PENDING, false)?
            .map(|bytes| Self::decode_pending(&bytes))
            .transpose()
    }
    fn decode_pending(bytes: &[u8]) -> Result<PendingUpdate, String> {
        let pending = serde_json::from_slice(bytes).map_err(describe)?;
        validate_pending(&pending)?;
        Ok(pending)
    }
    pub(super) fn remove_pending(&self) -> Result<(), String> {
        self.directory()?.remove(PENDING.as_ref()).map_err(describe)
    }
    pub(super) fn write_pending(&self, pending: &PendingUpdate) -> Result<(), String> {
        validate_pending(pending)?;
        self.replace(PENDING, &serde_json::to_vec(pending).map_err(describe)?)
    }
    #[cfg(target_os = "windows")]
    pub(super) fn write_handoff(&self, script: &str) -> Result<PathBuf, String> {
        self.replace(HANDOFF, script.as_bytes())?;
        Ok(self.resolved_root()?.join(HANDOFF))
    }
    #[cfg(target_os = "windows")]
    pub(super) fn open_log(&self) -> Result<File, String> {
        self.directory()?
            .file("updater.log".as_ref(), Access::Append)
            .map_err(describe)
    }
    #[cfg(target_os = "windows")]
    pub(super) fn open_handoff(&self) -> Result<File, String> {
        self.directory()?
            .file(HANDOFF.as_ref(), Access::Read)
            .map_err(describe)
    }
    #[cfg(target_os = "windows")]
    pub(super) fn pin_download_directory(&self) -> Result<impl Sized, String> {
        self.downloads()
    }

    #[cfg(target_os = "macos")]
    pub(super) fn protect_installer(file: &File) -> Result<(), String> {
        use std::os::unix::fs::MetadataExt;
        let metadata = file.metadata().map_err(describe)?;
        if !metadata.is_file() || metadata.nlink() != 1 {
            return Err(describe("expected a single-link installer"));
        }
        if metadata.mode() & 0o7777 != 0o444 {
            rustix::fs::fchmod(file, rustix::fs::Mode::from_raw_mode(0o444)).map_err(describe)?;
        }
        Ok(())
    }

    // Native tools need the actual .dmg filename. Compare the descriptor's
    // F_GETPATH result and the current directory entry against the saved identity.
    #[cfg(target_os = "macos")]
    pub(super) fn file_reference(
        &self,
        name: &str,
        pin: &File,
        verified: &std::fs::Metadata,
    ) -> Result<PathBuf, String> {
        use std::os::unix::{ffi::OsStringExt, fs::MetadataExt};
        let downloads = self.downloads()?;
        let current = downloads
            .file(basename(name)?, Access::Read)
            .map_err(describe)?;
        let path = PathBuf::from(std::ffi::OsString::from_vec(
            rustix::fs::getpath(pin).map_err(describe)?.into_bytes(),
        ));
        let expected_path = self
            .resolved_app_cache_dir()?
            .canonicalize()
            .map_err(describe)?
            .join("updater")
            .join("downloads")
            .join(name);
        let identity =
            |m: &std::fs::Metadata| (m.dev(), m.ino(), m.len(), m.ctime(), m.ctime_nsec());
        let matches = |m: &std::fs::Metadata| {
            m.is_file()
                && m.nlink() == 1
                && m.mode() & 0o7777 == 0o444
                && identity(m) == identity(verified)
        };
        if path.extension() != Some(OsStr::new("dmg"))
            || path != expected_path
            || !matches(verified)
            || !matches(&current.metadata().map_err(describe)?)
            || !matches(&std::fs::symlink_metadata(&path).map_err(describe)?)
            || !matches(&pin.metadata().map_err(describe)?)
        {
            return Err(describe("cached installer changed before native dispatch"));
        }
        Ok(path)
    }

    pub(super) fn with_signature_path(
        &self,
        name: &str,
        verified_file: &File,
        check: impl FnOnce(&Path) -> Result<(), String>,
    ) -> Result<(), String> {
        #[cfg(target_os = "macos")]
        {
            use std::io::{Seek, SeekFrom};
            let source_metadata = verified_file.metadata().map_err(describe)?;
            if !name.ends_with(".dmg.part") {
                let path = self.file_reference(name, verified_file, &source_metadata)?;
                let result = check(&path);
                self.file_reference(name, verified_file, &source_metadata)?;
                return result;
            }
            // Native signature tools need a real .dmg pathname for a partial download.
            let directory = self.downloads()?;
            let temporary = format!("verify-{}.dmg", uuid::Uuid::new_v4().simple());
            let mut copy = directory
                .file(temporary.as_ref(), Access::New)
                .map_err(describe)?;
            let result = (|| {
                let mut source = verified_file.try_clone().map_err(describe)?;
                source.seek(SeekFrom::Start(0)).map_err(describe)?;
                let size = source_metadata.len();
                if io::copy(&mut source.take(size), &mut copy).map_err(describe)? != size {
                    return Err(describe("signature verification source changed"));
                }
                copy.flush().map_err(describe)?;
                Self::protect_installer(&copy)?;
                let initial = copy.metadata().map_err(describe)?;
                let path = self.file_reference(&temporary, &copy, &initial)?;
                let result = check(&path);
                self.file_reference(&temporary, &copy, &initial)?;
                result
            })();
            directory.remove(temporary.as_ref()).map_err(describe)?;
            result
        }
        #[cfg(target_os = "windows")]
        {
            let _ = verified_file;
            check(&self.download_path(name)?)
        }
    }

    pub(super) fn cleanup_installed(&self, current: &Version) -> Result<StartupCleanup, String> {
        let Some(pending) = self.read_pending()? else {
            return Ok(StartupCleanup::Continue);
        };
        let target = Version::parse(&pending.target_version).map_err(describe)?;
        if current.cmp_precedence(&target).is_lt() {
            return Ok(StartupCleanup::Continue);
        }
        self.remove_download(&pending.asset_name)?;
        let dir = self.directory()?;
        dir.remove(HANDOFF.as_ref()).map_err(describe)?;
        // Remove the marker last: interrupted cleanup is safe to retry.
        dir.remove(PENDING.as_ref()).map_err(describe)?;
        Ok(StartupCleanup::FirstBootAfterUpdate)
    }

    pub(super) fn cleanup_expired_parts(&self) -> Result<(), String> {
        let dir = self.downloads()?;
        for name in dir.names().map_err(describe)? {
            if Path::new(&name).extension() != Some(OsStr::new("part")) {
                continue;
            }
            let file = dir.file(&name, Access::Inspect).map_err(describe)?;
            let modified = file
                .metadata()
                .and_then(|v| v.modified())
                .map_err(describe)?;
            drop(file);
            if modified.elapsed().is_ok_and(|age| age > PART_TTL) {
                dir.remove(&name).map_err(describe)?;
            }
        }
        Ok(())
    }

    pub(super) fn clear(&self) -> Result<UpdaterCacheInfo, String> {
        let dir = self.downloads()?;
        clear_directory(&dir, 0)?;
        let root = self.directory()?;
        root.remove(ETAG.as_ref()).map_err(describe)?;
        root.remove(PENDING.as_ref()).map_err(describe)?;
        self.info()
    }

    pub(super) fn info(&self) -> Result<UpdaterCacheInfo, String> {
        let mut info = UpdaterCacheInfo::default();
        let root = self.directory()?;
        let downloads = self.downloads()?;
        // Inventory must remain available when a pending record cannot be decoded.
        // collect_stats still checks every entry through the cache boundary.
        let pending = self
            .read_record_bytes(PENDING, true)?
            .and_then(|bytes| Self::decode_pending(&bytes).ok());
        collect_stats(&root, false, 0, None, &mut info)?;
        collect_stats(&downloads, true, 0, pending.as_ref(), &mut info)?;
        Ok(info)
    }
}

fn clear_directory(dir: &Directory, depth: u32) -> Result<(), String> {
    if depth > 64 {
        return Err(describe("unexpected depth in updater cache"));
    }
    for name in dir.names().map_err(describe)? {
        if dir.is_directory(&name).map_err(describe)? {
            clear_directory(&dir.child(&name).map_err(describe)?, depth + 1)?;
            dir.remove_directory(&name).map_err(describe)?;
        } else {
            dir.remove(&name).map_err(describe)?;
        }
    }
    Ok(())
}

fn collect_stats(
    dir: &Directory,
    downloads: bool,
    depth: u32,
    pending: Option<&PendingUpdate>,
    info: &mut UpdaterCacheInfo,
) -> Result<(), String> {
    if depth > 64 {
        return Err(describe("unexpected depth in updater cache"));
    }
    for name in dir.names().map_err(describe)? {
        if !downloads && depth == 0 && name == "downloads" {
            continue;
        }
        if dir.is_directory(&name).map_err(describe)? {
            collect_stats(
                &dir.child(&name).map_err(describe)?,
                downloads,
                depth + 1,
                None,
                info,
            )?;
            continue;
        }
        let metadata = dir
            .file(&name, Access::Inspect)
            .and_then(|v| v.metadata())
            .map_err(describe)?;
        info.file_count += 1;
        info.total_bytes += metadata.len();
        if downloads {
            info.downloads_bytes += metadata.len();
            info.has_partial_download |= Path::new(&name).extension() == Some(OsStr::new("part"));
            info.has_verified_installer |= pending.is_some_and(|v| {
                name == OsStr::new(&v.asset_name) && metadata.len() == v.size_bytes
            });
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests;

#[cfg(target_os = "macos")]
#[test]
fn cache_info_allows_private_directory_alias_and_rejects_linked_child() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().canonicalize().unwrap();
    use std::fs;
    let target = dir.join("managed");
    fs::create_dir(&target).unwrap();
    let alias = dir.join("alias");
    std::os::unix::fs::symlink(&target, &alias).unwrap();
    let nested_cache = alias.join("Caches").join("com.fyagent.desktop");
    let cache = Cache::new(nested_cache);
    cache.info().unwrap();
    cache
        .open_part("update.dmg.part", false)
        .unwrap()
        .write_all(b"dmg")
        .unwrap();
    cache.promote("update.dmg.part", "update.dmg").unwrap();
    let expected_dmg = target
        .join("Caches")
        .join("com.fyagent.desktop")
        .join("updater")
        .join("downloads")
        .join("update.dmg");
    assert_eq!(cache.download_path("update.dmg").unwrap(), expected_dmg);
    let pin = cache.open_download("update.dmg").unwrap();
    let meta = pin.metadata().unwrap();
    assert_eq!(
        cache.file_reference("update.dmg", &pin, &meta).unwrap(),
        expected_dmg
    );

    // Swapping the alias to an untrusted directory outside the parent boundary must be rejected.
    let outside = tempfile::tempdir().unwrap();
    fs::remove_file(&alias).unwrap();
    std::os::unix::fs::symlink(outside.path(), &alias).unwrap();
    assert!(cache.info().is_err());
    assert!(cache.download_path("update.dmg").is_err());
    assert!(cache.file_reference("update.dmg", &pin, &meta).is_err());
    drop(pin);

    // Restore trusted alias, then verify symlinked `updater` child is still rejected.
    fs::remove_file(&alias).unwrap();
    std::os::unix::fs::symlink(&target, &alias).unwrap();
    let updater = target
        .join("Caches")
        .join("com.fyagent.desktop")
        .join("updater");
    fs::rename(&updater, target.join("previous")).unwrap();
    std::os::unix::fs::symlink(target.join("previous"), &updater).unwrap();
    assert!(cache.info().is_err());
}
