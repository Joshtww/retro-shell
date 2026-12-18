//! The real Explorer context menu of a file, folder or shell item (Open,
//! Cut, Copy, Delete, Properties, Send to, apps' own entries...).
//!
//! Submenus such as "Send to" and "Open with" are filled lazily by the item's
//! IContextMenu2/3 through WM_INITMENUPOPUP / WM_DRAWITEM / WM_MEASUREITEM /
//! WM_MENUCHAR sent to the owner window: the controller's window procedure
//! passes those to `handle_menu_msg` while a menu is open.

use std::cell::RefCell;

use windows::core::*;
use windows::Win32::Foundation::*;
use windows::Win32::System::Com::CoTaskMemFree;
use windows::Win32::UI::Shell::Common::ITEMIDLIST;
use windows::Win32::UI::Input::KeyboardAndMouse::GetKeyState;
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::*;

thread_local! {
    static OPEN: RefCell<Option<IContextMenu>> = const { RefCell::new(None) };
}

/// CMIC_MASK_UNICODE (= SEE_MASK_UNICODE); not exported under that name.
const CMIC_MASK_UNICODE_: u32 = SEE_MASK_UNICODE;
const FIRST: u32 = 1;
const LAST: u32 = 0x7fff;

/// Forward a menu message to the open context menu. Some(result) when handled.
pub fn handle_menu_msg(msg: u32, wp: WPARAM, lp: LPARAM) -> Option<LRESULT> {
    if !matches!(msg, WM_INITMENUPOPUP | WM_DRAWITEM | WM_MEASUREITEM | WM_MENUCHAR) {
        return None;
    }
    let cm = OPEN.with(|o| o.borrow().clone())?;
    unsafe {
        if let Ok(cm3) = cm.cast::<IContextMenu3>() {
            let mut res = LRESULT(0);
            if cm3.HandleMenuMsg2(msg, wp, lp, Some(&mut res)).is_ok() {
                return Some(res);
            }
        } else if let Ok(cm2) = cm.cast::<IContextMenu2>() {
            if cm2.HandleMenuMsg(msg, wp, lp).is_ok() {
                return Some(LRESULT(0));
            }
        }
    }
    None
}

/// Show the context menu of `parse_name` (a path or "::{CLSID}") at screen
/// x/y and run the chosen command. Returns the chosen verb (empty when the
/// menu was dismissed or the command has no verb name).
pub fn show(owner: HWND, parse_name: &str, x: i32, y: i32) -> Option<String> {
    unsafe {
        let name: Vec<u16> = parse_name.encode_utf16().chain(Some(0)).collect();
        let mut pidl: *mut ITEMIDLIST = std::ptr::null_mut();
        SHParseDisplayName(PCWSTR(name.as_ptr()), None, &mut pidl, 0, None).ok()?;
        let result = (|| {
            let mut child: *mut ITEMIDLIST = std::ptr::null_mut();
            let folder: IShellFolder = SHBindToParent(pidl, Some(&mut child)).ok()?;
            let cm: IContextMenu = folder.GetUIObjectOf(owner, &[child as *const _], None).ok()?;
            let menu = CreatePopupMenu().ok()?;
            // CANRENAME: Explorer only offers Rename to hosts that say they can
            // (we do, with rename.rs)
            let mut flags = CMF_NORMAL | CMF_CANRENAME;
            if GetKeyState(0x10) < 0 {
                flags |= CMF_EXTENDEDVERBS; // Shift+right-click: extended verbs, as in Explorer
            }
            if cm.QueryContextMenu(menu, 0, FIRST, LAST, flags).is_err() {
                let _ = DestroyMenu(menu);
                return None;
            }
            OPEN.with(|o| *o.borrow_mut() = Some(cm.clone()));
            let _ = SetForegroundWindow(owner);
            let id = TrackPopupMenu(menu, TPM_RETURNCMD | TPM_RIGHTBUTTON, x, y, None, owner, None).0 as u32;
            let _ = PostMessageW(Some(owner), WM_NULL, WPARAM(0), LPARAM(0));
            let mut verb = String::new();
            if id >= FIRST {
                let off = (id - FIRST) as usize;
                verb = verb_of(&cm, off);
                // Explorer's rename needs a folder view to host it: the caller
                // opens our own rename box instead (rename.rs)
                if !verb.eq_ignore_ascii_case("rename") {
                    invoke(&cm, owner, off, x, y, None);
                }
            }
            OPEN.with(|o| *o.borrow_mut() = None);
            let _ = DestroyMenu(menu);
            if id >= FIRST { Some(verb) } else { None }
        })();
        CoTaskMemFree(Some(pidl as *const _));
        result
    }
}

