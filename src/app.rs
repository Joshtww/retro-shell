//! Shell state, windows, message handling. Drawing lives in draw.rs.
//!
//! Re-entrancy rule: Win32 calls that can synchronously re-enter our window
//! procedure (ShellExecute, SetWindowPos/ShowWindow/DestroyWindow on our windows,
//! SHAppBarMessage, TrackPopupMenu, SetForegroundWindow...) are never made while
//! the App is borrowed. Handlers return `Cmd`s that run after the borrow ends.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Mutex;
use std::time::Instant;

use windows::core::*;
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Dwm::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Shutdown::*;
use windows::Win32::System::SystemInformation::GetLocalTime;
use windows::Win32::UI::Accessibility::HWINEVENTHOOK;
use windows::Win32::UI::HiDpi::*;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::*;

use crate::appid;
use crate::gfx::{Canvas, R};
use crate::icons::{self, Icon};
use crate::monitors::{self, Mon};
use crate::programs::{self, DesktopItem, Program};
use crate::safety;
use crate::settings::{self, DeskSort, IconSize, Settings, ThemeKind, Wallpaper};
use crate::shellmenu;
use crate::{deskwatch, rename};
use crate::tasks::{self, Task};
use crate::tray;
use crate::update;
use crate::winkey;

pub const WM_APPBAR: u32 = WM_APP + 1;
pub const WM_PROGRAMS: u32 = WM_APP + 2;
pub const WM_REPAINT: u32 = WM_APP + 3;
pub const WM_EXIT_REQ: u32 = WM_APP + 4;
/// An update check or install finished (result in UPDATE_RESULT).
pub const WM_UPDATE: u32 = WM_APP + 30;

/// Where the desktop picture comes from.
pub enum WallSrc {
    Art(ThemeKind),
    /// File and a stamp that changes with it.
    Photo(String, u64),
    Solid(u32),
}

/// Where the update check / install stands (shown in Settings).
#[derive(Clone, Debug)]
pub enum UpdState {
    Idle,
    Checking,
    UpToDate,
    Available(update::Update),
    Installing,
    Failed(String),
}

enum UpdMsg {
    Checked(std::result::Result<Option<update::Update>, String>, bool),
    Applied(std::result::Result<std::path::PathBuf, String>),
}

static UPDATE_RESULT: std::sync::Mutex<Option<UpdMsg>> = std::sync::Mutex::new(None);
const WM_MOUSELEAVE: u32 = 0x02A3;
const HOTKEY_TOGGLE: i32 = 1;
const TIMER_CLOCK: usize = 1;
const TIMER_ICONS: usize = 2;
const TIMER_PLACE: usize = 3;
const TIMER_RELAYOUT: usize = 4;
/// Re-scan the desktop folder (after a context-menu command such as Delete).
const TIMER_DESK: usize = 9;
/// Tray slide animation frames.
const TIMER_TRAY: usize = 10;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Role {
    ClassicTaskbar,
    CalmDock,
    DuskTop,
    DuskDock,
    /// Aurora's thin top bar (its dock is the CalmDock role).
    AuroraTop,
    /// Daylight and Midnight: a full-width taskbar with centered icons (Windows 11 style).
    ElevenBar,
}

impl Role {
    /// (edge, thickness in logical px)
    fn spec(self) -> (u32, f32) {
        match self {
            Role::ClassicTaskbar => (ABE_BOTTOM, 40.0),
            Role::CalmDock => (ABE_BOTTOM, 104.0),
            Role::DuskTop => (ABE_TOP, 36.0),
            Role::DuskDock => (ABE_LEFT, 96.0),
            Role::AuroraTop => (ABE_TOP, 36.0),
            Role::ElevenBar => (ABE_BOTTOM, 48.0),
        }
    }
}

pub fn roles(t: ThemeKind) -> Vec<Role> {
    match t {
        ThemeKind::Classic => vec![Role::ClassicTaskbar],
        ThemeKind::Calm => vec![Role::CalmDock],
        ThemeKind::Dusk => vec![Role::DuskTop, Role::DuskDock],
        ThemeKind::Mist => vec![Role::CalmDock],
        ThemeKind::Aurora => vec![Role::AuroraTop, Role::CalmDock],
        ThemeKind::Daylight | ThemeKind::Midnight => vec![Role::ElevenBar],
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind {
    Controller,
    Desktop,
    Bar(Role),
    Launcher,
    Settings,
    Tip,
    Calendar,
}

#[derive(Clone, PartialEq, Debug)]
pub enum Hit {
    Start,
    Task(isize),
    /// A program pinned to Start.
    Pin(usize),
    /// A program pinned to the taskbar or dock.
    BarPin(usize),
    /// A page of Start's pinned apps (the dots under them).
    PinPage(usize),
    SettingsBtn,
    DeskIcon(usize),
    Background,
    Prog(usize),
    Recent(usize),
    Place(&'static str),
    AllPrograms,
    BackFromAll,
    Search,
    /// The Start menu's user picture (click: choose one).
    Avatar,
    ExitShell,
    CheckUpdates,
    InstallUpdate,
    /// Settings: open the releases page (copies that aren't installed).
    ReleasesPage,
    /// Start menu power button: Sleep / Restart / Shut down.
    Power,
    BackToWindows,
    LogOff,
    RunDialog,
    SetTheme(ThemeKind),
    SetScale(u32),
    SetIcon(IconSize),
    SetAccent(usize),
    Autostart(bool),
    Tray(u64),
    TrayMore,
    /// Arrow that slides the tray icons in and out.
    TrayToggle,
    /// Overflow button of the task area on a monitor.
    TaskMore(usize),
    /// Settings: desktop background choice (see WALL_CHOICES).
    SetWall(u32),
    /// The bar's clock (click: calendar).
    Clock,
    /// Calendar: previous / next month; back to today.
    CalPrev,
    CalNext,
    CalToday,
    /// The bar's network and speaker icons (click: Quick Settings).
    Quick,
    /// Quick Settings: Wi-Fi (or network) tile and its settings arrow.
    QNet,
    QNetMore,
    /// Bluetooth tile and its settings arrow.
    QBt,
    QBtMore,
    /// Speaker button (mute), volume slider, sound settings.
    QMute,
    QVol,
    QSound,
    /// The output device under the slider (click: list the outputs), back from the list, an output.
    QDevices,
    QDevBack,
    QDev(usize),
}

/// What the flyout window by the clock shows.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Flyout {
    Calendar,
    Quick,
}

/// Desktop icon grid of the primary monitor as last drawn (logical px).
#[derive(Clone, Copy, Default)]
pub struct DeskGrid {
    pub x0: f32,
    pub y0: f32,
    /// Column and row pitch.
    pub cw: f32,
    pub ch: f32,
    pub rows: usize,
    pub cols: usize,
}

impl DeskGrid {
    pub fn slot_at(&self, lx: f32, ly: f32) -> (usize, usize) {
        let c = ((lx - self.x0) / self.cw).floor().max(0.0) as usize;
        let r = ((ly - self.y0) / self.ch).floor().max(0.0) as usize;
        (c.min(self.cols.saturating_sub(1)), r.min(self.rows.saturating_sub(1)))
    }
    pub fn origin(&self, s: (usize, usize)) -> (f32, f32) {
        (self.x0 + s.0 as f32 * self.cw, self.y0 + s.1 as f32 * self.ch)
    }
}

/// A desktop icon being pressed / dragged.
/// Where Start's pinned apps are drawn (for dropping a dragged app among them).
#[derive(Clone, Copy, Default)]
pub struct PinGrid {
    pub x: f32,
    pub y: f32,
    pub cw: f32,
    pub ch: f32,
    pub gap: f32,
    pub cols: usize,
    pub rows: usize,
}

impl PinGrid {
    /// The pin index a drop at `at` (logical px) inserts before, given the first
    /// pin shown and how many there are; None outside the grid.
    pub fn slot(&self, at: (f32, f32), off: usize, n: usize) -> Option<usize> {
        let (row, col) = self.cell(at)?;
        let k = if self.cols == 1 { row + col } else { row * self.cols + col };
        Some((off + k).min(n))
    }

    /// The row and the gap (0..=cols; a list: 0 above the row, 1 below) a point is at.
    fn cell(&self, at: (f32, f32)) -> Option<(usize, usize)> {
        if self.cols == 0 || self.rows == 0 {
            return None;
        }
        let w = self.cols as f32 * (self.cw + self.gap);
        let h = self.rows as f32 * (self.ch + self.gap);
        if at.0 < self.x - 10.0 || at.0 > self.x + w + 10.0 || at.1 < self.y - 10.0 || at.1 > self.y + h + 10.0 {
            return None;
        }
        let row = (((at.1 - self.y) / (self.ch + self.gap)).floor().max(0.0) as usize).min(self.rows - 1);
        let col = if self.cols == 1 {
            (at.1 - self.y - row as f32 * (self.ch + self.gap) > self.ch / 2.0) as usize
        } else {
            (((at.0 - self.x) / (self.cw + self.gap)).round().max(0.0) as usize).min(self.cols)
        };
        Some((row, col))
    }

    /// Where to draw the insertion mark for a drop at `at`.
    pub fn mark(&self, at: (f32, f32)) -> Option<(f32, f32, f32, f32)> {
        let (row, col) = self.cell(at)?;
        if self.cols == 1 {
            let y = self.y + (row + col) as f32 * (self.ch + self.gap);
            Some((self.x + 4.0, y - 1.5, self.cw - 8.0, 3.0))
        } else {
            let x = self.x + col as f32 * (self.cw + self.gap) - self.gap / 2.0;
            Some((x - 1.5, self.y + row as f32 * (self.ch + self.gap) + 6.0, 3.0, self.ch - 12.0))
        }
    }
}

/// An app being dragged in Start: onto the pinned apps to pin or move it, or onto
/// the taskbar to pin it there.
pub struct PinDrag {
    pub prog: usize,
    /// Its place among the pins, when a pin is dragged.
    pub from: Option<usize>,
    pub start: (i32, i32),
    pub at: (f32, f32),
    pub active: bool,
}

pub struct Drag {
    pub idx: usize,
    /// Where the button went down (client px).
    pub start: (i32, i32),
    /// Cursor now (logical px).
    pub at: (f32, f32),
    /// Moved far enough to be a drag.
    pub active: bool,
}

pub struct Surf {
    pub hwnd: HWND,
    pub kind: Kind,
    pub cv: Option<Canvas>,
    pub hits: Vec<(R, Hit)>,
    pub hover: Option<Hit>,
    pub tracking: bool,
    /// Index into `App::mons` of the monitor this surface is on.
    pub mon: usize,
}

impl Surf {
    fn new(hwnd: HWND, kind: Kind, mon: usize) -> Surf {
        Surf { hwnd, kind, cv: None, hits: vec![], hover: None, tracking: false, mon }
    }
}

pub enum Cmd {
    /// Ask for a picture file for the desktop.
    ChooseWallpaper,
    /// Show / hide the calendar for the bar on this monitor.
    ToggleCalendar(usize),
    /// Show / hide Quick Settings (network, Bluetooth, volume) for the bar on this monitor.
    ToggleQuick(usize),
    HideCalendar,
    Launch(String, String),
    TaskClick(isize),
    TaskMenu(isize, i32, i32),
    /// (the last: from the Start button, with the system tools)
    ShellMenu(i32, i32, bool),
    ToggleLauncher,
    /// Pick a Start menu picture with a file dialog, then reopen Start.
    ChooseAvatar,
    /// Right-click on the picture: choose / use the account picture.
    AvatarMenu(i32, i32, HWND),
    HideLauncher,
    ShowSettings,
    Relayout,
    PlaceBars,
    ToggleShell,
    Exit,
    LogOff,
    /// The power menu at the cursor (Sleep, Restart, Shut down).
    PowerMenu,
    /// Look for an update (true: asked for in Settings, so report errors).
    CheckUpdates(bool),
    InstallUpdate,
    RedrawAll,
    /// New fullscreen state per monitor: hide/show that monitor's bars.
    Fullscreen(Vec<bool>),
    ResizeSettings(Option<(i32, i32)>),
    /// Our bars' space is not reserved: register them with Explorer again.
    ReRegisterBars,
    /// Explorer restarted: hide its new taskbar, re-register bars, re-gather tray icons.
    ExplorerRestarted,
    TrayEvent(u64, tray::Ev, i32, i32),
    TrayTip(Option<(String, RECT, bool, usize)>),
    TrayOverflow(i32, i32),
    /// Pin menu of program .0 at screen x/y, owned by window .3 (the launcher
    /// must own it, or it would lose activation and close).
    /// Program, screen point, owner, opened on the taskbar.
    PinMenu(usize, i32, i32, HWND, bool),
    /// Choose one of a pinned app's open windows.
    PickWindow(Vec<isize>, i32, i32),
    /// Desktop background menu (Explorer's New/Paste... plus ours) at screen x/y.
    DeskBgMenu(i32, i32),
    /// Open the rename box on desktop item .0.
    Rename(usize),
    /// Explorer's context menu of desktop item .0 at screen x/y.
    DeskMenu(usize, i32, i32),
    /// Delete a desktop item through Explorer (true: Shift held, skip the Recycle Bin).
    DeskDelete(usize, bool),
    /// Windows on monitor .0 that did not fit in its bar, as a menu.
    TaskOverflow(usize, i32, i32),
}

pub struct App {
    pub settings: Settings,
    pub scale: f32,
    pub dpi: u32,
    pub mons: Vec<Mon>,
    pub ctrl: HWND,
    pub desktops: Vec<HWND>,
    /// (window, role, monitor index)
    pub bars: Vec<(HWND, Role, usize)>,
    pub launcher: HWND,
    pub tip: HWND,
    pub calendar: HWND,
    /// The Windows desktop background (file, stamp) as last read.
    pub win_wall: (String, u64),
    /// The flyout by the clock is open (calendar or Quick Settings, see `flyout`).
    pub cal_visible: bool,
    pub flyout: Flyout,
    /// Network and radios as last read; speaker level, mute and device.
    pub sys: crate::sysctl::Status,
    pub vol: Option<(f32, bool, String)>,
    /// Dragging the volume slider.
    vol_drag: bool,
    /// Quick Settings is listing the sound outputs (them, the default's id, scroll).
    pub quick_devs: Option<(Vec<crate::sysctl::Output>, Option<String>, usize)>,
    /// The volume slider's track in the flyout (logical x, width).
    pub vol_track: std::cell::Cell<(f32, f32)>,
    cal_hidden_at: Instant,
    cal_mon: usize,
    /// Month the calendar shows (year, 1-12).
    pub cal_month: (i32, u32),
    /// Lines of the tooltip currently shown.
    pub tip_lines: Vec<String>,
    /// Monitor the launcher opens on (the one whose Start was clicked).
    pub launcher_mon: usize,
    pub settings_wnd: Option<HWND>,
    pub surfs: HashMap<isize, Surf>,
    pub shell_on: bool,
    pub tasks: Vec<Task>,
    pub task_icons: RefCell<HashMap<isize, Option<Rc<Icon>>>>,
    pub last_fg: isize,
    pub task_min: Vec<bool>,
    /// Monitor index of each entry of `tasks`.
    pub task_mon: Vec<usize>,
    /// Fullscreen state per monitor as last applied (empty = unknown).
    pub fs: Vec<bool>,
    /// Monitor whose bars are shown over its fullscreen window because Win
    /// opened the launcher there (like Windows); ends when the launcher hides.
    pub peek: Option<usize>,
    pub last_rereg: Instant,
    /// Explorer's taskbar window as last seen (0 = not yet), and a new one
    /// seen once but not yet acted on (Explorer restarted: explorer_watch).
    ex_tray: isize,
    ex_tray_new: isize,
    last_ex_restart: Option<Instant>,
    pub rereg_tries: u32,
    pub programs: Vec<Program>,
    pub pins: Vec<usize>,
    /// Apps pinned to the taskbar / dock (program indices).
    pub bar_pins: Vec<usize>,
    /// What the Windows taskbar has pinned (the taskbar's default set).
    pub win_bar_pins: Vec<String>,
    /// First pinned app Start shows (its pins scroll by pages or rows).
    pub pin_off: usize,
    /// How many pins Start shows at once, and how many make a row.
    pub pin_view: Cell<(usize, usize)>,
    pub pin_grid: Cell<PinGrid>,
    pub pin_drag: Option<PinDrag>,
    pub desk_items: Vec<DesktopItem>,
    pub desk_sel: Option<usize>,
    pub desk_grid: Cell<DeskGrid>,
    pub drag: Option<Drag>,
    /// When a background-menu command ran (New...): the one item it adds
    /// within a few seconds opens in the rename box, as in Explorer.
    pub rename_new: Option<Instant>,
    pub query: String,
    pub results: Vec<usize>,
    pub all_programs: bool,
    pub sel: usize,
    pub scroll: usize,
    pub list_rows: Cell<usize>,
    pub launcher_visible: bool,
    pub launcher_hidden_at: Instant,
    pub last_toggle: Instant,
    pub hooks: Vec<HWINEVENTHOOK>,
    pub registered: std::collections::HashSet<isize>,
    pub minute: u16,
    /// How many tray icons the primary bar could show (rest go to the overflow menu).
    pub tray_shown: Cell<usize>,
    /// How far the tray icons are slid out: 0 = hidden, 1 = shown (animated).
    pub tray_open: Cell<f32>,
    /// How many of a monitor's tasks its bar shows (rest go to the overflow menu).
    pub task_rest: RefCell<HashMap<usize, Vec<isize>>>,
    /// Whose window each task is, and what each pin starts (by target).
    win_ids: HashMap<isize, appid::WinId>,
    pin_ids: RefCell<HashMap<String, Rc<appid::ProgId>>>,
    pub user: String,
    /// Windows account picture, looked up once at start.
    pub account_pic: Option<String>,
    pub upd: UpdState,
    upd_checked: Option<Instant>,
    started: Instant,
}

thread_local! {
    static APP: RefCell<Option<App>> = const { RefCell::new(None) };
}

pub static PANIC_TEST: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
/// Scanned programs, and the apps pinned to the Windows taskbar.
static PROGRAMS: Mutex<Option<(Vec<Program>, Vec<String>)>> = Mutex::new(None);

fn with_app<T>(f: impl FnOnce(&mut App) -> T) -> Option<T> {
    APP.with(|a| match a.try_borrow_mut() {
        Ok(mut b) => b.as_mut().map(f),
        Err(_) => None,
    })
}

fn hw(h: isize) -> HWND {
    HWND(h as *mut _)
}
fn key(h: HWND) -> isize {
    h.0 as isize
}

fn loword(v: isize) -> i32 {
    (v & 0xffff) as i16 as i32
}
fn hiword(v: isize) -> i32 {
    ((v >> 16) & 0xffff) as i16 as i32
}

// ---------------------------------------------------------------------------
// window creation

fn register_class(name: PCWSTR, dbl: bool) {
    unsafe {
        let hinst = GetModuleHandleW(None).unwrap_or_default();
        let wc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            style: if dbl { CS_DBLCLKS } else { WNDCLASS_STYLES(0) },
            lpfnWndProc: Some(wndproc),
            hInstance: hinst.into(),
            hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
            lpszClassName: name,
            ..Default::default()
        };
        RegisterClassExW(&wc);
    }
}

fn create(class: PCWSTR, title: PCWSTR, ex: WINDOW_EX_STYLE, style: WINDOW_STYLE, r: (i32, i32, i32, i32)) -> HWND {
    unsafe {
        let hinst = GetModuleHandleW(None).unwrap_or_default();
        CreateWindowExW(ex, class, title, style, r.0, r.1, r.2, r.3, None, None, Some(hinst.into()), None)
            .unwrap_or_default()
    }
}

fn round_corners(h: HWND) {
    unsafe {
        let pref = DWMWCP_ROUND;
        let _ = DwmSetWindowAttribute(
            h,
            DWMWA_WINDOW_CORNER_PREFERENCE,
            &pref as *const _ as *const _,
            std::mem::size_of_val(&pref) as u32,
        );
    }
}

// ---------------------------------------------------------------------------
// appbar helpers (always called outside the App borrow)

fn appbar_new(h: HWND) {
    unsafe {
        let mut abd = APPBARDATA {
            cbSize: std::mem::size_of::<APPBARDATA>() as u32,
            hWnd: h,
            uCallbackMessage: WM_APPBAR,
            ..Default::default()
        };
        let r = tray::explorer_first(|| SHAppBarMessage(ABM_NEW, &mut abd));
        safety::log(&format!("appbar: ABM_NEW {:x} -> {r}", h.0 as usize));
    }
}

fn appbar_remove(h: HWND) {
    unsafe {
        let mut abd = APPBARDATA {
            cbSize: std::mem::size_of::<APPBARDATA>() as u32,
            hWnd: h,
            ..Default::default()
        };
        let r = tray::explorer_first(|| SHAppBarMessage(ABM_REMOVE, &mut abd));
        safety::log(&format!("appbar: ABM_REMOVE {:x} -> {r}", h.0 as usize));
    }
}

fn appbar_place(h: HWND, edge: u32, px: i32, mon: RECT, force: bool) {
    unsafe {
        let mut abd = APPBARDATA {
            cbSize: std::mem::size_of::<APPBARDATA>() as u32,
            hWnd: h,
            uEdge: edge,
            rc: mon,
            ..Default::default()
        };
        let fix = |rc: &mut RECT| match edge {
            ABE_BOTTOM => rc.top = rc.bottom - px,
            ABE_TOP => rc.bottom = rc.top + px,
            ABE_LEFT => rc.right = rc.left + px,
            _ => rc.left = rc.right - px,
        };
        fix(&mut abd.rc);
        tray::explorer_first(|| SHAppBarMessage(ABM_QUERYPOS, &mut abd));
        fix(&mut abd.rc);
        let mut cur = RECT::default();
        let _ = GetWindowRect(h, &mut cur);
        if cur == abd.rc && !force {
            return; // already there: no SETPOS, so no notification ping-pong
        }
        tray::explorer_first(|| SHAppBarMessage(ABM_SETPOS, &mut abd));
        let rc = abd.rc;
        let _ = SetWindowPos(
            h,
            Some(HWND_TOPMOST),
            rc.left,
            rc.top,
            rc.right - rc.left,
            rc.bottom - rc.top,
            SWP_NOACTIVATE,
        );
    }
}

/// Is there a strip between the work area's edge and `bar` that nothing uses
/// (only the desktop shows there)? Then Explorer kept a stale, bigger reservation.
unsafe fn stale_strip(bar: HWND, edge: u32, work: RECT) -> bool {
    let mut b = RECT::default();
    if !IsWindowVisible(bar).as_bool() || GetWindowRect(bar, &mut b).is_err() {
        return false;
    }
    let (gap, pt) = match edge {
        ABE_BOTTOM => (b.top - work.bottom, POINT { x: (b.left + b.right) / 2, y: (work.bottom + b.top) / 2 }),
        ABE_TOP => (work.top - b.bottom, POINT { x: (b.left + b.right) / 2, y: (b.bottom + work.top) / 2 }),
        ABE_LEFT => (work.left - b.right, POINT { x: (b.right + work.left) / 2, y: (b.top + b.bottom) / 2 }),
        _ => (b.left - work.right, POINT { x: (work.right + b.left) / 2, y: (b.top + b.bottom) / 2 }),
    };
    if gap <= 3 {
        return false;
    }
    let root = GetAncestor(WindowFromPoint(pt), GA_ROOT);
    let mut cls = [0u16; 64];
    let n = GetClassNameW(root, &mut cls) as usize;
    let cls = String::from_utf16_lossy(&cls[..n]);
    // another app's appbar (or anything else) in the strip: leave it alone
    matches!(cls.as_str(), "RetroShellDesktop" | "Progman" | "WorkerW" | "")
}

/// Put our desktop windows back right above Progman when they are not there.
fn place_desktops(desktops: &[HWND]) {
    for d in desktops {
        unsafe {
            if just_above_progman(*d) {
                continue;
            }
            let _ = SetWindowPos(*d, Some(desktop_insert_after(*d)), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE);
        }
    }
}

/// Is Progman the next window below `d` (ignoring WorkerW and our desktops)?
unsafe fn just_above_progman(d: HWND) -> bool {
    let mut h = GetWindow(d, GW_HWNDNEXT).unwrap_or_default();
    for _ in 0..16 {
        if h.is_invalid() {
            return false;
        }
        let mut cls = [0u16; 32];
        let n = GetClassNameW(h, &mut cls);
        match String::from_utf16_lossy(&cls[..n as usize]).as_str() {
            "Progman" => return true,
            "WorkerW" | "RetroShellDesktop" => h = GetWindow(h, GW_HWNDNEXT).unwrap_or_default(),
            _ => return false,
        }
    }
    false
}

/// Our desktop window sits directly above Explorer's desktop (Progman).
fn desktop_insert_after(me: HWND) -> HWND {
    unsafe {
        let Ok(progman) = FindWindowW(w!("Progman"), PCWSTR::null()) else { return HWND_BOTTOM };
        let mut prev = GetWindow(progman, GW_HWNDPREV).unwrap_or_default();
        for _ in 0..64 {
            if prev.is_invalid() {
                return HWND_TOP;
            }
            let mut cls = [0u16; 32];
            let n = GetClassNameW(prev, &mut cls);
            let c = String::from_utf16_lossy(&cls[..n as usize]);
            if prev == me || c == "WorkerW" || c == "RetroShellDesktop" {
                prev = GetWindow(prev, GW_HWNDPREV).unwrap_or_default();
                continue;
            }
            break;
        }
        if prev.is_invalid() {
            return HWND_TOP;
        }
        let ex = GetWindowLongPtrW(prev, GWL_EXSTYLE) as u32;
        if ex & WS_EX_TOPMOST.0 != 0 {
            return HWND_NOTOPMOST;
        }
        prev
    }
}

// ---------------------------------------------------------------------------

pub fn run() -> i32 {
    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    }
    register_class(w!("RetroShellCtrl"), false);
    register_class(w!("RetroShellDesktop"), true);
    register_class(w!("RetroShellBar"), true);
    register_class(w!("RetroShellLauncher"), false);
    register_class(w!("RetroShellTip"), false);
    register_class(w!("RetroShellCalendar"), false);
    register_class(w!("RetroShellSettings"), false);

    let settings = Settings::load();
    let tray_collapsed = settings.tray_collapsed;
    let desk_sort = settings.desk_sort;
    let mons = monitors::enumerate();
    let dpi = mons[0].dpi;
    let scale = settings.effective_scale(dpi);

    let ctrl = create(w!("RetroShellCtrl"), w!("Retro Shell"), WS_EX_TOOLWINDOW, WS_POPUP, (0, 0, 0, 0));
    let launcher = create(
        w!("RetroShellLauncher"),
        w!("Retro Shell Launcher"),
        WS_EX_TOOLWINDOW | WS_EX_TOPMOST,
        WS_POPUP,
        (0, 0, 100, 100),
    );
    round_corners(launcher);
    let tip = create(
        w!("RetroShellTip"),
        w!("Retro Shell Tooltip"),
        WS_EX_TOOLWINDOW | WS_EX_TOPMOST | WS_EX_NOACTIVATE | WS_EX_TRANSPARENT,
        WS_POPUP,
        (0, 0, 10, 10),
    );
    let calendar = create(
        w!("RetroShellCalendar"),
        w!("Retro Shell Calendar"),
        WS_EX_TOOLWINDOW | WS_EX_TOPMOST,
        WS_POPUP,
        (0, 0, 100, 100),
    );
    round_corners(calendar);
    tasks::NOTIFY_HWND.store(key(ctrl), std::sync::atomic::Ordering::Relaxed);
    icons::NOTIFY.store(key(ctrl), std::sync::atomic::Ordering::Relaxed);

    let mut surfs = HashMap::new();
    for (h, k) in [(ctrl, Kind::Controller), (launcher, Kind::Launcher), (tip, Kind::Tip), (calendar, Kind::Calendar)] {
        surfs.insert(key(h), Surf::new(h, k, 0));
    }

    let st = unsafe { GetLocalTime() };
    let app = App {
        settings,
        scale,
        dpi,
        mons,
        ctrl,
        desktops: vec![],
        bars: vec![],
        launcher,
        launcher_mon: 0,
        tip,
        tip_lines: vec![],
        calendar,
        win_wall: programs::windows_wallpaper(),
        cal_visible: false,
        flyout: Flyout::Calendar,
        sys: Default::default(),
        vol: crate::sysctl::volume(),
        vol_drag: false,
        quick_devs: None,
        vol_track: std::cell::Cell::new((0.0, 1.0)),
        cal_hidden_at: Instant::now(),
        cal_mon: 0,
        cal_month: (st.wYear as i32, st.wMonth as u32),
        settings_wnd: None,
        surfs,
        shell_on: false,
        tasks: vec![],
        task_icons: RefCell::new(HashMap::new()),
        last_fg: 0,
        task_min: vec![],
        task_mon: vec![],
        fs: vec![],
        peek: None,
        last_rereg: Instant::now() - std::time::Duration::from_secs(60),
        ex_tray: 0,
        ex_tray_new: 0,
        last_ex_restart: None,
        rereg_tries: 0,
        programs: vec![],
        pins: vec![],
        bar_pins: vec![],
        win_bar_pins: vec![],
        pin_off: 0,
        pin_view: Cell::new((8, 4)),
        pin_grid: Cell::new(PinGrid::default()),
        pin_drag: None,
        desk_items: programs::desktop_items(desk_sort),
        desk_sel: None,
        desk_grid: Cell::new(DeskGrid::default()),
        drag: None,
        rename_new: None,
        query: String::new(),
        results: vec![],
        all_programs: false,
        sel: 0,
        scroll: 0,
        list_rows: Cell::new(10),
        launcher_visible: false,
        launcher_hidden_at: Instant::now(),
        last_toggle: Instant::now() - std::time::Duration::from_secs(5),
        hooks: tasks::install_hooks(),
        registered: Default::default(),
        minute: st.wMinute,
        tray_shown: Cell::new(0),
        tray_open: Cell::new(if tray_collapsed { 0.0 } else { 1.0 }),
        task_rest: RefCell::new(HashMap::new()),
        win_ids: HashMap::new(),
        pin_ids: RefCell::new(HashMap::new()),
        user: std::env::var("USERNAME").unwrap_or_else(|_| "User".into()),
        account_pic: programs::account_picture(),
        upd: UpdState::Idle,
        upd_checked: None,
        started: Instant::now(),
    };
    APP.with(|a| *a.borrow_mut() = Some(app));
    crate::sysctl::refresh(key(ctrl));

    // Program scan in the background.
    {
        let ctrl_i = key(ctrl);
        std::thread::spawn(move || {
            unsafe {
                let _ = windows::Win32::System::Com::CoInitializeEx(None, windows::Win32::System::Com::COINIT_MULTITHREADED);
            }
            let p = programs::scan();
            let win = programs::windows_taskbar_pins(&p);
            safety::log(&format!("programs scanned: {}, {} pinned to the Windows taskbar", p.len(), win.len()));
            *PROGRAMS.lock().unwrap() = Some((p, win));
            unsafe {
                let _ = PostMessageW(Some(hw(ctrl_i)), WM_PROGRAMS, WPARAM(0), LPARAM(0));
            }
        });
    }

    unsafe {
        if RegisterHotKey(Some(ctrl), HOTKEY_TOGGLE, MOD_CONTROL | MOD_WIN | MOD_NOREPEAT, 'T' as u32).is_err() {
            safety::log("RegisterHotKey Ctrl+Win+T failed");
        }
        SetTimer(Some(ctrl), TIMER_CLOCK, 1000, None);
    }

    winkey::start(ctrl);
    deskwatch::start(ctrl);
    run_cmds(vec![Cmd::Relayout, Cmd::ToggleShell]);
    with_app(|a| a.refresh_tasks());

    let mut msg = MSG::default();
    unsafe {
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            if std::env::var_os("RS_TRACE").is_some() {
                safety::log(&format!("loop 0x{:x} hwnd={:x}", msg.message, msg.hwnd.0 as usize));
            }
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
            if std::env::var_os("RS_TRACE").is_some() {
                safety::log("loop done");
            }
        }
    }
    shutdown();
    // Release windows, render targets and COM objects now, while COM and the
    // DLLs are alive, not from thread-local destructors during process exit.
    let wins = with_app(|a| a.surfs.keys().copied().collect::<Vec<_>>()).unwrap_or_default();
    for h in wins {
        unsafe {
            let _ = DestroyWindow(hw(h));
        }
    }
    drop(APP.with(|a| a.borrow_mut().take()));
    crate::gfx::release();
    safety::log("exit: app state released");
    0
}

