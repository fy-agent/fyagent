//! Resolve permitted aliases before passing paths to SQLite or no-follow directory walks.
//! A checked pathname alone is insufficient for a staged commit. Pin the directory
//! while a write is in progress and compare the original names again at publication.
use crate::error::AppError;
use std::fs::{self, File};
use std::path::{Component, Path, PathBuf};

fn rejected() -> AppError {
    AppError::Config("config_directory_not_regular".into())
}

#[cfg(target_os = "macos")]
fn trusted_alias(path: &Path, lexical: &Path, link: &fs::Metadata) -> Result<PathBuf, AppError> {
    use std::os::unix::fs::MetadataExt;
    // SAFETY: geteuid takes no arguments and has no preconditions.
    let uid = unsafe { libc::geteuid() };
    let system_alias = matches!(path.to_str(), Some("/tmp" | "/var" | "/etc")) && link.uid() == 0;
    if !system_alias && link.uid() != uid {
        return Err(rejected());
    }
    // The OS bounds the number of links followed by realpath (including chains
    // hidden inside an absolute destination) and rejects cycles.
    let target = fs::canonicalize(path).map_err(|_| rejected())?;
    let home = super::get_home_dir();
    let xdg = std::env::var_os("XDG_CONFIG_HOME").map(PathBuf::from);
    let designated = [Some(home.as_path()), xdg.as_deref()]
        .into_iter()
        .flatten()
        .filter(|root| root.is_absolute() && lexical.starts_with(root))
        .max_by_key(|root| root.components().count());
    let parent = path.parent().ok_or_else(rejected)?;
    if !system_alias && designated != Some(lexical) {
        // An explicit override outside HOME may only use a sibling within
        // its own private tree. A dotfiles alias within HOME stays in HOME.
        let boundary = fs::canonicalize(designated.unwrap_or(parent)).map_err(|_| rejected())?;
        if !target.starts_with(&boundary) || boundary.parent().is_none() {
            return Err(rejected());
        }
    }
    let checked_parent = fs::canonicalize(parent).map_err(|_| rejected())?;
    for dir in target.ancestors().chain(checked_parent.ancestors()) {
        let meta = fs::symlink_metadata(dir).map_err(|_| rejected())?;
        let sticky_root = meta.uid() == 0 && meta.mode() & 0o1000 != 0;
        if !meta.is_dir()
            || (meta.uid() != uid && meta.uid() != 0)
            || (meta.mode() & 0o022 != 0 && !sticky_root)
            || (!system_alias && dir == target && meta.uid() != uid)
        {
            return Err(rejected());
        }
    }
    Ok(target)
}

