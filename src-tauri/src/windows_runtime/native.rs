//! Native Explorer-token resolution for the frozen Shell-user context.

use std::{ffi::OsString, os::windows::ffi::OsStringExt, path::PathBuf};

use windows::{
    core::{BOOL, PCWSTR, PWSTR},
    Win32::{
        Foundation::{CloseHandle, HANDLE, HWND},
        Security::{
            Authorization::ConvertSidToStringSidW, CheckTokenMembership, CreateWellKnownSid,
            DuplicateToken, GetTokenInformation, SecurityIdentification, TokenElevation,
            TokenSessionId, TokenUser, WinBuiltinAdministratorsSid, PSID, SECURITY_MAX_SID_SIZE,
            TOKEN_ACCESS_MASK, TOKEN_DUPLICATE, TOKEN_ELEVATION, TOKEN_IMPERSONATE, TOKEN_QUERY,
            TOKEN_USER,
        },
        Storage::FileSystem::GetDriveTypeW,
        System::{
            Com::CoTaskMemFree,
            Environment::{CreateEnvironmentBlock, DestroyEnvironmentBlock},
            Threading::{
                GetCurrentProcess, OpenProcess, OpenProcessToken, PROCESS_QUERY_LIMITED_INFORMATION,
            },
            WindowsProgramming::DRIVE_FIXED,
        },
        UI::{
            Shell::{
                FOLDERID_LocalAppData, FOLDERID_Profile, FOLDERID_ProgramFiles,
                FOLDERID_ProgramFilesX86, FOLDERID_RoamingAppData, SHGetKnownFolderPath,
                KNOWN_FOLDER_FLAG,
            },
            WindowsAndMessaging::{GetShellWindow, GetWindowThreadProcessId},
        },
    },
};

use super::{
    build_interactive_user_context, is_canonical_sid, InteractiveUserMatch,
    InteractiveUserObservation, RuntimePrivilegePlatform, RuntimePrivilegeStatus,
    WindowsInteractiveUserContext, WindowsStartupErrorCode,
};

struct OwnedHandle(HANDLE);

impl OwnedHandle {
    fn get(&self) -> HANDLE {
        self.0
    }
}

impl Drop for OwnedHandle {
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            unsafe {
                let _ = CloseHandle(self.0);
            }
        }
    }
}

struct IdentityProbe {
    process_session_id: u32,
    process_sid: Option<String>,
    shell_session_id: u32,
    shell_sid: String,
    user_profile: PathBuf,
    user_local_app_data: PathBuf,
    user_roaming_app_data: PathBuf,
    shell_command_paths: Vec<PathBuf>,
}

pub(super) fn resolve_interactive_user_context(
) -> Result<WindowsInteractiveUserContext, WindowsStartupErrorCode> {
    let probe = probe_identity(true)?;
    build_interactive_user_context(InteractiveUserObservation {
        process_session_id: Some(probe.process_session_id),
        process_sid: probe.process_sid.as_deref(),
        shell_session_id: Some(probe.shell_session_id),
        shell_sid: Some(&probe.shell_sid),
        user_profile: Some(probe.user_profile),
        user_local_app_data: Some(probe.user_local_app_data),
        user_roaming_app_data: Some(probe.user_roaming_app_data),
        shell_command_paths: probe.shell_command_paths,
    })
}

pub(super) fn revalidate_interactive_user_context(
    expected: &WindowsInteractiveUserContext,
) -> bool {
    let Ok(probe) = probe_identity(false) else {
        return false;
    };

    probe.shell_session_id == expected.shell_session_id()
        && probe.shell_sid == expected.canonical_sid()
        && probe.user_profile == expected.user_profile()
        && probe.user_local_app_data == expected.user_local_app_data()
        && probe.user_roaming_app_data == expected.user_roaming_app_data()
}

pub(super) fn runtime_privilege_status(
    context: Option<&WindowsInteractiveUserContext>,
) -> RuntimePrivilegeStatus {
    let (elevated, local_administrator, process_sid) =
        process_privilege_facts().unwrap_or((false, false, None));
    let interactive_user_match = match (process_sid.as_deref(), context) {
        (Some(process_sid), Some(context)) if process_sid == context.canonical_sid() => {
            InteractiveUserMatch::Match
        }
        (Some(_), Some(_)) => InteractiveUserMatch::Mismatch,
        _ => InteractiveUserMatch::Unavailable,
    };

    RuntimePrivilegeStatus {
        platform: RuntimePrivilegePlatform::Windows,
        supported: process_sid.is_some(),
        elevated,
        local_administrator,
        interactive_user_match,
    }
}

