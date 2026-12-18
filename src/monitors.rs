//! Display enumeration. Index 0 is always the primary monitor; the rest are
//! ordered left to right, then top to bottom.

use windows::core::BOOL;
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::UI::HiDpi::*;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Mon {
    pub hmon: isize,
    /// Full monitor rectangle in virtual-screen physical pixels.
    pub rect: RECT,
    pub dpi: u32,
    pub primary: bool,
}

impl Mon {
    pub fn size(&self) -> (i32, i32) {
        (self.rect.right - self.rect.left, self.rect.bottom - self.rect.top)
    }
}

unsafe extern "system" fn cb(hmon: HMONITOR, _hdc: HDC, _rc: *mut RECT, lp: LPARAM) -> BOOL {
    let v = &mut *(lp.0 as *mut Vec<Mon>);
    let mut mi = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
    if GetMonitorInfoW(hmon, &mut mi).as_bool() {
        let (mut dx, mut dy) = (96u32, 96u32);
        if GetDpiForMonitor(hmon, MDT_EFFECTIVE_DPI, &mut dx, &mut dy).is_err() {
            dx = 96;
        }
        v.push(Mon { hmon: hmon.0 as isize, rect: mi.rcMonitor, dpi: dx, primary: mi.dwFlags & 1 != 0 /* MONITORINFOF_PRIMARY */ });
    }
    BOOL(1)
}

pub fn enumerate() -> Vec<Mon> {
    let mut v: Vec<Mon> = Vec::new();
    unsafe {
        let _ = EnumDisplayMonitors(None, None, Some(cb), LPARAM(&mut v as *mut _ as isize));
    }
    v.sort_by_key(|m| (!m.primary, m.rect.left, m.rect.top));
    if v.is_empty() {
        // Should never happen; fall back to the primary screen metrics.
        use windows::Win32::UI::WindowsAndMessaging::*;
        let (w, h) = unsafe { (GetSystemMetrics(SM_CXSCREEN), GetSystemMetrics(SM_CYSCREEN)) };
        v.push(Mon { hmon: 0, rect: RECT { left: 0, top: 0, right: w, bottom: h }, dpi: 96, primary: true });
    }
    v
}

/// Index into `mons` of the monitor a window is on (nearest; for a minimized
/// window Windows uses its restored position).
pub fn index_of_window(mons: &[Mon], hwnd: HWND) -> usize {
    let hm = unsafe { MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST) };
    mons.iter().position(|m| m.hmon == hm.0 as isize).unwrap_or(0)
}