/// Leave shell mode and tear down (normal exit path).
fn shutdown() {
    let (bars, hooks) = with_app(|a| {
        (a.bars.iter().map(|b| b.0).collect::<Vec<_>>(), std::mem::take(&mut a.hooks))
    })
    .unwrap_or_default();
    tasks::remove_hooks(&hooks);
    for b in bars {
        unregister_bar(b);
    }
    winkey::set_active(false);
    winkey::stop();
    deskwatch::stop();
    rename::finish(false);
    tray::stop();
    safety::restore_taskbar();
    safety::log("normal exit: taskbar restored");
}

// ---------------------------------------------------------------------------
// command execution (outside the borrow)

fn run_cmds(cmds: Vec<Cmd>) {
    for c in cmds {
        run_cmd(c);
    }
}

fn redraw_all() {
    let hs = with_app(|a| a.surfs.keys().copied().collect::<Vec<_>>()).unwrap_or_default();
    for h in hs {
        unsafe {
            let _ = InvalidateRect(Some(hw(h)), None, false);
        }
    }
}

fn run_cmd(c: Cmd) {
    match c {
        Cmd::RedrawAll => redraw_all(),
        Cmd::ChooseWallpaper => choose_wallpaper(),
        Cmd::ToggleCalendar(mon) => toggle_flyout(mon, Flyout::Calendar),
        Cmd::ToggleQuick(mon) => toggle_flyout(mon, Flyout::Quick),
        Cmd::HideCalendar => {
            let h = with_app(|a| {
                let was = a.cal_visible;
                a.cal_visible = false;
                if was {
                    a.cal_hidden_at = Instant::now();
                }
                (a.calendar, was)
            });
            if let Some((h, true)) = h {
                unsafe {
                    let _ = ShowWindow(h, SW_HIDE);
                }
                redraw_bars();
            }
        }
        Cmd::Launch(target, name) => {
            run_cmd(Cmd::HideLauncher);
            let ok = programs::launch(&target);
            safety::log(&format!("launch {target} -> {ok}"));
            if ok {
                with_app(|a| {
                    a.settings.push_recent(&target, &name);
                    a.settings.save();
                });
            }
        }
        Cmd::TaskClick(h) => {
            let fg = with_app(|a| a.last_fg).unwrap_or(0);
            tasks::click(h, fg);
            with_app(|a| a.refresh_tasks());
        }
        Cmd::TaskMenu(h, x, y) => task_menu(h, x, y),
        Cmd::ShellMenu(x, y, start) => shell_menu(x, y, start),
        Cmd::ToggleLauncher => {
            let Some((vis, recently, bounce, moved)) = with_app(|a| {
                let bounce = a.last_toggle.elapsed().as_millis() < 350;
                if !bounce {
                    a.last_toggle = Instant::now();
                }
                let moved = a.surfs.get(&key(a.launcher)).is_some_and(|s| s.mon != a.launcher_mon);
                (a.launcher_visible, a.launcher_hidden_at.elapsed().as_millis() < 250 && !moved, bounce, moved)
            }) else {
                return;
            };
            if bounce {
                return;
            }
            if vis && moved {
                show_launcher();
            } else if vis {
                run_cmd(Cmd::HideLauncher);
            } else if !recently {
                show_launcher();
            }
        }
        Cmd::HideLauncher => {
            let h = with_app(|a| {
                let was = a.launcher_visible;
                a.launcher_visible = false;
                if was {
                    a.launcher_hidden_at = Instant::now();
                }
                (a.launcher, was, a.peek.take().is_some())
            });
            if let Some((h, was, peeked)) = h {
                if was {
                    unsafe {
                        let _ = ShowWindow(h, SW_HIDE);
                    }
                    redraw_bars();
                }
                if peeked {
                    // back to the game: hide its bars again (or keep them if the
                    // user switched to another app from the taskbar)
                    recheck_fullscreen();
                }
            }
        }
        Cmd::ShowSettings => show_settings(),
        Cmd::ResizeSettings(at) => resize_settings(at),
        // Explorer does not give space back to a bar window it saw removed:
        // re-registering means fresh bar windows (relayout).
        Cmd::ReRegisterBars => relayout(),
        Cmd::ExplorerRestarted => {
            // TaskbarCreated and explorer_watch can both report one restart
            let (on, recent) = with_app(|a| {
                let recent = a.last_ex_restart.is_some_and(|t| t.elapsed().as_secs() < 5);
                if a.shell_on && !recent {
                    a.last_ex_restart = Some(Instant::now());
                    a.ex_tray = tray::explorer_tray().map(|h| h.0 as isize).unwrap_or(0);
                    a.ex_tray_new = 0;
                    a.rereg_tries = 0;
                }
                (a.shell_on, recent)
            })
            .unwrap_or((false, true));
            if on && !recent {
                safety::hide_taskbar();
                relayout();
                tray::ensure_first();
                tray::broadcast(true);
            }
        }
        Cmd::TrayEvent(id, ev, x, y) => {
            hide_tip();
            tray::send(id, ev, x, y);
        }
        Cmd::TrayTip(Some((text, r, below, mon))) => show_tip(&text, r, below, mon),
        Cmd::TrayTip(None) => hide_tip(),
        Cmd::TrayOverflow(x, y) => tray_overflow(x, y),
        Cmd::TaskOverflow(m, x, y) => task_overflow(m, x, y),
        Cmd::PinMenu(p, x, y, owner, bar) => pin_menu(p, x, y, owner, bar),
        Cmd::PickWindow(w, x, y) => pick_window(&w, x, y),
        Cmd::ChooseAvatar => choose_avatar(),
        Cmd::AvatarMenu(x, y, owner) => {
            let custom = with_app(|a| a.settings.avatar.is_some()).unwrap_or(false);
            let mut items: Vec<(u32, &str)> = vec![(1, "Choose a picture…")];
            if custom {
                items.push((2, "Use my Windows account picture"));
            }
            match popup_on(owner, &items, x, y) {
                1 => choose_avatar(),
                2 => {
                    with_app(|a| {
                        a.settings.avatar = None;
                        a.settings.save();
                    });
                    redraw_all();
                }
                _ => {}
            }
        }
        Cmd::DeskMenu(i, x, y) => {
            let Some((ctrl, name)) = with_app(|a| (a.ctrl, a.desk_items.get(i).map(|d| d.icon_src.clone()))) else { return };
            let Some(name) = name else { return };
            if let Some(verb) = shellmenu::show(ctrl, &name, x, y) {
                safety::log(&format!("desktop menu: '{verb}' on {name}"));
                if verb.eq_ignore_ascii_case("rename") {
                    run_cmd(Cmd::Rename(i));
                }
                // other changes (Delete, Cut...) arrive through deskwatch
            }
        }
        Cmd::DeskBgMenu(x, y) => {
            let Some(ctrl) = with_app(|a| a.ctrl) else { return };
            let dir = programs::known_folder(&FOLDERID_Desktop).map(|p| p.to_string_lossy().into_owned()).unwrap_or_default();
            let Some(top) = with_app(|a| desk_top_items(&a.settings)) else { return };
            match shellmenu::show_background(ctrl, x, y, &top, DESK_ITEMS, &dir) {
                shellmenu::BgPick::Ours(id) => shell_action(id),
                shellmenu::BgPick::Shell(verb) => {
                    safety::log(&format!("desktop background menu: '{verb}'"));
                    with_app(|a| a.rename_new = Some(Instant::now()));
                }
                shellmenu::BgPick::None => {}
            }
        }
        Cmd::DeskDelete(i, shift) => {
            let Some((ctrl, name)) = with_app(|a| (a.ctrl, a.desk_items.get(i).map(|d| d.icon_src.clone()))) else { return };
            let Some(name) = name else { return };
            let ok = shellmenu::run_verb(ctrl, &name, "delete", shift);
            safety::log(&format!("desktop: delete{} {name} -> {ok}", if shift { " (shift)" } else { "" }));
            // the item's removal arrives through deskwatch
        }
        Cmd::Rename(i) => {
            match with_app(|a| a.rename_target(i)) {
                Some(Some((rect, path, shown, ext, scale))) => rename::begin(rect, &path, &shown, &ext, scale),
                _ => safety::log(&format!("rename: item {i} is not a file")),
            }
        }
        Cmd::Relayout => relayout(),
        Cmd::PlaceBars => place_bars(),
        Cmd::ToggleShell => toggle_shell(),
        Cmd::Exit => unsafe {
            run_cmd(Cmd::HideLauncher);
            PostQuitMessage(0);
        },
        Cmd::LogOff => unsafe {
            let r = MessageBoxW(
                None,
                w!("Sign out of Windows now?"),
                w!("Retro Shell"),
                MB_YESNO | MB_ICONQUESTION | MB_TOPMOST,
            );
            if r == IDYES {
                safety::restore_taskbar();
                let _ = ExitWindowsEx(EWX_LOGOFF, SHUTDOWN_REASON(0));
            }
        },
        Cmd::PowerMenu => power_menu(),
        Cmd::CheckUpdates(manual) => {
            let Some(ctrl) = with_app(|a| {
                a.upd_checked = Some(Instant::now());
                if manual {
                    a.upd = UpdState::Checking;
                }
                a.ctrl
            }) else {
                return;
            };
            redraw_all();
            let h = ctrl.0 as isize;
            std::thread::spawn(move || {
                let r = update::check();
                *UPDATE_RESULT.lock().unwrap() = Some(UpdMsg::Checked(r, manual));
                unsafe {
                    let _ = PostMessageW(Some(HWND(h as *mut _)), WM_UPDATE, WPARAM(0), LPARAM(0));
                }
            });
        }
        Cmd::InstallUpdate => {
            let Some((ctrl, u)) = with_app(|a| {
                let u = match &a.upd {
                    UpdState::Available(u) => Some(u.clone()),
                    _ => None,
                };
                if u.is_some() {
                    a.upd = UpdState::Installing;
                }
                (a.ctrl, u)
            }) else {
                return;
            };
            let Some(u) = u else { return };
            redraw_all();
            let h = ctrl.0 as isize;
            std::thread::spawn(move || {
                let r = update::download_and_apply(&u);
                *UPDATE_RESULT.lock().unwrap() = Some(UpdMsg::Applied(r));
                unsafe {
                    let _ = PostMessageW(Some(HWND(h as *mut _)), WM_UPDATE, WPARAM(0), LPARAM(0));
                }
            });
        }
        Cmd::Fullscreen(fs) => apply_fullscreen(&fs),
    }
}