unsafe fn verb_of(cm: &IContextMenu, off: usize) -> String {
    let mut buf = [0u16; 64];
    if cm.GetCommandString(off, GCS_VERBW, None, PSTR(buf.as_mut_ptr() as *mut u8), buf.len() as u32).is_ok() {
        let n = buf.iter().position(|c| *c == 0).unwrap_or(0);
        return String::from_utf16_lossy(&buf[..n]);
    }
    String::new()
}

unsafe fn invoke(cm: &IContextMenu, owner: HWND, off: usize, x: i32, y: i32, dir: Option<&[u16]>) {
    let info = CMINVOKECOMMANDINFOEX {
        cbSize: std::mem::size_of::<CMINVOKECOMMANDINFOEX>() as u32,
        fMask: CMIC_MASK_UNICODE_ | CMIC_MASK_PTINVOKE,
        hwnd: owner,
        lpVerb: PCSTR(off as *const u8),
        lpVerbW: PCWSTR(off as *const u16),
        lpDirectoryW: dir.map(|d| PCWSTR(d.as_ptr())).unwrap_or(PCWSTR::null()),
        nShow: SW_SHOWNORMAL.0,
        ptInvoke: POINT { x, y },
        ..Default::default()
    };
    let _ = cm.InvokeCommand(&info as *const _ as *const CMINVOKECOMMANDINFO);
}

/// Run Explorer's `verb` (e.g. "delete") on `parse_name`, as its context menu
/// would, dialogs included. `shift` passes Shift (Delete: skip the Recycle Bin).
pub fn run_verb(owner: HWND, parse_name: &str, verb: &str, shift: bool) -> bool {
    unsafe {
        let name: Vec<u16> = parse_name.encode_utf16().chain(Some(0)).collect();
        let mut pidl: *mut ITEMIDLIST = std::ptr::null_mut();
        if SHParseDisplayName(PCWSTR(name.as_ptr()), None, &mut pidl, 0, None).is_err() {
            return false;
        }
        let ok = (|| {
            let mut child: *mut ITEMIDLIST = std::ptr::null_mut();
            let folder: IShellFolder = SHBindToParent(pidl, Some(&mut child)).ok()?;
            let cm: IContextMenu = folder.GetUIObjectOf(owner, &[child as *const _], None).ok()?;
            // some handlers only accept a verb after building their menu
            let menu = CreatePopupMenu().ok()?;
            let _ = cm.QueryContextMenu(menu, 0, FIRST, LAST, CMF_NORMAL);
            let a: Vec<u8> = verb.bytes().chain(Some(0)).collect();
            let w: Vec<u16> = verb.encode_utf16().chain(Some(0)).collect();
            let mut mask = CMIC_MASK_UNICODE_;
            if shift {
                mask |= 0x1000_0000; // CMIC_MASK_SHIFT_DOWN
            }
            let info = CMINVOKECOMMANDINFOEX {
                cbSize: std::mem::size_of::<CMINVOKECOMMANDINFOEX>() as u32,
                fMask: mask,
                hwnd: owner,
                lpVerb: PCSTR(a.as_ptr()),
                lpVerbW: PCWSTR(w.as_ptr()),
                nShow: SW_SHOWNORMAL.0,
                ..Default::default()
            };
            let r = cm.InvokeCommand(&info as *const _ as *const CMINVOKECOMMANDINFO);
            let _ = DestroyMenu(menu);
            r.ok()
        })()
        .is_some();
        CoTaskMemFree(Some(pidl as *const _));
        ok
    }
}