#[cfg(target_os = "windows")]
fn trusted_alias(path: &Path, lexical: &Path, _: &fs::Metadata) -> Result<PathBuf, AppError> {
    use std::os::windows::{fs::OpenOptionsExt, io::AsRawHandle};
    use windows::{
        core::{Owned, PCWSTR},
        Win32::{
            Foundation::{HANDLE, HLOCAL},
            Security::{
                Authorization::{ConvertStringSidToSidW, GetSecurityInfo, SE_FILE_OBJECT},
                EqualSid, OWNER_SECURITY_INFORMATION, PSECURITY_DESCRIPTOR, PSID,
            },
            Storage::FileSystem::{
                FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT, FILE_READ_ATTRIBUTES,
                FILE_SHARE_READ, FILE_SHARE_WRITE, READ_CONTROL,
            },
        },
    };
    let home = super::get_home_dir();
    let xdg = std::env::var_os("XDG_CONFIG_HOME").map(PathBuf::from);
    let root = [Some(home.as_path()), xdg.as_deref()]
        .into_iter()
        .flatten()
        .filter(|root| root.is_absolute() && lexical.starts_with(root))
        .max_by_key(|root| root.components().count())
        .ok_or_else(rejected)?;
    #[cfg(test)]
    let (user, _) = crate::windows_runtime::test_snapshot_sids().map_err(|_| rejected())?;
    #[cfg(not(test))]
    let (user, _) = crate::windows_runtime::snapshot_user_sids().map_err(|_| rejected())?;
    let sid = user.encode_utf16().chain(Some(0)).collect::<Vec<_>>();
    let mut expected = PSID::default();
    // SAFETY: sid is NUL terminated. Keep the LocalAlloc owner alive for all comparisons.
    unsafe { ConvertStringSidToSidW(PCWSTR(sid.as_ptr()), &mut expected) }
        .map_err(|_| rejected())?;
    let _expected = unsafe { Owned::new(HLOCAL(expected.0)) };
    let open = |dir: &Path, follow: bool| -> Result<File, AppError> {
        let flags = FILE_FLAG_BACKUP_SEMANTICS.0
            | if follow {
                0
            } else {
                FILE_FLAG_OPEN_REPARSE_POINT.0
            };
        fs::OpenOptions::new()
            .access_mode((READ_CONTROL | FILE_READ_ATTRIBUTES).0)
            .custom_flags(flags)
            .share_mode((FILE_SHARE_READ | FILE_SHARE_WRITE).0)
            .open(dir)
            .map_err(|_| rejected())
    };
    let require_owner = |file: &File| -> Result<(), AppError> {
        let mut owner = PSID::default();
        let mut descriptor = PSECURITY_DESCRIPTOR::default();
        // SAFETY: owner points into the returned descriptor, retained until after EqualSid.
        let status = unsafe {
            GetSecurityInfo(
                HANDLE(file.as_raw_handle()),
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
            return Err(rejected());
        }
        let _descriptor = unsafe { Owned::new(HLOCAL(descriptor.0)) };
        if owner.0.is_null() {
            return Err(rejected());
        }
        unsafe { EqualSid(owner, expected) }.map_err(|_| rejected())
    };
    let link = open(path, false)?;
    require_owner(&link)?;
    // read_link accepts junctions and symbolic links, not arbitrary reparse providers.
    let destination = fs::read_link(path).map_err(|_| rejected())?;
    let target = fs::canonicalize(path).map_err(|_| rejected())?;
    let direct = path.parent().ok_or_else(rejected)?.join(destination);
    let followed = open(path, true)?;
    let actual = open(&target, false)?;
    let direct_target = open(&direct, false)?;
    let identity = |file: &File| Identity::of(file).map_err(|_| rejected());
    let metadata = actual.metadata().map_err(|_| rejected())?;
    if !metadata.is_dir()
        || super::recovery::is_link(&metadata)
        || identity(&actual)? != identity(&followed)?
        || identity(&actual)? != identity(&direct_target)?
    {
        return Err(rejected());
    }
    require_owner(&actual)?;
    if root != lexical {
        // Compare the frozen root by volume/file ID, not by drive-letter spelling.
        let boundary = identity(&open(root, true)?)?;
        if !target.ancestors().any(|dir| {
            open(dir, false)
                .and_then(|file| identity(&file))
                .is_ok_and(|id| id == boundary)
        }) {
            return Err(rejected());
        }
    }
    Ok(target)
}

pub(crate) fn resolved_parent(parent: &Path) -> Result<PathBuf, AppError> {
    if !parent.is_absolute() {
        return Err(rejected());
    }
    let mut resolved = PathBuf::new();
    let mut lexical = PathBuf::new();
    for component in parent.components() {
        lexical.push(component);
        match component {
            Component::RootDir | Component::Prefix(_) => {
                resolved.push(component);
                continue;
            }
            Component::Normal(name) => resolved.push(name),
            _ => return Err(rejected()),
        }
        match fs::symlink_metadata(&resolved) {
            Ok(meta) if super::recovery::is_link(&meta) => {
                resolved = trusted_alias(&resolved, &lexical, &meta)?;
            }
            Ok(meta) if !meta.is_dir() => return Err(rejected()),
            Ok(_) => (),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => (),
            Err(err) => return Err(AppError::io(&resolved, err)),
        }
    }
    Ok(resolved)
}

#[derive(Debug, PartialEq, Eq, Clone, Copy)]
pub(crate) struct Identity(u64, u64);

impl Identity {
    pub(crate) fn of(file: &File) -> std::io::Result<Self> {
        #[cfg(target_os = "macos")]
        {
            use std::os::unix::fs::MetadataExt;
            let meta = file.metadata()?;
            Ok(Self(meta.dev(), meta.ino()))
        }
        #[cfg(target_os = "windows")]
        {
            use std::os::windows::io::AsRawHandle;
            use windows_sys::Win32::Storage::FileSystem::{
                GetFileInformationByHandle, BY_HANDLE_FILE_INFORMATION,
            };
            let mut info = BY_HANDLE_FILE_INFORMATION::default();
            // SAFETY: file owns the handle and info points to writable storage.
            if unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut info) } == 0 {
                return Err(std::io::Error::last_os_error());
            }
            Ok(Self(
                u64::from(info.dwVolumeSerialNumber),
                (u64::from(info.nFileIndexHigh) << 32) | u64::from(info.nFileIndexLow),
            ))
        }
    }
}

#[derive(Debug)]
pub(crate) struct Parent {
    pub(crate) resolved: PathBuf,
    pub(crate) handle: File,
}