/// Start menu power button. The launcher owns the menu, so it stays open
/// while the menu is up; picking an entry closes it first.
fn power_menu() {
    let Some(owner) = with_app(|a| a.launcher) else { return };
    let mut pt = POINT::default();
    unsafe {
        let _ = GetCursorPos(&mut pt);
    }
    let pick = popup_on(owner, &[(1, "Sleep"), (2, "Restart"), (3, "Shut down")], pt.x, pt.y);
    if pick == 0 {
        return;
    }
    run_cmd(Cmd::HideLauncher);
    safety::log(&format!("power menu: {}", ["", "sleep", "restart", "shut down"][pick as usize]));
    unsafe {
        if pick == 1 {
            // sleep (not hibernate), wake events allowed
            let _ = windows::Win32::System::Power::SetSuspendState(false, false, false);
            return;
        }
        if !shutdown_privilege() {
            let _ = MessageBoxW(None, w!("Windows did not allow Retro Shell to shut down or restart."), w!("Retro Shell"), MB_OK | MB_ICONWARNING);
            return;
        }
        // our bars go away cleanly through WM_ENDSESSION; restore first anyway
        safety::restore_taskbar();
        let how = if pick == 2 { EWX_REBOOT } else { EWX_SHUTDOWN | EWX_POWEROFF };
        let reason = SHUTDOWN_REASON(0x0004_0000 | 0x8000_0000); // planned, other
        let _ = ExitWindowsEx(how, reason);
    }
}

/// Enable SeShutdownPrivilege for this process (needed by ExitWindowsEx).
unsafe fn shutdown_privilege() -> bool {
    use windows::Win32::Foundation::{CloseHandle, HANDLE, LUID};
    use windows::Win32::Security::{
        AdjustTokenPrivileges, LookupPrivilegeValueW, LUID_AND_ATTRIBUTES, SE_PRIVILEGE_ENABLED, TOKEN_ADJUST_PRIVILEGES,
        TOKEN_PRIVILEGES, TOKEN_QUERY,
    };
    use windows::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};
    let mut tok = HANDLE::default();
    if OpenProcessToken(GetCurrentProcess(), TOKEN_ADJUST_PRIVILEGES | TOKEN_QUERY, &mut tok).is_err() {
        return false;
    }
    let mut luid = LUID::default();
    let ok = LookupPrivilegeValueW(None, w!("SeShutdownPrivilege"), &mut luid).is_ok() && {
        let tp = TOKEN_PRIVILEGES {
            PrivilegeCount: 1,
            Privileges: [LUID_AND_ATTRIBUTES { Luid: luid, Attributes: SE_PRIVILEGE_ENABLED }],
        };
        AdjustTokenPrivileges(tok, false, Some(&tp), 0, None, None).is_ok()
            && windows::Win32::Foundation::GetLastError() == windows::Win32::Foundation::ERROR_SUCCESS
    };
    let _ = CloseHandle(tok);
    ok
}

fn redraw_bars() {
    let hs = with_app(|a| a.bars.iter().map(|b| b.0).collect::<Vec<_>>()).unwrap_or_default();
    for h in hs {
        unsafe {
            let _ = InvalidateRect(Some(h), None, false);
        }
    }
}

fn relayout() {
    // 1. re-read the monitors, detach old bars (desktops are reused by index)
    let Some((old, old_desks, new_roles, mons, shell_on)) = with_app(|a| {
        a.mons = monitors::enumerate();
        a.dpi = a.mons[0].dpi;
        a.scale = a.settings.effective_scale(a.dpi);
        if a.launcher_mon >= a.mons.len() {
            a.launcher_mon = 0;
        }
        let old: Vec<HWND> = a.bars.drain(..).map(|b| b.0).collect();
        for h in &old {
            a.surfs.remove(&key(*h));
        }
        let desks = std::mem::take(&mut a.desktops);
        for h in &desks {
            a.surfs.remove(&key(*h));
        }
        for s in a.surfs.values_mut() {
            s.cv = None; // fonts/scale may change
            s.hits.clear();
        }
        (old, desks, roles(a.settings.theme), a.mons.clone(), a.shell_on)
    }) else {
        return;
    };
    safety::log(&format!(
        "layout: {} monitor(s) {}",
        mons.len(),
        mons.iter()
            .map(|m| format!("[{},{} {}x{} dpi {}{}]", m.rect.left, m.rect.top, m.size().0, m.size().1, m.dpi, if m.primary { " primary" } else { "" }))
            .collect::<Vec<_>>()
            .join(" ")
    ));
    run_cmd(Cmd::HideLauncher);
    for h in old {
        unregister_bar(h);
        unsafe {
            let _ = DestroyWindow(h);
        }
    }
    // 2. one desktop per monitor (reuse existing windows), all bars per monitor
    let mut desks = Vec::new();
    let mut fresh_desks = Vec::new();
    for (i, m) in mons.iter().enumerate() {
        let (w, h) = m.size();
        let d = match old_desks.get(i) {
            Some(d) => *d,
            None => {
                let d = create(
                    w!("RetroShellDesktop"),
                    w!("Retro Shell Desktop"),
                    WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
                    WS_POPUP,
                    (m.rect.left, m.rect.top, w, h),
                );
                fresh_desks.push(d);
                d
            }
        };
        unsafe {
            let _ = SetWindowPos(d, Some(desktop_insert_after(d)), m.rect.left, m.rect.top, w, h, SWP_NOACTIVATE);
        }
        desks.push(d);
    }
    for d in old_desks.iter().skip(mons.len()) {
        unsafe {
            let _ = DestroyWindow(*d);
        }
    }
    let mut created = Vec::new();
    for i in 0..mons.len() {
        for r in &new_roles {
            let h = create(
                w!("RetroShellBar"),
                w!("Retro Shell Bar"),
                WS_EX_TOOLWINDOW | WS_EX_TOPMOST | WS_EX_NOACTIVATE,
                WS_POPUP,
                (mons[i].rect.left, mons[i].rect.top, 10, 10),
            );
            created.push((h, *r, i));
        }
    }
    with_app(|a| {
        for (i, d) in desks.iter().enumerate() {
            a.surfs.insert(key(*d), Surf::new(*d, Kind::Desktop, i));
        }
        a.desktops = desks.clone();
        for (h, r, i) in &created {
            a.bars.push((*h, *r, *i));
            a.surfs.insert(key(*h), Surf::new(*h, Kind::Bar(*r), *i));
        }
    });
    run_cmd(Cmd::ResizeSettings(None));
    if shell_on {
        for d in &fresh_desks {
            unsafe {
                let _ = ShowWindow(*d, SW_SHOWNA);
            }
        }
        place_bars();
        for (h, _, _) in &created {
            unsafe {
                let _ = ShowWindow(*h, SW_SHOWNA);
            }
        }
    }
    redraw_all();
    recheck_fullscreen();
}

/// Register (once) and position our appbars. Never call this from inside an
/// appbar notification: ABN_POSCHANGED is deferred through TIMER_PLACE, because
/// calling SHAppBarMessage re-entrantly deadlocks with Explorer.
fn place_bars() {
    let Some((bars, on, newly)) = with_app(|a| {
        // Only while the shell is on: marking bars registered while it is off
        // (a deferred TIMER_PLACE) would skip their ABM_NEW later.
        let newly: Vec<HWND> = if a.shell_on {
            a.bars.iter().map(|b| b.0).filter(|h| !a.registered.contains(&key(*h))).collect()
        } else {
            vec![]
        };
        for h in &newly {
            a.registered.insert(key(*h));
        }
        let bars: Vec<(HWND, Role, RECT, f32)> = a
            .bars
            .iter()
            .filter_map(|(h, r, m)| a.mons.get(*m).map(|mon| (*h, *r, mon.rect, a.mon_scale(*m))))
            .collect();
        (bars, a.shell_on, newly)
    }) else {
        return;
    };
    if !on {
        return;
    }
    for (h, r, rect, scale) in bars {
        let (edge, th) = r.spec();
        let fresh = newly.contains(&h);
        if fresh {
            appbar_new(h);
        }
        appbar_place(h, edge, (th * scale).round() as i32, rect, fresh);
    }
}

fn unregister_bar(h: HWND) {
    let was = with_app(|a| a.registered.remove(&key(h))).unwrap_or(false);
    if was {
        appbar_remove(h);
    }
}

fn toggle_shell() {
    let Some((on, bars, desktops)) = with_app(|a| (a.shell_on, a.bars.clone(), a.desktops.clone())) else { return };
    if on {
        run_cmd(Cmd::HideLauncher);
        unsafe {
            for (b, _, _) in &bars {
                let _ = ShowWindow(*b, SW_HIDE);
                unregister_bar(*b);
            }
            for d in &desktops {
                let _ = ShowWindow(*d, SW_HIDE);
            }
        }
        winkey::set_active(false);
        tray::stop();
        safety::restore_taskbar();
        with_app(|a| {
            a.shell_on = false;
            a.fs.clear();
        });
        safety::log("shell OFF (normal Windows)");
    } else {
        safety::hide_taskbar();
        with_app(|a| a.shell_on = true);
        if let Some(ctrl) = with_app(|a| a.ctrl) {
            tray::start(ctrl);
        }
        winkey::set_active(true);
        unsafe {
            for d in &desktops {
                let _ = SetWindowPos(*d, Some(desktop_insert_after(*d)), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE);
                let _ = ShowWindow(*d, SW_SHOWNA);
            }
        }
        // Fresh bar windows on every turn-on: re-registering the old ones
        // sometimes left no reserved space. check_reservation() covers the rest.
        relayout();
        safety::log("shell ON");
    }
    redraw_all();
    recheck_fullscreen();
}

pub fn launcher_size(t: ThemeKind) -> (f32, f32) {
    match t {
        ThemeKind::Classic => (420.0, 470.0),
        ThemeKind::Calm => (500.0, 548.0),
        ThemeKind::Dusk => (440.0, 520.0),
        ThemeKind::Mist => (540.0, 560.0),
        ThemeKind::Aurora => (580.0, 540.0),
        ThemeKind::Daylight | ThemeKind::Midnight => (600.0, 600.0),
    }
}

fn show_launcher() {
    let Some((h, rect)) = with_app(|a| {
        a.query.clear();
        a.all_programs = false;
        a.sel = 0;
        a.scroll = 0;
        a.update_results();
        a.launcher_visible = true;
        let mi = a.launcher_mon.min(a.mons.len() - 1);
        let m = a.mons[mi];
        let s = a.mon_scale(mi);
        if let Some(sf) = a.surfs.get_mut(&key(a.launcher)) {
            if sf.mon != mi {
                sf.mon = mi;
                sf.cv = None;
                sf.hits.clear();
            }
        }
        let (lw, lh) = launcher_size(a.settings.theme);
        let (w, h) = ((lw * s).round() as i32, (lh * s).round() as i32);
        let (sw, sh) = m.size();
        let (ox, oy) = (m.rect.left, m.rect.top);
        let r = match a.settings.theme {
            ThemeKind::Classic => (ox, oy + sh - (40.0 * s).round() as i32 - h, w, h),
            ThemeKind::Calm => (ox + (sw - w) / 2, oy + sh - (100.0 * s).round() as i32 - h, w, h),
            ThemeKind::Dusk => (ox + (96.0 * s).round() as i32, oy + ((150.0 * s).round() as i32).min(sh - h - 10), w, h),
            ThemeKind::Mist => (ox + (sw - w) / 2, oy + sh - (100.0 * s).round() as i32 - h, w, h),
            ThemeKind::Daylight | ThemeKind::Midnight => (ox + (sw - w) / 2, oy + sh - (60.0 * s).round() as i32 - h, w, h),
            // search first: in the upper middle of the screen, like a command palette
            ThemeKind::Aurora => {
                let top = ((sh - h) / 2 - (70.0 * s).round() as i32).max((56.0 * s).round() as i32);
                (ox + (sw - w) / 2, oy + top.min(sh - h - (104.0 * s).round() as i32).max(0), w, h)
            }
        };
        (a.launcher, r)
    }) else {
        return;
    };
    unsafe {
        let _ = SetWindowPos(h, Some(HWND_TOPMOST), rect.0, rect.1, rect.2, rect.3, SWP_SHOWWINDOW);
        tasks::activate(key(h));
        let _ = SetFocus(Some(h));
        let _ = InvalidateRect(Some(h), None, false);
    }
    redraw_bars();
}

fn toggle_flyout(mon: usize, mode: Flyout) {
    let Some((vis, recently, same)) = with_app(|a| {
        (a.cal_visible, a.cal_hidden_at.elapsed().as_millis() < 250, a.cal_mon == mon && a.flyout == mode)
    }) else {
        return;
    };
    if vis && same {
        run_cmd(Cmd::HideCalendar);
    } else if vis || !(recently && same) {
        // (just hidden by this very click taking focus away: leave it closed)
        show_calendar(mon, mode);
    }
}

pub fn quick_size(t: ThemeKind) -> (f32, f32) {
    match t {
        ThemeKind::Classic => (320.0, 228.0),
        _ => (352.0, 240.0),
    }
}

pub fn calendar_size(t: ThemeKind) -> (f32, f32) {
    match t {
        ThemeKind::Classic => (300.0, 372.0),
        ThemeKind::Calm => (340.0, 420.0),
        ThemeKind::Dusk => (330.0, 410.0),
        ThemeKind::Mist => (340.0, 420.0),
        ThemeKind::Aurora => (330.0, 410.0),
        ThemeKind::Daylight | ThemeKind::Midnight => (340.0, 420.0),
    }
}