fn probe_identity(
    capture_shell_environment: bool,
) -> Result<IdentityProbe, WindowsStartupErrorCode> {
    let process_token = current_process_token(TOKEN_QUERY)?;
    let process_session_id = token_session_id(process_token.get())?;
    // Process identity is diagnostic only. A failure to render Bob's SID must
    // never select another user or invalidate an otherwise proven Alice Shell
    // context.
    let process_sid = token_user_sid(process_token.get()).ok();

    let shell_token = shell_process_token()?;
    let shell_session_id = token_session_id(shell_token.get())?;
    let shell_sid = token_user_sid(shell_token.get())?;
    if !is_canonical_sid(&shell_sid) {
        return Err(WindowsStartupErrorCode::InteractiveUserUnavailable);
    }

    let user_profile = known_folder_for_token(
        Some(shell_token.get()),
        &FOLDERID_Profile,
        WindowsStartupErrorCode::InteractiveUserProfileUnavailable,
    )?;
    let user_local_app_data = known_folder_for_token(
        Some(shell_token.get()),
        &FOLDERID_LocalAppData,
        WindowsStartupErrorCode::InteractiveUserLocalAppDataUnavailable,
    )?;
    let user_roaming_app_data = known_folder_for_token(
        Some(shell_token.get()),
        &FOLDERID_RoamingAppData,
        WindowsStartupErrorCode::InteractiveUserRoamingAppDataUnavailable,
    )?;
    let shell_command_paths = if capture_shell_environment {
        environment_path_for_token(shell_token.get())?
    } else {
        Vec::new()
    };

    Ok(IdentityProbe {
        process_session_id,
        process_sid,
        shell_session_id,
        shell_sid,
        user_profile,
        user_local_app_data,
        user_roaming_app_data,
        shell_command_paths,
    })
}

struct OwnedEnvironmentBlock(*mut core::ffi::c_void);

impl Drop for OwnedEnvironmentBlock {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe {
                let _ = DestroyEnvironmentBlock(self.0);
            }
        }
    }
}

fn environment_path_for_token(token: HANDLE) -> Result<Vec<PathBuf>, WindowsStartupErrorCode> {
    let mut raw = std::ptr::null_mut();
    if unsafe { CreateEnvironmentBlock(&mut raw, Some(token), false) }.is_err() || raw.is_null() {
        return Err(WindowsStartupErrorCode::InteractiveUserEnvironmentUnavailable);
    }
    let block = OwnedEnvironmentBlock(raw);
    let base = block.0.cast::<u16>();
    let mut offset = 0_usize;
    const MAX_ENVIRONMENT_CHARS: usize = 1024 * 1024;

    while offset < MAX_ENVIRONMENT_CHARS {
        let mut length = 0_usize;
        unsafe {
            while offset + length < MAX_ENVIRONMENT_CHARS && *base.add(offset + length) != 0 {
                length += 1;
            }
        }
        if length == 0 || offset + length >= MAX_ENVIRONMENT_CHARS {
            break;
        }
        let entry =
            OsString::from_wide(unsafe { std::slice::from_raw_parts(base.add(offset), length) });
        let entry = entry.to_string_lossy();
        if let Some((name, value)) = entry.split_once('=') {
            if name.eq_ignore_ascii_case("PATH") {
                let paths = super::parse_windows_command_path(value);
                return if paths.is_empty() {
                    Err(WindowsStartupErrorCode::InteractiveUserEnvironmentUnavailable)
                } else {
                    Ok(paths)
                };
            }
        }
        offset += length + 1;
    }

    Err(WindowsStartupErrorCode::InteractiveUserEnvironmentUnavailable)
}

pub(super) fn is_local_fixed_drive_path(path: &std::path::Path) -> bool {
    let Some(value) = path.to_str() else {
        return false;
    };
    let bytes = value.as_bytes();
    if bytes.len() < 3
        || !bytes[0].is_ascii_alphabetic()
        || bytes[1] != b':'
        || !matches!(bytes[2], b'\\' | b'/')
    {
        return false;
    }

    let root = [bytes[0] as u16, b':' as u16, b'\\' as u16, 0];
    unsafe { GetDriveTypeW(PCWSTR(root.as_ptr())) == DRIVE_FIXED }
}

fn current_process_token(
    access: TOKEN_ACCESS_MASK,
) -> Result<OwnedHandle, WindowsStartupErrorCode> {
    let mut token = HANDLE::default();
    unsafe { OpenProcessToken(GetCurrentProcess(), access, &mut token) }
        .map_err(|_| WindowsStartupErrorCode::InteractiveUserUnavailable)?;
    if token.is_invalid() {
        return Err(WindowsStartupErrorCode::InteractiveUserUnavailable);
    }
    Ok(OwnedHandle(token))
}

