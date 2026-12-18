//! Inline rename box for a desktop item. Explorer's "Rename" verb needs a
//! folder view to host its edit box, so ours is a small popup with a plain
//! EDIT control over the icon's label: Enter or clicking away renames, Esc
//! cancels. The desktop watcher (deskwatch.rs) picks up the new name.

use std::cell::{Cell, RefCell};
use std::path::PathBuf;

use windows::core::*;
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::*;

use crate::safety;

struct State {
    frame: HWND,
    edit: HWND,
    font: HFONT,
    path: PathBuf,
    /// Extension the label hides (".lnk", ".url"...), kept on rename.
    hidden_ext: String,
    /// Label centre x, top, and the box's min/max width and height (screen px).
    cx: i32,
    top: i32,
    min_w: i32,
    max_w: i32,
    h: i32,
}

thread_local! {
    static ST: RefCell<Option<State>> = const { RefCell::new(None) };
    static OLD_PROC: Cell<isize> = const { Cell::new(0) };
    static REGISTERED: Cell<bool> = const { Cell::new(false) };
}

/// EM_SETSEL (in the Controls feature, not enabled here).
const EM_SETSEL: u32 = 0x00B1;

const BAD: &[char] = &['\\', '/', ':', '*', '?', '"', '<', '>', '|'];

/// Open the rename box over `label` (screen px) for the file at `path`.
/// `shown` is the name as the desktop shows it; `scale` sizes the font.
pub fn begin(label: RECT, path: &str, shown: &str, hidden_ext: &str, scale: f32) {
    finish(false);
    unsafe {
        let hinst: HINSTANCE = GetModuleHandleW(None).map(|m| m.into()).unwrap_or_default();
        if !REGISTERED.get() {
            let wc = WNDCLASSW {
                lpfnWndProc: Some(frame_proc),
                hInstance: hinst,
                lpszClassName: w!("RetroShellRename"),
                hCursor: LoadCursorW(None, IDC_IBEAM).unwrap_or_default(),
                hbrBackground: HBRUSH((COLOR_WINDOW.0 + 1) as usize as *mut _),
                ..Default::default()
            };
            RegisterClassW(&wc);
            REGISTERED.set(true);
        }
        // starts as wide as the icon's label; fit() grows it with the text
        let lw = label.right - label.left;
        let w = lw;
        let h = (24.0 * scale) as i32;
        let x = label.left;
        let Ok(frame) = CreateWindowExW(
            WS_EX_TOOLWINDOW | WS_EX_TOPMOST,
            w!("RetroShellRename"),
            w!("Rename"),
            WS_POPUP | WS_BORDER,
            x,
            label.top,
            w,
            h,
            None,
            None,
            Some(hinst),
            None,
        ) else {
            return;
        };
        let text: Vec<u16> = shown.encode_utf16().chain(Some(0)).collect();
        let Ok(edit) = CreateWindowExW(
            WINDOW_EX_STYLE(0),
            w!("EDIT"),
            PCWSTR(text.as_ptr()),
            WS_CHILD | WS_VISIBLE | WINDOW_STYLE((ES_AUTOHSCROLL | ES_CENTER) as u32),
            2,
            2,
            w - 6,
            h - 6,
            Some(frame),
            None,
            Some(hinst),
            None,
        ) else {
            let _ = DestroyWindow(frame);
            return;
        };
        let font = CreateFontW(
            -((12.0 * scale).round() as i32),
            0,
            0,
            0,
            400,
            0,
            0,
            0,
            DEFAULT_CHARSET,
            OUT_DEFAULT_PRECIS,
            CLIP_DEFAULT_PRECIS,
            CLEARTYPE_QUALITY,
            0,
            w!("Segoe UI"),
        );
        SendMessageW(edit, WM_SETFONT, Some(WPARAM(font.0 as usize)), Some(LPARAM(1)));
        OLD_PROC.set(SetWindowLongPtrW(edit, GWLP_WNDPROC, edit_proc as *const () as usize as isize));
        // like Explorer: select the name without its extension
        let n = shown.encode_utf16().count();
        let stem = if hidden_ext.is_empty() {
            shown.rfind('.').filter(|i| *i > 0).map(|i| shown[..i].encode_utf16().count()).unwrap_or(n)
        } else {
            n
        };
        SendMessageW(edit, EM_SETSEL, Some(WPARAM(0)), Some(LPARAM(stem as isize)));
        ST.with(|s| {
            *s.borrow_mut() = Some(State {
                frame,
                edit,
                font,
                path: PathBuf::from(path),
                hidden_ext: hidden_ext.to_string(),
                cx: label.left + lw / 2,
                top: label.top,
                min_w: lw,
                max_w: lw * 3,
                h,
            })
        });
        fit();
        let _ = ShowWindow(frame, SW_SHOW);
        // same activation path as the launcher (Alt tap when Windows refuses)
        crate::tasks::activate(frame.0 as isize);
        let _ = SetFocus(Some(edit));
        let fg = GetForegroundWindow() == frame;
        safety::log(&format!("rename: box open for {path} (foreground: {fg})"));
    }
}