/// Open the calendar (on this month) or Quick Settings by the clock of the bar on monitor `mi`.
fn show_calendar(mi: usize, mode: Flyout) {
    run_cmd(Cmd::HideLauncher);
    let Some((h, r)) = with_app(|a| {
        let mi = mi.min(a.mons.len() - 1);
        let st = unsafe { GetLocalTime() };
        a.cal_month = (st.wYear as i32, st.wMonth as u32);
        a.cal_visible = true;
        a.cal_mon = mi;
        a.flyout = mode;
        a.quick_devs = None;
        if mode == Flyout::Quick {
            a.vol = crate::sysctl::volume();
            crate::sysctl::refresh(key(a.ctrl));
        }
        let m = a.mons[mi];
        let s = a.mon_scale(mi);
        if let Some(sf) = a.surfs.get_mut(&key(a.calendar)) {
            if sf.mon != mi {
                sf.mon = mi;
                sf.cv = None;
                sf.hits.clear();
            }
        }
        let (cw, ch) = if mode == Flyout::Quick { quick_size(a.settings.theme) } else { calendar_size(a.settings.theme) };
        let (w, h) = ((cw * s).round() as i32, (ch * s).round() as i32);
        let (sw, sh) = m.size();
        let (ox, oy) = (m.rect.left, m.rect.top);
        let px = |v: f32| (v * s).round() as i32;
        let r = match a.settings.theme {
            ThemeKind::Classic => (ox + sw - w - px(2.0), oy + sh - px(40.0) - h - px(2.0), w, h),
            ThemeKind::Calm => (ox + sw - w - px(20.0), oy + sh - px(104.0) - h + px(8.0), w, h),
            // Dusk's clock is in the middle of its top bar, its tray at the right
            ThemeKind::Dusk if mode == Flyout::Quick => (ox + sw - w - px(12.0), oy + px(36.0) + px(8.0), w, h),
            ThemeKind::Dusk => (ox + (sw - w) / 2, oy + px(36.0) + px(8.0), w, h),
            ThemeKind::Mist => (ox + sw - w - px(20.0), oy + sh - px(104.0) - h + px(8.0), w, h),
            ThemeKind::Aurora => (ox + sw - w - px(12.0), oy + px(36.0) + px(8.0), w, h),
            ThemeKind::Daylight | ThemeKind::Midnight => (ox + sw - w - px(12.0), oy + sh - px(60.0) - h, w, h),
        };
        (a.calendar, r)
    }) else {
        return;
    };
    unsafe {
        let _ = SetWindowPos(h, Some(HWND_TOPMOST), r.0, r.1, r.2, r.3, SWP_SHOWWINDOW);
        tasks::activate(key(h));
        let _ = SetFocus(Some(h));
        let _ = InvalidateRect(Some(h), None, false);
    }
    redraw_bars();
}

fn settings_size(scale: f32) -> (i32, i32) {
    let (cw, ch) = ((540.0 * scale).round() as i32, (744.0 * scale).round() as i32);
    let mut rc = RECT { left: 0, top: 0, right: cw, bottom: ch };
    unsafe {
        let _ = AdjustWindowRectEx(&mut rc, WS_OVERLAPPED | WS_CAPTION | WS_SYSMENU | WS_MINIMIZEBOX, false, WINDOW_EX_STYLE(0));
    }
    (rc.right - rc.left, rc.bottom - rc.top)
}

fn show_settings() {
    run_cmd(Cmd::HideLauncher);
    let Some((existing, scale, mon)) = with_app(|a| (a.settings_wnd, a.mon_scale(0), a.mons[0])) else { return };
    if let Some(h) = existing {
        tasks::activate(key(h));
        return;
    }
    let (w, h) = settings_size(scale);
    let (sw, sh) = mon.size();
    let hwnd = create(
        w!("RetroShellSettings"),
        w!("Retro Shell Settings"),
        WINDOW_EX_STYLE(0),
        WS_OVERLAPPED | WS_CAPTION | WS_SYSMENU | WS_MINIMIZEBOX,
        (mon.rect.left + (sw - w) / 2, mon.rect.top + (sh - h) / 2, w, h),
    );
    with_app(|a| {
        a.settings_wnd = Some(hwnd);
        a.surfs.insert(key(hwnd), Surf::new(hwnd, Kind::Settings, 0));
    });
    unsafe {
        let _ = ShowWindow(hwnd, SW_SHOW);
        let _ = SetForegroundWindow(hwnd);
    }
}

/// Hide the bars of monitors showing a fullscreen window, show the others.
fn apply_fullscreen(fs: &[bool]) {
    let Some((bars, launcher_on_fs, peek)) = with_app(|a| {
        let lm = a.surfs.get(&key(a.launcher)).map_or(0, |s| s.mon);
        let peek = a.peek;
        (a.bars.clone(), a.launcher_visible && peek != Some(lm) && fs.get(lm).copied().unwrap_or(false), peek)
    }) else {
        return;
    };
    if launcher_on_fs {
        run_cmd(Cmd::HideLauncher);
    }
    for (b, _, m) in bars {
        let full = fs.get(m).copied().unwrap_or(false) && peek != Some(m);
        unsafe {
            if full {
                let _ = ShowWindow(b, SW_HIDE);
            } else if !IsWindowVisible(b).as_bool() {
                let _ = SetWindowPos(b, Some(HWND_TOPMOST), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_SHOWWINDOW);
            }
        }
    }
}

/// Bars were (re)shown by relayout/toggle: forget the applied state and
/// apply the current one again.
fn recheck_fullscreen() {
    if let Some(Some(c)) = with_app(|a| {
        a.fs.clear();
        a.check_fullscreen()
    }) {
        run_cmd(c);
    }
}

/// Fit the settings window to the scale of the monitor it is on now
/// (after a relayout or after being dragged to a monitor with another DPI).
fn resize_settings(at: Option<(i32, i32)>) {
    let Some(Some((hwnd, scale))) = with_app(|a| {
        let hwnd = a.settings_wnd?;
        let m = monitors::index_of_window(&a.mons, hwnd);
        if let Some(s) = a.surfs.get_mut(&key(hwnd)) {
            s.mon = m;
            s.cv = None;
        }
        Some((hwnd, a.mon_scale(m)))
    }) else {
        return;
    };
    let (w, h) = settings_size(scale);
    unsafe {
        match at {
            Some((x, y)) => {
                let _ = SetWindowPos(hwnd, None, x, y, w, h, SWP_NOZORDER | SWP_NOACTIVATE);
            }
            None => {
                let _ = SetWindowPos(hwnd, None, 0, 0, w, h, SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE);
            }
        }
        let _ = InvalidateRect(Some(hwnd), None, false);
    }
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(Some(0)).collect()
}

fn popup(items: &[(u32, &str)], x: i32, y: i32) -> u32 {
    let Some(owner) = with_app(|a| a.ctrl) else { return 0 };
    popup_on(owner, items, x, y)
}

fn popup_on(owner: HWND, items: &[(u32, &str)], x: i32, y: i32) -> u32 {
    unsafe {
        let Ok(m) = CreatePopupMenu() else { return 0 };
        for (id, text) in items {
            if *id == 0 {
                let _ = AppendMenuW(m, MF_SEPARATOR, 0, PCWSTR::null());
            } else {
                let t = wide(text);
                let _ = AppendMenuW(m, MF_STRING, *id as usize, PCWSTR(t.as_ptr()));
            }
        }
        let _ = SetForegroundWindow(owner);
        let r = TrackPopupMenu(m, TPM_RETURNCMD | TPM_RIGHTBUTTON | TPM_BOTTOMALIGN, x, y, None, owner, None);
        let _ = PostMessageW(Some(owner), WM_NULL, WPARAM(0), LPARAM(0));
        let _ = DestroyMenu(m);
        r.0 as u32
    }
}

fn task_menu(h: isize, x: i32, y: i32) {
    let min = tasks::is_minimized(h);
    // Classic shows an open pinned app only as this button
    let pin = with_app(|a| a.bar_pins.iter().copied().find(|&p| a.pin_windows(None, p).contains(&h))).flatten();
    let mut items = vec![(1, if min { "Restore" } else { "Minimize" }), (0, "")];
    if pin.is_some() {
        items.extend([(3, "Open another"), (4, "Unpin from taskbar"), (0, "")]);
    }
    items.push((2, "Close window"));
    match popup(&items, x, y) {
        3 => {
            let cmds = pin.and_then(|p| with_app(|a| a.launch_prog(p))).unwrap_or_default();
            cmds.into_iter().for_each(run_cmd);
        }
        4 => {
            with_app(|a| {
                a.bar_pins.retain(|&q| Some(q) != pin);
                a.save_pins(true);
            });
            redraw_all();
        }
        1 => {
            if min {
                tasks::activate(h)
            } else {
                tasks::minimize(h)
            }
        }
        2 => tasks::close(h),
        _ => {}
    }
}

pub const TIP_FONT_SIZE: f32 = 12.0;
pub const TIP_PAD: (f32, f32) = (9.0, 6.0);
pub const TIP_LINE: f32 = 17.0;

/// Show a tooltip for a tray icon at screen rect `r` on monitor `mon`.
fn show_tip(text: &str, r: RECT, below: bool, mon: usize) {
    let Some((tip, x, y, w, h)) = with_app(|a| {
        let lines: Vec<String> = text.lines().map(|l| l.trim().to_string()).filter(|l| !l.is_empty()).take(6).collect();
        if lines.is_empty() {
            return None;
        }
        let s = a.mon_scale(mon);
        let font = crate::gfx::Font::new(crate::theme::font_family(a.settings.theme), TIP_FONT_SIZE, 400);
        let tw = lines.iter().map(|l| crate::gfx::Canvas::text_width(l, &font)).fold(0.0f32, f32::max).min(460.0);
        let (lw, lh) = (tw + 2.0 * TIP_PAD.0 + 2.0, lines.len() as f32 * TIP_LINE + 2.0 * TIP_PAD.1);
        let (w, h) = ((lw * s).ceil() as i32, (lh * s).ceil() as i32);
        let m = a.mons.get(mon).map_or(r, |m| m.rect);
        let x = ((r.left + r.right) / 2 - w / 2).clamp(m.left + 4, (m.right - w - 4).max(m.left));
        let y = if below { r.bottom + (6.0 * s) as i32 } else { r.top - h - (6.0 * s) as i32 };
        a.tip_lines = lines;
        if let Some(sf) = a.surfs.get_mut(&key(a.tip)) {
            sf.mon = mon;
        }
        Some((a.tip, x, y, w, h))
    })
    .flatten() else {
        return;
    };
    unsafe {
        let _ = SetWindowPos(tip, Some(HWND_TOPMOST), x, y, w, h, SWP_NOACTIVATE | SWP_SHOWWINDOW);
        let _ = InvalidateRect(Some(tip), None, false);
    }
}

fn hide_tip() {
    if let Some(tip) = with_app(|a| a.tip) {
        unsafe {
            let _ = ShowWindow(tip, SW_HIDE);
        }
    }
}

/// Ask for a picture file (None: cancelled).
fn pick_picture(title: &str) -> Option<String> {
    use windows::Win32::System::Com::{CoCreateInstance, CoTaskMemFree, CLSCTX_INPROC_SERVER};
    use windows::Win32::UI::Shell::Common::COMDLG_FILTERSPEC;
    let t: Vec<u16> = title.encode_utf16().chain(Some(0)).collect();
    unsafe {
        let dlg: IFileOpenDialog = CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER).ok()?;
        let specs = [
            COMDLG_FILTERSPEC { pszName: w!("Pictures"), pszSpec: w!("*.png;*.jpg;*.jpeg;*.bmp;*.gif;*.webp;*.tif;*.tiff;*.ico") },
            COMDLG_FILTERSPEC { pszName: w!("All files"), pszSpec: w!("*.*") },
        ];
        dlg.SetFileTypes(&specs).ok()?;
        dlg.SetTitle(PCWSTR(t.as_ptr())).ok()?;
        if let Some(dir) = programs::known_folder(&FOLDERID_Pictures) {
            let d: Vec<u16> = dir.to_string_lossy().encode_utf16().chain(Some(0)).collect();
            if let Ok(item) = SHCreateItemFromParsingName::<_, _, IShellItem>(PCWSTR(d.as_ptr()), None) {
                let _ = dlg.SetFolder(&item);
            }
        }
        dlg.Show(None).ok()?; // cancelled -> Err
        let item = dlg.GetResult().ok()?;
        let p = item.GetDisplayName(SIGDN_FILESYSPATH).ok()?;
        let s = p.to_string().ok();
        CoTaskMemFree(Some(p.0 as *const _));
        s
    }
}

/// Ask for a picture file and use it in the Start menu (saved in settings).
fn choose_avatar() {
    run_cmd(Cmd::HideLauncher);
    if let Some(path) = pick_picture("Choose your Start menu picture") {
        safety::log(&format!("start menu picture: {path}"));
        with_app(|a| {
            a.settings.avatar = Some(path);
            a.settings.save();
        });
        run_cmd(Cmd::ToggleLauncher);
    }
}

/// Desktop picture from a file the user picks.
fn choose_wallpaper() {
    if let Some(path) = pick_picture("Choose a desktop background") {
        safety::log(&format!("wallpaper: {path}"));
        with_app(|a| {
            a.settings.wallpaper = Some(Wallpaper::Picture(path));
            a.settings.save();
        });
        redraw_all();
    }
}

/// Classic start button: use a picture of the user's own as its logo.
fn choose_start_logo() {
    if let Some(path) = pick_picture("Choose a logo for the start button") {
        safety::log(&format!("start button logo: {path}"));
        with_app(|a| {
            a.settings.start_logo = Some(path);
            a.settings.save();
        });
        redraw_bars();
    }
}

/// Open / pin / unpin / reorder one program (Start and the taskbar keep their own pins).
fn pin_menu(p: usize, x: i32, y: i32, owner: HWND, bar: bool) {
    let Some((start_pos, bar_pos, n_start, n_bar, list, wins)) = with_app(|a| {
        (
            a.pins.iter().position(|&q| q == p),
            a.bar_pins.iter().position(|&q| q == p),
            a.pins.len(),
            a.bar_pins.len(),
            a.settings.theme == ThemeKind::Classic,
            if bar { a.pin_windows(None, p) } else { vec![] },
        )
    }) else {
        return;
    };
    // Classic's Start lists pins top to bottom; elsewhere they go left to right
    let (earlier, later) = if list && !bar { ("Move up", "Move down") } else { ("Move left", "Move right") };
    let mut items: Vec<(u32, &str)> = vec![(1, if wins.is_empty() { "Open" } else { "Open another" })];
    // desktop programs only: Store apps have no administrator mode of their own
    let target = with_app(|a| a.programs.get(p).map(|q| q.target.clone())).flatten().unwrap_or_default();
    let lt = target.to_lowercase();
    if lt.ends_with(".lnk") || lt.ends_with(".exe") && !lt.starts_with("shell:") {
        items.push((12, "Run as administrator"));
    }
    items.push((0, ""));
    items.push(if start_pos.is_some() { (2, "Unpin from Start") } else { (5, "Pin to Start") });
    items.push(if bar_pos.is_some() { (8, "Unpin from taskbar") } else { (9, "Pin to taskbar") });
    let (pos, n) = if bar { (bar_pos, n_bar) } else { (start_pos, n_start) };
    if let Some(i) = pos {
        if i > 0 || i + 1 < n {
            items.push((0, ""));
        }
        if i > 0 {
            items.push((3, earlier));
        }
        if i + 1 < n {
            items.push((4, later));
        }
    }
    items.push((0, ""));
    items.push(if bar { (10, "Reset taskbar pins") } else { (7, "Reset Start pins") });
    let close_all = format!("Close all {} windows", wins.len());
    if !wins.is_empty() {
        items.push((0, ""));
        items.push((11, if wins.len() == 1 { "Close window" } else { &close_all }));
    }
    let r = popup_on(owner, &items, x, y);
    if r == 1 {
        let cmds = with_app(|a| a.launch_prog(p)).unwrap_or_default();
        for c in cmds {
            run_cmd(c);
        }
        return;
    }
    if r == 12 {
        run_cmd(Cmd::HideLauncher);
        programs::run(&target, true);
        return;
    }
    if r == 11 {
        wins.iter().for_each(|&h| tasks::close(h));
        return;
    }
    with_app(|a| {
        let list = if bar { &mut a.bar_pins } else { &mut a.pins };
        match (r, pos) {
            (3, Some(i)) => list.swap(i, i - 1),
            (4, Some(i)) => list.swap(i, i + 1),
            (2, _) => a.pins.retain(|&q| q != p),
            (5, _) => a.pins.push(p),
            (8, _) => a.bar_pins.retain(|&q| q != p),
            (9, _) => a.bar_pins.push(p),
            (7, _) => {
                a.settings.pins = None;
                a.pins = programs::default_pins(&a.programs);
                a.pin_off = 0;
                a.save_pins(false);
                return;
            }
            (10, _) => {
                a.settings.bar_pins = None;
                let win = a.win_bar_pins.clone();
                a.bar_pins = programs::resolve(&mut a.programs, &win);
                a.save_pins(false);
                return;
            }
            _ => return,
        }
        a.save_pins(true);
    });
    redraw_all();
}

/// Windows that did not fit in a bar, as a menu; choosing one activates it.
fn task_overflow(mon: usize, x: i32, y: i32) {
    let rest = with_app(|a| a.task_rest.borrow().get(&mon).cloned()).flatten().unwrap_or_default();
    pick_window(&rest, x, y);
}

/// A menu of open windows; choosing one brings it to the front.
fn pick_window(wins: &[isize], x: i32, y: i32) {
    let rest: Vec<(isize, String)> = with_app(|a| {
        a.tasks.iter().filter(|t| wins.contains(&t.hwnd)).map(|t| (t.hwnd, t.title.clone())).collect()
    })
    .unwrap_or_default();
    if rest.is_empty() {
        return;
    }
    let names: Vec<String> = rest
        .iter()
        .map(|(_, t)| {
            let t: String = t.chars().take(60).collect();
            // '&' would be taken as a menu accelerator
            if t.is_empty() { "(untitled)".to_string() } else { t.replace('&', "&&") }
        })
        .collect();
    let items: Vec<(u32, &str)> = names.iter().enumerate().map(|(i, n)| (i as u32 + 1, n.as_str())).collect();
    let r = popup(&items, x, y);
    if r >= 1 {
        if let Some((h, _)) = rest.get(r as usize - 1) {
            tasks::activate(*h);
            with_app(|a| a.refresh_tasks());
        }
    }
}

/// Icons that did not fit in the bar, as a menu; choosing one left-clicks it.
fn tray_overflow(x: i32, y: i32) {
    let skip = with_app(|a| a.tray_shown.get()).unwrap_or(0);
    let rest: Vec<tray::TrayIcon> = tray::visible().into_iter().skip(skip).collect();
    if rest.is_empty() {
        return;
    }
    let names: Vec<String> = rest
        .iter()
        .map(|t| {
            let n = t.tip.lines().next().unwrap_or("").trim().to_string();
            if n.is_empty() { "(icon)".to_string() } else { n.chars().take(60).collect() }
        })
        .collect();
    let items: Vec<(u32, &str)> = names.iter().enumerate().map(|(i, n)| (i as u32 + 1, n.as_str())).collect();
    let r = popup(&items, x, y);
    if r >= 1 {
        if let Some(t) = rest.get(r as usize - 1) {
            tray::send(t.id, tray::Ev::Activate, x, y);
        }
    }
}