fn shell_process_token() -> Result<OwnedHandle, WindowsStartupErrorCode> {
    let shell_window = unsafe { GetShellWindow() };
    if shell_window == HWND::default() {
        return Err(WindowsStartupErrorCode::InteractiveUserUnavailable);
    }

    let mut shell_pid = 0_u32;
    unsafe { GetWindowThreadProcessId(shell_window, Some(&mut shell_pid)) };
    if shell_pid == 0 {
        return Err(WindowsStartupErrorCode::InteractiveUserUnavailable);
    }

    let shell_process = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, shell_pid) }
        .map_err(|_| WindowsStartupErrorCode::InteractiveUserUnavailable)?;
    if shell_process.is_invalid() {
        return Err(WindowsStartupErrorCode::InteractiveUserUnavailable);
    }
    let shell_process = OwnedHandle(shell_process);

    let mut shell_token = HANDLE::default();
    // SHGetKnownFolderPath requires TOKEN_QUERY | TOKEN_IMPERSONATE, while
    // CreateEnvironmentBlock additionally requires TOKEN_DUPLICATE. Explorer's
    // profile hive is already mounted, so no ambient process-user lookup or
    // profile loading is needed.
    unsafe {
        OpenProcessToken(
            shell_process.get(),
            TOKEN_QUERY | TOKEN_DUPLICATE | TOKEN_IMPERSONATE,
            &mut shell_token,
        )
    }
    .map_err(|_| WindowsStartupErrorCode::InteractiveUserUnavailable)?;
    if shell_token.is_invalid() {
        return Err(WindowsStartupErrorCode::InteractiveUserUnavailable);
    }
    Ok(OwnedHandle(shell_token))
}

/// On Windows the persistent history belongs to the interactive user. Treat its
/// paths and file contents with that user's access rights throughout replay.
pub(crate) fn with_snapshot_user<T, E>(
    unavailable: impl Fn() -> E,
    operation: impl FnOnce() -> Result<T, E>,
) -> Result<T, E> {
    with_verified_snapshot_token(unavailable, |_, _, _| operation())
}

pub(crate) fn snapshot_user_sids() -> Result<(String, String), WindowsStartupErrorCode> {
    with_verified_snapshot_token(
        || WindowsStartupErrorCode::InteractiveUserUnavailable,
        |token, context, shell_elevated| {
            let user = context.canonical_sid().to_owned();
            let owner = token_owner_sid(token)?;
            if !shell_elevated && owner != user {
                return Err(WindowsStartupErrorCode::InteractiveUserUnavailable);
            }
            Ok((user, owner))
        },
    )
}

fn with_verified_snapshot_token<T, E>(
    unavailable: impl Fn() -> E,
    operation: impl FnOnce(HANDLE, &WindowsInteractiveUserContext, bool) -> Result<T, E>,
) -> Result<T, E> {
    use windows::Win32::{
        Foundation::ERROR_NO_TOKEN,
        Security::{ImpersonateLoggedOnUser, RevertToSelf},
        System::Threading::{GetCurrentThread, OpenThreadToken},
    };

    let context = super::interactive_user_context().ok_or_else(&unavailable)?;
    let check_identity = |token: HANDLE| -> Result<(), E> {
        if token_session_id(token).map_err(|_| unavailable())? != context.shell_session_id()
            || token_user_sid(token).map_err(|_| unavailable())? != context.canonical_sid()
        {
            return Err(unavailable());
        }
        Ok(())
    };
    let shell = shell_process_token().map_err(|_| unavailable())?;
    check_identity(shell.get())?;
    let shell_elevated = token_is_elevated(shell.get()).map_err(|_| unavailable())?;

    // A nested history operation can reuse the already verified identity.
    // Never replace another component's existing impersonation context.
    let mut current = HANDLE::default();
    match unsafe { OpenThreadToken(GetCurrentThread(), TOKEN_QUERY, true, &mut current) } {
        Ok(()) => {
            let current = OwnedHandle(current);
            check_identity(current.get())?;
            if !shell_elevated && token_is_elevated(current.get()).map_err(|_| unavailable())? {
                return Err(unavailable());
            }
            return operation(current.get(), context, shell_elevated);
        }
        Err(error) if error.code() == ERROR_NO_TOKEN.to_hresult() => {}
        Err(_) => return Err(unavailable()),
    }

    unsafe { ImpersonateLoggedOnUser(shell.get()) }.map_err(|_| unavailable())?;
    struct Revert;
    impl Drop for Revert {
        fn drop(&mut self) {
            // Do not allow the runtime to recycle a thread with a leaked identity.
            if unsafe { RevertToSelf() }.is_err() {
                std::process::abort();
            }
        }
    }
    let _revert = Revert;
    operation(shell.get(), context, shell_elevated)
}

