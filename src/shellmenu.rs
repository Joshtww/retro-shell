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
            let mut flags = CMF_NORMAL;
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
                let mut buf = [0u16; 64];
                if cm.GetCommandString(off, GCS_VERBW, None, PSTR(buf.as_mut_ptr() as *mut u8), buf.len() as u32).is_ok() {
                    let n = buf.iter().position(|c| *c == 0).unwrap_or(0);
                    verb = String::from_utf16_lossy(&buf[..n]);
                }
                let info = CMINVOKECOMMANDINFOEX {
                    cbSize: std::mem::size_of::<CMINVOKECOMMANDINFOEX>() as u32,
                    fMask: CMIC_MASK_UNICODE_ | CMIC_MASK_PTINVOKE,
                    hwnd: owner,
                    lpVerb: PCSTR(off as *const u8),
                    lpVerbW: PCWSTR(off as *const u16),
                    nShow: SW_SHOWNORMAL.0,
                    ptInvoke: POINT { x, y },
                    ..Default::default()
                };
                let _ = cm.InvokeCommand(&info as *const _ as *const CMINVOKECOMMANDINFO);
            }
            OPEN.with(|o| *o.borrow_mut() = None);
            let _ = DestroyMenu(menu);
            if id >= FIRST { Some(verb) } else { None }
        })();
        CoTaskMemFree(Some(pidl as *const _));
        result
    }
}
