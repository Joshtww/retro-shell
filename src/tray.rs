//! Notification area ("tray") host.
//!
//! Shell_NotifyIcon sends WM_COPYDATA to the first window of class
//! "Shell_TrayWnd" that FindWindow returns. While the shell is on we own such a
//! window and keep it above Explorer's. Every message it receives is forwarded
//! to Explorer's real (hidden) tray, so Explorer stays fully up to date: when we
//! exit or crash, our window simply disappears and apps keep working with
//! Explorer's tray as if nothing happened.
//!
//! This window never touches the App state, so it is safe to receive messages
//! at any time (including during the safety restore paths).

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::atomic::{AtomicU64, Ordering};

use windows::core::*;
use windows::Win32::Foundation::*;
use windows::Win32::System::DataExchange::COPYDATASTRUCT;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::SystemInformation::GetTickCount64;
use windows::Win32::UI::WindowsAndMessaging::*;

use crate::icons::{self, Icon};
use crate::safety;

#[derive(Clone)]
pub struct TrayIcon {
    /// Stable id for hit-testing.
    pub id: u64,
    pub owner: isize,
    pub uid: u32,
    pub guid: Option<GUID>,
    pub callback: u32,
    pub version: u32,
    pub icon: Option<Rc<Icon>>,
    pub tip: String,
    pub hidden: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Ev {
    LDown,
    LUp,
    LDbl,
    RClick,
    Move,
    /// Full left click (from the overflow menu).
    Activate,
}

thread_local! {
    static ICONS: RefCell<Vec<TrayIcon>> = const { RefCell::new(Vec::new()) };
    static HOST: Cell<isize> = const { Cell::new(0) };
    static NOTIFY: Cell<isize> = const { Cell::new(0) };
    /// First-seen sequence per icon identity, so an app that deletes and
    /// re-adds its icon (e.g. on TaskbarCreated) keeps its place.
    static ORDER: RefCell<std::collections::HashMap<(u128, isize, u32), u64>> = RefCell::new(Default::default());
}
static NEXT_ID: AtomicU64 = AtomicU64::new(1);
/// GetTickCount64 until which a TaskbarCreated broadcast is our own.
static OWN_BROADCAST_UNTIL: AtomicU64 = AtomicU64::new(0);
/// Tick of our last TaskbarCreated broadcast, and whether a catch-up one is due.
static LAST_BROADCAST: AtomicU64 = AtomicU64::new(0);
static BROADCAST_DUE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
static RAISES: AtomicU64 = AtomicU64::new(0);

const SIG: u32 = 0x3475_3423;
const NIM_ADD: u32 = 0;
const NIM_MODIFY: u32 = 1;
const NIM_DELETE: u32 = 2;
const NIM_SETVERSION: u32 = 4;
const NIF_MESSAGE: u32 = 0x1;
const NIF_ICON: u32 = 0x2;
const NIF_TIP: u32 = 0x4;
const NIF_STATE: u32 = 0x8;
const NIF_GUID: u32 = 0x20;
const NIS_HIDDEN: u32 = 0x1;
const NIN_SELECT: u32 = WM_USER;

fn host() -> HWND {
    HWND(HOST.get() as *mut _)
}

fn own_pid() -> u32 {
    std::process::id()
}

fn pid_of(h: HWND) -> u32 {
    let mut pid = 0u32;
    unsafe {
        GetWindowThreadProcessId(h, Some(&mut pid));
    }
    pid
}

/// Explorer's own tray window (never ours).
pub fn explorer_tray() -> Option<HWND> {
    let mut after: Option<HWND> = None;
    for _ in 0..8 {
        let h = unsafe { FindWindowExW(None, after, w!("Shell_TrayWnd"), PCWSTR::null()) }.ok()?;
        if h.is_invalid() {
            return None;
        }
        if pid_of(h) != own_pid() {
            return Some(h);
        }
        after = Some(h);
    }
    None
}

/// Start hosting (shell turned on). `notify` gets WM_ICONS_READY on changes.
pub fn start(notify: HWND) {
    if HOST.get() != 0 || std::env::var_os("RS_NO_TRAY").is_some() {
        return;
    }
    NOTIFY.set(notify.0 as isize);
    unsafe {
        let hinst = GetModuleHandleW(None).unwrap_or_default();
        let wc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(host_proc),
            hInstance: hinst.into(),
            lpszClassName: w!("Shell_TrayWnd"),
            ..Default::default()
        };
        RegisterClassExW(&wc);
        let Ok(h) = CreateWindowExW(
            WS_EX_TOOLWINDOW | WS_EX_TOPMOST,
            w!("Shell_TrayWnd"),
            PCWSTR::null(),
            WS_POPUP,
            0,
            0,
            0,
            0,
            None,
            None,
            Some(hinst.into()),
            None,
        ) else {
            safety::log("tray: could not create host window");
            return;
        };
        HOST.set(h.0 as isize);
        let _ = SetWindowPos(h, Some(HWND_TOPMOST), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE);
    }
    let first = unsafe { FindWindowW(w!("Shell_TrayWnd"), PCWSTR::null()) }.unwrap_or_default();
    safety::log(&format!("tray: host started (found first: {})", first == host()));
    broadcast(true);
}