/// Our own desktop/Start menu entries (also appended to Explorer's desktop menu).
const SHELL_ITEMS: &[(u32, &str)] = &[
    (1, "Retro Shell settings…"),
    (2, "Refresh desktop"),
];

/// Our entries at the end of the desktop background menu (View, Sort by and
/// Refresh go on top: desk_top_items).
/// (Back to Windows and Exit are in Retro Shell settings.)
const DESK_ITEMS: &[(u32, &str)] = &[(1, "Retro Shell settings…")];

const VIEW_SIZES: [(u32, IconSize, &str); 3] =
    [(101, IconSize::Large, "Large icons"), (102, IconSize::Medium, "Medium icons"), (103, IconSize::Small, "Small icons")];
const SORTS: [(u32, DeskSort, &str); 4] = [
    (111, DeskSort::Name, "Name"),
    (112, DeskSort::Size, "Size"),
    (113, DeskSort::Type, "Item type"),
    (114, DeskSort::Modified, "Date modified"),
];

fn desk_top_items(s: &Settings) -> Vec<shellmenu::TopItem> {
    let mut view: Vec<(u32, String, bool)> =
        VIEW_SIZES.iter().map(|(id, k, t)| (*id, t.to_string(), *k == s.icon_size)).collect();
    view.push((0, String::new(), false));
    view.push((104, "Show desktop icons".into(), !s.desk_icons_hidden));
    let sort = SORTS.iter().map(|(id, k, t)| (*id, t.to_string(), *k == s.desk_sort)).collect();
    vec![
        shellmenu::TopItem { id: 0, text: "View".into(), subs: view },
        shellmenu::TopItem { id: 0, text: "Sort by".into(), subs: sort },
        shellmenu::TopItem { id: 0, text: "Background".into(), subs: wall_menu(s) },
        shellmenu::TopItem { id: 2, text: "Refresh".into(), subs: vec![] },
    ]
}

/// Desktop background choices: (menu id, menu text, Settings chip text).
/// 200 = the theme's own picture (the default).
pub const WALL_CHOICES: [(u32, &str, &str); 10] = [
    (200, "Theme's own picture", "Theme"),
    (201, "Lakeside", "Lakeside"),
    (202, "Dunes", "Dunes"),
    (203, "Night sky", "Night sky"),
    (207, "Mist", "Mist"),
    (208, "Aurora", "Aurora"),
    (209, "Daylight", "Daylight"),
    (210, "Midnight", "Midnight"),
    (204, "Windows background", "Windows"),
    (WALL_PICTURE, "Choose a picture…", "Picture…"),
];
pub const WALL_PICTURE: u32 = 205;
const WALL_PERSONALIZE: u32 = 206;

fn wall_choice(id: u32) -> Option<Wallpaper> {
    match id {
        201 => Some(Wallpaper::Art(ThemeKind::Classic)),
        202 => Some(Wallpaper::Art(ThemeKind::Calm)),
        203 => Some(Wallpaper::Art(ThemeKind::Dusk)),
        207 => Some(Wallpaper::Art(ThemeKind::Mist)),
        208 => Some(Wallpaper::Art(ThemeKind::Aurora)),
        209 => Some(Wallpaper::Art(ThemeKind::Daylight)),
        210 => Some(Wallpaper::Art(ThemeKind::Midnight)),
        204 => Some(Wallpaper::Windows),
        _ => None,
    }
}

/// Which choice is in use (for the check mark / selected chip).
pub fn wall_current(s: &Settings) -> u32 {
    match &s.wallpaper {
        None => 200,
        Some(Wallpaper::Art(ThemeKind::Classic)) => 201,
        Some(Wallpaper::Art(ThemeKind::Calm)) => 202,
        Some(Wallpaper::Art(ThemeKind::Dusk)) => 203,
        Some(Wallpaper::Art(ThemeKind::Mist)) => 207,
        Some(Wallpaper::Art(ThemeKind::Aurora)) => 208,
        Some(Wallpaper::Art(ThemeKind::Daylight)) => 209,
        Some(Wallpaper::Art(ThemeKind::Midnight)) => 210,
        Some(Wallpaper::Windows) => 204,
        Some(Wallpaper::Picture(_)) => WALL_PICTURE,
    }
}

fn wall_menu(s: &Settings) -> Vec<(u32, String, bool)> {
    let cur = wall_current(s);
    let mut v: Vec<(u32, String, bool)> = Vec::new();
    for (id, text, _) in WALL_CHOICES.iter() {
        if *id == 204 {
            v.push((0, String::new(), false));
        }
        v.push((*id, text.to_string(), *id == cur));
    }
    v.push((0, String::new(), false));
    v.push((WALL_PERSONALIZE, "Windows background settings…".into(), false));
    v
}

/// System tools on the Start button's menu: (menu id, text, program, as administrator).
const START_TOOLS: [(u32, &str, &str, bool); 7] = [
    (301, "Terminal", "wt.exe", false),
    (302, "Terminal (Admin)", "wt.exe", true),
    (303, "Command Prompt", "cmd.exe", false),
    (304, "Command Prompt (Admin)", "cmd.exe", true),
    (305, "Windows PowerShell", "powershell.exe", false),
    (306, "Windows PowerShell (Admin)", "powershell.exe", true),
    (307, "Task Manager", "taskmgr.exe", false),
];

/// Windows Terminal is a Store app, and may not be installed.
fn has_terminal() -> bool {
    programs::known_folder(&FOLDERID_LocalAppData).is_some_and(|d| d.join("Microsoft\\WindowsApps\\wt.exe").symlink_metadata().is_ok())
}

fn shell_menu(x: i32, y: i32, start: bool) {
    let (classic, custom) =
        with_app(|a| (a.settings.theme == ThemeKind::Classic, a.settings.start_logo.is_some())).unwrap_or((false, false));
    let mut items: Vec<(u32, &str)> = vec![];
    if start {
        let wt = has_terminal();
        for (id, text, exe, _) in START_TOOLS {
            if exe == "wt.exe" && !wt {
                continue;
            }
            if matches!(id, 303 | 305 | 307) && !items.is_empty() {
                items.push((0, ""));
            }
            items.push((id, text));
        }
        items.push((0, ""));
    }
    items.extend(SHELL_ITEMS);
    if classic {
        items.push((0, ""));
        items.push((6, "Choose start button logo…"));
        if custom {
            items.push((7, "Use the Retro Shell logo"));
        }
    }
    shell_action(popup(&items, x, y));
}

fn shell_action(id: u32) {
    match id {
        301..=307 => {
            if let Some(t) = START_TOOLS.iter().find(|t| t.0 == id) {
                programs::run(t.2, t.3);
            }
        }
        1 => run_cmd(Cmd::ShowSettings),
        2 => {
            with_app(|a| a.desk_items = programs::desktop_items(a.settings.desk_sort));
            redraw_all();
        }
        3 => run_cmd(Cmd::ToggleShell),
        4 => run_cmd(Cmd::Exit),
        101..=103 => {
            let size = VIEW_SIZES.iter().find(|v| v.0 == id).map(|v| v.1);
            with_app(|a| {
                a.settings.icon_size = size.unwrap_or(IconSize::Medium);
                a.settings.save();
            });
            redraw_all();
        }
        6 => choose_start_logo(),
        7 => {
            with_app(|a| {
                a.settings.start_logo = None;
                a.settings.save();
            });
            redraw_bars();
        }
        104 => {
            with_app(|a| {
                a.settings.desk_icons_hidden = !a.settings.desk_icons_hidden;
                a.desk_sel = None;
                a.settings.save();
            });
            redraw_all();
        }
        200..=204 | 207..=210 => {
            with_app(|a| {
                a.settings.wallpaper = wall_choice(id);
                a.settings.save();
                a.refresh_win_wall();
                safety::log(&format!("wallpaper: {:?}", a.settings.wallpaper));
            });
            redraw_all();
        }
        WALL_PICTURE => choose_wallpaper(),
        WALL_PERSONALIZE => {
            // what's picked there shows here (WM_SETTINGCHANGE)
            with_app(|a| {
                a.settings.wallpaper = Some(Wallpaper::Windows);
                a.settings.save();
            });
            let _ = programs::launch("ms-settings:personalization-background");
            redraw_all();
        }
        111..=114 => {
            // sorting lays the icons out afresh, forgetting dragged positions (as Explorer)
            let sort = SORTS.iter().find(|v| v.0 == id).map(|v| v.1).unwrap_or_default();
            with_app(|a| {
                a.settings.desk_sort = sort;
                a.settings.desk_pos.clear();
                a.settings.save();
                a.desk_items = programs::desktop_items(sort);
                a.desk_sel = None;
                safety::log(&format!("desktop: sorted by {sort:?}"));
            });
            redraw_all();
        }
        _ => {}
    }
}

struct SlowGuard(Instant, isize);
impl Drop for SlowGuard {
    fn drop(&mut self) {
        let ms = self.0.elapsed().as_millis();
        if ms > 150 {
            safety::log(&format!("slow paint of {:x}: {ms} ms", self.1));
        }
    }
}

// ---------------------------------------------------------------------------

impl App {
    /// The Start menu picture: the one chosen in settings, else the account picture.
    pub fn avatar_path(&self) -> Option<&str> {
        self.settings.avatar.as_deref().filter(|p| std::path::Path::new(p).exists()).or(self.account_pic.as_deref())
    }

    /// Where the desktop picture comes from now.
    pub fn wall_src(&self) -> WallSrc {
        match &self.settings.wallpaper {
            None => WallSrc::Art(self.settings.theme),
            Some(Wallpaper::Art(k)) => WallSrc::Art(*k),
            Some(Wallpaper::Picture(p)) if std::path::Path::new(p).exists() => WallSrc::Photo(p.clone(), 0),
            Some(Wallpaper::Picture(_)) => WallSrc::Art(self.settings.theme),
            Some(Wallpaper::Windows) => match &self.win_wall {
                (p, s) if !p.is_empty() => WallSrc::Photo(p.clone(), *s),
                _ => WallSrc::Solid(programs::desktop_color()),
            },
        }
    }

    /// The Windows background was set (or may have been): follow it unless a
    /// picture was chosen here and this is only a slideshow turning over.
    fn win_wall_changed(&mut self, changed: bool) {
        let follow = self.settings.wallpaper.is_none() || (changed && !programs::windows_slideshow());
        if follow && self.settings.wallpaper != Some(Wallpaper::Windows) {
            self.settings.wallpaper = Some(Wallpaper::Windows);
            self.settings.save();
            safety::log(&format!("wallpaper: set through Windows ({}), following it", self.win_wall.0));
        }
    }

    /// Re-read the Windows background; true if it changed.
    fn refresh_win_wall(&mut self) -> bool {
        let w = programs::windows_wallpaper();
        let changed = w != self.win_wall;
        self.win_wall = w;
        changed
    }

    pub fn accent(&self) -> crate::gfx::C {
        self.accent_of(self.settings.theme)
    }

    /// A theme's accent colour (the built-in pictures use it too).
    pub fn accent_of(&self, t: ThemeKind) -> crate::gfx::C {
        use crate::theme::*;
        match t {
            ThemeKind::Classic => crate::gfx::hex(classic_scheme(self.settings.accent_classic).sel),
            ThemeKind::Calm => crate::gfx::hex(CALM_ACCENTS[self.settings.accent_calm % 4]),
            ThemeKind::Dusk => crate::gfx::hex(DUSK_ACCENTS[self.settings.accent_dusk % 4]),
            ThemeKind::Mist => crate::gfx::hex(MIST_ACCENTS[self.settings.accent_mist % 4]),
            ThemeKind::Aurora => crate::gfx::hex(AURORA_ACCENTS[self.settings.accent_aurora % 4]),
            ThemeKind::Daylight => crate::gfx::hex(DAYLIGHT_ACCENTS[self.settings.accent_daylight % 4]),
            ThemeKind::Midnight => crate::gfx::hex(MIDNIGHT_ACCENTS[self.settings.accent_midnight % 4]),
        }
    }

    /// Drop an app dragged in Start: among the pinned apps (pin it there, or move
    /// it), or on a taskbar (pin it there, before the pin it was dropped on).
    fn drop_pin(&mut self, _launcher: HWND, d: PinDrag) {
        let mut pt = POINT::default();
        unsafe {
            let _ = GetCursorPos(&mut pt);
        }
        let root = unsafe { GetAncestor(WindowFromPoint(pt), GA_ROOT) };
        if matches!(self.kind(key(root)), Some(Kind::Bar(_))) {
            unsafe {
                let _ = ScreenToClient(root, &mut pt);
            }
            let target = self.hit_bar_target(root, pt);
            if target == Some(d.prog) {
                return;
            }
            self.bar_pins.retain(|&q| q != d.prog);
            let at = target.and_then(|q| self.bar_pins.iter().position(|&b| b == q)).unwrap_or(self.bar_pins.len());
            self.bar_pins.insert(at, d.prog);
            safety::log("pins: an app was dropped on the taskbar");
            self.save_pins(true);
            return;
        }
        let g = self.pin_grid.get();
        let Some(slot) = g.slot(d.at, self.pin_first(), self.pins.len()) else { return };
        let mut slot = slot;
        if let Some(from) = d.from {
            if slot == from || slot == from + 1 {
                return;
            }
            self.pins.remove(from);
            if slot > from {
                slot -= 1;
            }
        } else if let Some(old) = self.pins.iter().position(|&q| q == d.prog) {
            self.pins.remove(old);
            if slot > old {
                slot -= 1;
            }
        }
        self.pins.insert(slot.min(self.pins.len()), d.prog);
        self.save_pins(true);
        // dragged from search or All apps: show where it landed
        if self.list_mode() {
            self.query.clear();
            self.all_programs = false;
            self.update_results();
        }
    }

    fn hit_bar_target(&self, bar: HWND, pt: POINT) -> Option<usize> {
        match self.hit_at(key(bar), pt.x, pt.y) {
            Some(Hit::BarPin(q)) => Some(q),
            _ => None,
        }
    }

    /// Save both pin lists (`mine`: as the user's own; else only what was reset).
    pub fn save_pins(&mut self, mine: bool) {
        let targets = |v: &[usize], progs: &[Program]| -> Vec<String> { v.iter().filter_map(|&i| progs.get(i).map(|q| q.target.clone())).collect() };
        if mine {
            self.settings.pins = Some(targets(&self.pins, &self.programs));
            self.settings.bar_pins = Some(targets(&self.bar_pins, &self.programs));
        }
        let (per, _) = self.pin_view.get();
        if self.pin_off >= self.pins.len() {
            self.pin_off = self.pins.len().saturating_sub(1) / per.max(1) * per.max(1);
        }
        self.settings.save();
    }

    /// The first pinned app Start shows (Classic scrolls by rows, others by pages).
    pub fn pin_first(&self) -> usize {
        let (per, _) = self.pin_view.get();
        let per = per.max(1);
        let n = self.pins.len();
        if self.settings.theme == ThemeKind::Classic {
            self.pin_off.min(n.saturating_sub(per))
        } else {
            self.pin_off.min(n.saturating_sub(1) / per * per) / per * per
        }
    }

    /// Show Start's pinned apps (not the list) while an app is dragged in it.
    pub fn show_list(&self) -> bool {
        self.list_mode() && !self.pin_drag.as_ref().is_some_and(|d| d.active)
    }

    pub fn update_results(&mut self) {
        self.results = if self.query.trim().is_empty() && !self.all_programs {
            vec![]
        } else {
            programs::search(&self.programs, &self.query)
        };
        self.sel = 0;
        self.scroll = 0;
    }

    pub fn list_mode(&self) -> bool {
        !self.query.trim().is_empty() || self.all_programs
    }

    pub fn refresh_tasks(&mut self) {
        let changed = tasks::refresh(&mut self.tasks);
        if changed {
            safety::log(&format!("tasks: {}", self.tasks.iter().map(|t| t.title.chars().take(12).collect::<String>()).collect::<Vec<_>>().join(" | ")));
        }
        self.identify_tasks();
        let fg = tasks::foreground();
        let mut fg_changed = false;
        if self.tasks.iter().any(|t| t.hwnd == fg) && fg != self.last_fg {
            self.last_fg = fg;
            fg_changed = true;
        } else if !self.tasks.iter().any(|t| t.hwnd == self.last_fg) && self.last_fg != 0 {
            self.last_fg = 0;
            fg_changed = true;
        }
        let mins: Vec<bool> = self.tasks.iter().map(|t| tasks::is_minimized(t.hwnd)).collect();
        if mins != self.task_min {
            self.task_min = mins;
            fg_changed = true;
        }
        let tm: Vec<usize> = self.tasks.iter().map(|t| monitors::index_of_window(&self.mons, hw(t.hwnd))).collect();
        if tm != self.task_mon {
            self.task_mon = tm;
            fg_changed = true;
        }
        let live: Vec<isize> = self.tasks.iter().map(|t| t.hwnd).collect();
        self.task_icons.borrow_mut().retain(|k, _| {
            let keep = live.contains(k);
            if !keep {
                icons::forget_window(*k);
            }
            keep
        });
        for h in &live {
            self.task_icons.borrow_mut().entry(*h).or_insert(None);
        }
        if changed || fg_changed {
            for (b, _, _) in &self.bars {
                unsafe {
                    let _ = InvalidateRect(Some(*b), None, false);
                }
            }
        }
    }

    /// Look for updates 30 s after start, then twice a day.
    fn update_due(&mut self) -> Option<Cmd> {
        let due = match self.upd_checked {
            None => self.started.elapsed().as_secs() >= 30,
            Some(t) => t.elapsed().as_secs() >= 12 * 3600,
        };
        if due && !matches!(self.upd, UpdState::Checking | UpdState::Installing | UpdState::Available(_)) {
            self.upd_checked = Some(Instant::now());
            return Some(Cmd::CheckUpdates(false));
        }
        None
    }

    pub fn update_available(&self) -> bool {
        matches!(self.upd, UpdState::Available(_))
    }

    /// Explorer's own TaskbarCreated broadcast does not always reach us (seen
    /// with our tray host already in place), so also watch its taskbar window:
    /// a new one, still there a second later, means Explorer restarted.
    fn explorer_watch(&mut self) -> Option<Cmd> {
        let now = tray::explorer_tray().map(|h| h.0 as isize).unwrap_or(0);
        if now == 0 || now == self.ex_tray {
            self.ex_tray_new = 0;
            return None;
        }
        if self.ex_tray == 0 {
            self.ex_tray = now; // first look
            return None;
        }
        if self.ex_tray_new != now {
            self.ex_tray_new = now; // give the new Explorer a moment
            return None;
        }
        safety::log(&format!("explorer restarted (taskbar window {:x} -> {now:x})", self.ex_tray));
        self.ex_tray = now;
        self.ex_tray_new = 0;
        Some(Cmd::ExplorerRestarted)
    }

