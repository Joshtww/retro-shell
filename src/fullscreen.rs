//! Per-monitor fullscreen detection.
//!
//! Explorer's ABN_FULLSCREENAPP is not used: its (hidden) taskbar decides it,
//! and it does not say which monitor. Instead, for every monitor we walk the
//! top-level windows from the top of the z-order down:
//!   * a window that covers the whole monitor  -> fullscreen on that monitor
//!   * a normal (non-topmost) app window there -> not fullscreen (it is on top
//!     of anything below it, e.g. the user switched away from a video)
//!   * anything else (small topmost tools, click-through overlays) is skipped.
//! A maximized window never covers the monitor because our bars reserve their
//! edge of the work area.

use windows::core::BOOL;
use windows::Win32::Foundation::*;
use windows::Win32::UI::WindowsAndMessaging::*;

use crate::monitors::Mon;
use crate::tasks;

unsafe extern "system" fn collect(h: HWND, lp: LPARAM) -> BOOL {
    (*(lp.0 as *mut Vec<isize>)).push(h.0 as isize);
    BOOL(1)
}

fn class_of(h: HWND) -> String {
    let mut buf = [0u16; 64];
    let n = unsafe { GetClassNameW(h, &mut buf) };
    String::from_utf16_lossy(&buf[..n.max(0) as usize])
}

struct Cand {
    rect: RECT,
    /// A normal maximized window (title bar): never fullscreen, even when the
    /// work area is briefly the whole monitor (bars being re-registered).
    maximized: bool,
    task: bool,
    topmost: bool,
}

fn candidate(h: HWND, me: u32) -> Option<Cand> {
    unsafe {
        if !IsWindowVisible(h).as_bool() || IsIconic(h).as_bool() || tasks::is_cloaked(h) {
            return None;
        }
        let mut pid = 0u32;
        GetWindowThreadProcessId(h, Some(&mut pid));
        if pid == me {
            return None; // our own bars, desktops, launcher, tray host
        }
        let ex = GetWindowLongPtrW(h, GWL_EXSTYLE) as u32;
        if ex & WS_EX_TRANSPARENT.0 != 0 {
            return None; // click-through overlays (Discord, GeForce...)
        }
        match class_of(h).as_str() {
            "Progman" | "WorkerW" | "Shell_TrayWnd" | "Shell_SecondaryTrayWnd" => return None,
            _ => {}
        }
        let mut rect = RECT::default();
        if GetWindowRect(h, &mut rect).is_err() || rect.right <= rect.left || rect.bottom <= rect.top {
            return None;
        }
        let style = GetWindowLongPtrW(h, GWL_STYLE) as u32;
        let maximized = IsZoomed(h).as_bool() && style & WS_CAPTION.0 == WS_CAPTION.0;
        Some(Cand { rect, maximized, task: tasks::is_task_window(h), topmost: ex & WS_EX_TOPMOST.0 != 0 })
    }
}

/// Fullscreen state per monitor (same order as `mons`).
pub fn detect(mons: &[Mon]) -> Vec<bool> {
    let mut wins: Vec<isize> = Vec::new();
    unsafe {
        let _ = EnumWindows(Some(collect), LPARAM(&mut wins as *mut _ as isize));
    }
    let me = std::process::id();
    let cands: Vec<Cand> = wins.iter().filter_map(|h| candidate(HWND(*h as *mut _), me)).collect();
    mons.iter()
        .map(|m| {
            let mr = m.rect;
            for c in &cands {
                let r = c.rect;
                let hits = r.left < mr.right && r.right > mr.left && r.top < mr.bottom && r.bottom > mr.top;
                if !hits {
                    continue;
                }
                if !c.maximized && r.left <= mr.left && r.top <= mr.top && r.right >= mr.right && r.bottom >= mr.bottom {
                    return true;
                }
                if c.task && !c.topmost {
                    return false;
                }
            }
            false
        })
        .collect()
}