/// Stop hosting (shell off / exit): apps go back to Explorer's tray, which has
/// every icon already because we forwarded everything.
pub fn stop() {
    let h = HOST.replace(0);
    if h != 0 {
        unsafe {
            let _ = DestroyWindow(HWND(h as *mut _));
        }
        safety::log("tray: host stopped");
    }
    ICONS.with(|i| i.borrow_mut().clear());
}

pub fn running() -> bool {
    HOST.get() != 0
}

/// Ask apps to (re-)add their icons; they now reach us first.
/// `with_explorer`: also Explorer's own icons (Bluetooth, safely remove...).
/// Explorer then re-raises its hidden taskbar once, so catch-up broadcasts
/// leave it out.
pub fn broadcast(with_explorer: bool) {
    unsafe {
        let now = GetTickCount64();
        OWN_BROADCAST_UNTIL.store(now + 3000, Ordering::Relaxed);
        LAST_BROADCAST.store(now, Ordering::Relaxed);
        BROADCAST_DUE.store(false, Ordering::Relaxed);
        // Not to Explorer: it reacts by re-raising its own (hidden) taskbar,
        // which would put its tray window ahead of ours again.
        let explorer = if with_explorer { 0 } else { explorer_tray().map(pid_of).unwrap_or(0) };
        let mut wins: Vec<isize> = Vec::new();
        let _ = EnumWindows(Some(collect), LPARAM(&mut wins as *mut _ as isize));
        let msg = RegisterWindowMessageW(w!("TaskbarCreated"));
        let me = own_pid();
        for h in wins {
            let h = HWND(h as *mut _);
            let pid = pid_of(h);
            if (explorer == 0 || pid != explorer) && pid != me {
                let _ = SendNotifyMessageW(h, msg, WPARAM(0), LPARAM(0));
            }
        }
    }
}

unsafe extern "system" fn collect(h: HWND, lp: LPARAM) -> windows::core::BOOL {
    (*(lp.0 as *mut Vec<isize>)).push(h.0 as isize);
    windows::core::BOOL(1)
}

/// Is a TaskbarCreated we just received one we sent ourselves?
pub fn own_broadcast() -> bool {
    unsafe { GetTickCount64() < OWN_BROADCAST_UNTIL.load(Ordering::Relaxed) }
}

/// Explorer re-raises its (hidden) taskbar now and then; apps that talked to it
/// in the meantime were missed. Re-broadcast, but at most every 10 s.
pub fn catch_up() {
    if running() && BROADCAST_DUE.load(Ordering::Relaxed) {
        let since = unsafe { GetTickCount64() } - LAST_BROADCAST.load(Ordering::Relaxed);
        if since >= 10_000 {
            broadcast(false);
        }
    }
}

/// Keep our window ahead of Explorer's in FindWindow order. Returns true if it
/// had slipped behind (then apps may have talked to Explorer only).
pub fn ensure_first() -> bool {
    if !running() {
        return false;
    }
    let first = unsafe { FindWindowW(w!("Shell_TrayWnd"), PCWSTR::null()) }.unwrap_or_default();
    if first != host() {
        unsafe {
            let _ = SetWindowPos(host(), Some(HWND_TOPMOST), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE);
        }
        BROADCAST_DUE.store(true, Ordering::Relaxed);
        let n = RAISES.fetch_add(1, Ordering::Relaxed);
        if n < 5 || n % 100 == 0 {
            safety::log(&format!("tray: host was behind Explorer's tray, raised (#{n})"));
        }
        return true;
    }
    false
}

/// Run `f` with Explorer's tray ahead of our host, so SHAppBarMessage calls
/// made by Retro Shell itself go straight to Explorer. Routed through our own
/// host (same thread, nested) Explorer accepts them but never reserves the
/// space; other apps' appbar messages forward fine and keep going through us.
pub fn explorer_first<R>(f: impl FnOnce() -> R) -> R {
    let ex = if running() { explorer_tray() } else { None };
    let Some(ex) = ex else { return f() };
    unsafe {
        let _ = SetWindowPos(host(), Some(ex), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE);
        if FindWindowW(w!("Shell_TrayWnd"), PCWSTR::null()).ok() != Some(ex) {
            safety::log("tray: could not put Explorer's tray first for an appbar call");
        }
    }
    let r = f();
    unsafe {
        let _ = SetWindowPos(host(), Some(HWND_TOPMOST), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE);
    }
    r
}