    /// Is every bar's edge really kept out of its monitor's work area? Explorer
    /// can drop the reservation (seen after Ctrl+Win+T off/on). At most every 5 s.
    fn check_reservation(&mut self) -> Option<Cmd> {
        if !self.shell_on || self.last_rereg.elapsed().as_secs() < 5 || self.rereg_tries >= 3 {
            return None;
        }
        for (bar, role, m) in &self.bars {
            let Some(mon) = self.mons.get(*m) else { continue };
            let mut mi = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
            if !unsafe { GetMonitorInfoW(HMONITOR(mon.hmon as *mut _), &mut mi) }.as_bool() {
                continue;
            }
            let (edge, th) = role.spec();
            let px = (th * self.mon_scale(*m)).round() as i32 - 2;
            let (w, r) = (mi.rcWork, mi.rcMonitor);
            let ok = match edge {
                ABE_BOTTOM => w.bottom <= r.bottom - px,
                ABE_TOP => w.top >= r.top + px,
                ABE_LEFT => w.left >= r.left + px,
                _ => w.right <= r.right - px,
            };
            // the opposite fault: more space kept than the bar uses (seen once
            // after a scale change; Steam's pop-ups then float above the bar)
            let stale = ok && unsafe { stale_strip(*bar, edge, w) };
            if !ok || stale {
                self.last_rereg = Instant::now();
                self.rereg_tries += 1;
                let what = if ok { "too much appbar space kept" } else { "appbar space lost" };
                safety::log(&format!("{what} on monitor {m} -> re-registering bars (try {})", self.rereg_tries));
                if self.rereg_tries == 3 {
                    safety::log("appbar: giving up after 3 tries (Ctrl+Win+T twice re-registers)");
                }
                return Some(Cmd::ReRegisterBars);
            }
        }
        self.rereg_tries = 0;
        None
    }

    /// Re-detect fullscreen windows; a command when a monitor's state changed.
    pub fn check_fullscreen(&mut self) -> Option<Cmd> {
        if !self.shell_on {
            return None;
        }
        let now = crate::fullscreen::detect(&self.mons);
        if now == self.fs {
            return None;
        }
        safety::log(&format!("fullscreen per monitor: {now:?}"));
        self.fs = now.clone();
        Some(Cmd::Fullscreen(now))
    }

    /// UI scale on monitor `m` (Classic: fixed unless overridden; else its DPI).
    pub fn mon_scale(&self, m: usize) -> f32 {
        self.settings.effective_scale(self.mons.get(m).map_or(self.dpi, |x| x.dpi))
    }

    /// Note whose window each task is (again when its title changes: some apps set
    /// their id, or fill their frame, only after the window appears).
    fn identify_tasks(&mut self) {
        let old = std::mem::take(&mut self.win_ids);
        for t in &self.tasks {
            let id = match old.get(&t.hwnd) {
                Some(w) if w.title == t.title.to_lowercase() && !(w.exe.is_empty() && w.aumid.is_empty()) => w.clone(),
                _ => appid::window(hw(t.hwnd), &t.title),
            };
            self.win_ids.insert(t.hwnd, id);
        }
    }

    /// The open windows of taskbar pin `p` (on monitor `mon`, or on all).
    pub fn pin_windows(&self, mon: Option<usize>, p: usize) -> Vec<isize> {
        let ids: Vec<(usize, Rc<appid::ProgId>)> = self
            .bar_pins
            .iter()
            .filter_map(|&i| {
                let pr = self.programs.get(i)?;
                let mut c = self.pin_ids.borrow_mut();
                Some((i, c.entry(pr.target.clone()).or_insert_with(|| Rc::new(appid::program(&pr.target, &pr.name))).clone()))
            })
            .collect();
        let list: Vec<&Task> = match mon {
            Some(m) => self.tasks_on(m),
            None => self.tasks.iter().collect(),
        };
        list.into_iter()
            .map(|t| t.hwnd)
            .filter(|h| self.win_ids.get(h).and_then(|w| appid::best(w, ids.iter().map(|(i, d)| (*i, &**d)))) == Some(p))
            .collect()
    }

    /// Windows whose taskbar button belongs on monitor `m`.
    pub fn tasks_on(&self, m: usize) -> Vec<&Task> {
        let single = self.mons.len() <= 1;
        self.tasks
            .iter()
            .enumerate()
            .filter(|(i, _)| single || self.task_mon.get(*i).copied().unwrap_or(0) == m)
            .map(|(_, t)| t)
            .collect()
    }

    /// Screen rect of a hit target on surface `h`, and whether the surface is
    /// in the top half of its monitor (tooltips then go below it).
    fn hit_screen_rect(&self, h: isize, hit: &Hit) -> Option<(RECT, bool)> {
        let s = self.surfs.get(&h)?;
        let (r, _) = s.hits.iter().find(|(_, x)| x == hit)?;
        let sc = self.mon_scale(s.mon);
        let (x0, y0) = Self::screen_pt(s.hwnd, (r.x * sc) as i32, (r.y * sc) as i32);
        let rc = RECT { left: x0, top: y0, right: x0 + (r.w * sc) as i32, bottom: y0 + (r.h * sc) as i32 };
        let below = self.mons.get(s.mon).is_some_and(|m| rc.top < (m.rect.top + m.rect.bottom) / 2);
        Some((rc, below))
    }

    fn redraw_tray_bars(&self) {
        for (b, _, m) in &self.bars {
            if *m == 0 {
                unsafe {
                    let _ = InvalidateRect(Some(*b), None, false);
                }
            }
        }
    }

    pub fn task_icon(&self, h: isize) -> Option<Rc<Icon>> {
        icons::for_window(h, if self.scale > 1.2 { 48 } else { 32 })
    }

    pub fn is_fg(&self, h: isize) -> bool {
        h == self.last_fg && !tasks::is_minimized(h)
    }

    fn paint(&mut self, h: isize) {
        let t0 = Instant::now();
        let _guard = SlowGuard(t0, h);
        let Some(mut s) = self.surfs.remove(&h) else { return };
        if s.cv.is_none() {
            s.cv = Canvas::new(s.hwnd);
        }
        let mut ok = true;
        if let Some(cv) = s.cv.as_mut() {
            cv.begin();
            let mut dc = crate::draw::Dc { cv, hits: Vec::new(), hover: s.hover.clone(), scale: self.mon_scale(s.mon), mon: s.mon };
            match s.kind {
                Kind::Desktop => self.draw_desktop(&mut dc),
                Kind::Bar(r) => self.draw_bar(&mut dc, r, s.hwnd),
                Kind::Launcher => self.draw_launcher(&mut dc),
                Kind::Settings => self.draw_settings(&mut dc),
                Kind::Tip => self.draw_tip(&mut dc),
                Kind::Calendar if self.flyout == Flyout::Quick => self.draw_quick(&mut dc),
                Kind::Calendar => self.draw_cal_flyout(&mut dc),
                Kind::Controller => {}
            }
            let hits = std::mem::take(&mut dc.hits);
            drop(dc);
            ok = cv.end();
            s.hits = hits;
        }
        if !ok {
            s.cv = None;
            unsafe {
                let _ = InvalidateRect(Some(s.hwnd), None, false);
            }
        }
        self.surfs.insert(h, s);
    }

    fn hit_at(&self, h: isize, x: i32, y: i32) -> Option<Hit> {
        let s = self.surfs.get(&h)?;
        let sc = self.mon_scale(s.mon);
        let (lx, ly) = (x as f32 / sc, y as f32 / sc);
        s.hits.iter().rev().find(|(r, _)| r.contains(lx, ly)).map(|(_, h)| h.clone())
    }

    fn set_hover(&mut self, h: isize, hit: Option<Hit>, track: bool) {
        if let Some(s) = self.surfs.get_mut(&h) {
            if track && !s.tracking {
                let mut tme = TRACKMOUSEEVENT {
                    cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
                    dwFlags: TME_LEAVE,
                    hwndTrack: s.hwnd,
                    dwHoverTime: 0,
                };
                unsafe {
                    let _ = TrackMouseEvent(&mut tme);
                }
                s.tracking = true;
            }
            if s.hover != hit {
                s.hover = hit;
                unsafe {
                    let _ = InvalidateRect(Some(s.hwnd), None, false);
                }
            }
        }
    }

    fn kind(&self, h: isize) -> Option<Kind> {
        self.surfs.get(&h).map(|s| s.kind)
    }

    /// Drop a dragged desktop icon on the slot under the cursor. Every icon is
    /// pinned where it is now (so nothing else moves); an icon already in the
    /// target slot swaps places with the dragged one.
    fn drop_icon(&mut self, d: Drag) {
        let g = self.desk_grid.get();
        if g.rows == 0 || d.idx >= self.desk_items.len() {
            return;
        }
        let slots = self.desk_slots(&g);
        let from = slots[d.idx];
        let to = g.slot_at(d.at.0, d.at.1);
        if to == from {
            return;
        }
        let as_u = |s: (usize, usize)| (s.0 as u32, s.1 as u32);
        let mut pos: HashMap<String, (u32, u32)> =
            self.desk_items.iter().zip(&slots).map(|(it, s)| (it.target.clone(), as_u(*s))).collect();
        if let Some(j) = slots.iter().position(|s| *s == to) {
            pos.insert(self.desk_items[j].target.clone(), as_u(from));
        }
        pos.insert(self.desk_items[d.idx].target.clone(), as_u(to));
        self.settings.desk_pos = pos;
        self.settings.save();
    }

    /// Where and what to rename for desktop item `i`: label rect (screen px),
    /// file path, name as shown, the extension the label hides, scale.
    /// None for items that are not files (This PC, Recycle Bin).
    fn rename_target(&self, i: usize) -> Option<(RECT, String, String, String, f32)> {
        let it = self.desk_items.get(i)?;
        let path = std::path::Path::new(&it.target);
        if !path.exists() {
            return None;
        }
        let fname = path.file_name()?.to_string_lossy().into_owned();
        let hidden_ext = fname.strip_prefix(it.name.as_str()).unwrap_or("").to_string();
        let g = self.desk_grid.get();
        let slot = *self.desk_slots(&g).get(i)?;
        let (x, y) = g.origin(slot);
        let ip = crate::draw::icon_px(self.settings.icon_size);
        let sc = self.mon_scale(0);
        let mut wr = RECT::default();
        unsafe {
            GetWindowRect(*self.desktops.first()?, &mut wr).ok()?;
        }
        let px = |v: f32| (v * sc).round() as i32;
        let rect = RECT {
            left: wr.left + px(x + 2.0),
            top: wr.top + px(y + ip + 8.0),
            right: wr.left + px(x + g.cw - 8.0),
            bottom: wr.top + px(y + ip + 8.0 + 24.0),
        };
        Some((rect, it.target.clone(), it.name.clone(), hidden_ext, sc))
    }

    fn screen_pt(hwnd: HWND, x: i32, y: i32) -> (i32, i32) {
        let mut p = POINT { x, y };
        unsafe {
            let _ = ClientToScreen(hwnd, &mut p);
        }
        (p.x, p.y)
    }

    /// Set the speaker level from the cursor over the flyout's volume slider.
    fn drag_volume(&mut self, h: isize, x: i32) {
        let sc = self.surfs.get(&h).map(|s| self.mon_scale(s.mon)).unwrap_or(1.0);
        let (tx, tw) = self.vol_track.get();
        let level = ((x as f32 / sc - tx) / tw.max(1.0)).clamp(0.0, 1.0);
        crate::sysctl::set_volume(level);
        self.vol = crate::sysctl::volume();
        unsafe {
            let _ = InvalidateRect(Some(self.calendar), None, false);
        }
        self.redraw_own_bars();
    }

    /// Redraw every bar (from inside a handler, where `redraw_bars` can't reach the app).
    fn redraw_own_bars(&self) {
        for (b, _, _) in &self.bars {
            unsafe {
                let _ = InvalidateRect(Some(*b), None, false);
            }
        }
    }

    pub fn cal_open(&self) -> bool {
        self.cal_visible && self.flyout == Flyout::Calendar
    }

    pub fn quick_open(&self) -> bool {
        self.cal_visible && self.flyout == Flyout::Quick
    }

    fn launch_prog(&self, i: usize) -> Vec<Cmd> {
        match self.programs.get(i) {
            Some(p) => vec![Cmd::Launch(p.target.clone(), p.name.clone())],
            None => vec![],
        }
    }

    fn click(&mut self, hwnd: HWND, hit: Hit, right: bool, x: i32, y: i32) -> Vec<Cmd> {
        let kind = self.kind(key(hwnd));
        let (sx, sy) = Self::screen_pt(hwnd, x, y);
        let mut cmds = Vec::new();
        if kind != Some(Kind::Launcher) && hit != Hit::Start && hit != Hit::Search {
            cmds.push(Cmd::HideLauncher);
        }
        if kind != Some(Kind::Calendar) && hit != Hit::Clock && hit != Hit::Quick {
            cmds.push(Cmd::HideCalendar);
        }
        if right {
            match hit {
                Hit::Task(h) => cmds.push(Cmd::TaskMenu(h, sx, sy)),
                Hit::Tray(id) => cmds.push(Cmd::TrayEvent(id, tray::Ev::RClick, sx, sy)),
                Hit::Start | Hit::Background | Hit::SettingsBtn => cmds.push(Cmd::ShellMenu(sx, sy, hit == Hit::Start)),
                _ => {}
            }
            return cmds;
        }
        match hit {
            Hit::Start => {
                if let Some(s) = self.surfs.get(&key(hwnd)) {
                    if matches!(s.kind, Kind::Bar(_)) {
                        self.launcher_mon = s.mon;
                    }
                }
                cmds.push(Cmd::ToggleLauncher)
            }
            Hit::Task(h) => cmds.push(Cmd::TaskClick(h)),
            Hit::Tray(id) => cmds.push(Cmd::TrayEvent(id, tray::Ev::LUp, sx, sy)),
            Hit::TrayMore => cmds.push(Cmd::TrayOverflow(sx, sy)),
            Hit::Clock => {
                let mon = self.surfs.get(&key(hwnd)).map_or(0, |s| s.mon);
                cmds.push(Cmd::ToggleCalendar(mon));
            }
            Hit::Quick => {
                let mon = self.surfs.get(&key(hwnd)).map_or(0, |s| s.mon);
                cmds.push(Cmd::ToggleQuick(mon));
            }
            Hit::QNet => match self.sys.wifi {
                Some(on) => {
                    self.sys.wifi = Some(!on);
                    crate::sysctl::set_radio(true, !on, key(self.ctrl));
                    cmds.push(Cmd::RedrawAll);
                }
                None => cmds.extend([Cmd::HideCalendar, Cmd::Launch("ms-settings:network-status".into(), String::new())]),
            },
            Hit::QNetMore => {
                let page = if self.sys.wifi.is_some() { "ms-settings:network-wifi" } else { "ms-settings:network-status" };
                cmds.extend([Cmd::HideCalendar, Cmd::Launch(page.into(), String::new())]);
            }
            Hit::QBt => {
                if let Some(on) = self.sys.bt {
                    self.sys.bt = Some(!on);
                    crate::sysctl::set_radio(false, !on, key(self.ctrl));
                    cmds.push(Cmd::RedrawAll);
                }
            }
            Hit::QBtMore => cmds.extend([Cmd::HideCalendar, Cmd::Launch("ms-settings:bluetooth".into(), String::new())]),
            Hit::QSound => cmds.extend([Cmd::HideCalendar, Cmd::Launch("ms-settings:sound".into(), String::new())]),
            Hit::QMute => {
                if let Some((_, m, _)) = &self.vol {
                    crate::sysctl::set_mute(!*m);
                }
                self.vol = crate::sysctl::volume();
                cmds.push(Cmd::RedrawAll);
            }
            Hit::QVol => {}
            Hit::QDevices => {
                let (v, cur) = crate::sysctl::outputs();
                self.quick_devs = Some((v, cur, 0));
                cmds.push(Cmd::RedrawAll);
            }
            Hit::QDevBack => {
                self.quick_devs = None;
                cmds.push(Cmd::RedrawAll);
            }
            Hit::QDev(i) => {
                if let Some(o) = self.quick_devs.as_ref().and_then(|d| d.0.get(i)) {
                    crate::sysctl::set_output(&o.id);
                }
                self.quick_devs = None;
                self.vol = crate::sysctl::volume();
                cmds.push(Cmd::RedrawAll);
            }
            Hit::CalPrev | Hit::CalNext => {
                let d = if hit == Hit::CalPrev { -1 } else { 1 };
                self.cal_month = crate::calendar::add_months(self.cal_month.0, self.cal_month.1, d);
                cmds.push(Cmd::RedrawAll);
            }
            Hit::CalToday => {
                let st = unsafe { GetLocalTime() };
                self.cal_month = (st.wYear as i32, st.wMonth as u32);
                cmds.push(Cmd::RedrawAll);
            }
            Hit::TrayToggle => {
                self.settings.tray_collapsed = !self.settings.tray_collapsed;
                self.settings.save();
                unsafe {
                    SetTimer(Some(self.ctrl), TIMER_TRAY, 15, None);
                }
            }
            Hit::TaskMore(m) => cmds.push(Cmd::TaskOverflow(m, sx, sy)),
            // a pinned app that is open: its window (Shift: another one, as in Windows)
            Hit::BarPin(i) if unsafe { GetKeyState(VK_SHIFT.0 as i32) } >= 0 => {
                let mon = self.surfs.get(&key(hwnd)).map_or(0, |s| s.mon);
                let mut wins = self.pin_windows(Some(mon), i);
                if wins.is_empty() {
                    wins = self.pin_windows(None, i); // open on another monitor
                }
                match wins[..] {
                    [] => cmds.extend(self.launch_prog(i)),
                    [h] => cmds.push(Cmd::TaskClick(h)),
                    _ => {
                        // the menu goes above the icon, not over its neighbours
                        let at = self.hit_screen_rect(key(hwnd), &hit).map_or((sx, sy), |(r, _)| (r.left, r.top - 8));
                        cmds.push(Cmd::PickWindow(wins, at.0, at.1));
                    }
                }
            }
            Hit::Pin(i) | Hit::Prog(i) | Hit::BarPin(i) => cmds.extend(self.launch_prog(i)),
            Hit::PinPage(k) => {
                self.pin_off = k * self.pin_view.get().0.max(1);
                cmds.push(Cmd::RedrawAll);
            }
            Hit::Recent(i) => {
                if let Some(r) = self.settings.recent.get(i) {
                    cmds.push(Cmd::Launch(r.target.clone(), r.name.clone()));
                }
            }
            Hit::Place(t) => cmds.push(Cmd::Launch(t.to_string(), String::new())),
            Hit::SettingsBtn => cmds.push(Cmd::ShowSettings),
            Hit::DeskIcon(i) => {
                self.desk_sel = Some(i);
                cmds.push(Cmd::RedrawAll);
            }
            Hit::Background => {
                if self.desk_sel.take().is_some() {
                    cmds.push(Cmd::RedrawAll);
                }
            }
            Hit::AllPrograms => {
                self.all_programs = true;
                self.update_results();
                cmds.push(Cmd::RedrawAll);
            }
            Hit::BackFromAll => {
                self.all_programs = false;
                self.update_results();
                cmds.push(Cmd::RedrawAll);
            }
            Hit::Search => {
                // the taskbar's search pill (Daylight, Midnight): open Start, ready to type
                if let Some(sf) = self.surfs.get(&key(hwnd)) {
                    if matches!(sf.kind, Kind::Bar(_)) {
                        self.launcher_mon = sf.mon;
                        if !self.launcher_visible {
                            cmds.push(Cmd::ToggleLauncher);
                        }
                    }
                }
            }
            Hit::Avatar => cmds.push(Cmd::ChooseAvatar),
            Hit::ExitShell => cmds.push(Cmd::Exit),
            Hit::CheckUpdates => cmds.push(Cmd::CheckUpdates(true)),
            Hit::InstallUpdate => cmds.push(Cmd::InstallUpdate),
            Hit::ReleasesPage => {
                cmds.push(Cmd::Launch(format!("https://github.com/{}/releases/latest", update::REPO), String::new()))
            }
            Hit::Power => cmds.push(Cmd::PowerMenu),
            Hit::BackToWindows => {
                cmds.push(Cmd::HideLauncher);
                cmds.push(Cmd::ToggleShell);
            }
            Hit::LogOff => {
                cmds.push(Cmd::HideLauncher);
                cmds.push(Cmd::LogOff);
            }
            Hit::RunDialog => cmds.push(Cmd::Launch("shell:::{2559a1f3-21d7-11d4-bdaf-00c04f60b9f0}".into(), String::new())),
            Hit::SetTheme(t) => {
                if self.settings.theme != t {
                    self.settings.theme = t;
                    self.settings.save();
                    cmds.push(Cmd::Relayout);
                }
            }
            Hit::SetScale(v) => {
                self.settings.scale = v;
                self.settings.save();
                cmds.push(Cmd::Relayout);
            }
            Hit::SetIcon(v) => {
                self.settings.icon_size = v;
                self.settings.save();
                cmds.push(Cmd::RedrawAll);
            }
            Hit::SetAccent(i) => {
                match self.settings.theme {
                    ThemeKind::Calm => self.settings.accent_calm = i,
                    ThemeKind::Dusk => self.settings.accent_dusk = i,
                    ThemeKind::Mist => self.settings.accent_mist = i,
                    ThemeKind::Aurora => self.settings.accent_aurora = i,
                    ThemeKind::Daylight => self.settings.accent_daylight = i,
                    ThemeKind::Midnight => self.settings.accent_midnight = i,
                    ThemeKind::Classic => self.settings.accent_classic = i,
                }
                self.settings.save();
                cmds.push(Cmd::RedrawAll);
            }
            Hit::SetWall(id) => {
                if id == WALL_PICTURE {
                    cmds.push(Cmd::ChooseWallpaper);
                } else {
                    self.settings.wallpaper = wall_choice(id);
                    self.settings.save();
                    self.refresh_win_wall();
                    cmds.push(Cmd::RedrawAll);
                }
            }
            Hit::Autostart(on) => {
                self.settings.start_with_windows = on;
                self.settings.save();
                settings::apply_autostart(on);
                cmds.push(Cmd::RedrawAll);
            }
        }
        cmds
    }

