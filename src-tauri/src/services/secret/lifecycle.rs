//! One observer per app process. Notifications never request user interaction,
//! invoke a client, access SQLite or renew the unlock deadline.
use crate::database::Database;
use std::{
    sync::{Arc, Weak},
    time::Duration,
};

fn lock(db: &Weak<Database>) {
    if let Some(db) = db.upgrade() {
        db.credential_stores.lock_all()
    }
}

pub(crate) fn install(app: &tauri::AppHandle, db: &Arc<Database>) {
    let weak = Arc::downgrade(db);
    #[cfg(target_os = "macos")]
    observe_macos(&weak);
    #[cfg(target_os = "windows")]
    windows::observe(app, &weak);
    #[cfg(not(target_os = "windows"))]
    let _ = app;
    tauri::async_runtime::spawn(async move {
        let mut previous = std::time::SystemTime::now();
        loop {
            tokio::time::sleep(Duration::from_secs(1)).await;
            let Some(db) = weak.upgrade() else { break };
            let now = std::time::SystemTime::now();
            // A missed suspend notification or wall-clock rollback cannot
            // grant the app an extended unlocked period on resume.
            if now
                .duration_since(previous)
                .map_or(true, |gap| gap > Duration::from_secs(5))
            {
                lock(&weak);
            } else {
                db.credential_stores.local.lock_if_idle();
                #[cfg(any(test, target_os = "macos"))]
                db.credential_stores.wrapped.lock_if_idle();
            }
            previous = now;
        }
    });
}

#[cfg(target_os = "macos")]
fn observe_macos(db: &Weak<Database>) {
    use block2::RcBlock;
    use objc2_app_kit::{
        NSWorkspace, NSWorkspaceSessionDidResignActiveNotification,
        NSWorkspaceWillSleepNotification,
    };
    use objc2_foundation::{NSDistributedNotificationCenter, NSNotification, NSString};
    use std::ptr::NonNull;
    let weak = db.clone();
    let block = RcBlock::new(move |_: NonNull<NSNotification>| lock(&weak));
    // SAFETY: Tauri setup is on the AppKit main thread. Each center retains
    // its observer and copies the block for its process-long registration.
    // The callback ignores the notification pointer and holds only Weak.
    unsafe {
        let center = NSWorkspace::sharedWorkspace().notificationCenter();
        for name in [
            NSWorkspaceWillSleepNotification,
            NSWorkspaceSessionDidResignActiveNotification,
        ] {
            let _observer =
                center.addObserverForName_object_queue_usingBlock(Some(name), None, None, &block);
        }
        let screen = NSString::from_str("com.apple.screenIsLocked");
        let distributed = NSDistributedNotificationCenter::defaultCenter();
        let _observer = distributed.addObserverForName_object_queue_usingBlock(
            Some(&screen),
            None,
            None,
            &block,
        );
    }
}

#[cfg(target_os = "windows")]
mod windows {
    use super::*;
    use std::sync::OnceLock;
    use tauri::Manager;
    use windows_sys::Win32::{
        Foundation::{HWND, LPARAM, LRESULT, WPARAM},
        System::RemoteDesktop::{
            WTSRegisterSessionNotification, WTSUnRegisterSessionNotification,
            NOTIFY_FOR_THIS_SESSION,
        },
        UI::{
            Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass},
            WindowsAndMessaging::{
                PBT_APMSUSPEND, WM_NCDESTROY, WM_POWERBROADCAST, WM_WTSSESSION_CHANGE,
                WTS_SESSION_LOCK,
            },
        },
    };
    static STATE: OnceLock<Weak<Database>> = OnceLock::new();
    const OBSERVER: usize = 0x46594156;
    unsafe extern "system" fn messages(
        hwnd: HWND,
        msg: u32,
        wp: WPARAM,
        lp: LPARAM,
        id: usize,
        _data: usize,
    ) -> LRESULT {
        if (msg == WM_WTSSESSION_CHANGE && wp == WTS_SESSION_LOCK as usize)
            || (msg == WM_POWERBROADCAST && wp == PBT_APMSUSPEND as usize)
        {
            if let Some(db) = STATE.get() {
                lock(db);
            }
        }
        // SAFETY: HWND belongs to the main Tauri window. Cleanup runs on
        // that same window thread before forwarding its final message.
        unsafe {
            if msg == WM_NCDESTROY {
                WTSUnRegisterSessionNotification(hwnd);
                RemoveWindowSubclass(hwnd, Some(messages), id);
            }
            DefSubclassProc(hwnd, msg, wp, lp)
        }
    }
    pub(super) fn observe(app: &tauri::AppHandle, db: &Weak<Database>) {
        let Some(handle) = app.get_webview_window("main").and_then(|w| w.hwnd().ok()) else {
            return;
        };
        let _ = STATE.set(db.clone());
        // SAFETY: setup runs on the window owner thread. No window is
        // created or activated. No untrusted pointer is stored in the hook.
        let installed = unsafe {
            SetWindowSubclass(handle.0, Some(messages), OBSERVER, 0) != 0
                && WTSRegisterSessionNotification(handle.0, NOTIFY_FOR_THIS_SESSION) != 0
        };
        if !installed {
            log::warn!("Credential lock observer unavailable")
        }
    }
}