impl Parent {
    pub(crate) fn open(path: &Path, create: bool) -> Result<Self, AppError> {
        let resolved = resolved_parent(path)?;
        #[cfg(target_os = "macos")]
        let handle = {
            use rustix::fs::{mkdirat, openat, Mode, OFlags};
            let mut dir = File::open("/").map_err(|e| AppError::io(path, e))?;
            for component in resolved.components() {
                let Component::Normal(name) = component else {
                    continue;
                };
                let flags = OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC;
                dir = match openat(&dir, name, flags, Mode::empty()) {
                    Err(rustix::io::Errno::NOENT) if create => {
                        match mkdirat(&dir, name, Mode::RWXU) {
                            Ok(()) | Err(rustix::io::Errno::EXIST) => (),
                            Err(e) => return Err(AppError::io(path, e.into())),
                        }
                        openat(&dir, name, flags, Mode::empty())
                    }
                    result => result,
                }
                .map_err(|e| AppError::io(path, e.into()))?
                .into();
            }
            dir
        };
        #[cfg(target_os = "windows")]
        let handle = {
            use std::os::windows::fs::OpenOptionsExt;
            use windows_sys::Win32::Storage::FileSystem::{
                FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT, FILE_SHARE_READ,
                FILE_SHARE_WRITE,
            };
            if create {
                fs::create_dir_all(&resolved).map_err(|e| AppError::io(path, e))?;
            }
            // Excluding FILE_SHARE_DELETE prevents renaming the parent during publication.
            let dir = fs::OpenOptions::new()
                .read(true)
                .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
                .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
                .open(&resolved)
                .map_err(|e| AppError::io(path, e))?;
            let metadata = dir.metadata().map_err(|e| AppError::io(path, e))?;
            if !metadata.is_dir() || super::recovery::is_link(&metadata) {
                return Err(rejected());
            }
            dir
        };
        Ok(Self { resolved, handle })
    }

    pub(crate) fn verify(&self, path: &Path) -> Result<(), AppError> {
        let current = Self::open(path, false)?;
        if current.resolved != self.resolved
            || Identity::of(&current.handle).map_err(|e| AppError::io(path, e))?
                != Identity::of(&self.handle).map_err(|e| AppError::io(path, e))?
        {
            return Err(rejected());
        }
        Ok(())
    }

    pub(crate) fn identity(&self, path: &Path) -> Result<Option<Identity>, AppError> {
        let name = path.file_name().ok_or_else(rejected)?;
        #[cfg(target_os = "macos")]
        {
            use rustix::fs::{statat, AtFlags, FileType};
            match statat(&self.handle, name, AtFlags::SYMLINK_NOFOLLOW) {
                Ok(stat) if FileType::from_raw_mode(stat.st_mode) == FileType::RegularFile => {
                    Ok(Some(Identity(stat.st_dev as u64, stat.st_ino)))
                }
                Ok(_) => Err(AppError::Config("config_file_not_regular".into())),
                Err(rustix::io::Errno::NOENT) => Ok(None),
                Err(e) => Err(AppError::io(path, e.into())),
            }
        }
        #[cfg(target_os = "windows")]
        {
            use std::os::windows::fs::OpenOptionsExt;
            use windows_sys::Win32::Storage::FileSystem::FILE_FLAG_OPEN_REPARSE_POINT;
            let file = match fs::OpenOptions::new()
                .read(true)
                .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
                .open(self.resolved.join(name))
            {
                Ok(file) => file,
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
                Err(e) => return Err(AppError::io(path, e)),
            };
            let meta = file.metadata().map_err(|e| AppError::io(path, e))?;
            if !meta.is_file() || super::recovery::is_link(&meta) {
                return Err(AppError::Config("config_file_not_regular".into()));
            }
            Identity::of(&file)
                .map(Some)
                .map_err(|e| AppError::io(path, e))
        }
    }

    pub(crate) fn remove_checked(&self, path: &Path, expected: Identity) -> Result<(), AppError> {
        if self.identity(path)? != Some(expected) {
            return Err(AppError::Config("config_external_change".into()));
        }
        let name = path.file_name().ok_or_else(rejected)?;
        #[cfg(target_os = "macos")]
        {
            rustix::fs::unlinkat(&self.handle, name, rustix::fs::AtFlags::empty())
                .map_err(|e| AppError::io(path, e.into()))?;
            self.handle.sync_all().map_err(|e| AppError::io(path, e))?;
        }
        #[cfg(target_os = "windows")]
        {
            use std::os::windows::{fs::OpenOptionsExt, io::AsRawHandle};
            use windows_sys::Win32::Storage::FileSystem::{
                FileDispositionInfo, SetFileInformationByHandle, DELETE, FILE_DISPOSITION_INFO,
                FILE_FLAG_OPEN_REPARSE_POINT, FILE_READ_ATTRIBUTES,
            };
            let file = fs::OpenOptions::new()
                .access_mode(DELETE | FILE_READ_ATTRIBUTES)
                .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
                .open(self.resolved.join(name))
                .map_err(|e| AppError::io(path, e))?;
            if Identity::of(&file).map_err(|e| AppError::io(path, e))? != expected {
                return Err(AppError::Config("config_external_change".into()));
            }
            let disposition = FILE_DISPOSITION_INFO { DeleteFile: true };
            // SAFETY: the live handle and correctly sized structure outlive the call.
            if unsafe {
                SetFileInformationByHandle(
                    file.as_raw_handle(),
                    FileDispositionInfo,
                    std::ptr::from_ref(&disposition).cast(),
                    std::mem::size_of_val(&disposition) as u32,
                )
            } == 0
            {
                return Err(AppError::io(path, std::io::Error::last_os_error()));
            }
        }
        Ok(())
    }