    fn launcher_key(&mut self, vk: u16) -> Vec<Cmd> {
        let n = self.results.len();
        let rows = self.list_rows.get().max(1);
        match VIRTUAL_KEY(vk) {
            VK_ESCAPE => {
                if self.all_programs && self.query.is_empty() {
                    self.all_programs = false;
                    self.update_results();
                    return vec![Cmd::RedrawAll];
                }
                return vec![Cmd::HideLauncher];
            }
            VK_DOWN if n > 0 => {
                self.sel = (self.sel + 1).min(n - 1);
            }
            VK_UP => {
                self.sel = self.sel.saturating_sub(1);
            }
            VK_RETURN => {
                if let Some(i) = self.results.get(self.sel).copied() {
                    return self.launch_prog(i);
                }
                return vec![];
            }
            _ => return vec![],
        }
        if self.sel < self.scroll {
            self.scroll = self.sel;
        } else if self.sel >= self.scroll + rows {
            self.scroll = self.sel + 1 - rows;
        }
        vec![Cmd::RedrawAll]
    }

    fn launcher_char(&mut self, ch: u32) -> Vec<Cmd> {
        match ch {
            8 => {
                self.query.pop();
            }
            0..=31 | 127 => return vec![],
            c => {
                if let Some(c) = char::from_u32(c) {
                    self.query.push(c);
                }
            }
        }
        self.update_results();
        vec![Cmd::RedrawAll]
    }

