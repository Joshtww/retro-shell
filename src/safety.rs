//! Taskbar hide/restore + crash safety.
//!
//! Invariant: whenever the real taskbar is hidden by us, `restore-state.txt`
//! exists in the data dir and records the taskbar's original AppBar state.
//! Every restore path (normal exit, panic, WM_ENDSESSION, watchdog, `--restore`,
//! next launch, RunOnce at next logon) calls `restore_taskbar()`, which is idempotent.

use std::path::PathBuf;
use windows::core::*;
use windows::Win32::Foundation::*;
use windows::Win32::System::Registry::*;
use windows::Win32::System::Threading::*;
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::*;

pub const INSTANCE_MUTEX: PCWSTR = w!("Local\\RetroShell.Instance.v1");
const RUNONCE_KEY: PCWSTR = w!("Software\\Microsoft\\Windows\\CurrentVersion\\RunOnce");
const RUNONCE_VALUE: PCWSTR = w!("RetroShellRestore");

pub fn data_dir() -> PathBuf {
    let base = std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(|| std::env::temp_dir());
    let d = base.join("RetroShell");
    let _ = std::fs::create_dir_all(&d);
    d
}

fn state_path() -> PathBuf {
    data_dir().join("restore-state.txt")
}

pub fn log(msg: &str) {
    use std::io::Write;
    if let Ok(mut f) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(data_dir().join("retro-shell.log"))
    {
        let t = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        let _ = writeln!(f, "[{t}] pid {} {msg}", std::process::id());
    }
}

pub fn taskbar_windows() -> Vec<HWND> {
    let mut v = Vec::new();
    unsafe {
        // Our own tray host has this class too (tray.rs): skip windows of this process.
        let mut after: Option<HWND> = None;
        for _ in 0..8 {
            match FindWindowExW(None, after, w!("Shell_TrayWnd"), PCWSTR::null()) {
                Ok(h) if !h.is_invalid() => {
                    let mut pid = 0u32;
                    GetWindowThreadProcessId(h, Some(&mut pid));
                    if pid != std::process::id() {
                        v.push(h);
                        break;
                    }
                    after = Some(h);
                }
                _ => break,
            }
        }
        let mut after: Option<HWND> = None;
        for _ in 0..16 {
            match FindWindowExW(None, after, w!("Shell_SecondaryTrayWnd"), PCWSTR::null()) {
                Ok(h) if !h.is_invalid() => {
                    v.push(h);
                    after = Some(h);
                }
                _ => break,
            }
        }
    }
    v
}

fn appbar_state() -> u32 {
    unsafe {
        let mut abd = APPBARDATA {
            cbSize: std::mem::size_of::<APPBARDATA>() as u32,
            ..Default::default()
        };
        if let Some(h) = taskbar_windows().first() {
            abd.hWnd = *h;
        }
        SHAppBarMessage(ABM_GETSTATE, &mut abd) as u32
    }
}

fn set_appbar_state(state: u32) {
    unsafe {
        let mut abd = APPBARDATA {
            cbSize: std::mem::size_of::<APPBARDATA>() as u32,
            ..Default::default()
        };
        if let Some(h) = taskbar_windows().first() {
            abd.hWnd = *h;
        }
        abd.lParam = LPARAM(state as isize);
        SHAppBarMessage(ABM_SETSTATE, &mut abd);
    }
}

fn read_saved_state() -> Option<u32> {
    std::fs::read_to_string(state_path())
        .ok()
        .and_then(|s| s.trim().parse().ok())
}

pub fn taskbar_hidden_flag() -> bool {
    state_path().exists()
}

/// Hide the Windows taskbar(s). Records the original state first.
pub fn hide_taskbar() {
    let saved = read_saved_state();
    let orig = match saved {
        Some(s) => s,
        None => {
            let s = appbar_state();
            // Write the restore record BEFORE touching anything.
            let _ = std::fs::write(state_path(), format!("{s}"));
            set_runonce(true);
            log(&format!("hide: saved original appbar state {s}"));
            s
        }
    };
    // Auto-hide releases the taskbar's work-area reservation, so our own
    // AppBar (and maximised windows) get the full screen edge.
    let ah = ABS_AUTOHIDE;
    if appbar_state() & ah == 0 {
        set_appbar_state(orig | ah);
    }
    for h in taskbar_windows() {
        unsafe {
            if IsWindowVisible(h).as_bool() {
                let _ = ShowWindow(h, SW_HIDE);
            }
        }
    }
}

/// Re-hide if Explorer brought the taskbar back (auto-hide hover, explorer restart...).
pub fn enforce_hidden() {
    for h in taskbar_windows() {
        unsafe {
            if IsWindowVisible(h).as_bool() {
                let _ = ShowWindow(h, SW_HIDE);
            }
        }
    }
}

