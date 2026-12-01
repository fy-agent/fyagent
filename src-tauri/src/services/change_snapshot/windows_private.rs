//! Create the ledger directory with an inheritable, protected user-only DACL.
//! Validate existing artifacts by handle before allowing SQLite to open them.
use super::*;
use std::os::windows::{ffi::OsStrExt, fs::OpenOptionsExt, io::AsRawHandle};
use windows::{
    core::{Owned, PCWSTR},
    Win32::{
        Foundation::{ERROR_ALREADY_EXISTS, HANDLE, HLOCAL},
        Security::{
            Authorization::{
                ConvertStringSecurityDescriptorToSecurityDescriptorW, ConvertStringSidToSidW,
                GetSecurityInfo, SDDL_REVISION_1, SE_FILE_OBJECT,
            },
            EqualSid, GetAce, GetSecurityDescriptorControl, ACCESS_ALLOWED_ACE,
            CONTAINER_INHERIT_ACE, DACL_SECURITY_INFORMATION, OBJECT_INHERIT_ACE,
            OWNER_SECURITY_INFORMATION, PSECURITY_DESCRIPTOR, PSID, SECURITY_ATTRIBUTES,
            SE_DACL_PROTECTED,
        },
        Storage::FileSystem::{
            CreateDirectoryW, GetFileInformationByHandle, BY_HANDLE_FILE_INFORMATION,
            FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT,
            FILE_READ_ATTRIBUTES, READ_CONTROL,
        },
        System::SystemServices::ACCESS_ALLOWED_ACE_TYPE,
    },
};

fn snapshot_sids() -> Result<(String, String), AppError> {
    #[cfg(any(test, all(feature = "test-hooks", debug_assertions)))]
    if headless_test_store() {
        return crate::windows_runtime::test_snapshot_sids()
            .map_err(|_| error("snapshot_user_unavailable"));
    }
    crate::windows_runtime::snapshot_user_sids().map_err(|_| error("snapshot_user_unavailable"))
}

fn require_sid(actual: PSID, expected: &str) -> Result<(), AppError> {
    let denied = || error("snapshot_store_permissions");
    let sid = expected.encode_utf16().chain(Some(0)).collect::<Vec<_>>();
    let mut expected = PSID::default();
    unsafe { ConvertStringSidToSidW(PCWSTR(sid.as_ptr()), &mut expected) }.map_err(|_| denied())?;
    let _sid = unsafe { Owned::new(HLOCAL(expected.0)) };
    unsafe { EqualSid(actual, expected) }.map_err(|_| denied())
}

pub(super) fn prepare_directory(path: &Path, create: bool) -> Result<(), AppError> {
    if create {
        std::fs::create_dir_all(path.parent().ok_or_else(|| error("snapshot_store_path"))?)
            .map_err(|e| AppError::io(path, e))?;
        let (user, default_owner) = snapshot_sids()?;
        let sddl = format!("O:{default_owner}D:P(A;OICI;FA;;;{user})")
            .encode_utf16()
            .chain(Some(0))
            .collect::<Vec<_>>();
        let mut descriptor = PSECURITY_DESCRIPTOR::default();
        unsafe {
            ConvertStringSecurityDescriptorToSecurityDescriptorW(
                PCWSTR(sddl.as_ptr()),
                SDDL_REVISION_1,
                &mut descriptor,
                None,
            )
        }
        .map_err(|_| error("snapshot_store_permissions"))?;
        let _descriptor = unsafe { Owned::new(HLOCAL(descriptor.0)) };
        let attributes = SECURITY_ATTRIBUTES {
            nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: descriptor.0,
            ..Default::default()
        };
        let name = path
            .as_os_str()
            .encode_wide()
            .chain(Some(0))
            .collect::<Vec<_>>();
        match unsafe { CreateDirectoryW(PCWSTR(name.as_ptr()), Some(&attributes)) } {
            Ok(()) => {}
            Err(e) if e.code() == ERROR_ALREADY_EXISTS.to_hresult() => {}
            Err(_) => return Err(error("snapshot_store_permissions")),
        }
    }
    validate(path, true)
}

pub(super) fn validate(path: &Path, directory: bool) -> Result<(), AppError> {
    let denied = || error("snapshot_store_permissions");
    let file = OpenOptions::new()
        .access_mode((READ_CONTROL | FILE_READ_ATTRIBUTES).0)
        .custom_flags((FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT).0)
        .open(path)
        .map_err(|e| AppError::io(path, e))?;
    let handle = HANDLE(file.as_raw_handle());
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    unsafe { GetFileInformationByHandle(handle, &mut info) }.map_err(|_| denied())?;
    if info.dwFileAttributes & FILE_ATTRIBUTE_REPARSE_POINT.0 != 0
        || directory != file.metadata().map_err(|e| AppError::io(path, e))?.is_dir()
        || (!directory && info.nNumberOfLinks != 1)
    {
        return Err(denied());
    }
    let mut acl = std::ptr::null_mut();
    let mut owner = PSID::default();
    let mut descriptor = PSECURITY_DESCRIPTOR::default();
    let result = unsafe {
        GetSecurityInfo(
            handle,
            SE_FILE_OBJECT,
            OWNER_SECURITY_INFORMATION | DACL_SECURITY_INFORMATION,
            Some(&mut owner),
            None,
            Some(&mut acl),
            None,
            Some(&mut descriptor),
        )
    };
    if result.0 != 0 || descriptor.0.is_null() {
        return Err(denied());
    }
    let _descriptor = unsafe { Owned::new(HLOCAL(descriptor.0)) };
    if directory {
        let mut control = 0;
        let mut revision = 0;
        unsafe { GetSecurityDescriptorControl(descriptor, &mut control, &mut revision) }
            .map_err(|_| denied())?;
        if control & SE_DACL_PROTECTED.0 == 0 {
            return Err(denied());
        }
    }
    if owner.0.is_null() || acl.is_null() || unsafe { (*acl).AceCount } != 1 {
        return Err(denied());
    }
    let (user, default_owner) = snapshot_sids()?;
    // Existing stores can be user-owned even when the token now defaults to a group.
    require_sid(owner, &default_owner).or_else(|_| require_sid(owner, &user))?;
    let mut ace = std::ptr::null_mut();
    unsafe { GetAce(acl, 0, &mut ace) }.map_err(|_| denied())?;
    let ace = ace.cast::<ACCESS_ALLOWED_ACE>();
    if ace.is_null() {
        return Err(denied());
    }
    // The OS supplies a validated security descriptor and ACE bounds.
    let entry = unsafe { &*ace };
    let inherit = (OBJECT_INHERIT_ACE | CONTAINER_INHERIT_ACE).0 as u8;
    if u32::from(entry.Header.AceType) != ACCESS_ALLOWED_ACE_TYPE
        || (directory && entry.Header.AceFlags & inherit != inherit)
    {
        return Err(denied());
    }
    require_sid(
        PSID(std::ptr::addr_of!(entry.SidStart).cast_mut().cast()),
        &user,
    )
}
