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
//!   * Win+Space: Windows switches the keyboard language. Explorer does that, and
//!     sometimes stops doing it (seen after it hung and restarted), so when the
//!     language has not changed shortly after, we ask the window to change it.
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
const WM_WIN_SPACE: u32 = WM_APP + 23;
const WM_SEND_MASK: u32 = WM_APP + 22;
const MASK_VK: u16 = 0xE8;
/// dwExtraInfo of our own injected mask key.
const TAG: usize = 0x5253_574B;

static ACTIVE: AtomicBool = AtomicBool::new(false);
static NOTIFY: AtomicIsize = AtomicIsize::new(0);
static THREAD: AtomicU32 = AtomicU32::new(0);
static WIN_DOWN: AtomicBool = AtomicBool::new(false);
static OTHER: AtomicBool = AtomicBool::new(false);
/// Space is held (its auto-repeat is not another press).
static SPACE_DOWN: AtomicBool = AtomicBool::new(false);
static SPACE_BACK: AtomicBool = AtomicBool::new(false);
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
            } else if msg.message == WM_WIN_SPACE {
                // on another thread: a wait here would delay the user's keys
                let (w, layout, back) = (msg.wParam.0 as isize, msg.lParam.0, SPACE_BACK.load(Ordering::Relaxed));
                std::thread::spawn(move || switch_if_unchanged(w, layout, back));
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

/// The window being typed in and its keyboard layout (None: it can't be told).
fn typing_window() -> Option<(isize, isize)> {
    unsafe {
        let mut h = GetForegroundWindow();
        let mut cls = [0u16; 64];
        let n = GetClassNameW(h, &mut cls);
        match String::from_utf16_lossy(&cls[..n.max(0) as usize]).as_str() {
            // a console window does not report its real layout
            "" | "ConsoleWindowClass" => return None,
            // a Store app's frame: the app's own window is inside
            "ApplicationFrameWindow" => {
                h = FindWindowExW(Some(h), None, windows::core::w!("Windows.UI.Core.CoreWindow"), windows::core::PCWSTR::null()).ok()?
            }
            _ => {}
        }
        Some((h.0 as isize, GetKeyboardLayout(GetWindowThreadProcessId(h, None)).0 as isize))
    }
}

/// The languages in the user's Windows settings (language ids).
fn user_languages() -> Vec<u16> {
    use windows::core::{w, PCWSTR};
    use windows::Win32::Globalization::LocaleNameToLCID;
    use windows::Win32::System::Registry::*;
    let mut buf = [0u16; 1024];
    let mut len = std::mem::size_of_val(&buf) as u32;
    let ok = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            w!("Control Panel\\International\\User Profile"),
            w!("Languages"),
            RRF_RT_REG_MULTI_SZ,
            None,
            Some(buf.as_mut_ptr() as *mut _),
            Some(&mut len),
        )
    }
    .is_ok();
    if !ok {
        return vec![];
    }
    buf.split(|&c| c == 0)
        .take_while(|s| !s.is_empty())
        .map(|s| {
            let z: Vec<u16> = s.iter().copied().chain(Some(0)).collect();
            unsafe { LocaleNameToLCID(PCWSTR(z.as_ptr()), 0) as u16 }
        })
        .collect()
}

/// The layout after (or before) `now`, among those of the user's languages: Windows
/// can have others loaded that the user never added.
fn next_layout(all: &[isize], langs: &[u16], now: isize, back: bool) -> Option<isize> {
    let mut list: Vec<isize> = all.iter().copied().filter(|&l| langs.contains(&(l as u16))).collect();
    if list.is_empty() {
        list = all.to_vec();
    }
    let n = list.len();
    let next = match list.iter().position(|&l| l == now) {
        Some(i) => list[if back { i + n - 1 } else { i + 1 } % n],
        None => *list.first()?,
    };
    (next != now).then_some(next)
}

/// Win+Space was pressed when `w` had `layout`: switch it ourselves if Windows does not.
fn switch_if_unchanged(w: isize, layout: isize, back: bool) {
    std::thread::sleep(std::time::Duration::from_millis(350));
    if typing_window() != Some((w, layout)) {
        return;
    }
    let mut all = [HKL::default(); 32];
    let n = unsafe { GetKeyboardLayoutList(Some(&mut all)) }.max(0) as usize;
    let all: Vec<isize> = all[..n].iter().map(|l| l.0 as isize).collect();
    let Some(next) = next_layout(&all, &user_languages(), layout, back) else { return };
    let r = unsafe { PostMessageW(Some(HWND(w as *mut _)), WM_INPUTLANGCHANGEREQUEST, WPARAM(0), LPARAM(next)) };
    safety::log(&format!("winkey: Windows did not switch the language, asked the window: {}", r.is_ok()));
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
                if vk == VK_SPACE.0 && !SPACE_DOWN.swap(true, Ordering::Relaxed) && GetAsyncKeyState(VK_CONTROL.0 as i32) >= 0 {
                    SPACE_BACK.store(GetAsyncKeyState(VK_SHIFT.0 as i32) < 0, Ordering::Relaxed);
                    // read the layout now, before Windows acts on the key
                    if let Some((w, layout)) = typing_window() {
                        let _ = PostThreadMessageW(THREAD.load(Ordering::Relaxed), WM_WIN_SPACE, WPARAM(w as usize), LPARAM(layout));
                    }
                }
            } else if !down && vk == VK_SPACE.0 {
                SPACE_DOWN.store(false, Ordering::Relaxed);
            }
        }
    }
    CallNextHookEx(None, code, wp, lp)
}

#[cfg(test)]
mod tests {
    use super::next_layout;

    #[test]
    fn only_the_users_languages_are_switched_to() {
        let (en, ar, uk) = (0x0409_0409, 0x0401_1001, 0x0809_0809);
        let all = [en, ar, uk];
        let langs = [0x0409, 0x1001];
        assert_eq!(next_layout(&all, &langs, en, false), Some(ar));
        assert_eq!(next_layout(&all, &langs, ar, false), Some(en));
        assert_eq!(next_layout(&all, &langs, en, true), Some(ar));
        assert_eq!(next_layout(&all, &langs, uk, false), Some(en));
        assert_eq!(next_layout(&all, &[], ar, false), Some(uk));
        assert_eq!(next_layout(&[en], &langs, en, false), None);
    }
}