/// Restore the Windows taskbar. Idempotent and safe to call from any path.
pub fn restore_taskbar() {
    if let Some(orig) = read_saved_state() {
        set_appbar_state(orig);
        log(&format!("restore: appbar state -> {orig}"));
    }
    for h in taskbar_windows() {
        unsafe {
            let _ = ShowWindow(h, SW_SHOWNA);
        }
    }
    let _ = std::fs::remove_file(state_path());
    set_runonce(false);
}

/// While the taskbar is hidden, a RunOnce entry restores it at next logon
/// (covers power loss / forced shutdown while hidden).
fn set_runonce(on: bool) {
    unsafe {
        if on {
            let exe = std::env::current_exe().unwrap_or_default();
            let cmd = format!("\"{}\" --restore", exe.display());
            let w: Vec<u16> = cmd.encode_utf16().chain(Some(0)).collect();
            let _ = RegSetKeyValueW(
                HKEY_CURRENT_USER,
                RUNONCE_KEY,
                RUNONCE_VALUE,
                REG_SZ.0,
                Some(w.as_ptr() as *const _),
                (w.len() * 2) as u32,
            );
        } else {
            let _ = RegDeleteKeyValueW(HKEY_CURRENT_USER, RUNONCE_KEY, RUNONCE_VALUE);
        }
    }
}

pub fn other_instance_running() -> bool {
    unsafe {
        match OpenMutexW(SYNCHRONIZATION_SYNCHRONIZE, false, INSTANCE_MUTEX) {
            Ok(h) => {
                let _ = CloseHandle(h);
                true
            }
            Err(_) => false,
        }
    }
}

/// `--restore` entry point: restore unless a live shell instance owns the taskbar.
pub fn cli_restore() {
    if other_instance_running() {
        log("--restore: shell instance running, skipped");
        return;
    }
    restore_taskbar();
    log("--restore: done");
}

/// Spawn a watchdog copy of ourselves (different exe name so `taskkill /im retro-shell.exe`
/// does not take it down too). It waits for our process to die and restores the taskbar.
pub fn spawn_watchdog() {
    use std::os::windows::process::CommandExt;
    let Ok(exe) = std::env::current_exe() else { return };
    let wd = data_dir().join("retro-shell-watchdog.exe");
    let need_copy = match (std::fs::metadata(&exe), std::fs::metadata(&wd)) {
        (Ok(a), Ok(b)) => a.len() != b.len() || a.modified().ok() > b.modified().ok(),
        _ => true,
    };
    // After an update the previous watchdog may still be running from that
    // file for a moment (it exits once its parent is gone): retry, and never
    // fall back to a stale copy from another version.
    let mut fresh = !need_copy;
    for _ in 0..if need_copy { 20 } else { 0 } {
        if std::fs::copy(&exe, &wd).is_ok() {
            fresh = true;
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(250));
    }
    if !fresh {
        log("watchdog copy failed; using main exe");
    }
    let target = if fresh { wd } else { exe };
    const DETACHED_PROCESS: u32 = 0x0000_0008;
    const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
    const CREATE_BREAKAWAY_FROM_JOB: u32 = 0x0100_0000;
    let pid = std::process::id().to_string();
    let r = std::process::Command::new(&target)
        .args(["--watchdog", &pid])
        .creation_flags(DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP | CREATE_BREAKAWAY_FROM_JOB)
        .spawn();
    let r = match r {
        Ok(c) => Ok(c),
        Err(_) => std::process::Command::new(&target)
            .args(["--watchdog", &pid])
            .creation_flags(DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP)
            .spawn(),
    };
    match r {
        Ok(c) => log(&format!("watchdog spawned pid {}", c.id())),
        Err(e) => log(&format!("watchdog spawn FAILED: {e}")),
    }
}

pub fn run_watchdog(parent: u32) {
    unsafe {
        let Ok(h) = OpenProcess(PROCESS_SYNCHRONIZE, false, parent) else {
            log("watchdog: cannot open parent; restoring now");
            if !other_instance_running() {
                restore_taskbar();
            }
            return;
        };
        WaitForSingleObject(h, INFINITE);
        let _ = CloseHandle(h);
        // Give a restarting instance a moment to claim the mutex.
        std::thread::sleep(std::time::Duration::from_millis(400));
        if other_instance_running() {
            log("watchdog: parent gone, but another instance is running; no restore");
            return;
        }
        if taskbar_hidden_flag() {
            log("watchdog: parent died without restoring -> restoring taskbar");
        }
        restore_taskbar();
    }
}