    /// Handle a message for one of our windows. Returns (result, commands).
    fn handle(&mut self, hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> (Option<LRESULT>, Vec<Cmd>) {
        let h = key(hwnd);
        let Some(kind) = self.kind(h) else { return (None, vec![]) };
        let x = loword(lp.0);
        let y = hiword(lp.0);
        match msg {
            WM_PAINT => {
                self.paint(h);
                unsafe {
                    let _ = ValidateRect(Some(hwnd), None);
                }
                (Some(LRESULT(0)), vec![])
            }
            WM_TIMER if kind == Kind::Controller => {
                let id = wp.0;
                if id == TIMER_PLACE {
                    unsafe {
                        let _ = KillTimer(Some(hwnd), id);
                    }
                    return (Some(LRESULT(0)), vec![Cmd::PlaceBars]);
                }
                if id == TIMER_RELAYOUT {
                    unsafe {
                        let _ = KillTimer(Some(hwnd), id);
                    }
                    safety::log("display change -> relayout");
                    return (Some(LRESULT(0)), vec![Cmd::Relayout]);
                }
                if id == TIMER_ICONS {
                    unsafe {
                        let _ = KillTimer(Some(hwnd), id);
                    }
                    return (Some(LRESULT(0)), vec![Cmd::RedrawAll]);
                }
                if id == TIMER_TRAY {
                    let target = if self.settings.tray_collapsed { 0.0 } else { 1.0 };
                    let p = self.tray_open.get();
                    // ~180 ms from one end to the other
                    let next = if target > p { (p + 0.09).min(1.0) } else { (p - 0.09).max(0.0) };
                    self.tray_open.set(next);
                    if next == target {
                        unsafe {
                            let _ = KillTimer(Some(hwnd), id);
                        }
                    }
                    self.redraw_tray_bars();
                    return (Some(LRESULT(0)), vec![]);
                }
                if id == TIMER_DESK {
                    unsafe {
                        let _ = KillTimer(Some(hwnd), id);
                    }
                    let items = programs::desktop_items(self.settings.desk_sort);
                    let same = items.len() == self.desk_items.len()
                        && items.iter().zip(&self.desk_items).all(|(a, b)| a.target == b.target && a.name == b.name);
                    if same {
                        return (Some(LRESULT(0)), vec![]);
                    }
                    // the one item a recent New command added goes straight to rename
                    let added: Vec<usize> = items
                        .iter()
                        .enumerate()
                        .filter(|(_, it)| !self.desk_items.iter().any(|o| o.target == it.target))
                        .map(|(i, _)| i)
                        .collect();
                    let sel = self.desk_sel.and_then(|i| self.desk_items.get(i)).map(|d| d.target.clone());
                    safety::log(&format!("desktop: {} -> {} items, new: {:?}", self.desk_items.len(), items.len(),
                        added.iter().map(|&i| items[i].name.as_str()).collect::<Vec<_>>()));
                    self.desk_items = items;
                    self.desk_sel = sel.and_then(|t| self.desk_items.iter().position(|d| d.target == t));
                    self.drag = None;
                    let mut cmds = vec![Cmd::RedrawAll];
                    if self.rename_new.take().is_some_and(|t| t.elapsed().as_secs() < 10) && added.len() == 1 {
                        self.desk_sel = Some(added[0]);
                        cmds.push(Cmd::Rename(added[0]));
                    }
                    return (Some(LRESULT(0)), cmds);
                }
                if id == tasks::TIMER_TASKS {
                    unsafe {
                        let _ = KillTimer(Some(hwnd), id);
                    }
                    self.refresh_tasks();
                    // foreground changes are when Explorer tends to re-raise its taskbar
                    tray::ensure_first();
                    if self.shell_on {
                        // Show desktop (Win+D) raises Explorer's desktop above ours
                        // (and drops it again on restore): stay right above it.
                        place_desktops(&self.desktops);
                    }
                    if let Some(c) = self.check_fullscreen() {
                        return (Some(LRESULT(0)), vec![c]);
                    }
                } else if id == tasks::TIMER_FS {
                    unsafe {
                        let _ = KillTimer(Some(hwnd), id);
                    }
                    if let Some(c) = self.check_fullscreen() {
                        return (Some(LRESULT(0)), vec![c]);
                    }
                } else if id == TIMER_CLOCK {
                    let st = unsafe { GetLocalTime() };
                    if self.shell_on {
                        safety::enforce_hidden();
                        tray::ensure_first();
                        tray::catch_up();
                        if tray::prune() {
                            self.redraw_tray_bars();
                        }
                    }
                    let fs = self.check_fullscreen();
                    let fix = self.explorer_watch().or_else(|| self.check_reservation()).or_else(|| self.update_due());
                    {
                        // cheap; also catches windows moved between monitors by keyboard
                        self.refresh_tasks();
                    }
                    if PANIC_TEST.load(std::sync::atomic::Ordering::Relaxed)
                        && self.launcher_hidden_at.elapsed().as_secs() >= 4
                    {
                        panic!("--panic-test: deliberate panic inside the window procedure");
                    }
                    if self.cal_visible {
                        unsafe {
                            let _ = InvalidateRect(Some(self.calendar), None, false); // its clock shows seconds
                        }
                    }
                    // speaker level (changed by keys or other apps) and, now and then, the network
                    if !self.vol_drag {
                        let v = crate::sysctl::volume();
                        if v != self.vol {
                            self.vol = v;
                            self.redraw_own_bars();
                        }
                    }
                    if st.wSecond % 5 == 0 {
                        crate::sysctl::refresh(key(self.ctrl));
                    }
                    // not every way of setting the Windows background broadcasts it
                    if st.wSecond % 2 == 0 && self.refresh_win_wall() {
                        self.win_wall_changed(true);
                        return (Some(LRESULT(0)), fs.into_iter().chain(fix).chain(Some(Cmd::RedrawAll)).collect());
                    }
                    if st.wMinute != self.minute {
                        self.minute = st.wMinute;
                        return (Some(LRESULT(0)), fs.into_iter().chain(Some(Cmd::RedrawAll)).collect());
                    }
                    let cmds: Vec<Cmd> = fs.into_iter().chain(fix).collect();
                    if !cmds.is_empty() {
                        return (Some(LRESULT(0)), cmds);
                    }
                }
                (Some(LRESULT(0)), vec![])
            }
            WM_HOTKEY if kind == Kind::Controller => (Some(LRESULT(0)), vec![Cmd::ToggleShell]),
            icons::WM_ICONS_READY if kind == Kind::Controller => {
                unsafe {
                    SetTimer(Some(hwnd), TIMER_ICONS, 50, None);
                }
                (Some(LRESULT(0)), vec![])
            }
            WM_EXIT_REQ if kind == Kind::Controller => (Some(LRESULT(0)), vec![Cmd::Exit]),
            crate::sysctl::WM_SYS_READY if kind == Kind::Controller => {
                match crate::sysctl::take() {
                    Some(s) if s != self.sys => {
                        if (s.net.kind, s.wifi, s.bt) != (self.sys.net.kind, self.sys.wifi, self.sys.bt) {
                            safety::log(&format!("sys: net {:?}, wifi {:?}, bluetooth {:?}", s.net.kind, s.wifi, s.bt));
                        }
                        self.sys = s;
                        (Some(LRESULT(0)), vec![Cmd::RedrawAll])
                    }
                    _ => (Some(LRESULT(0)), vec![]),
                }
            }
            WM_UPDATE if kind == Kind::Controller => {
                let msg = UPDATE_RESULT.lock().unwrap().take();
                let cmds = match msg {
                    Some(UpdMsg::Checked(Ok(Some(u)), _)) => {
                        safety::log(&format!("update: {} available", u.version));
                        self.upd = UpdState::Available(u);
                        vec![Cmd::RedrawAll]
                    }
                    Some(UpdMsg::Checked(Ok(None), _)) => {
                        safety::log("update: up to date");
                        self.upd = UpdState::UpToDate;
                        vec![Cmd::RedrawAll]
                    }
                    Some(UpdMsg::Checked(Err(e), manual)) => {
                        safety::log(&format!("update check failed: {e}"));
                        self.upd = if manual { UpdState::Failed(e) } else { UpdState::Idle };
                        vec![Cmd::RedrawAll]
                    }
                    Some(UpdMsg::Applied(Ok(exe))) => {
                        // start the new copy (it waits for us to go) and leave
                        let _ = std::process::Command::new(exe).arg("--updated").spawn();
                        vec![Cmd::Exit]
                    }
                    Some(UpdMsg::Applied(Err(e))) => {
                        safety::log(&format!("update failed: {e}"));
                        self.upd = UpdState::Failed(e);
                        vec![Cmd::RedrawAll]
                    }
                    None => vec![],
                };
                (Some(LRESULT(0)), cmds)
            }
            winkey::WM_WINKEY if kind == Kind::Controller => {
                if !self.shell_on {
                    return (Some(LRESULT(0)), vec![]);
                }
                let mut p = POINT::default();
                unsafe {
                    let _ = GetCursorPos(&mut p);
                }
                let m = self
                    .mons
                    .iter()
                    .position(|m| p.x >= m.rect.left && p.x < m.rect.right && p.y >= m.rect.top && p.y < m.rect.bottom)
                    .unwrap_or(0);
                self.launcher_mon = m;
                // over a fullscreen app (a game): show that monitor's bars with the
                // launcher, like Windows shows its taskbar with Start
                if self.fs.get(m).copied().unwrap_or(false) && !self.launcher_visible {
                    self.peek = Some(m);
                    return (Some(LRESULT(0)), vec![Cmd::Fullscreen(self.fs.clone()), Cmd::ToggleLauncher]);
                }
                (Some(LRESULT(0)), vec![Cmd::ToggleLauncher])
            }
            deskwatch::WM_DESK_CHANGED => {
                // a burst of changes (copying many files) becomes one re-read
                unsafe {
                    SetTimer(Some(self.ctrl), TIMER_DESK, 300, None);
                }
                (Some(LRESULT(0)), vec![])
            }
            WM_PROGRAMS => {
                if let Some((mut p, win)) = PROGRAMS.lock().unwrap().take() {
                    self.pins = programs::resolve_pins(&mut p, &self.settings.pins);
                    self.bar_pins = programs::resolve(&mut p, self.settings.bar_pins.as_ref().unwrap_or(&win));
                    self.win_bar_pins = win;
                    self.programs = p;
                    self.pin_ids.borrow_mut().clear();
                    self.update_results();
                }
                (Some(LRESULT(0)), vec![Cmd::RedrawAll])
            }
            // Monitors added/removed/moved, or a monitor's DPI changed (our desktop
            // windows never move, so their WM_DPICHANGED means exactly that).
            WM_DISPLAYCHANGE if kind == Kind::Controller => {
                unsafe {
                    SetTimer(Some(self.ctrl), TIMER_RELAYOUT, 500, None);
                }
                (Some(LRESULT(0)), vec![])
            }
            WM_DPICHANGED if kind == Kind::Desktop => {
                unsafe {
                    SetTimer(Some(self.ctrl), TIMER_RELAYOUT, 500, None);
                }
                (Some(LRESULT(0)), vec![])
            }
            WM_DPICHANGED if kind == Kind::Settings => {
                let r = unsafe { &*(lp.0 as *const RECT) };
                (Some(LRESULT(0)), vec![Cmd::ResizeSettings(Some((r.left, r.top)))])
            }
            // bars/launcher are placed by us in physical pixels: ignore the suggestion
            WM_DPICHANGED => (Some(LRESULT(0)), vec![]),
            // a background set through Windows (Personalize, "Set as desktop
            // background"): show it. A slideshow's own changes don't override a
            // picture chosen here.
            WM_SETTINGCHANGE if kind == Kind::Controller && wp.0 as u32 == SPI_SETDESKWALLPAPER.0 => {
                let changed = self.refresh_win_wall();
                self.win_wall_changed(changed);
                (None, vec![Cmd::RedrawAll])
            }
            WM_SETTINGCHANGE if kind == Kind::Controller && wp.0 as u32 == SPI_SETWORKAREA.0 => {
                unsafe {
                    SetTimer(Some(self.ctrl), TIMER_PLACE, 300, None);
                }
                (None, vec![])
            }
            WM_APPBAR => {
                match wp.0 as u32 {
                    ABN_POSCHANGED => {
                        unsafe {
                            SetTimer(Some(self.ctrl), TIMER_PLACE, 300, None);
                        }
                        return (Some(LRESULT(0)), vec![]);
                    }
                    // Explorer's hint: re-check with our own per-monitor detection.
                    ABN_FULLSCREENAPP => {
                        unsafe {
                            SetTimer(Some(self.ctrl), tasks::TIMER_FS, 50, None);
                        }
                        return (Some(LRESULT(0)), vec![]);
                    }
                    _ => {}
                }
                (Some(LRESULT(0)), vec![])
            }
            WM_MOUSEMOVE if self.vol_drag => {
                self.drag_volume(h, x);
                (Some(LRESULT(0)), vec![])
            }
            WM_LBUTTONUP if self.vol_drag => {
                self.vol_drag = false;
                unsafe {
                    let _ = ReleaseCapture();
                }
                (Some(LRESULT(0)), vec![])
            }
            WM_CAPTURECHANGED if self.vol_drag => {
                self.vol_drag = false;
                (Some(LRESULT(0)), vec![])
            }
            WM_MOUSEMOVE if self.pin_drag.is_some() && kind == Kind::Launcher => {
                let sc = self.surfs.get(&h).map(|s| self.mon_scale(s.mon)).unwrap_or(1.0);
                if let Some(d) = self.pin_drag.as_mut() {
                    d.at = (x as f32 / sc, y as f32 / sc);
                    if !d.active && ((x - d.start.0).abs() > 6 || (y - d.start.1).abs() > 6) {
                        d.active = true;
                    }
                }
                let active = self.pin_drag.as_ref().is_some_and(|d| d.active);
                if active {
                    self.set_hover(h, None, false);
                    unsafe {
                        let _ = InvalidateRect(Some(hwnd), None, false);
                    }
                }
                (Some(LRESULT(0)), vec![])
            }
            WM_LBUTTONUP if self.pin_drag.is_some() && kind == Kind::Launcher => {
                let d = self.pin_drag.take();
                unsafe {
                    let _ = ReleaseCapture();
                }
                let Some(d) = d else { return (Some(LRESULT(0)), vec![]) };
                if !d.active {
                    // a plain click
                    let cmds = match self.hit_at(h, x, y) {
                        Some(hit) => self.click(hwnd, hit, false, x, y),
                        None => vec![],
                    };
                    return (Some(LRESULT(0)), cmds);
                }
                self.drop_pin(hwnd, d);
                (Some(LRESULT(0)), vec![Cmd::RedrawAll])
            }
            WM_CAPTURECHANGED if self.pin_drag.is_some() => {
                self.pin_drag = None;
                unsafe {
                    let _ = InvalidateRect(Some(hwnd), None, false);
                }
                (Some(LRESULT(0)), vec![])
            }
            WM_MOUSEMOVE if self.drag.is_some() && kind == Kind::Desktop => {
                let sc = self.surfs.get(&h).map(|s| self.mon_scale(s.mon)).unwrap_or(1.0);
                if let Some(d) = self.drag.as_mut() {
                    d.at = (x as f32 / sc, y as f32 / sc);
                    if !d.active && ((x - d.start.0).abs() > 4 || (y - d.start.1).abs() > 4) {
                        d.active = true;
                    }
                    if d.active {
                        unsafe {
                            let _ = InvalidateRect(Some(hwnd), None, false);
                        }
                    }
                }
                (Some(LRESULT(0)), vec![])
            }
            WM_CAPTURECHANGED if self.drag.is_some() => {
                // capture taken away (Alt+Tab, a menu...): cancel the drag
                self.drag = None;
                unsafe {
                    let _ = InvalidateRect(Some(hwnd), None, false);
                }
                (Some(LRESULT(0)), vec![])
            }
            WM_MOUSEMOVE => {
                let hit = self.hit_at(h, x, y);
                let prev = self.surfs.get(&h).and_then(|s| s.hover.clone());
                let mut cmds = vec![];
                if prev != hit {
                    if let Some(Hit::Tray(id)) = hit {
                        let (sx, sy) = Self::screen_pt(hwnd, x, y);
                        cmds.push(Cmd::TrayEvent(id, tray::Ev::Move, sx, sy));
                        if let Some(t) = tray::tip_of(id) {
                            if let Some((r, below)) = self.hit_screen_rect(h, &Hit::Tray(id)) {
                                let mon = self.surfs.get(&h).map_or(0, |s| s.mon);
                                cmds.push(Cmd::TrayTip(Some((t, r, below, mon))));
                            }
                        }
                    } else if matches!(prev, Some(Hit::Tray(_))) {
                        cmds.push(Cmd::TrayTip(None));
                    }
                }
                self.set_hover(h, hit, true);
                (Some(LRESULT(0)), cmds)
            }
            WM_MOUSELEAVE => {
                // Never re-arm TrackMouseEvent here: with the cursor outside it
                // posts WM_MOUSELEAVE again at once (endless loop starving timers).
                if let Some(s) = self.surfs.get_mut(&h) {
                    s.tracking = false;
                }
                let was_tray = self.surfs.get(&h).is_some_and(|s| matches!(s.hover, Some(Hit::Tray(_))));
                self.set_hover(h, None, false);
                // RS_KEEP_TIP: test aid (synthetic hovers get an instant mouse-leave)
                let hide = was_tray && std::env::var_os("RS_KEEP_TIP").is_none();
                (Some(LRESULT(0)), if hide { vec![Cmd::TrayTip(None)] } else { vec![] })
            }
            WM_LBUTTONDOWN => {
                let hit = self.hit_at(h, x, y);
                let cmds = match hit {
                    Some(Hit::QVol) => {
                        self.vol_drag = true;
                        unsafe {
                            SetCapture(hwnd);
                        }
                        self.drag_volume(h, x);
                        vec![]
                    }
                    Some(Hit::Tray(id)) => {
                        let (sx, sy) = Self::screen_pt(hwnd, x, y);
                        vec![Cmd::HideLauncher, Cmd::TrayEvent(id, tray::Ev::LDown, sx, sy)]
                    }
                    Some(Hit::Pin(p)) | Some(Hit::Prog(p)) if kind == Kind::Launcher => {
                        let sc = self.surfs.get(&h).map(|s| self.mon_scale(s.mon)).unwrap_or(1.0);
                        let from = if matches!(hit, Some(Hit::Pin(_))) { self.pins.iter().position(|&q| q == p) } else { None };
                        self.pin_drag = Some(PinDrag { prog: p, from, start: (x, y), at: (x as f32 / sc, y as f32 / sc), active: false });
                        unsafe {
                            SetCapture(hwnd);
                        }
                        vec![]
                    }
                    Some(Hit::DeskIcon(i)) => {
                        self.desk_sel = Some(i);
                        let sc = self.surfs.get(&h).map(|s| self.mon_scale(s.mon)).unwrap_or(1.0);
                        self.drag = Some(Drag { idx: i, start: (x, y), at: (x as f32 / sc, y as f32 / sc), active: false });
                        unsafe {
                            SetCapture(hwnd);
                        }
                        vec![Cmd::HideLauncher, Cmd::RedrawAll]
                    }
                    Some(Hit::Background) | None if kind == Kind::Desktop => {
                        self.desk_sel = None;
                        vec![Cmd::HideLauncher, Cmd::RedrawAll]
                    }
                    _ => vec![],
                };
                (Some(LRESULT(0)), cmds)
            }
            WM_LBUTTONUP if self.drag.is_some() => {
                let d = self.drag.take();
                unsafe {
                    let _ = ReleaseCapture();
                }
                if let Some(d) = d.filter(|d| d.active) {
                    self.drop_icon(d);
                }
                (Some(LRESULT(0)), vec![Cmd::RedrawAll])
            }
            WM_LBUTTONUP => {
                let cmds = match self.hit_at(h, x, y) {
                    Some(Hit::DeskIcon(_)) | Some(Hit::Background) | None => vec![],
                    Some(hit) => self.click(hwnd, hit, false, x, y),
                };
                (Some(LRESULT(0)), cmds)
            }
            WM_LBUTTONDBLCLK if matches!(kind, Kind::Bar(_)) => {
                let cmds = match self.hit_at(h, x, y) {
                    Some(Hit::Tray(id)) => {
                        let (sx, sy) = Self::screen_pt(hwnd, x, y);
                        vec![Cmd::TrayEvent(id, tray::Ev::LDbl, sx, sy)]
                    }
                    _ => vec![],
                };
                (Some(LRESULT(0)), cmds)
            }
            WM_LBUTTONDBLCLK if kind == Kind::Desktop => {
                let cmds = match self.hit_at(h, x, y) {
                    Some(Hit::DeskIcon(i)) => match self.desk_items.get(i) {
                        Some(d) => vec![Cmd::Launch(d.target.clone(), d.name.clone())],
                        None => vec![],
                    },
                    _ => vec![],
                };
                (Some(LRESULT(0)), cmds)
            }
            WM_RBUTTONUP => {
                let hit = self.hit_at(h, x, y).unwrap_or(Hit::Background);
                if kind == Kind::Desktop && hit == Hit::Background {
                    let (sx, sy) = Self::screen_pt(hwnd, x, y);
                    return (Some(LRESULT(0)), vec![Cmd::HideLauncher, Cmd::DeskBgMenu(sx, sy)]);
                }
                if let (Kind::Desktop, Hit::DeskIcon(i)) = (kind, &hit) {
                    self.desk_sel = Some(*i);
                    let (sx, sy) = Self::screen_pt(hwnd, x, y);
                    return (Some(LRESULT(0)), vec![Cmd::HideLauncher, Cmd::RedrawAll, Cmd::DeskMenu(*i, sx, sy)]);
                }
                if kind == Kind::Launcher || matches!(kind, Kind::Bar(_)) {
                    let bar = matches!(hit, Hit::BarPin(_));
                    let prog = match &hit {
                        Hit::Pin(i) | Hit::Prog(i) | Hit::BarPin(i) => Some(*i),
                        Hit::Recent(i) => self.settings.recent.get(*i).and_then(|r| {
                            self.programs.iter().position(|p| p.target.eq_ignore_ascii_case(&r.target))
                        }),
                        _ => None,
                    };
                    if let Some(p) = prog {
                        let (sx, sy) = Self::screen_pt(hwnd, x, y);
                        // from a bar: the controller owns the menu (bars never activate)
                        let owner = if kind == Kind::Launcher { hwnd } else { self.ctrl };
                        return (Some(LRESULT(0)), vec![Cmd::PinMenu(p, sx, sy, owner, bar)]);
                    }
                }
                if kind == Kind::Launcher && hit == Hit::Avatar {
                    let (sx, sy) = Self::screen_pt(hwnd, x, y);
                    return (Some(LRESULT(0)), vec![Cmd::AvatarMenu(sx, sy, hwnd)]);
                }
                if kind == Kind::Launcher || kind == Kind::Settings {
                    return (Some(LRESULT(0)), vec![]);
                }
                (Some(LRESULT(0)), self.click(hwnd, hit, true, x, y))
            }
            WM_MOUSEWHEEL if kind == Kind::Launcher && !self.show_list() => {
                // a page of pinned apps (Classic: a few rows)
                let down = hiword(wp.0 as isize) < 0;
                let (per, row) = self.pin_view.get();
                let step = if self.settings.theme == ThemeKind::Classic { row.max(1) * 3 } else { per.max(1) };
                let n = self.pins.len();
                let max = if self.settings.theme == ThemeKind::Classic { n.saturating_sub(per) } else { n.saturating_sub(1) / per.max(1) * per.max(1) };
                self.pin_off = if down { (self.pin_off + step).min(max) } else { self.pin_off.saturating_sub(step) };
                (Some(LRESULT(0)), vec![Cmd::RedrawAll])
            }
            WM_MOUSEWHEEL if kind == Kind::Launcher => {
                let delta = hiword(wp.0 as isize);
                let n = self.results.len();
                let rows = self.list_rows.get();
                if delta < 0 {
                    self.scroll = (self.scroll + 3).min(n.saturating_sub(rows));
                } else {
                    self.scroll = self.scroll.saturating_sub(3);
                }
                (Some(LRESULT(0)), vec![Cmd::RedrawAll])
            }
            WM_KEYDOWN if kind == Kind::Launcher => (Some(LRESULT(0)), self.launcher_key(wp.0 as u16)),
            WM_CHAR if kind == Kind::Launcher => (Some(LRESULT(0)), self.launcher_char(wp.0 as u32)),
            WM_ACTIVATE if kind == Kind::Calendar => {
                if (wp.0 & 0xffff) as u32 == WA_INACTIVE && self.cal_visible {
                    return (Some(LRESULT(0)), vec![Cmd::HideCalendar]);
                }
                (None, vec![])
            }
            WM_MOUSEWHEEL if kind == Kind::Calendar && self.flyout == Flyout::Quick && self.quick_devs.is_some() => {
                // scroll the list of outputs
                let down = hiword(wp.0 as isize) < 0;
                if let Some((v, _, top)) = self.quick_devs.as_mut() {
                    let max = v.len().saturating_sub(crate::draw::QUICK_DEV_ROWS);
                    *top = if down { (*top + 1).min(max) } else { top.saturating_sub(1) };
                }
                (Some(LRESULT(0)), vec![Cmd::RedrawAll])
            }
            WM_MOUSEWHEEL
                if (kind == Kind::Calendar && self.flyout == Flyout::Quick)
                    || (matches!(kind, Kind::Bar(_)) && self.surfs.get(&h).is_some_and(|s| s.hover == Some(Hit::Quick))) =>
            {
                // wheel over the speaker: volume up / down in steps of 2
                let up = hiword(wp.0 as isize) > 0;
                let cur = self.vol.as_ref().map_or(0.0, |v| v.0);
                let next = ((cur * 50.0).round() + if up { 1.0 } else { -1.0 }) / 50.0;
                crate::sysctl::set_volume(next.clamp(0.0, 1.0));
                self.vol = crate::sysctl::volume();
                (Some(LRESULT(0)), vec![Cmd::RedrawAll])
            }
            WM_MOUSEWHEEL if kind == Kind::Calendar => {
                let d = if hiword(wp.0 as isize) < 0 { 1 } else { -1 };
                self.cal_month = crate::calendar::add_months(self.cal_month.0, self.cal_month.1, d);
                (Some(LRESULT(0)), vec![Cmd::RedrawAll])
            }
            WM_KEYDOWN if kind == Kind::Calendar && self.flyout == Flyout::Quick => {
                let step = match wp.0 as u16 {
                    0x1B if self.quick_devs.is_some() => {
                        // Esc: from the outputs back to the panel
                        self.quick_devs = None;
                        return (Some(LRESULT(0)), vec![Cmd::RedrawAll]);
                    }
                    0x1B => return (Some(LRESULT(0)), vec![Cmd::HideCalendar]), // Esc
                    0x26 | 0x27 => 1.0,                                          // Up, Right
                    0x25 | 0x28 => -1.0,                                         // Left, Down
                    _ => return (Some(LRESULT(0)), vec![]),
                };
                let cur = self.vol.as_ref().map_or(0.0, |v| v.0);
                crate::sysctl::set_volume((((cur * 50.0).round() + step) / 50.0).clamp(0.0, 1.0));
                self.vol = crate::sysctl::volume();
                (Some(LRESULT(0)), vec![Cmd::RedrawAll])
            }
            WM_KEYDOWN if kind == Kind::Calendar => {
                let d = match wp.0 as u16 {
                    0x1B => return (Some(LRESULT(0)), vec![Cmd::HideCalendar]), // Esc
                    0x21 | 0x25 => -1,                                          // PgUp, Left
                    0x22 | 0x27 => 1,                                           // PgDn, Right
                    0x24 => {
                        // Home: today
                        let st = unsafe { GetLocalTime() };
                        self.cal_month = (st.wYear as i32, st.wMonth as u32);
                        return (Some(LRESULT(0)), vec![Cmd::RedrawAll]);
                    }
                    _ => 0,
                };
                if d != 0 {
                    self.cal_month = crate::calendar::add_months(self.cal_month.0, self.cal_month.1, d);
                }
                (Some(LRESULT(0)), if d != 0 { vec![Cmd::RedrawAll] } else { vec![] })
            }
            WM_ACTIVATE if kind == Kind::Launcher => {
                if (wp.0 & 0xffff) as u32 == WA_INACTIVE && self.launcher_visible {
                    return (Some(LRESULT(0)), vec![Cmd::HideLauncher]);
                }
                (None, vec![])
            }
            WM_KEYDOWN if kind == Kind::Desktop => {
                let shift = unsafe { GetKeyState(0x10) } < 0;
                let cmds = match (wp.0 as u16, self.desk_sel) {
                    (0x71, Some(i)) => vec![Cmd::Rename(i)],          // F2
                    (0x2E, Some(i)) => vec![Cmd::DeskDelete(i, shift)], // Delete
                    _ => vec![],
                };
                (Some(LRESULT(0)), cmds)
            }
            // The desktop takes focus when clicked (for F2/Delete), as Explorer's
            // does; WM_WINDOWPOSCHANGING keeps it right above Progman.
            WM_MOUSEACTIVATE if kind == Kind::Desktop => (Some(LRESULT(MA_ACTIVATE as isize)), vec![]),
            WM_MOUSEACTIVATE if kind == Kind::Tip || matches!(kind, Kind::Bar(_)) => {
                (Some(LRESULT(MA_NOACTIVATE as isize)), vec![])
            }
            WM_CLOSE if kind == Kind::Settings => {
                self.settings_wnd = None;
                self.surfs.remove(&h);
                unsafe {
                    let _ = DestroyWindow(hwnd);
                }
                (Some(LRESULT(0)), vec![])
            }
            _ => (None, vec![]),
        }
    }
}

// ---------------------------------------------------------------------------

static TASKBAR_CREATED: std::sync::OnceLock<u32> = std::sync::OnceLock::new();

extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    let tbc = *TASKBAR_CREATED.get_or_init(|| unsafe { RegisterWindowMessageW(w!("TaskbarCreated")) });
    // Explorer context menus fill their submenus through the owner window.
    if let Some(r) = shellmenu::handle_menu_msg(msg, wp, lp) {
        return r;
    }
    unsafe {
        match msg {
            WM_ERASEBKGND => return LRESULT(1),
            WM_QUERYENDSESSION => return LRESULT(1),
            WM_ENDSESSION => {
                if wp.0 != 0 {
                    safety::restore_taskbar();
                    safety::log("WM_ENDSESSION: taskbar restored");
                }
                return LRESULT(0);
            }
            WM_WINDOWPOSCHANGING => {
                let is_desktop = with_app(|a| a.desktops.contains(&hwnd)).unwrap_or(false);
                if is_desktop {
                    let wp_ = &mut *(lp.0 as *mut WINDOWPOS);
                    if wp_.flags.0 & SWP_NOZORDER.0 == 0 {
                        wp_.hwndInsertAfter = desktop_insert_after(hwnd);
                    }
                }
                return DefWindowProcW(hwnd, msg, wp, lp);
            }
            _ => {}
        }
        if msg == tbc && tbc != 0 {
            // Our own tray re-broadcast (tray.rs) also lands here: ignore it.
            if tray::own_broadcast() {
                return LRESULT(0);
            }
            // Explorer restarted: hide its new taskbar again, re-register our
            // appbars and make apps re-add their icons to our tray host.
            let (on, is_ctrl) = with_app(|a| (a.shell_on, a.ctrl == hwnd)).unwrap_or((false, false));
            if on && is_ctrl {
                safety::log("TaskbarCreated: explorer restarted, re-hiding");
                run_cmd(Cmd::ExplorerRestarted);
            }
            return LRESULT(0);
        }
        let trace = std::env::var_os("RS_TRACE").is_some();
        if trace { safety::log(&format!("> 0x{msg:x} wp={}", wp.0)); }
        let rr = with_app(|a| a.handle(hwnd, msg, wp, lp));
        if trace { safety::log(&format!("< 0x{msg:x}")); }
        match rr {
            Some((res, cmds)) => {
                run_cmds(cmds);
                if let Some(r) = res {
                    return r;
                }
            }
            None => {
                static BUSY: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
                let n = BUSY.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                if n < 20 || n % 500 == 0 {
                    safety::log(&format!("app busy: msg 0x{msg:x} dropped (#{n})"));
                }
                if msg == WM_PAINT {
                    // App busy (re-entrant call): repaint shortly.
                    let _ = PostMessageW(Some(hwnd), WM_REPAINT, WPARAM(0), LPARAM(0));
                }
            }
        }
        if msg == WM_REPAINT {
            let _ = InvalidateRect(Some(hwnd), None, false);
            return LRESULT(0);
        }
        DefWindowProcW(hwnd, msg, wp, lp)
    }
}
