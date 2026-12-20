//! Real top-level app windows (Alt-Tab style filter), kept live via WinEvent hooks.

use std::sync::atomic::{AtomicIsize, Ordering};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Dwm::*;
use windows::Win32::UI::Accessibility::*;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::*;

#[derive(Clone, Debug, PartialEq)]
pub struct Task {
    pub hwnd: isize,
    pub title: String,
}

pub fn title(hwnd: HWND) -> String {
    let mut buf = [0u16; 256];
    let n = unsafe { GetWindowTextW(hwnd, &mut buf) };
    String::from_utf16_lossy(&buf[..n.max(0) as usize])
}

pub fn is_cloaked(hwnd: HWND) -> bool {
    let mut v: u32 = 0;
    unsafe {
        DwmGetWindowAttribute(hwnd, DWMWA_CLOAKED, &mut v as *mut _ as *mut _, 4).is_ok() && v != 0
    }
}

pub fn is_task_window(hwnd: HWND) -> bool {
    unsafe {
        if !IsWindowVisible(hwnd).as_bool() {
            return false;
        }
        let ex = GetWindowLongPtrW(hwnd, GWL_EXSTYLE) as u32;
        let app = ex & WS_EX_APPWINDOW.0 != 0;
        if !app {
            if ex & WS_EX_TOOLWINDOW.0 != 0 || ex & WS_EX_NOACTIVATE.0 != 0 {
                return false;
            }
            if let Ok(o) = GetWindow(hwnd, GW_OWNER) {
                if !o.is_invalid() {
                    return false;
                }
            }
        }
        if is_cloaked(hwnd) {
            return false;
        }
        GetWindowTextLengthW(hwnd) > 0
    }
}

unsafe extern "system" fn enum_cb(hwnd: HWND, lp: LPARAM) -> BOOL {
    let v = &mut *(lp.0 as *mut Vec<isize>);
    if is_task_window(hwnd) {
        v.push(hwnd.0 as isize);
    }
    BOOL(1)
}
use windows::core::BOOL;

/// Update `list` in place keeping a stable order (new windows appended).
pub fn refresh(list: &mut Vec<Task>) -> bool {
    let mut found: Vec<isize> = Vec::new();
    unsafe {
        let _ = EnumWindows(Some(enum_cb), LPARAM(&mut found as *mut _ as isize));
    }
    let before = list.clone();
    list.retain(|t| found.contains(&t.hwnd));
    for t in list.iter_mut() {
        t.title = title(HWND(t.hwnd as *mut _));
    }
    // EnumWindows is z-order; append unseen ones in reverse z-order (oldest first-ish).
    for h in found.iter().rev() {
        if !list.iter().any(|t| t.hwnd == *h) {
            list.push(Task { hwnd: *h, title: title(HWND(*h as *mut _)) });
        }
    }
    *list != before
}

pub fn foreground() -> isize {
    unsafe { GetForegroundWindow().0 as isize }
}

/// Bring a window to the front reliably (we just received the user's click,
/// so the foreground lock allows it; ALT trick as a fallback).
pub fn activate(h: isize) {
    let hwnd = HWND(h as *mut _);
    unsafe {
        if IsIconic(hwnd).as_bool() {
            let _ = ShowWindow(hwnd, SW_RESTORE);
            if IsIconic(hwnd).as_bool() {
                // A window of a program running as administrator ignores ShowWindow
                // from us; the switch Windows' own taskbar uses still restores it.
                SwitchToThisWindow(hwnd, true);
                return;
            }
        }
        if !SetForegroundWindow(hwnd).as_bool() {
            let inputs = [
                INPUT {
                    r#type: INPUT_KEYBOARD,
                    Anonymous: INPUT_0 { ki: KEYBDINPUT { wVk: VK_MENU, ..Default::default() } },
                },
                INPUT {
                    r#type: INPUT_KEYBOARD,
                    Anonymous: INPUT_0 {
                        ki: KEYBDINPUT { wVk: VK_MENU, dwFlags: KEYEVENTF_KEYUP, ..Default::default() },
                    },
                },
            ];
            SendInput(&inputs, std::mem::size_of::<INPUT>() as i32);
            let _ = SetForegroundWindow(hwnd);
        }
    }
}

