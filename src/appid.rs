//! Which app a window belongs to, to show it on its taskbar pin.
//!
//! A window and a pin are the same app when their AppUserModelIDs are equal, or
//! else when the pin starts the program that owns the window.

use windows::core::*;
use windows::Win32::Foundation::*;
use windows::Win32::Storage::EnhancedStorage::*;
use windows::Win32::Storage::Packaging::Appx::GetApplicationUserModelId;
use windows::Win32::System::Com::CoTaskMemFree;
use windows::Win32::System::Threading::*;
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::*;

use crate::icons;

const EXPLORER: &str = "microsoft.windows.explorer";

/// Programs that only host what their arguments name.
const HOSTS: &[&str] = &[
    "mmc.exe", "cmd.exe", "powershell.exe", "pwsh.exe", "rundll32.exe", "control.exe", "python.exe", "pythonw.exe",
    "java.exe", "javaw.exe", "wscript.exe", "mshta.exe", "wt.exe",
];

/// All in lower case; empty when unknown.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct WinId {
    pub title: String,
    pub exe: String,
    pub aumid: String,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct ProgId {
    pub name: String,
    pub exe: String,
    pub aumid: String,
    pub args: String,
}

fn file_name(p: &str) -> &str {
    p.rsplit('\\').next().unwrap_or(p)
}

fn dir(p: &str) -> &str {
    p.rfind('\\').map_or("", |i| &p[..i + 1])
}

/// The id Windows gives the process of a Store app.
fn process_aumid(hwnd: HWND) -> Option<String> {
    unsafe {
        let mut pid = 0u32;
        GetWindowThreadProcessId(hwnd, Some(&mut pid));
        let hp = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let mut buf = [0u16; 256];
        let mut n = buf.len() as u32;
        let r = GetApplicationUserModelId(hp, &mut n, Some(PWSTR(buf.as_mut_ptr())));
        let _ = CloseHandle(hp);
        (r == ERROR_SUCCESS && n > 1).then(|| String::from_utf16_lossy(&buf[..n as usize - 1]))
    }
}

pub fn window(hwnd: HWND, title: &str) -> WinId {
    let mut id = WinId { title: title.to_lowercase(), ..Default::default() };
    let mut cls = [0u16; 64];
    let n = unsafe { GetClassNameW(hwnd, &mut cls) };
    let class = String::from_utf16_lossy(&cls[..n.max(0) as usize]);
    let lower = |s: Option<String>| s.unwrap_or_default().to_lowercase();
    unsafe {
        match class.as_str() {
            "CabinetWClass" => id.aumid = EXPLORER.into(),
            "ApplicationFrameWindow" => {
                // the frame is Windows' own process: ask the app inside it
                let core = FindWindowExW(Some(hwnd), None, w!("Windows.UI.Core.CoreWindow"), PCWSTR::null()).ok();
                id.aumid = lower(icons::window_aumid(hwnd).or_else(|| core.and_then(|c| icons::window_aumid(c).or_else(|| process_aumid(c)))));
            }
            _ => {
                id.exe = lower(icons::process_path(hwnd));
                id.aumid = lower(icons::window_aumid(hwnd));
                // (a program started by a Store app can inherit its identity)
                if id.aumid.is_empty() && id.exe.contains("\\windowsapps\\") {
                    id.aumid = lower(process_aumid(hwnd));
                }
            }
        }
    }
    id
}

pub fn program(target: &str, name: &str) -> ProgId {
    let mut id = ProgId { name: name.to_lowercase(), ..Default::default() };
    let t = target.to_lowercase();
    if t.ends_with(".exe") && !t.starts_with("shell:") {
        id.exe = t;
        return id;
    }
    let wt: Vec<u16> = target.encode_utf16().chain(Some(0)).collect();
    unsafe {
        if let Ok(item) = SHCreateItemFromParsingName::<_, _, IShellItem2>(PCWSTR(wt.as_ptr()), None) {
            let get = |k: &PROPERTYKEY| -> String {
                let Ok(p) = item.GetString(k) else { return String::new() };
                let s = p.to_string().unwrap_or_default().to_lowercase();
                CoTaskMemFree(Some(p.0 as *const _));
                s
            };
            id.exe = get(&PKEY_Link_TargetParsingPath);
            id.args = get(&PKEY_Link_Arguments);
            id.aumid = get(&PKEY_AppUserModel_ID);
        }
    }
    if let Some(a) = t.strip_prefix("shell:appsfolder\\") {
        id.aumid = a.to_string();
    }
    if file_name(&id.exe) == "explorer.exe" && id.args.is_empty() && id.aumid.is_empty() {
        id.aumid = EXPLORER.into();
    }
    id
}

