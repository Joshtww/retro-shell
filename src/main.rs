#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
mod appid;
mod calendar;
mod deskwatch;
mod draw;
mod fullscreen;
mod gfx;
mod icons;
mod install;
mod monitors;
mod programs;
mod rename;
mod safety;
mod settings;
mod shellmenu;
mod sysctl;
mod tasks;
mod theme;
mod tray;
mod update;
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
                safety::run_watchdog(pid, args.get(3).map(std::path::PathBuf::from));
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
        Some("--install") => {
            unsafe {
                let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
            }
            match install::install() {
                Ok(()) => {
                    let _ = std::process::Command::new(install::installed_exe()).spawn();
                }
                Err(e) => eprintln!("install failed: {e}"),
            }
            return;
        }
        Some("--uninstall") => {
            install::uninstall(args.iter().any(|a| a == "--quiet"));
            return;
        }
        Some("--release-keygen") => {
            match update::keygen() {
                Ok(s) => println!("{s}"),
                Err(e) => eprintln!("{e}"),
            }
            return;
        }
        Some("--release-sign") => {
            match (args.get(2), args.get(3)) {
                (Some(exe), Some(ver)) => match update::sign(exe, ver) {
                    Ok(out) => println!("signed: {out}"),
                    Err(e) => {
                        eprintln!("{e}");
                        std::process::exit(1);
                    }
                },
                _ => eprintln!("usage: --release-sign <exe> <version>"),
            }
            return;
        }
        Some("--release-verify") => {
            let ok = matches!((args.get(2), args.get(3)), (Some(e), Some(v)) if update::verify_file(e, v));
            println!("{}", if ok { "signature OK" } else { "signature BAD" });
            std::process::exit(if ok { 0 } else { 1 });
        }
        Some("--taskbar-pins") => {
            // diagnostics: what the taskbar pins are seeded from
            unsafe {
                let _ = windows::Win32::System::Com::CoInitializeEx(None, windows::Win32::System::Com::COINIT_APARTMENTTHREADED);
            }
            let mut progs = programs::scan();
            let t = programs::windows_taskbar_pins(&progs);
            for i in programs::resolve(&mut progs, &t) {
                let p = &progs[i];
                println!("{}{}  ->  {}", p.name, if p.extra { " (extra)" } else { "" }, p.target);
            }
            return;
        }
        Some("--taskbar-match") => {
            // diagnostics: which taskbar pin each open window is shown on
            unsafe {
                let _ = windows::Win32::System::Com::CoInitializeEx(None, windows::Win32::System::Com::COINIT_APARTMENTTHREADED);
            }
            let mut progs = programs::scan();
            let t = programs::windows_taskbar_pins(&progs);
            let pins: Vec<_> = programs::resolve(&mut progs, &t).into_iter().map(|i| appid::program(&progs[i].target, &progs[i].name)).collect();
            for p in &pins {
                println!("pin {p:?}");
            }
            let mut v = Vec::new();
            tasks::refresh(&mut v);
            for t in v {
                let w = appid::window(HWND(t.hwnd as *mut _), &t.title);
                let m = appid::best(&w, pins.iter().enumerate()).map_or("-", |i| pins[i].name.as_str());
                println!("[{m}] {w:?}");
            }
            return;
        }
        Some("--sys-status") => {
            // diagnostics: what Quick Settings reads
            println!("{}", sysctl::diagnose());
            return;
        }
        Some("--check-update") => {
            match update::check() {
                Ok(Some(u)) => println!("update available: {}", u.version),
                Ok(None) => println!("up to date ({})", update::VERSION),
                Err(e) => println!("check failed: {e}"),
            }
            return;
        }
        Some("--version") => {
            println!("{}", update::VERSION);
            return;
        }
        Some("--help") | Some("-h") => {
            println!("retro-shell [--restore | --exit | --install | --uninstall | --version]\n  Ctrl+Win+T toggles shell / normal Windows.\n  --restore  bring the Windows taskbar back and exit.");
            return;
        }
        _ => {}
    }

    // The setup download: offer to install rather than run from Downloads.
    if install::looks_like_setup() && !install::is_installed_copy() {
        unsafe {
            let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        }
        install::run_setup();
        return;
    }

    // Single instance. Right after an update the old copy may still be
    // closing: wait for it rather than refuse.
    let updated = args.iter().any(|a| a == "--updated");
    unsafe {
        let mut m = CreateMutexW(None, true, safety::INSTANCE_MUTEX);
        let mut tries = 0;
        while updated && tries < 50 && m.as_ref().is_ok() && GetLastError() == ERROR_ALREADY_EXISTS {
            if let Ok(h) = m {
                let _ = CloseHandle(h);
            }
            std::thread::sleep(std::time::Duration::from_millis(200));
            tries += 1;
            m = CreateMutexW(None, true, safety::INSTANCE_MUTEX);
        }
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
    safety::log(&format!("start {}{}", update::VERSION, if updated { " (just updated)" } else { "" }));
    if install::is_installed_copy() {
        install::register(); // keeps the version in Settings > Apps current
        std::thread::spawn(update::cleanup_old);
    }
    safety::spawn_watchdog();

    let code = std::panic::catch_unwind(app::run).unwrap_or(1);
    safety::restore_taskbar();
    safety::log("exit: leaving main");
    std::process::exit(code);
}
