//! Per-user install (no admin rights): the exe copies itself to
//! `%LOCALAPPDATA%\Programs\RetroShell`, adds a Start menu shortcut and an
//! entry in Settings > Apps (uninstall), and starts with Windows.
//!
//! The download is the same exe named `RetroShell-Setup-<version>.exe`: run
//! under a name with "setup" in it, it offers to install instead of starting.

use std::path::PathBuf;
use windows::core::*;
use windows::Win32::Foundation::*;
use windows::Win32::System::Com::*;
use windows::Win32::System::Registry::*;
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::*;

const UNINSTALL_KEY: PCWSTR = w!("Software\\Microsoft\\Windows\\CurrentVersion\\Uninstall\\RetroShell");

pub fn install_dir() -> PathBuf {
    let base = std::env::var_os("LOCALAPPDATA").map(PathBuf::from).unwrap_or_else(std::env::temp_dir);
    base.join("Programs").join("RetroShell")
}

pub fn installed_exe() -> PathBuf {
    install_dir().join("retro-shell.exe")
}

fn same_path(a: &std::path::Path, b: &std::path::Path) -> bool {
    a.to_string_lossy().eq_ignore_ascii_case(&b.to_string_lossy())
}

/// Is this process the installed copy?
pub fn is_installed_copy() -> bool {
    std::env::current_exe().map(|e| same_path(&e, &installed_exe())).unwrap_or(false)
}

/// Started as the setup download (a name with "setup" in it)?
pub fn looks_like_setup() -> bool {
    std::env::current_exe()
        .ok()
        .and_then(|e| e.file_name().map(|n| n.to_string_lossy().to_lowercase()))
        .is_some_and(|n| n.contains("setup"))
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(Some(0)).collect()
}

fn ask(text: &str, flags: MESSAGEBOX_STYLE) -> MESSAGEBOX_RESULT {
    let t = wide(text);
    unsafe { MessageBoxW(None, PCWSTR(t.as_ptr()), w!("Retro Shell setup"), flags | MB_TOPMOST | MB_SETFOREGROUND) }
}

/// The setup download was opened: offer to install.
pub fn run_setup() {
    let installed = installed_exe().exists();
    let text = format!(
        "{} Retro Shell {} for this Windows user?\n\n\
         It replaces the taskbar, Start menu and desktop while it runs. Ctrl+Win+T switches back to \
         normal Windows at any time, and it starts each time you sign in (you can turn that off in its Settings).\n\n\
         No administrator rights are needed. Uninstall it from Settings > Apps.",
        if installed { "Update" } else { "Install" },
        crate::update::VERSION
    );
    if ask(&text, MB_YESNO | MB_ICONQUESTION) != IDYES {
        return;
    }
    match install() {
        Ok(()) => {
            let _ = std::process::Command::new(installed_exe()).spawn();
        }
        Err(e) => {
            ask(&format!("Retro Shell couldn't be installed:\n{e}"), MB_OK | MB_ICONERROR);
        }
    }
}

/// Ask a running Retro Shell to exit (it restores the taskbar) and wait.
fn stop_running() {
    unsafe {
        let Ok(h) = FindWindowW(w!("RetroShellCtrl"), PCWSTR::null()) else { return };
        let _ = PostMessageW(Some(h), crate::app::WM_EXIT_REQ, WPARAM(0), LPARAM(0));
        for _ in 0..60 {
            std::thread::sleep(std::time::Duration::from_millis(200));
            if FindWindowW(w!("RetroShellCtrl"), PCWSTR::null()).is_err() {
                break;
            }
        }
        std::thread::sleep(std::time::Duration::from_millis(500));
    }
}

/// Copy this exe into place, add the shortcut, the Apps entry and autostart.
pub fn install() -> std::result::Result<(), String> {
    let me = std::env::current_exe().map_err(|e| e.to_string())?;
    let dst = installed_exe();
    stop_running();
    std::fs::create_dir_all(install_dir()).map_err(|e| e.to_string())?;
    if !same_path(&me, &dst) {
        let mut last = String::new();
        let mut ok = false;
        for _ in 0..10 {
            match std::fs::copy(&me, &dst) {
                Ok(_) => {
                    ok = true;
                    break;
                }
                Err(e) => last = e.to_string(),
            }
            std::thread::sleep(std::time::Duration::from_millis(300));
        }
        if !ok {
            return Err(format!("copying to {}: {last}", dst.display()));
        }
    }
    shortcut(&dst).map_err(|e| format!("Start menu shortcut: {e}"))?;
    register_with(&dst);
    let mut s = crate::settings::Settings::load();
    s.start_with_windows = true;
    s.save();
    crate::settings::set_autostart_path(true, &dst);
    crate::safety::log(&format!("installed {} to {}", crate::update::VERSION, dst.display()));
    Ok(())
}