fn token_is_elevated(token: HANDLE) -> Result<bool, WindowsStartupErrorCode> {
    let mut elevation = TOKEN_ELEVATION::default();
    let mut returned = 0;
    unsafe {
        GetTokenInformation(
            token,
            TokenElevation,
            Some((&mut elevation as *mut TOKEN_ELEVATION).cast()),
            std::mem::size_of::<TOKEN_ELEVATION>() as u32,
            &mut returned,
        )
    }
    .map_err(|_| WindowsStartupErrorCode::InteractiveUserUnavailable)?;
    if returned < std::mem::size_of::<TOKEN_ELEVATION>() as u32 {
        return Err(WindowsStartupErrorCode::InteractiveUserUnavailable);
    }
    Ok(elevation.TokenIsElevated != 0)
}

fn token_session_id(token: HANDLE) -> Result<u32, WindowsStartupErrorCode> {
    let mut session_id = 0_u32;
    let mut returned = 0_u32;
    unsafe {
        GetTokenInformation(
            token,
            TokenSessionId,
            Some((&mut session_id as *mut u32).cast()),
            std::mem::size_of::<u32>() as u32,
            &mut returned,
        )
    }
    .map_err(|_| WindowsStartupErrorCode::InteractiveUserUnavailable)?;
    if returned < std::mem::size_of::<u32>() as u32 {
        return Err(WindowsStartupErrorCode::InteractiveUserUnavailable);
    }
    Ok(session_id)
}

// Files created by an elevated headless runner can be owned by its default
// token owner (Administrators), even when its user SID is a different SID.
#[cfg(any(test, all(feature = "test-hooks", debug_assertions)))]
pub(crate) fn test_snapshot_sids() -> Result<(String, String), WindowsStartupErrorCode> {
    let token = current_process_token(TOKEN_QUERY)?;
    Ok((token_user_sid(token.get())?, token_owner_sid(token.get())?))
}

fn token_owner_sid(token: HANDLE) -> Result<String, WindowsStartupErrorCode> {
    use windows::Win32::Security::{TokenOwner, TOKEN_OWNER};
    let info = token_information(token, TokenOwner)?;
    let owner = unsafe { &*info.as_ptr().cast::<TOKEN_OWNER>() };
    sid_to_string(owner.Owner)
}

fn token_user_sid(token: HANDLE) -> Result<String, WindowsStartupErrorCode> {
    let info = token_information(token, TokenUser)?;
    let user = unsafe { &*info.as_ptr().cast::<TOKEN_USER>() };
    sid_to_string(user.User.Sid)
}

fn token_information(
    token: HANDLE,
    class: windows::Win32::Security::TOKEN_INFORMATION_CLASS,
) -> Result<Vec<usize>, WindowsStartupErrorCode> {
    let mut required = 0_u32;
    let _ = unsafe { GetTokenInformation(token, class, None, 0, &mut required) };
    if required == 0 {
        return Err(WindowsStartupErrorCode::InteractiveUserUnavailable);
    }

    let word = std::mem::size_of::<usize>();
    let words = (required as usize).div_ceil(word);
    let mut aligned = vec![0_usize; words];
    unsafe {
        GetTokenInformation(
            token,
            class,
            Some(aligned.as_mut_ptr().cast()),
            required,
            &mut required,
        )
    }
    .map_err(|_| WindowsStartupErrorCode::InteractiveUserUnavailable)?;

    Ok(aligned)
}

fn sid_to_string(sid: PSID) -> Result<String, WindowsStartupErrorCode> {
    let mut string_sid = PWSTR::null();
    unsafe { ConvertSidToStringSidW(sid, &mut string_sid) }
        .map_err(|_| WindowsStartupErrorCode::InteractiveUserUnavailable)?;
    if string_sid.is_null() {
        return Err(WindowsStartupErrorCode::InteractiveUserUnavailable);
    }

    let rendered = unsafe { PCWSTR(string_sid.0).to_string() }
        .map_err(|_| WindowsStartupErrorCode::InteractiveUserUnavailable);
    unsafe {
        let _ = windows::Win32::Foundation::LocalFree(Some(windows::Win32::Foundation::HLOCAL(
            string_sid.0.cast(),
        )));
    }
    rendered
}