/// Drop icons whose owner window is gone. Returns true if anything changed.
pub fn prune() -> bool {
    ICONS.with(|i| {
        let mut v = i.borrow_mut();
        let n = v.len();
        v.retain(|t| unsafe { IsWindow(Some(HWND(t.owner as *mut _))).as_bool() });
        n != v.len()
    })
}

/// Visible icons, in the order they were added.
pub fn visible() -> Vec<TrayIcon> {
    let mut v: Vec<TrayIcon> = ICONS.with(|i| i.borrow().iter().filter(|t| !t.hidden && t.icon.is_some()).cloned().collect());
    ORDER.with(|o| {
        let o = o.borrow();
        v.sort_by_key(|t| o.get(&order_key(t)).copied().unwrap_or(u64::MAX));
    });
    v
}

fn order_key(t: &TrayIcon) -> (u128, isize, u32) {
    match t.guid {
        Some(g) => (g.to_u128(), 0, 0),
        None => (0, t.owner, t.uid),
    }
}

fn changed() {
    let n = NOTIFY.get();
    if n != 0 {
        unsafe {
            let _ = PostMessageW(Some(HWND(n as *mut _)), icons::WM_ICONS_READY, WPARAM(0), LPARAM(0));
        }
    }
}

// ---- messages from apps ------------------------------------------------------

unsafe extern "system" fn host_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    if msg == WM_COPYDATA && lp.0 != 0 {
        // Forward first so Explorer always sees exactly what the app sent.
        // (No SMTO_BLOCK: Explorer may send appbar notifications back to us.)
        let mut res = 0usize;
        let ok = match explorer_tray() {
            Some(ex) => {
                SendMessageTimeoutW(ex, WM_COPYDATA, wp, lp, SMTO_ABORTIFHUNG | SMTO_NORMAL, 5000, Some(&mut res)).0 != 0
            }
            None => false,
        };
        let cds = &*(lp.0 as *const COPYDATASTRUCT);
        if cds.dwData == 1 && !cds.lpData.is_null() {
            let data = std::slice::from_raw_parts(cds.lpData as *const u8, cds.cbData as usize);
            if let Some(accepted) = on_notify(data) {
                changed();
                if accepted {
                    return LRESULT(1);
                }
            }
        }
        return LRESULT(if ok { res as isize } else { 1 });
    }
    if msg == WM_COMMAND {
        // Taskbar commands meant for Explorer's tray (Show desktop = 407,
        // Minimize all = 419, Undo = 416...: Shell.Application.ToggleDesktop
        // and tools send these to the first Shell_TrayWnd, which is us).
        if let Some(ex) = explorer_tray() {
            let _ = PostMessageW(Some(ex), msg, wp, lp);
        }
        return LRESULT(0);
    }
    DefWindowProcW(hwnd, msg, wp, lp)
}

fn rd32(b: &[u8], o: usize) -> Option<u32> {
    b.get(o..o + 4).map(|s| u32::from_le_bytes([s[0], s[1], s[2], s[3]]))
}

fn rd_str(b: &[u8], o: usize, chars: usize) -> String {
    let Some(s) = b.get(o..(o + chars * 2).min(b.len())) else { return String::new() };
    let u: Vec<u16> = s.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).take_while(|c| *c != 0).collect();
    String::from_utf16_lossy(&u)
}