/// Size the box to its text (label width .. 3 label widths), centred on the label.
fn fit() {
    ST.with(|s| {
        let s = s.borrow();
        let Some(st) = s.as_ref() else { return };
        unsafe {
            let mut buf = [0u16; 260];
            let n = GetWindowTextW(st.edit, &mut buf) as usize;
            let dc = GetDC(Some(st.edit));
            let old = SelectObject(dc, st.font.into());
            let mut size = SIZE::default();
            let _ = GetTextExtentPoint32W(dc, &buf[..n], &mut size);
            SelectObject(dc, old);
            ReleaseDC(Some(st.edit), dc);
            // border + edit margins + room for the caret
            let w = (size.cx + st.h).clamp(st.min_w, st.max_w);
            // centred on the label, but kept inside its monitor (first/last column)
            let mut x = st.cx - w / 2;
            let mon = MonitorFromPoint(POINT { x: st.cx, y: st.top }, MONITOR_DEFAULTTONEAREST);
            let mut mi = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
            if GetMonitorInfoW(mon, &mut mi).as_bool() {
                let (l, r) = (mi.rcWork.left + 4, mi.rcWork.right - 4);
                x = x.min(r - w).max(l);
            }
            let _ = SetWindowPos(st.frame, None, x, st.top, w, st.h, SWP_NOZORDER | SWP_NOACTIVATE);
            let _ = SetWindowPos(st.edit, None, 2, 2, w - 6, st.h - 6, SWP_NOZORDER | SWP_NOACTIVATE);
        }
    });
}

/// Close the box; with `commit`, rename the file to the typed name.
pub fn finish(commit: bool) {
    let Some(st) = ST.with(|s| s.borrow_mut().take()) else { return };
    safety::log(&format!("rename: box closed (commit: {commit})"));
    let mut buf = [0u16; 260];
    let n = unsafe { GetWindowTextW(st.edit, &mut buf) } as usize;
    let typed = String::from_utf16_lossy(&buf[..n]).trim().to_string();
    unsafe {
        let _ = DestroyWindow(st.frame);
        let _ = DeleteObject(st.font.into());
    }
    if !commit {
        return;
    }
    let Some(old) = st.path.file_name().map(|f| f.to_string_lossy().into_owned()) else { return };
    let new = format!("{typed}{}", st.hidden_ext);
    if typed.is_empty() || new == old {
        return;
    }
    if typed.contains(BAD) || typed.ends_with('.') {
        error(&format!("A file name can't contain any of these characters:\n\\ / : * ? \" < > |\n\n\"{typed}\""));
        return;
    }
    let dest = st.path.with_file_name(&new);
    // a case-only change is the same file on Windows: allowed
    if dest.exists() && !new.eq_ignore_ascii_case(&old) {
        error(&format!("There is already an item named \"{new}\" on the desktop."));
        return;
    }
    match std::fs::rename(&st.path, &dest) {
        Ok(()) => safety::log(&format!("rename: {old} -> {new}")),
        Err(e) => error(&format!("Couldn't rename \"{old}\":\n{e}")),
    }
}

fn error(msg: &str) {
    let m: Vec<u16> = msg.encode_utf16().chain(Some(0)).collect();
    unsafe {
        MessageBoxW(None, PCWSTR(m.as_ptr()), w!("Rename"), MB_OK | MB_ICONWARNING | MB_TOPMOST);
    }
}

extern "system" fn frame_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    // EN_CHANGE from the edit: grow or shrink with the text
    if msg == WM_COMMAND && (wp.0 >> 16) as u32 == 0x0300 {
        fit();
        return LRESULT(0);
    }
    if msg == WM_ACTIVATE && (wp.0 & 0xffff) as u32 == WA_INACTIVE {
        // clicked elsewhere: keep the name typed so far, as Explorer does
        if ST.with(|s| s.borrow().as_ref().is_some_and(|st| st.frame == hwnd)) {
            finish(true);
            return LRESULT(0);
        }
    }
    unsafe { DefWindowProcW(hwnd, msg, wp, lp) }
}

extern "system" fn edit_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_GETDLGCODE => return LRESULT(DLGC_WANTALLKEYS as isize),
        WM_KEYDOWN if wp.0 as u16 == VK_RETURN.0 => {
            finish(true);
            return LRESULT(0);
        }
        WM_KEYDOWN if wp.0 as u16 == VK_ESCAPE.0 => {
            finish(false);
            return LRESULT(0);
        }
        // no beep for Enter/Esc
        WM_CHAR if wp.0 == 13 || wp.0 == 27 => return LRESULT(0),
        _ => {}
    }
    unsafe {
        let old: WNDPROC = std::mem::transmute(OLD_PROC.get());
        CallWindowProcW(old, hwnd, msg, wp, lp)
    }
}