/// What was chosen in the desktop background menu.
pub enum BgPick {
    /// One of the caller's own entries (its id).
    Ours(u32),
    /// An Explorer command, already run (its verb, possibly empty).
    Shell(String),
    None,
}

/// First id of the caller's own entries in the background menu.
const OURS: u32 = 0x8000;

/// The desktop background menu: Explorer's (New, Paste, Paste shortcut,
/// Undo, display/personalize entries...) followed by the caller's own entries
/// (`ours`, id 0 = separator). `desktop_dir` is where New/Paste create items.
/// One entry the caller puts above Explorer's: a plain item (`subs` empty)
/// or a submenu of (id, text, checked).
pub struct TopItem {
    pub id: u32,
    pub text: String,
    pub subs: Vec<(u32, String, bool)>,
}

pub fn show_background(owner: HWND, x: i32, y: i32, top: &[TopItem], ours: &[(u32, &str)], desktop_dir: &str) -> BgPick {
    unsafe {
        let Ok(menu) = CreatePopupMenu() else { return BgPick::None };
        let cm: Option<IContextMenu> = SHGetDesktopFolder()
            .ok()
            .and_then(|desk| desk.CreateViewObject::<IContextMenu>(owner).ok())
            .filter(|cm| cm.QueryContextMenu(menu, 0, FIRST, LAST, CMF_NORMAL).is_ok());
        if cm.is_some() && GetMenuItemCount(Some(menu)) > 0 {
            let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
        }
        // ours on top (View, Sort by, Refresh), as in Explorer's desktop menu
        if !top.is_empty() {
            let _ = InsertMenuW(menu, 0, MF_BYPOSITION | MF_SEPARATOR, 0, PCWSTR::null());
        }
        for t in top.iter().rev() {
            let text: Vec<u16> = t.text.encode_utf16().chain(Some(0)).collect();
            if t.subs.is_empty() {
                let _ = InsertMenuW(menu, 0, MF_BYPOSITION | MF_STRING, (OURS + t.id) as usize, PCWSTR(text.as_ptr()));
                continue;
            }
            let Ok(sub) = CreatePopupMenu() else { continue };
            for (id, s, checked) in &t.subs {
                if *id == 0 {
                    let _ = AppendMenuW(sub, MF_SEPARATOR, 0, PCWSTR::null());
                    continue;
                }
                let st: Vec<u16> = s.encode_utf16().chain(Some(0)).collect();
                let f = if *checked { MF_STRING | MF_CHECKED } else { MF_STRING };
                let _ = AppendMenuW(sub, f, (OURS + id) as usize, PCWSTR(st.as_ptr()));
            }
            // the submenu is destroyed with `menu`
            let _ = InsertMenuW(menu, 0, MF_BYPOSITION | MF_POPUP | MF_STRING, sub.0 as usize, PCWSTR(text.as_ptr()));
        }
        for (id, text) in ours {
            if *id == 0 {
                let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
            } else {
                let t: Vec<u16> = text.encode_utf16().chain(Some(0)).collect();
                let _ = AppendMenuW(menu, MF_STRING, (OURS + id) as usize, PCWSTR(t.as_ptr()));
            }
        }
        OPEN.with(|o| *o.borrow_mut() = cm.clone());
        let _ = SetForegroundWindow(owner);
        let id = TrackPopupMenu(menu, TPM_RETURNCMD | TPM_RIGHTBUTTON, x, y, None, owner, None).0 as u32;
        let _ = PostMessageW(Some(owner), WM_NULL, WPARAM(0), LPARAM(0));
        let pick = if id > OURS {
            BgPick::Ours(id - OURS)
        } else if let (true, Some(cm)) = (id >= FIRST, cm.as_ref()) {
            let off = (id - FIRST) as usize;
            let verb = verb_of(cm, off);
            let dir: Vec<u16> = desktop_dir.encode_utf16().chain(Some(0)).collect();
            invoke(cm, owner, off, x, y, Some(&dir));
            BgPick::Shell(verb)
        } else {
            BgPick::None
        };
        OPEN.with(|o| *o.borrow_mut() = None);
        let _ = DestroyMenu(menu);
        pick
    }
}
