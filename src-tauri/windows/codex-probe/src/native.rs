//! Read-only Windows preflight. This tool never resolves a profile, adopts a
//! token, sets an app ID, registers a COM server, or displays a notification.
use crate::identity::{Hints, Snapshot, Token};
use std::{io, mem::size_of, os::windows::io::AsRawHandle, ptr};
use windows_sys::Win32::{
    Foundation::{CloseHandle, HANDLE},
    Security::{
        GetLengthSid, GetTokenInformation, IsValidSid, TokenElevation, TokenSessionId, TokenUser,
        SECURITY_MAX_SID_SIZE, TOKEN_INFORMATION_CLASS, TOKEN_QUERY, TOKEN_USER,
    },
    Storage::FileSystem::{GetFileType, FILE_TYPE_PIPE},
    System::{
        Com::{CoInitializeEx, CoTaskMemFree, CoUninitialize, COINIT_MULTITHREADED},
        Threading::{
            GetCurrentProcess, OpenProcess, OpenProcessToken, PROCESS_QUERY_LIMITED_INFORMATION,
        },
    },
    UI::{
        Shell::{
            GetCurrentProcessExplicitAppUserModelID, SHQueryUserNotificationState,
            QUNS_ACCEPTS_NOTIFICATIONS, QUNS_APP, QUNS_BUSY, QUNS_NOT_PRESENT,
            QUNS_PRESENTATION_MODE, QUNS_QUIET_TIME, QUNS_RUNNING_D3D_FULL_SCREEN,
        },
        WindowsAndMessaging::{GetShellWindow, GetWindowThreadProcessId},
    },
};

struct Owned(HANDLE);

pub(super) fn stdin_is_pipe() -> bool {
    // An interactive console or redirected file is never a hook input.
    // A pipe suffices for this isolated shape check only, not authentication.
    let input = io::stdin();
    // SAFETY: the standard input handle is borrowed for the duration of this call.
    unsafe { GetFileType(input.as_raw_handle()) == FILE_TYPE_PIPE }
}

impl Drop for Owned {
    fn drop(&mut self) {
        // SAFETY: only successful OpenProcess / OpenProcessToken results are owned.
        unsafe { CloseHandle(self.0) };
    }
}

fn shell() -> Option<(usize, u32)> {
    // SAFETY: this is a borrowed HWND, and pid is writable for the call.
    let window = unsafe { GetShellWindow() };
    let mut pid = 0;
    if window.is_null() || unsafe { GetWindowThreadProcessId(window, &mut pid) } == 0 || pid == 0 {
        return None;
    }
    Some((window as usize, pid))
}

fn token_word(token: &Owned, class: TOKEN_INFORMATION_CLASS) -> Option<u32> {
    // Both TokenSessionId and TOKEN_ELEVATION contain one DWORD.
    let mut value = 0u32;
    let mut returned = 0;
    let size = size_of::<u32>() as u32;
    // SAFETY: value is an aligned writable DWORD and token is live.
    let ok = unsafe {
        GetTokenInformation(token.0, class, (&raw mut value).cast(), size, &mut returned)
    };
    (ok != 0 && returned == size).then_some(value)
}

fn token_sid(token: &Owned) -> Option<Vec<u8>> {
    #[repr(C)]
    struct UserBuffer {
        user: TOKEN_USER,
        storage: [u8; SECURITY_MAX_SID_SIZE as usize],
    }
    let mut buffer = UserBuffer {
        user: TOKEN_USER::default(),
        storage: [0; SECURITY_MAX_SID_SIZE as usize],
    };
    let mut returned = 0;
    let size = size_of::<UserBuffer>() as u32;
    // SAFETY: the fixed, aligned output buffer owns both TOKEN_USER and its SID.
    let ok = unsafe {
        GetTokenInformation(
            token.0,
            TokenUser,
            (&raw mut buffer).cast(),
            size,
            &mut returned,
        )
    };
    if ok == 0 || returned > size {
        return None;
    }
    let sid = buffer.user.User.Sid;
    let offset = sid.addr().checked_sub(buffer.storage.as_ptr().addr())?;
    let used = (returned as usize).checked_sub(size_of::<TOKEN_USER>())?;
    let bytes = buffer.storage.get(offset..used)?;
    // SID header is eight bytes, followed by SubAuthorityCount DWORDs.
    let len = 8 + 4 * usize::from(*bytes.get(1)?);
    let bytes = bytes.get(..len)?;
    // SAFETY: the complete SID is within the Windows-owned result above.
    if unsafe { IsValidSid(sid) } == 0 || unsafe { GetLengthSid(sid) } as usize != len {
        return None;
    }
    Some(bytes.to_vec())
}

fn token(process: HANDLE) -> Option<Token> {
    let mut handle = ptr::null_mut();
    // SAFETY: the caller holds the process open, the result is query-only.
    if unsafe { OpenProcessToken(process, TOKEN_QUERY, &mut handle) } == 0 || handle.is_null() {
        return None;
    }
    let handle = Owned(handle);
    Some(Token {
        session: token_word(&handle, TokenSessionId)?,
        elevated: token_word(&handle, TokenElevation)? != 0,
        sid: token_sid(&handle)?,
    })
}

pub(super) fn snapshot() -> Option<Snapshot> {
    let (window, pid) = shell()?;
    // SAFETY: non-inheritable, query-only handle, kept alive through recheck.
    let handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
    if handle.is_null() {
        return None;
    }
    let handle = Owned(handle);
    let result = Snapshot {
        // SAFETY: the current process pseudo-handle is borrowed, never closed.
        process: token(unsafe { GetCurrentProcess() })?,
        shell: token(handle.0)?,
        window,
        pid,
    };
    (shell()? == (window, pid)).then_some(result)
}

pub(super) fn notification_hints() -> Hints {
    let mut hints = Hints {
        shell_accepts_notifications: None,
        explicit_app_id_observed: false,
    };
    // SAFETY: this preflight runs once in a fresh thread. Balance S_OK / S_FALSE.
    if unsafe { CoInitializeEx(ptr::null(), COINIT_MULTITHREADED as u32) } < 0 {
        return hints;
    }
    let mut state = 0;
    let mut app_id = ptr::null_mut();
    // SAFETY: both are output slots. An explicit ID is freed without reading it.
    unsafe {
        if SHQueryUserNotificationState(&mut state) == 0 {
            hints.shell_accepts_notifications = match state {
                QUNS_ACCEPTS_NOTIFICATIONS => Some(true),
                QUNS_NOT_PRESENT
                | QUNS_BUSY
                | QUNS_RUNNING_D3D_FULL_SCREEN
                | QUNS_PRESENTATION_MODE
                | QUNS_QUIET_TIME
                | QUNS_APP => Some(false),
                _ => None,
            };
        }
        if GetCurrentProcessExplicitAppUserModelID(&mut app_id) == 0 && !app_id.is_null() {
            hints.explicit_app_id_observed = true;
            CoTaskMemFree(app_id.cast());
        }
        CoUninitialize();
    }
    hints
}
