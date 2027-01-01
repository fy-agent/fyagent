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
fn require_safe_access(
    file: &File,
    user: windows::Win32::Security::PSID,
    require_user_owner: bool,
) -> Result<(), AppError> {
    use std::{mem::offset_of, os::windows::io::AsRawHandle};
    use windows::{
        core::Owned,
        Win32::{
            Foundation::{GENERIC_EXECUTE, GENERIC_READ, HANDLE, HLOCAL},
            Security::{
                Authorization::{GetSecurityInfo, SE_FILE_OBJECT},
                EqualSid, GetAce, GetLengthSid, IsValidAcl, IsValidSid, IsWellKnownSid,
                WinBuiltinAdministratorsSid, WinCreatorOwnerSid, WinLocalSystemSid,
                ACCESS_ALLOWED_ACE, ACE_HEADER, DACL_SECURITY_INFORMATION, INHERIT_ONLY_ACE,
                OWNER_SECURITY_INFORMATION, PSECURITY_DESCRIPTOR, PSID, SID,
            },
            Storage::FileSystem::{FILE_GENERIC_EXECUTE, FILE_GENERIC_READ},
            System::SystemServices::{ACCESS_ALLOWED_ACE_TYPE, ACCESS_DENIED_ACE_TYPE},
        },
    };
    let mut owner = PSID::default();
    let mut acl = std::ptr::null_mut();
    let mut descriptor = PSECURITY_DESCRIPTOR::default();
    // SAFETY: owner and ACL borrow the same descriptor from this open handle.
    let status = unsafe {
        GetSecurityInfo(
            HANDLE(file.as_raw_handle()),
            SE_FILE_OBJECT,
            OWNER_SECURITY_INFORMATION | DACL_SECURITY_INFORMATION,
            Some(&mut owner),
            None,
            Some(&mut acl),
            None,
            Some(&mut descriptor),
        )
    };
    if status.0 != 0 || descriptor.0.is_null() {
        return Err(rejected());
    }
    let _descriptor = unsafe { Owned::new(HLOCAL(descriptor.0)) };
    let system = |sid| unsafe {
        IsWellKnownSid(sid, WinLocalSystemSid).as_bool()
            || IsWellKnownSid(sid, WinBuiltinAdministratorsSid).as_bool()
    };
    if owner.0.is_null()
        || !unsafe { IsValidSid(owner) }.as_bool()
        || (unsafe { EqualSid(owner, user) }.is_err() && (require_user_owner || !system(owner)))
        || acl.is_null()
        || !unsafe { IsValidAcl(acl) }.as_bool()
    {
        return Err(rejected());
    }
    // Only read/traverse rights are safe for arbitrary principals. This also
    // excludes generic write/all, DELETE_CHILD, and changes to owner or DACL.
    let read_only =
        FILE_GENERIC_READ.0 | FILE_GENERIC_EXECUTE.0 | GENERIC_READ.0 | GENERIC_EXECUTE.0;
    for index in 0..u32::from(unsafe { (*acl).AceCount }) {
        let mut ace = std::ptr::null_mut();
        // SAFETY: GetAce bounds the header within the live, validated ACL.
        unsafe { GetAce(acl, index, &mut ace) }.map_err(|_| rejected())?;
        let header = unsafe { &*ace.cast::<ACE_HEADER>() };
        match u32::from(header.AceType) {
            ACCESS_DENIED_ACE_TYPE => continue,
            ACCESS_ALLOWED_ACE_TYPE => (),
            _ => return Err(rejected()),
        }
        let size = usize::from(header.AceSize);
        let offset = offset_of!(ACCESS_ALLOWED_ACE, SidStart);
        if size < offset + offset_of!(SID, SubAuthority) {
            return Err(rejected());
        }
        // SAFETY: the mask and fixed SID header fit; check the variable-length
        // SID before comparing it to any trusted principal.
        let entry = unsafe { &*ace.cast::<ACCESS_ALLOWED_ACE>() };
        let sid = PSID(unsafe { ace.cast::<u8>().add(offset).cast() });
        if !unsafe { IsValidSid(sid) }.as_bool()
            || unsafe { GetLengthSid(sid) } as usize > size - offset
        {
            return Err(rejected());
        }
        if entry.Mask & !read_only != 0
            && unsafe { EqualSid(sid, user) }.is_err()
            && !system(sid)
            && !(header.AceFlags & INHERIT_ONLY_ACE.0 as u8 != 0
                && unsafe { IsWellKnownSid(sid, WinCreatorOwnerSid) }.as_bool())
        {
            return Err(rejected());
        }
    }
    Ok(())
}