/// Taskbar click semantics: active -> minimise, otherwise activate.
pub fn click(h: isize, last_fg: isize) {
    let hwnd = HWND(h as *mut _);
    unsafe {
        if (h == last_fg || h == foreground()) && !IsIconic(hwnd).as_bool() {
            let _ = ShowWindow(hwnd, SW_MINIMIZE);
        } else {
            activate(h);
        }
    }
}

pub fn minimize(h: isize) {
    unsafe {
        let _ = ShowWindow(HWND(h as *mut _), SW_MINIMIZE);
    }
}

pub fn close(h: isize) {
    unsafe {
        let _ = PostMessageW(Some(HWND(h as *mut _)), WM_CLOSE, WPARAM(0), LPARAM(0));
    }
}

pub fn is_minimized(h: isize) -> bool {
    unsafe { IsIconic(HWND(h as *mut _)).as_bool() }
}

// ---- live updates ---------------------------------------------------------

pub static NOTIFY_HWND: AtomicIsize = AtomicIsize::new(0);
pub const TIMER_TASKS: usize = 7;
/// Armed by window moves/resizes: re-check fullscreen state only.
pub const TIMER_FS: usize = 8;

unsafe extern "system" fn win_event(
    _hook: HWINEVENTHOOK,
    event: u32,
    hwnd: HWND,
    id_object: i32,
    id_child: i32,
    _thread: u32,
    _time: u32,
) {
    if event != EVENT_SYSTEM_FOREGROUND && (id_object != OBJID_WINDOW.0 || id_child != 0) {
        return;
    }
    let _ = hwnd;
    let n = NOTIFY_HWND.load(Ordering::Relaxed);
    if n != 0 {
        // Debounce: (re)arm a short timer on the controller window.
        SetTimer(Some(HWND(n as *mut _)), TIMER_TASKS, 40, None);
    }
}

/// Top-level windows moving or resizing (F11, a video going fullscreen...).
unsafe extern "system" fn win_event_loc(
    _hook: HWINEVENTHOOK,
    _event: u32,
    hwnd: HWND,
    id_object: i32,
    id_child: i32,
    _thread: u32,
    _time: u32,
) {
    if id_object != OBJID_WINDOW.0 || id_child != 0 || hwnd.is_invalid() {
        return;
    }
    if GetWindowLongPtrW(hwnd, GWL_STYLE) as u32 & WS_CHILD.0 != 0 {
        return;
    }
    let n = NOTIFY_HWND.load(Ordering::Relaxed);
    if n != 0 {
        SetTimer(Some(HWND(n as *mut _)), TIMER_FS, 100, None);
    }
}

pub fn install_hooks() -> Vec<HWINEVENTHOOK> {
    let ranges = [
        (EVENT_SYSTEM_FOREGROUND, EVENT_SYSTEM_FOREGROUND),
        (EVENT_SYSTEM_MINIMIZESTART, EVENT_SYSTEM_MINIMIZEEND),
        (EVENT_SYSTEM_MOVESIZEEND, EVENT_SYSTEM_MOVESIZEEND),
        (EVENT_OBJECT_CREATE, EVENT_OBJECT_HIDE),
        (EVENT_OBJECT_NAMECHANGE, EVENT_OBJECT_NAMECHANGE),
        (EVENT_OBJECT_CLOAKED, EVENT_OBJECT_UNCLOAKED),
    ];
    ranges
        .iter()
        .map(|(a, b)| unsafe { SetWinEventHook(*a, *b, None, Some(win_event), 0, 0, WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS) })
        .chain(std::iter::once(unsafe {
            SetWinEventHook(
                EVENT_OBJECT_LOCATIONCHANGE,
                EVENT_OBJECT_LOCATIONCHANGE,
                None,
                Some(win_event_loc),
                0,
                0,
                WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS,
            )
        }))
        .collect()
}

pub fn remove_hooks(h: &[HWINEVENTHOOK]) {
    for x in h {
        unsafe {
            let _ = UnhookWinEvent(*x);
        }
    }
}