fn known_folder_for_token(
    token: Option<HANDLE>,
    folder: *const windows::core::GUID,
    error: WindowsStartupErrorCode,
) -> Result<PathBuf, WindowsStartupErrorCode> {
    let path =
        unsafe { SHGetKnownFolderPath(folder, KNOWN_FOLDER_FLAG(0), token) }.map_err(|_| error)?;
    if path.is_null() {
        return Err(error);
    }

    let mut len = 0_usize;
    unsafe {
        while *path.0.add(len) != 0 {
            len += 1;
        }
    }
    let value = PathBuf::from(OsString::from_wide(unsafe {
        std::slice::from_raw_parts(path.0, len)
    }));
    unsafe { CoTaskMemFree(Some(path.0.cast())) };
    if !value.is_absolute() || value.as_os_str().is_empty() {
        return Err(error);
    }
    Ok(value)
}

fn system_directory() -> Option<PathBuf> {
    use windows::Win32::System::SystemInformation::GetSystemDirectoryW;

    let mut buffer = vec![0_u16; 32_768];
    let length = unsafe { GetSystemDirectoryW(Some(&mut buffer)) } as usize;
    if length > 0 && length < buffer.len() {
        return Some(PathBuf::from(OsString::from_wide(&buffer[..length])));
    }
    None
}

pub(super) fn system_executable_path(filename: &str) -> Option<PathBuf> {
    if filename.is_empty()
        || matches!(filename, "." | "..")
        || !filename.chars().all(|character| {
            character.is_ascii_alphanumeric() || matches!(character, '.' | '-' | '_')
        })
    {
        return None;
    }
    Some(system_directory()?.join(filename))
}

pub(super) fn system_command_directories() -> Vec<PathBuf> {
    let mut directories = Vec::new();
    if let Some(system) = system_directory() {
        directories.push(system);
    }

    if let Ok(program_files) = known_folder_for_token(
        None,
        &FOLDERID_ProgramFiles,
        WindowsStartupErrorCode::InteractiveUserUnavailable,
    ) {
        directories.push(program_files.join("nodejs"));
    }
    directories
}

/// Machine Program Files locations. These are OS known folders, not Alice
/// profile paths, so the query uses the process token (`None`).
pub(super) fn machine_program_files_directories() -> Vec<PathBuf> {
    let mut directories = Vec::new();
    for folder in [&FOLDERID_ProgramFiles, &FOLDERID_ProgramFilesX86] {
        if let Ok(path) = known_folder_for_token(
            None,
            folder,
            WindowsStartupErrorCode::InteractiveUserUnavailable,
        ) {
            directories.push(path);
        }
    }
    directories
}

fn process_privilege_facts() -> Option<(bool, bool, Option<String>)> {
    let token = current_process_token(TOKEN_QUERY | TOKEN_DUPLICATE).ok()?;
    let process_sid = token_user_sid(token.get()).ok();

    let elevated = token_is_elevated(token.get()).unwrap_or(false);

    // Check the process even when the calling thread impersonates the Shell user.
    let mut duplicate = HANDLE::default();
    unsafe { DuplicateToken(token.get(), SecurityIdentification, &mut duplicate) }.ok()?;
    let impersonation = OwnedHandle(duplicate);
    let local_administrator = administrator_membership(Some(impersonation.get())).ok()?;
    Some((elevated, local_administrator, process_sid))
}

fn administrator_membership(token: Option<HANDLE>) -> windows::core::Result<bool> {
    let mut administrators =
        [0_usize; (SECURITY_MAX_SID_SIZE as usize).div_ceil(std::mem::size_of::<usize>())];
    let mut administrators_len = SECURITY_MAX_SID_SIZE;
    let administrators_sid = PSID(administrators.as_mut_ptr().cast());
    let mut member = BOOL::default();
    unsafe {
        CreateWellKnownSid(
            WinBuiltinAdministratorsSid,
            None,
            Some(administrators_sid),
            &mut administrators_len,
        )?;
        CheckTokenMembership(token, administrators_sid, &mut member)?;
    }
    Ok(member.as_bool())
}

#[test]
fn process_administrator_matches_windows_effective_membership() {
    // On a fresh thread, a null token asks Windows to duplicate the process
    // token itself. A failed explicit check must not pass as a non-member.
    std::thread::spawn(|| {
        let expected = administrator_membership(None).unwrap();
        let (_, member, sid) = process_privilege_facts().expect("query process privilege facts");
        assert!(sid.is_some());
        assert_eq!(member, expected);
        assert_eq!(runtime_privilege_status(None).local_administrator, expected);
    })
    .join()
    .unwrap();
}