#[cfg(target_os = "windows")]
fn trusted_alias(path: &Path, lexical: &Path, _: &fs::Metadata) -> Result<PathBuf, AppError> {
    use std::os::windows::fs::OpenOptionsExt;
    use windows::{
        core::{Owned, PCWSTR},
        Win32::{
            Foundation::HLOCAL,
            Security::{Authorization::ConvertStringSidToSidW, PSID},
            Storage::FileSystem::{
                FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT, FILE_READ_ATTRIBUTES,
                FILE_SHARE_READ, FILE_SHARE_WRITE, READ_CONTROL,
            },
        },
    };
    let home = super::get_home_dir();
    // Only the desktop user's home can designate a Windows junction root.
    // A process-level directory override must not change the owner boundary.
    let root = home.as_path();
    if !root.is_absolute() || !lexical.starts_with(root) {
        return Err(rejected());
    }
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
    let link = open(path, false)?;
    require_safe_access(&link, expected, true)?;
    // read_link accepts junctions and symbolic links, not arbitrary reparse providers.
    let destination = fs::read_link(path).map_err(|_| rejected())?;
    let target = fs::canonicalize(path).map_err(|_| rejected())?;
    let direct = path.parent().ok_or_else(rejected)?.join(destination);
    let followed = open(path, true)?;
    let actual = open(&target, false)?;
    let direct_target = open(&direct, false)?;
    let identity = |file: &File| Identity::of(file).map_err(|_| rejected());
    let metadata = actual.metadata().map_err(|_| rejected())?;
    let target_id = identity(&actual)?;
    if !metadata.is_dir()
        || super::recovery::is_link(&metadata)
        || target_id != identity(&followed)?
        || target_id != identity(&direct_target)?
    {
        return Err(rejected());
    }
    require_safe_access(&actual, expected, true)?;
    if root != lexical {
        // A writable parent can replace a protected child. Verify both sides
        // through the frozen home by volume/file ID, not drive-letter spelling.
        let boundary = identity(&open(root, true)?)?;
        let check_parents = |child: &Path| {
            for dir in child.ancestors().skip(1) {
                let file = open(dir, false)?;
                let meta = file.metadata().map_err(|_| rejected())?;
                let id = identity(&file)?;
                if super::recovery::is_link(&meta) {
                    // A destination may spell the checked home junction, but
                    // must not hide a second, unchecked reparse point.
                    if id == identity(&open(root, false)?)? {
                        return require_safe_access(&file, expected, true);
                    }
                    return Err(rejected());
                }
                if !meta.is_dir() {
                    return Err(rejected());
                }
                require_safe_access(&file, expected, false)?;
                if id == boundary {
                    return Ok(());
                }
            }
            Err(rejected())
        };
        check_parents(path)?;
        if target_id != boundary {
            check_parents(&target)?;
            if direct != target {
                check_parents(&direct)?;
            }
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

#[derive(Debug, PartialEq, Eq, Clone, Copy, serde::Serialize, serde::Deserialize)]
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
    fs::create_dir_all(base.path().join(r"real\links")).unwrap();
    fs::create_dir_all(base.path().join(r"real\storage\inside")).unwrap();
    fs::create_dir(base.path().join("outside")).unwrap();
    let junction = |name: &str, destination: &str| {
        let command = crate::windows_runtime::system_command_path().unwrap();
        let result = std::process::Command::new(command)
            .creation_flags(0x08000000)
            .current_dir(base.path())
            .args(["/d", "/c", "mklink", "/J", name, destination])
            .output()
            .unwrap();
        assert!(result.status.success());
    };
    junction("home", "real");
    junction(r"real\links\local", r"real\storage\inside");
    junction(r"real\redirect", r"real\storage");
    junction(r"real\indirect", r"real\redirect\inside");
    junction(r"real\escape", "outside");
    let home = base.path().join("home");
    let _home = super::TestHomeGuard::set(&home);
    let (user, _) = crate::windows_runtime::test_snapshot_sids().unwrap();
    for name in [
        "home",
        "real",
        r"real\links",
        r"real\links\local",
        r"real\storage",
        r"real\storage\inside",
        r"real\redirect",
        r"real\indirect",
        r"real\escape",
        "outside",
    ] {
        set_fixture_owner(&base.path().join(name), &user);
    }
    assert_eq!(
        resolved_parent(&home).unwrap(),
        base.path().join("real").canonicalize().unwrap()
    );
    let local = home.join(r"links\local");
    let inside = base
        .path()
        .join(r"real\storage\inside")
        .canonicalize()
        .unwrap();
    assert_eq!(resolved_parent(&local).unwrap(), inside);
    assert!(super::validate_user_file_path(&local).is_err());
    assert!(resolved_parent(&home.join("escape")).is_err());
    set_fixture_access(&base.path().join(r"real\redirect"), &user, "FW");
    assert!(resolved_parent(&home.join("indirect")).is_err());

    // Change only one DACL at a time, including both sides of the junction.
    for (name, rights) in [
        (r"real\links\local", "FW"),
        (r"real\storage\inside", "WD"),
        (r"real\links", "0x40"), // FILE_DELETE_CHILD
        (r"real\storage", "FA"),
    ] {
        let path = base.path().join(name);
        set_fixture_access(&path, &user, rights);
        assert!(resolved_parent(&local).is_err(), "writable {name}");
        set_fixture_owner(&path, &user);
        assert_eq!(resolved_parent(&local).unwrap(), inside);
    }
}

#[cfg(all(test, target_os = "windows"))]
pub(crate) fn set_fixture_owner(path: &Path, user: &str) {
    set_fixture_access(path, user, "FR");
}

#[cfg(all(test, target_os = "windows"))]
fn set_fixture_access(path: &Path, user: &str, everyone: &str) {
    use std::os::windows::{fs::OpenOptionsExt, io::AsRawHandle};
    use windows::{
        core::{Owned, PCWSTR},
        Win32::{
            Foundation::{HANDLE, HLOCAL},
            Security::{
                Authorization::{
                    ConvertStringSecurityDescriptorToSecurityDescriptorW, SetSecurityInfo,
                    SDDL_REVISION_1, SE_FILE_OBJECT,
                },
                GetSecurityDescriptorDacl, GetSecurityDescriptorOwner, DACL_SECURITY_INFORMATION,
                OWNER_SECURITY_INFORMATION, PROTECTED_DACL_SECURITY_INFORMATION,
                PSECURITY_DESCRIPTOR, PSID,
            },
            Storage::FileSystem::{
                FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT, READ_CONTROL, WRITE_DAC,
                WRITE_OWNER,
            },
        },
    };
    // Elevated tokens can default to Administrators as owner. Pin both the
    // owner and the DACL instead of relying on the temp directory's defaults.
    let sddl = format!(
        "O:{user}D:P(A;OICI;FA;;;{user})(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)(A;;{everyone};;;WD)"
    );
    let encoded = sddl.encode_utf16().chain(Some(0)).collect::<Vec<_>>();
    let mut descriptor = PSECURITY_DESCRIPTOR::default();
    let mut sid = PSID::default();
    let mut acl = std::ptr::null_mut();
    let mut present = Default::default();
    let mut defaulted = Default::default();
    // SAFETY: the NUL-terminated SDDL yields an owned descriptor. Both outputs
    // borrow its storage until SetSecurityInfo returns.
    unsafe {
        ConvertStringSecurityDescriptorToSecurityDescriptorW(
            PCWSTR(encoded.as_ptr()),
            SDDL_REVISION_1,
            &mut descriptor,
            None,
        )
        .unwrap();
    }
    let _descriptor = unsafe { Owned::new(HLOCAL(descriptor.0)) };
    unsafe {
        GetSecurityDescriptorOwner(descriptor, &mut sid, &mut defaulted).unwrap();
        GetSecurityDescriptorDacl(descriptor, &mut present, &mut acl, &mut defaulted).unwrap();
    }
    assert!(present.as_bool() && !acl.is_null());
    let (_, default_owner) = crate::windows_runtime::test_snapshot_sids().unwrap();
    let mut access = READ_CONTROL | WRITE_DAC;
    let mut flags = DACL_SECURITY_INFORMATION | PROTECTED_DACL_SECURITY_INFORMATION;
    let owner = (default_owner != user).then(|| {
        access |= WRITE_OWNER;
        flags |= OWNER_SECURITY_INFORMATION;
        sid
    });
    let file = fs::OpenOptions::new()
        .access_mode(access.0)
        .custom_flags((FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT).0)
        .open(path)
        .unwrap();
    // SAFETY: this handle references a temporary fixture without following its last component.
    let status = unsafe {
        SetSecurityInfo(
            HANDLE(file.as_raw_handle()),
            SE_FILE_OBJECT,
            flags,
            owner,
            None,
            Some(acl),
            None,
        )
    };
    assert_eq!(status.0, 0, "could not secure temporary directory");
}
