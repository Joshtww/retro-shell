//! The Windows key opens our launcher instead of the Windows Start menu.
//!
//! A low-level keyboard hook on its own thread (so a slow UI paint can never
//! delay the user's keyboard). Nothing is ever swallowed:
//!   * Win down (first, not auto-repeat): let it through, then inject a
//!     harmless unassigned key (0xE8, the usual "menu mask" key). Windows now
//!     sees Win as part of a combination and does not open its Start menu when
//!     Win is released. Win+E, Win+D, Win+L... all still work.
//!   * Win up with no other key pressed in between: ask the UI to toggle our
//!     launcher.
//! Because no key-up is ever blocked, the Win key can never get stuck down.
//! While the shell is off (Ctrl+Win+T) the hook passes everything untouched.

use std::sync::atomic::{AtomicBool, AtomicIsize, AtomicU32, Ordering};

use windows::Win32::Foundation::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::*;

use crate::safety;

/// Posted to the UI controller window: the Win key was tapped alone.
pub const WM_WINKEY: u32 = WM_APP + 21;
const WM_SEND_MASK: u32 = WM_APP + 22;
const MASK_VK: u16 = 0xE8;
/// dwExtraInfo of our own injected mask key.
const TAG: usize = 0x5253_574B;

static ACTIVE: AtomicBool = AtomicBool::new(false);
static NOTIFY: AtomicIsize = AtomicIsize::new(0);
static THREAD: AtomicU32 = AtomicU32::new(0);
static WIN_DOWN: AtomicBool = AtomicBool::new(false);
static OTHER: AtomicBool = AtomicBool::new(false);
/// Test aid (RS_WINKEY_TEST=1): also react to injected keys other than ours.
static ACCEPT_INJECTED: AtomicBool = AtomicBool::new(false);

/// Install the hook (its thread lives until `stop`).
pub fn start(notify: HWND) {
    NOTIFY.store(notify.0 as isize, Ordering::Relaxed);
    ACCEPT_INJECTED.store(std::env::var_os("RS_WINKEY_TEST").is_some(), Ordering::Relaxed);
    std::thread::spawn(|| unsafe {
        THREAD.store(GetCurrentThreadId(), Ordering::Relaxed);
        let hinst = GetModuleHandleW(None).unwrap_or_default();
        let hook = match SetWindowsHookExW(WH_KEYBOARD_LL, Some(hook_proc), Some(hinst.into()), 0) {
            Ok(h) => h,
            Err(e) => {
                safety::log(&format!("winkey: hook failed: {e}"));
                return;
            }
        };
        safety::log("winkey: hook installed");
        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            if msg.message == WM_SEND_MASK {
                send_mask();
            }
        }
        let _ = UnhookWindowsHookEx(hook);
    });
}

pub fn stop() {
    let t = THREAD.swap(0, Ordering::Relaxed);
    if t != 0 {
        unsafe {
            let _ = PostThreadMessageW(t, WM_QUIT, WPARAM(0), LPARAM(0));
        }
    }
}

/// On while the shell is on; off = Windows' own Start menu.
pub fn set_active(on: bool) {
    ACTIVE.store(on, Ordering::Relaxed);
    WIN_DOWN.store(false, Ordering::Relaxed);
}

fn send_mask() {
    let key = |up: bool| INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: VIRTUAL_KEY(MASK_VK),
                dwFlags: if up { KEYEVENTF_KEYUP } else { KEYBD_EVENT_FLAGS(0) },
                dwExtraInfo: TAG,
                ..Default::default()
            },
        },
    };
    unsafe {
        SendInput(&[key(false), key(true)], std::mem::size_of::<INPUT>() as i32);
    }
}

unsafe extern "system" fn hook_proc(code: i32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    if code == HC_ACTION as i32 && ACTIVE.load(Ordering::Relaxed) {
        let k = &*(lp.0 as *const KBDLLHOOKSTRUCT);
        // Ignore injected input (our own mask key, remote tools...).
        let injected = k.flags.0 & LLKHF_INJECTED.0 != 0;
        if !injected || (ACCEPT_INJECTED.load(Ordering::Relaxed) && k.dwExtraInfo != TAG) {
            let down = wp.0 as u32 == WM_KEYDOWN || wp.0 as u32 == WM_SYSKEYDOWN;
            let vk = k.vkCode as u16;
            if vk == VK_LWIN.0 || vk == VK_RWIN.0 {
                if down {
                    if !WIN_DOWN.swap(true, Ordering::Relaxed) {
                        OTHER.store(false, Ordering::Relaxed);
                        // After this event is processed (we are inside its hook call).
                        let _ = PostThreadMessageW(THREAD.load(Ordering::Relaxed), WM_SEND_MASK, WPARAM(0), LPARAM(0));
                    }
                } else if WIN_DOWN.swap(false, Ordering::Relaxed) && !OTHER.load(Ordering::Relaxed) {
                    let n = NOTIFY.load(Ordering::Relaxed);
                    let _ = PostMessageW(Some(HWND(n as *mut _)), WM_WINKEY, WPARAM(0), LPARAM(0));
                }
            } else if down && WIN_DOWN.load(Ordering::Relaxed) {
                OTHER.store(true, Ordering::Relaxed);
            }
        }
    }
    CallNextHookEx(None, code, wp, lp)
}