/// How surely the window is the pin's app (0: it is not).
pub fn score(w: &WinId, p: &ProgId) -> u32 {
    if !w.aumid.is_empty() && w.aumid == p.aumid {
        return 4;
    }
    // web apps run in the browser's program, and are told apart by id only
    if w.aumid.contains("_crx_") || p.args.contains("--app-id=") || p.args.contains("--app=") {
        return 0;
    }
    if w.exe.is_empty() || p.exe.is_empty() || p.aumid.contains('!') {
        return 0;
    }
    let (wf, pf) = (file_name(&w.exe), file_name(&p.exe));
    if pf == "explorer.exe" {
        return 0;
    }
    // started through an updater: "Update.exe --processStart App.exe"
    if let Some((_, rest)) = p.args.split_once("--processstart") {
        let app = rest.trim_start_matches(['=', ' ', '"']).split(['"', ' ']).next().unwrap_or("");
        return if app == wf && w.exe.starts_with(dir(&p.exe)) { 3 } else { 0 };
    }
    if w.exe == p.exe {
        if !p.args.is_empty() && HOSTS.contains(&pf) {
            return if w.title.contains(&p.name) { 2 } else { 0 };
        }
        return 3;
    }
    // a helper that owns the app's window (steam.exe -> steamwebhelper.exe)
    let stem = pf.trim_end_matches(".exe");
    let wstem = wf.trim_end_matches(".exe");
    // ... or a launcher and its app (lastwarlauncher.exe -> lastwar.exe)
    let related = (stem.len() >= 4 && wstem.starts_with(stem)) || (wstem.len() >= 4 && stem.starts_with(wstem));
    if related && w.exe.starts_with(dir(&p.exe)) {
        return 1;
    }
    0
}

/// The pin a window belongs to (the surest; the first of equals).
pub fn best<'a>(w: &WinId, pins: impl Iterator<Item = (usize, &'a ProgId)>) -> Option<usize> {
    let mut top = (0, None);
    for (i, p) in pins {
        let s = score(w, p);
        if s > top.0 {
            top = (s, Some(i));
        }
    }
    top.1
}

#[cfg(test)]
mod tests {
    use super::*;

    fn w(exe: &str, aumid: &str, title: &str) -> WinId {
        WinId { title: title.into(), exe: exe.into(), aumid: aumid.into() }
    }
    fn p(name: &str, exe: &str, aumid: &str, args: &str) -> ProgId {
        ProgId { name: name.into(), exe: exe.into(), aumid: aumid.into(), args: args.into() }
    }

    #[test]
    fn windows_find_their_pin() {
        let pins = [
            p("chrome", r"c:\pf\chrome\chrome.exe", "chrome", ""),
            p("mail", r"c:\pf\chrome\chrome_proxy.exe", "chrome._crx_abc", "--app-id=abc"),
            p("discord", r"c:\u\discord\update.exe", "com.squirrel.discord.discord", "--processstart discord.exe"),
            p("steam", r"c:\steam\steam.exe", "", ""),
            p("event viewer", r"c:\windows\system32\mmc.exe", "", "eventvwr.msc"),
            p("file explorer", "", EXPLORER, ""),
        ];
        let find = |x: WinId| best(&x, pins.iter().enumerate());
        assert_eq!(find(w(r"c:\pf\chrome\chrome.exe", "chrome.default", "")), Some(0));
        assert_eq!(find(w(r"c:\pf\chrome\chrome.exe", "chrome._crx_abc", "")), Some(1));
        assert_eq!(find(w(r"c:\pf\chrome\chrome.exe", "chrome._crx_other", "")), None);
        assert_eq!(find(w(r"c:\u\discord\app-1.0\discord.exe", "", "")), Some(2));
        assert_eq!(find(w(r"c:\steam\bin\cef\steamwebhelper.exe", "", "")), Some(3));
        assert_eq!(find(w(r"c:\steam\steamapps\common\game\game.exe", "", "")), None);
        assert_eq!(find(w(r"c:\windows\system32\mmc.exe", "", "event viewer")), Some(4));
        assert_eq!(find(w(r"c:\windows\system32\mmc.exe", "", "services")), None);
        assert_eq!(find(w("", EXPLORER, "downloads")), Some(5));
    }
}