    pub(crate) fn remove_if_matches(&self, path: &Path, expected: Identity) {
        let _ = self.remove_checked(path, expected);
    }
}

#[cfg(all(test, target_os = "macos"))]
#[test]
#[serial_test::serial]
fn review_home_alias_under_system_alias() {
    use std::os::unix::fs::symlink;
    let base = tempfile::tempdir_in("/tmp").unwrap();
    let links = base.path().join("links");
    let real = base.path().join("real");
    fs::create_dir(&links).unwrap();
    fs::create_dir(&real).unwrap();
    let home = links.join("home");
    symlink(&real, &home).unwrap();
    let _home = super::TestHomeGuard::set(&home);
    assert_eq!(
        resolved_parent(&home).unwrap(),
        real.canonicalize().unwrap()
    );
}

#[cfg(all(test, target_os = "windows"))]
#[test]
#[serial_test::serial]
fn review_home_junction_and_external_child() {
    use std::os::windows::process::CommandExt;
    let base = tempfile::tempdir().unwrap();
    fs::create_dir(base.path().join("real")).unwrap();
    fs::create_dir(base.path().join("real").join("inside")).unwrap();
    fs::create_dir(base.path().join("outside")).unwrap();
    let junction = |name: &str, destination: &str| {
        let result = std::process::Command::new("cmd.exe")
            .creation_flags(0x08000000)
            .current_dir(base.path())
            .args(["/d", "/c", "mklink", "/J", name, destination])
            .output()
            .unwrap();
        assert!(result.status.success());
    };
    junction("home", "real");
    junction(r"real\local", r"real\inside");
    junction(r"real\escape", "outside");
    let home = base.path().join("home");
    let _home = super::TestHomeGuard::set(&home);
    // An elevated process can assign Administrators as the default owner.
    // Create the user-owned fixture explicitly, including the junctions
    // themselves. Keep the runtime SID check identical in both environments.
    let (user, default_owner) = crate::windows_runtime::test_snapshot_sids().unwrap();
    if user != default_owner {
        for name in [
            "home",
            "real",
            r"real\local",
            r"real\inside",
            r"real\escape",
            "outside",
        ] {
            set_fixture_owner(&base.path().join(name), &user);
        }
    }
    assert_eq!(
        resolved_parent(&home).unwrap(),
        base.path().join("real").canonicalize().unwrap()
    );
    assert_eq!(
        resolved_parent(&home.join("local")).unwrap(),
        base.path()
            .join("real")
            .join("inside")
            .canonicalize()
            .unwrap()
    );
    assert!(resolved_parent(&home.join("escape")).is_err());
}

#[cfg(all(test, target_os = "windows"))]
fn set_fixture_owner(path: &Path, user: &str) {
    use std::os::windows::{fs::OpenOptionsExt, io::AsRawHandle};
    use windows::{
        core::{Owned, PCWSTR},
        Win32::{
            Foundation::{HANDLE, HLOCAL},
            Security::{
                Authorization::{ConvertStringSidToSidW, SetSecurityInfo, SE_FILE_OBJECT},
                OWNER_SECURITY_INFORMATION, PSID,
            },
            Storage::FileSystem::{
                FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT, WRITE_OWNER,
            },
        },
    };
    let encoded = user.encode_utf16().chain(Some(0)).collect::<Vec<_>>();
    let mut sid = PSID::default();
    // SAFETY: encoded is NUL-terminated and the allocated SID remains live until after SetSecurityInfo.
    unsafe { ConvertStringSidToSidW(PCWSTR(encoded.as_ptr()), &mut sid) }.unwrap();
    let _sid = unsafe { Owned::new(HLOCAL(sid.0)) };
    let file = fs::OpenOptions::new()
        .access_mode(WRITE_OWNER.0)
        .custom_flags((FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT).0)
        .open(path)
        .unwrap();
    // SAFETY: this handle references a temporary fixture without following its last component.
    let status = unsafe {
        SetSecurityInfo(
            HANDLE(file.as_raw_handle()),
            SE_FILE_OBJECT,
            OWNER_SECURITY_INFORMATION,
            Some(sid),
            None,
            None,
            None,
        )
    };
    assert_eq!(status.0, 0, "could not set temporary directory owner");
}
