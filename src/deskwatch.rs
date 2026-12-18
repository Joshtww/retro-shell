//! Watches the user's and the public Desktop folders. Any file or folder
//! added, removed, renamed or hidden there posts WM_DESK_CHANGED to the
//! controller, which re-reads the desktop shortly after (debounced).

use std::sync::atomic::{AtomicIsize, Ordering};

use windows::core::*;
use windows::Win32::Foundation::*;
use windows::Win32::Storage::FileSystem::*;
use windows::Win32::System::Threading::*;
use windows::Win32::UI::Shell::{FOLDERID_Desktop, FOLDERID_PublicDesktop};
use windows::Win32::UI::WindowsAndMessaging::*;

use crate::programs;

pub const WM_DESK_CHANGED: u32 = WM_APP + 23;

/// Manual-reset event that ends the watcher thread.
static STOP: AtomicIsize = AtomicIsize::new(0);

pub fn start(notify: HWND) {
    if STOP.load(Ordering::SeqCst) != 0 {
        return;
    }
    let Ok(stop) = (unsafe { CreateEventW(None, true, false, None) }) else { return };
    STOP.store(stop.0 as isize, Ordering::SeqCst);
    let notify = notify.0 as isize;
    let dirs: Vec<String> = [&FOLDERID_Desktop, &FOLDERID_PublicDesktop]
        .into_iter()
        .filter_map(|id| programs::known_folder(id))
        .map(|p| p.to_string_lossy().into_owned())
        .collect();
    let _ = std::thread::Builder::new().name("deskwatch".into()).spawn(move || unsafe {
        let mut handles = vec![HANDLE(STOP.load(Ordering::SeqCst) as *mut _)];
        for d in &dirs {
            let w: Vec<u16> = d.encode_utf16().chain(Some(0)).collect();
            let filter = FILE_NOTIFY_CHANGE_FILE_NAME | FILE_NOTIFY_CHANGE_DIR_NAME | FILE_NOTIFY_CHANGE_ATTRIBUTES;
            if let Ok(h) = FindFirstChangeNotificationW(PCWSTR(w.as_ptr()), false, filter) {
                handles.push(h);
            }
        }
        loop {
            let r = WaitForMultipleObjects(&handles, false, INFINITE).0;
            let i = r.wrapping_sub(WAIT_OBJECT_0.0) as usize;
            if i == 0 || i >= handles.len() {
                break; // stop event, or an error
            }
            let _ = PostMessageW(Some(HWND(notify as *mut _)), WM_DESK_CHANGED, WPARAM(0), LPARAM(0));
            if FindNextChangeNotification(handles[i]).is_err() {
                break;
            }
        }
        for h in &handles[1..] {
            let _ = FindCloseChangeNotification(*h);
        }
    });
}

pub fn stop() {
    let h = STOP.swap(0, Ordering::SeqCst);
    if h != 0 {
        unsafe {
            let _ = SetEvent(HANDLE(h as *mut _));
            // the thread may still be waiting on it: leak the event handle
        }
    }
}