fn start_menu_link() -> Option<PathBuf> {
    crate::programs::known_folder(&FOLDERID_Programs).map(|p| p.join("Retro Shell.lnk"))
}

fn shortcut(target: &std::path::Path) -> windows::core::Result<()> {
    let Some(lnk) = start_menu_link() else { return Ok(()) };
    unsafe {
        let sl: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER)?;
        sl.SetPath(PCWSTR(wide(&target.to_string_lossy()).as_ptr()))?;
        sl.SetWorkingDirectory(PCWSTR(wide(&install_dir().to_string_lossy()).as_ptr()))?;
        sl.SetDescription(w!("Retro Shell: a retro taskbar, Start menu and desktop"))?;
        let pf: IPersistFile = sl.cast()?;
        pf.Save(PCWSTR(wide(&lnk.to_string_lossy()).as_ptr()), true)?;
    }
    Ok(())
}

fn set_str(key: HKEY, name: &str, val: &str) {
    let (n, v) = (wide(name), wide(val));
    unsafe {
        let _ = RegSetValueExW(key, PCWSTR(n.as_ptr()), None, REG_SZ, Some(std::slice::from_raw_parts(v.as_ptr() as *const u8, v.len() * 2)));
    }
}

fn set_dword(key: HKEY, name: &str, val: u32) {
    let n = wide(name);
    unsafe {
        let _ = RegSetValueExW(key, PCWSTR(n.as_ptr()), None, REG_DWORD, Some(&val.to_le_bytes()));
    }
}

/// Write (or refresh, after an update) the Settings > Apps entry.
pub fn register() {
    if is_installed_copy() {
        register_with(&installed_exe());
    }
}

fn register_with(exe: &std::path::Path) {
    unsafe {
        let mut key = HKEY::default();
        if RegCreateKeyExW(HKEY_CURRENT_USER, UNINSTALL_KEY, None, PCWSTR::null(), REG_OPTION_NON_VOLATILE, KEY_WRITE, None, &mut key, None)
            .is_err()
        {
            return;
        }
        let e = exe.to_string_lossy();
        set_str(key, "DisplayName", "Retro Shell");
        set_str(key, "DisplayVersion", crate::update::VERSION);
        set_str(key, "Publisher", "Retro Shell");
        set_str(key, "DisplayIcon", &e);
        set_str(key, "InstallLocation", &install_dir().to_string_lossy());
        set_str(key, "UninstallString", &format!("\"{e}\" --uninstall"));
        set_str(key, "URLInfoAbout", &format!("https://github.com/{}", crate::update::REPO));
        let kb = std::fs::metadata(exe).map(|m| (m.len() / 1024) as u32).unwrap_or(0);
        set_dword(key, "EstimatedSize", kb);
        set_dword(key, "NoModify", 1);
        set_dword(key, "NoRepair", 1);
        let _ = RegCloseKey(key);
    }
}

/// `--uninstall` (from Settings > Apps). `quiet`: no questions, settings kept.
pub fn uninstall(quiet: bool) {
    if !quiet && ask("Uninstall Retro Shell?\n\nYour normal Windows taskbar comes back.", MB_YESNO | MB_ICONQUESTION) != IDYES {
        return;
    }
    stop_running();
    crate::safety::restore_taskbar();
    crate::settings::set_autostart_path(false, &installed_exe());
    if let Some(l) = start_menu_link() {
        let _ = std::fs::remove_file(l);
    }
    unsafe {
        let _ = RegDeleteTreeW(HKEY_CURRENT_USER, UNINSTALL_KEY);
    }
    let keep = quiet || ask("Keep your Retro Shell settings (theme, pins, icon positions) in case you install it again?", MB_YESNO | MB_ICONQUESTION) == IDYES;
    crate::safety::log("uninstalled");
    // this exe (and maybe the data folder's watchdog copy) can't delete itself
    // while running: a hidden cmd does it a moment after we exit
    use std::os::windows::process::CommandExt;
    let mut cmd = format!("ping -n 3 127.0.0.1 >nul & rmdir /s /q \"{}\"", install_dir().display());
    if !keep {
        cmd.push_str(&format!(" & rmdir /s /q \"{}\"", crate::safety::data_dir().display()));
    }
    let _ = std::process::Command::new("cmd").raw_arg(format!("/c {cmd}")).creation_flags(0x0800_0000).spawn();
    if !quiet {
        ask("Retro Shell has been uninstalled.", MB_OK | MB_ICONINFORMATION);
    }
}