/// Parse a SHELLTRAYDATA (signature, message, 32-bit NOTIFYICONDATAW) and apply
/// it. Returns Some(true) when an icon was added (so we report success even if
/// Explorer said "already exists" after our re-broadcast).
fn on_notify(data: &[u8]) -> Option<bool> {
    if rd32(data, 0)? != SIG {
        return None;
    }
    let msg = rd32(data, 4)?;
    let nid = data.get(8..)?;
    let cb = (rd32(nid, 0)? as usize).min(nid.len());
    let nid = &nid[..cb];
    let owner = rd32(nid, 4)? as i32 as isize;
    let uid = rd32(nid, 8)?;
    let flags = rd32(nid, 12)?;
    let callback = rd32(nid, 16).unwrap_or(0);
    let hicon = rd32(nid, 20).unwrap_or(0) as i32 as isize;
    let tip = rd_str(nid, 24, if cb >= 280 { 128 } else { 64 });
    let state = rd32(nid, 280);
    let mask = rd32(nid, 284);
    let version = rd32(nid, 800);
    let guid = if flags & NIF_GUID != 0 && cb >= 952 {
        let g = &nid[936..952];
        Some(GUID::from_u128(u128::from_be_bytes({
            // GUID memory layout -> u128 (data1..3 little endian)
            let mut b = [0u8; 16];
            b[0..4].copy_from_slice(&[g[3], g[2], g[1], g[0]]);
            b[4..6].copy_from_slice(&[g[5], g[4]]);
            b[6..8].copy_from_slice(&[g[7], g[6]]);
            b[8..16].copy_from_slice(&g[8..16]);
            b
        })))
    } else {
        None
    };

    ICONS.with(|cell| {
        let mut v = cell.borrow_mut();
        let pos = v.iter().position(|t| match (guid, t.guid) {
            (Some(a), Some(b)) => a == b,
            _ => t.owner == owner && t.uid == uid,
        });
        let apply = |t: &mut TrayIcon| {
            if flags & NIF_MESSAGE != 0 {
                t.callback = callback;
            }
            if flags & NIF_ICON != 0 {
                t.icon = copy_icon(hicon);
            }
            if flags & NIF_TIP != 0 {
                t.tip = tip.clone();
            }
            if flags & NIF_STATE != 0 {
                if let (Some(s), Some(m)) = (state, mask) {
                    if m & NIS_HIDDEN != 0 {
                        t.hidden = s & NIS_HIDDEN != 0;
                    }
                }
            }
            if t.owner == 0 {
                t.owner = owner;
            }
        };
        match msg {
            NIM_ADD | NIM_MODIFY => {
                if let Some(p) = pos {
                    apply(&mut v[p]);
                    Some(msg == NIM_ADD)
                } else if msg == NIM_ADD {
                    let mut t = TrayIcon {
                        id: NEXT_ID.fetch_add(1, Ordering::Relaxed),
                        owner,
                        uid,
                        guid,
                        callback: 0,
                        version: 0,
                        icon: None,
                        tip: String::new(),
                        hidden: false,
                    };
                    apply(&mut t);
                    ORDER.with(|o| {
                        let mut o = o.borrow_mut();
                        let n = o.len() as u64;
                        o.entry(order_key(&t)).or_insert(n);
                    });
                    v.push(t);
                    Some(true)
                } else {
                    None
                }
            }
            NIM_DELETE => {
                let p = pos?;
                v.remove(p);
                Some(false)
            }
            NIM_SETVERSION => {
                let p = pos?;
                v[p].version = version.unwrap_or(0);
                Some(false)
            }
            _ => None,
        }
    })
}

fn copy_icon(h: isize) -> Option<Rc<Icon>> {
    if h == 0 {
        return None;
    }
    unsafe {
        let c = CopyIcon(HICON(h as *mut _)).ok()?;
        let r = icons::from_hicon(c);
        let _ = DestroyIcon(c);
        r
    }
}

// ---- input to apps ---------------------------------------------------------

/// Send a mouse event to an icon's owner, the way Explorer does.
/// (x, y): screen position of the event.
pub fn send(id: u64, ev: Ev, x: i32, y: i32) {
    let Some(t) = ICONS.with(|i| i.borrow().iter().find(|t| t.id == id).cloned()) else { return };
    let owner = HWND(t.owner as *mut _);
    unsafe {
        if !IsWindow(Some(owner)).as_bool() {
            prune();
            changed();
            return;
        }
        if t.callback == 0 {
            return;
        }
        // Let the app take the foreground for its window or menu.
        let _ = AllowSetForegroundWindow(pid_of(owner));
        let v4 = t.version >= 4;
        let post = |m: u32| {
            let (w, l) = if v4 {
                (((y as u32 & 0xffff) << 16 | (x as u32 & 0xffff)) as usize, ((t.uid & 0xffff) << 16 | (m & 0xffff)) as isize)
            } else {
                (t.uid as usize, m as isize)
            };
            let _ = PostMessageW(Some(owner), t.callback, WPARAM(w), LPARAM(l));
        };
        match ev {
            Ev::LDown => post(WM_LBUTTONDOWN),
            Ev::LUp => {
                post(WM_LBUTTONUP);
                if v4 {
                    post(NIN_SELECT);
                }
            }
            Ev::LDbl => post(WM_LBUTTONDBLCLK),
            Ev::RClick => {
                post(WM_RBUTTONDOWN);
                post(WM_RBUTTONUP);
                if v4 {
                    post(WM_CONTEXTMENU);
                }
            }
            Ev::Move => post(WM_MOUSEMOVE),
            Ev::Activate => {
                post(WM_LBUTTONDOWN);
                post(WM_LBUTTONUP);
                if v4 {
                    post(NIN_SELECT);
                }
            }
        }
    }
}

pub fn tip_of(id: u64) -> Option<String> {
    ICONS.with(|i| i.borrow().iter().find(|t| t.id == id).map(|t| t.tip.clone())).filter(|s| !s.trim().is_empty())
}
