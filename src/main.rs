#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
mod deskwatch;
mod draw;
mod fullscreen;
mod gfx;
mod icons;
mod monitors;
mod programs;
mod rename;
mod safety;
mod settings;
mod shellmenu;
mod tasks;
mod theme;
mod tray;
mod winkey;

use windows::core::*;
use windows::Win32::Foundation::*;
use windows::Win32::System::Com::*;
use windows::Win32::System::Console::SetConsoleCtrlHandler;
use windows::Win32::System::Threading::CreateMutexW;
use windows::Win32::UI::WindowsAndMessaging::*;

unsafe extern "system" fn ctrl_handler(_ctrl: u32) -> BOOL {
    // Ctrl+C / Ctrl+Break / console close: restore before the process dies.
    safety::restore_taskbar();
    safety::log("console ctrl event: taskbar restored");
    std::process::exit(0);
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    match args.get(1).map(|s| s.as_str()) {
        Some("--restore") => {
            safety::cli_restore();
            return;
        }
        Some("--exit") => {
            // Ask a running instance to exit cleanly (restores the taskbar).
            unsafe {
                if let Ok(h) = FindWindowW(w!("RetroShellCtrl"), PCWSTR::null()) {
                    let _ = PostMessageW(Some(h), app::WM_EXIT_REQ, WPARAM(0), LPARAM(0));
                }
            }
            return;
        }
        Some("--watchdog") => {
            if let Some(pid) = args.get(2).and_then(|p| p.parse().ok()) {
                safety::run_watchdog(pid);
            }
            return;
        }
        Some("--list-tasks") => {
            let mut v = Vec::new();
            tasks::refresh(&mut v);
            for t in v {
                println!("{:>10} {}", t.hwnd, t.title);
            }
            return;
        }
        Some("--help") | Some("-h") => {
            println!("retro-shell [--restore | --exit]\n  Ctrl+Win+T toggles shell / normal Windows.\n  --restore  bring the Windows taskbar back and exit.");
            return;
        }
        _ => {}
    }

    // Single instance.
    unsafe {
        let m = CreateMutexW(None, true, safety::INSTANCE_MUTEX);
        if m.is_err() || GetLastError() == ERROR_ALREADY_EXISTS {
            MessageBoxW(None, w!("Retro Shell is already running.\nCtrl+Win+T toggles it."), w!("Retro Shell"), MB_OK | MB_ICONINFORMATION);
            return;
        }
        std::mem::forget(m); // held for the life of the process
    }

    // A previous run died with the taskbar hidden: restore first.
    if safety::taskbar_hidden_flag() {
        safety::log("startup: stale hidden state found -> restoring first");
        safety::restore_taskbar();
    }

    let default_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        safety::restore_taskbar();
        safety::log(&format!("PANIC: {info} -> taskbar restored"));
        default_hook(info);
    }));
    unsafe {
        let _ = SetConsoleCtrlHandler(Some(ctrl_handler), true);
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
    }

    if args.iter().any(|a| a == "--panic-test") {
        app::PANIC_TEST.store(true, std::sync::atomic::Ordering::Relaxed);
    }
    safety::log("start");
    safety::spawn_watchdog();

    let code = std::panic::catch_unwind(app::run).unwrap_or(1);
    safety::restore_taskbar();
    safety::log("exit: leaving main");
    std::process::exit(code);
}
