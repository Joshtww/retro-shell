//! Installed programs (Start Menu folders + AppsFolder for Store apps) and
//! desktop items. Launching via ShellExecute.

use std::path::{Path, PathBuf};
use windows::core::*;
use windows::Win32::System::Com::*;
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::*;

#[derive(Clone, Debug)]
pub struct Program {
    pub name: String,
    pub lname: String,
    /// File path, or "shell:AppsFolder\\<AUMID>".
    pub target: String,
    /// Added only to be pinned (a taskbar shortcut that is not in the Start
    /// Menu): never listed in All apps or search.
    pub extra: bool,
}

pub fn known_folder(id: &GUID) -> Option<PathBuf> {
    unsafe {
        let p = SHGetKnownFolderPath(id, KF_FLAG_DEFAULT, None).ok()?;
        let s = p.to_string().ok();
        CoTaskMemFree(Some(p.0 as *const _));
        s.map(PathBuf::from)
    }
}

fn walk(dir: &Path, out: &mut Vec<Program>, depth: u32) {
    if depth > 6 {
        return;
    }
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    for e in rd.flatten() {
        let p = e.path();
        if p.is_dir() {
            walk(&p, out, depth + 1);
            continue;
        }
        let ext = p.extension().and_then(|e| e.to_str()).unwrap_or("").to_lowercase();
        if !matches!(ext.as_str(), "lnk" | "url" | "appref-ms") {
            continue;
        }
        let name = p.file_stem().and_then(|s| s.to_str()).unwrap_or("").to_string();
        let lname = name.to_lowercase();
        if name.is_empty() || lname.contains("uninstall") || lname == "desktop" {
            continue;
        }
        out.push(Program { name, lname, target: p.to_string_lossy().into_owned(), extra: false });
    }
}

unsafe fn apps_folder(out: &mut Vec<Program>) -> Result<()> {
    let folder: IShellItem = SHGetKnownFolderItem(&FOLDERID_AppsFolder, KF_FLAG_DEFAULT, None)?;
    let en: IEnumShellItems = folder.BindToHandler(None, &BHID_EnumItems)?;
    loop {
        let mut items = [None];
        let mut fetched = 0u32;
        if en.Next(&mut items, Some(&mut fetched)).is_err() || fetched == 0 {
            break;
        }
        let Some(item) = items[0].take() else { break };
        let name = item.GetDisplayName(SIGDN_NORMALDISPLAY).ok().and_then(|p| {
            let s = p.to_string().ok();
            CoTaskMemFree(Some(p.0 as *const _));
            s
        });
        let id = item.GetDisplayName(SIGDN_PARENTRELATIVEPARSING).ok().and_then(|p| {
            let s = p.to_string().ok();
            CoTaskMemFree(Some(p.0 as *const _));
            s
        });
        if let (Some(name), Some(id)) = (name, id) {
            let lname = name.to_lowercase();
            if lname.contains("uninstall") || id.starts_with("http") {
                continue;
            }
            out.push(Program { name, lname, target: format!("shell:AppsFolder\\{id}"), extra: false });
        }
    }
    Ok(())
}

/// Blocking scan (run on a worker thread; initialises COM itself).
pub fn scan() -> Vec<Program> {
    let mut v = Vec::new();
    for id in [&FOLDERID_Programs, &FOLDERID_CommonPrograms] {
        if let Some(p) = known_folder(id) {
            walk(&p, &mut v, 0);
        }
    }
    let mut extra = Vec::new();
    unsafe {
        let _ = apps_folder(&mut extra);
    }
    let mut seen = std::collections::HashSet::new();
    v.retain(|p| seen.insert(p.lname.clone()));
    for p in extra {
        if seen.insert(p.lname.clone()) {
            v.push(p);
        }
    }
    v.sort_by(|a, b| a.lname.cmp(&b.lname));
    v
}

/// The user's Start pins (targets, in order) as program indices.
pub fn resolve_pins(progs: &mut Vec<Program>, saved: &Option<Vec<String>>) -> Vec<usize> {
    match saved {
        Some(targets) => resolve(progs, targets),
        None => default_pins(progs),
    }
}

/// Targets as program indices, in order. A shortcut or program file that is not in
/// the list is added to it (as an extra); targets that no longer exist are skipped.
pub fn resolve(progs: &mut Vec<Program>, targets: &[String]) -> Vec<usize> {
    let mut out = Vec::new();
    for t in targets {
        let i = match progs.iter().position(|p| p.target.eq_ignore_ascii_case(t)) {
            Some(i) => i,
            None if !t.starts_with("shell:") && Path::new(t).exists() => {
                let name = Path::new(t).file_stem().and_then(|s| s.to_str()).unwrap_or(t).to_string();
                progs.push(Program { lname: name.to_lowercase(), name, target: t.clone(), extra: true });
                progs.len() - 1
            }
            None => continue,
        };
        if !out.contains(&i) {
            out.push(i);
        }
    }
    out
}

/// The apps pinned to the Windows taskbar, in its order, as targets: the Start
/// Menu entry of the same name where there is one, else the pinned shortcut.
pub fn windows_taskbar_pins(progs: &[Program]) -> Vec<String> {
    let Some(appdata) = known_folder(&FOLDERID_RoamingAppData) else { return vec![] };
    let pinned = appdata.join("Microsoft\\Internet Explorer\\Quick Launch\\User Pinned");
    // the order lives in a binary list of item ids; each pin's name appears in it
    let blob = taskband_favorites();
    let wide = |s: &str| -> Vec<u8> { s.encode_utf16().flat_map(|c| c.to_le_bytes()).collect() };
    let find = |hay: &[u8], needle: &[u8]| -> Option<usize> {
        if needle.is_empty() || hay.len() < needle.len() {
            return None;
        }
        hay.windows(needle.len()).position(|w| w.eq_ignore_ascii_case(needle))
    };
    let pos_of = |name: &str| -> Option<usize> {
        let a = find(&blob, name.as_bytes());
        let w = find(&blob, &wide(name));
        match (a, w) {
            (Some(a), Some(w)) => Some(a.min(w)),
            (a, w) => a.or(w),
        }
    };
    let mut found: Vec<(usize, String)> = Vec::new();
    // shortcuts: the TaskBar folder, and the ones Windows made for some apps
    let mut lnks = Vec::new();
    if let Ok(rd) = std::fs::read_dir(pinned.join("TaskBar")) {
        lnks.extend(rd.flatten().map(|e| (e.path(), true)));
    }
    if let Ok(rd) = std::fs::read_dir(pinned.join("ImplicitAppShortcuts")) {
        for d in rd.flatten() {
            if let Ok(rd2) = std::fs::read_dir(d.path()) {
                lnks.extend(rd2.flatten().map(|e| (e.path(), false)));
            }
        }
    }
    for (path, in_taskbar) in lnks {
        if !path.extension().is_some_and(|e| e.eq_ignore_ascii_case("lnk")) {
            continue;
        }
        let Some(file) = path.file_name().and_then(|s| s.to_str()) else { continue };
        let pos = match pos_of(file) {
            Some(p) => p,
            // a shortcut in TaskBar is pinned even if its name was not found
            None if in_taskbar => usize::MAX - 1,
            None => continue,
        };
        let stem = file.trim_end_matches(".lnk").trim_end_matches(".LNK").to_lowercase();
        let target = progs
            .iter()
            .find(|p| !p.extra && p.lname == stem)
            .map(|p| p.target.clone())
            .unwrap_or_else(|| path.to_string_lossy().into_owned());
        found.push((pos, target));
    }
    // Store apps: their app id, or their package (name ... publisher hash)
    let mut families_done = std::collections::HashSet::new();
    for p in progs.iter().filter(|p| !p.extra) {
        let Some(aumid) = p.target.strip_prefix("shell:AppsFolder\\") else { continue };
        let Some((family, _app)) = aumid.split_once('!') else { continue };
        let Some((name, hash)) = family.rsplit_once('_') else { continue };
        let mut pos = pos_of(aumid);
        if pos.is_none() && !families_done.contains(family) {
            let pre = wide(&format!("{name}_"));
            let hw = wide(hash);
            let mut from = 0;
            while let Some(i) = find(&blob[from..], &pre) {
                let at = from + i;
                let end = (at + pre.len() + 160).min(blob.len());
                if find(&blob[at..end], &hw).is_some() {
                    pos = Some(at);
                    break;
                }
                from = at + 1;
            }
        }
        if let Some(pos) = pos {
            families_done.insert(family.to_string());
            found.push((pos, p.target.clone()));
        }
    }
    found.sort_by_key(|f| f.0);
    let mut out: Vec<String> = Vec::new();
    for (_, t) in found {
        if !out.iter().any(|o| o.eq_ignore_ascii_case(&t)) {
            out.push(t);
        }
    }
    out
}

fn taskband_favorites() -> Vec<u8> {
    use windows::Win32::System::Registry::*;
    let key = w!("Software\\Microsoft\\Windows\\CurrentVersion\\Explorer\\Taskband");
    let val = w!("Favorites");
    unsafe {
        let mut len = 0u32;
        if RegGetValueW(HKEY_CURRENT_USER, key, val, RRF_RT_REG_BINARY, None, None, Some(&mut len)).is_err() || len == 0 {
            return vec![];
        }
        let mut buf = vec![0u8; len as usize];
        if RegGetValueW(HKEY_CURRENT_USER, key, val, RRF_RT_REG_BINARY, None, Some(buf.as_mut_ptr() as *mut _), Some(&mut len)).is_err() {
            return vec![];
        }
        buf.truncate(len as usize);
        buf
    }
}

/// Default pinned set: well-known apps if present, else the first programs.
pub fn default_pins(progs: &[Program]) -> Vec<usize> {
    let wanted: &[&[&str]] = &[
        &["file explorer"],
        &["microsoft edge", "google chrome", "firefox", "brave"],
        &["notepad"],
        &["calculator"],
        &["paint"],
        &["settings"],
        &["terminal", "windows terminal", "command prompt", "windows powershell"],
        &["photos"],
        &["outlook", "outlook (new)", "mail"],
        &["word", "microsoft word"],
    ];
    let mut pins = Vec::new();
    for alts in wanted {
        if let Some(i) = alts.iter().find_map(|a| progs.iter().position(|p| p.lname == *a)) {
            if !pins.contains(&i) {
                pins.push(i);
            }
        }
        if pins.len() >= 8 {
            break;
        }
    }
    let mut i = 0;
    while pins.len() < 8 && i < progs.len() {
        if !pins.contains(&i) {
            pins.push(i);
        }
        i += 1;
    }
    pins
}

/// Names people type for an app that its own name does not contain.
fn aliases(lname: &str) -> &'static [&'static str] {
    match lname {
        "command prompt" => &["cmd", "cmd.exe", "dos"],
        "windows powershell" => &["powershell", "powershell.exe"],
        "terminal" | "windows terminal" => &["wt", "wt.exe", "console"],
        "registry editor" => &["regedit"],
        "task manager" => &["taskmgr"],
        "calculator" => &["calc"],
        "paint" => &["mspaint"],
        "file explorer" => &["explorer"],
        "remote desktop connection" => &["mstsc", "rdp"],
        "event viewer" => &["eventvwr"],
        "resource monitor" => &["resmon"],
        "system information" => &["msinfo32"],
        "computer management" => &["compmgmt"],
        n if n.starts_with("powershell 7") => &["pwsh"],
        _ => &[],
    }
}

/// Ranked search: other names for the app, then a prefix match on the name or a
/// word, then a substring (also ignoring spaces: "power shell").
pub fn search(progs: &[Program], q: &str) -> Vec<usize> {
    let q = q.trim().to_lowercase();
    if q.is_empty() {
        return (0..progs.len()).filter(|&i| !progs[i].extra).collect();
    }
    let squash = |s: &str| s.split_whitespace().collect::<String>();
    let qs = squash(&q);
    let mut scored: Vec<(u32, usize)> = progs
        .iter()
        .enumerate()
        .filter(|(_, p)| !p.extra)
        .filter_map(|(i, p)| {
            if p.lname == q || aliases(&p.lname).iter().any(|a| *a == q || *a == qs) {
                Some((0, i))
            } else if p.lname.starts_with(&q) {
                Some((1, i))
            } else if p.lname.split(|c: char| !c.is_alphanumeric()).any(|w| w.starts_with(&q)) {
                Some((2, i))
            } else if q.chars().count() >= 2 && aliases(&p.lname).iter().any(|a| a.starts_with(&q)) {
                Some((3, i))
            } else if p.lname.contains(&q) || squash(&p.lname).contains(&qs) {
                Some((4, i))
            } else {
                None
            }
        })
        .collect();
    scored.sort();
    scored.into_iter().map(|(_, i)| i).collect()
}

/// Start a program in the user's folder, as administrator if asked. On its own
/// thread: the administrator prompt keeps the call waiting for an answer.
pub fn run(target: &str, admin: bool) {
    let wide = |s: &str| -> Vec<u16> { s.encode_utf16().chain(Some(0)).collect() };
    let (name, file) = (target.to_string(), wide(target));
    let home = wide(&std::env::var("USERPROFILE").unwrap_or_default());
    std::thread::spawn(move || unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let verb = if admin { w!("runas") } else { w!("open") };
        let r = ShellExecuteW(None, verb, PCWSTR(file.as_ptr()), PCWSTR::null(), PCWSTR(home.as_ptr()), SW_SHOWNORMAL);
        crate::safety::log(&format!("run {name} (admin: {admin}) -> {}", r.0 as isize > 32));
        CoUninitialize();
    });
}

pub fn launch(target: &str) -> bool {
    unsafe {
        let wt: Vec<u16> = target.encode_utf16().chain(Some(0)).collect();
        if target.starts_with("shell:") {
            // Shell namespaces (Store apps, known folders) open reliably via explorer.exe.
            let r = ShellExecuteW(None, w!("open"), w!("explorer.exe"), PCWSTR(wt.as_ptr()), PCWSTR::null(), SW_SHOWNORMAL);
            return r.0 as isize > 32;
        }
        let r = ShellExecuteW(None, w!("open"), PCWSTR(wt.as_ptr()), PCWSTR::null(), PCWSTR::null(), SW_SHOWNORMAL);
        if r.0 as isize > 32 {
            return true;
        }
        // Fallback for shell: namespaces.
        let r = ShellExecuteW(None, w!("open"), w!("explorer.exe"), PCWSTR(wt.as_ptr()), PCWSTR::null(), SW_SHOWNORMAL);
        r.0 as isize > 32
    }
}

#[derive(Clone, Debug)]
pub struct DesktopItem {
    pub name: String,
    /// What to open.
    pub target: String,
    /// Parsing name used for the icon.
    pub icon_src: String,
}

/// The Windows account picture of the signed-in user (largest available).
/// The Windows desktop background: (file, a stamp that changes with the file).
/// An empty file means a solid colour.
pub fn windows_wallpaper() -> (String, u64) {
    let mut buf = [0u16; 1024];
    let ok = unsafe {
        SystemParametersInfoW(SPI_GETDESKWALLPAPER, buf.len() as u32, Some(buf.as_mut_ptr() as *mut _), SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0))
            .is_ok()
    };
    if !ok {
        return (String::new(), 0);
    }
    let n = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    let path = String::from_utf16_lossy(&buf[..n]);
    let stamp = std::fs::metadata(&path)
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map_or(0, |d| d.as_millis() as u64);
    (path, stamp)
}

/// Is the Windows background a slideshow (changing by itself)?
pub fn windows_slideshow() -> bool {
    let mut v = 0u32;
    let mut len = 4u32;
    unsafe {
        windows::Win32::System::Registry::RegGetValueW(
            windows::Win32::System::Registry::HKEY_CURRENT_USER,
            windows::core::w!("Software\\Microsoft\\Windows\\CurrentVersion\\Explorer\\Wallpapers"),
            windows::core::w!("BackgroundType"),
            windows::Win32::System::Registry::RRF_RT_REG_DWORD,
            None,
            Some(&mut v as *mut u32 as *mut _),
            Some(&mut len),
        )
        .is_ok()
            && v == 2
    }
}

/// Windows' desktop colour (shown when there is no background picture), as 0xRRGGBB.
pub fn desktop_color() -> u32 {
    let c = unsafe { windows::Win32::Graphics::Gdi::GetSysColor(windows::Win32::Graphics::Gdi::COLOR_DESKTOP) };
    ((c & 0xff) << 16) | (c & 0xff00) | ((c >> 16) & 0xff)
}

pub fn account_picture() -> Option<String> {
    use windows::Win32::Foundation::{CloseHandle, HANDLE};
    use windows::Win32::Security::Authorization::ConvertSidToStringSidW;
    use windows::Win32::Security::{GetTokenInformation, TokenUser, TOKEN_QUERY, TOKEN_USER};
    use windows::Win32::System::Registry::{RegGetValueW, HKEY_LOCAL_MACHINE, RRF_RT_REG_SZ};
    use windows::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};
    unsafe {
        let mut tok = HANDLE::default();
        OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut tok).ok()?;
        let mut buf = vec![0u8; 256];
        let mut n = 0u32;
        let ok = GetTokenInformation(tok, TokenUser, Some(buf.as_mut_ptr() as *mut _), buf.len() as u32, &mut n);
        let _ = CloseHandle(tok);
        ok.ok()?;
        let tu = &*(buf.as_ptr() as *const TOKEN_USER);
        let mut sid = PWSTR::null();
        ConvertSidToStringSidW(tu.User.Sid, &mut sid).ok()?;
        let sid_s = sid.to_string().ok()?;
        let _ = windows::Win32::Foundation::LocalFree(Some(windows::Win32::Foundation::HLOCAL(sid.0 as *mut _)));
        let key: Vec<u16> = format!("SOFTWARE\\Microsoft\\Windows\\CurrentVersion\\AccountPicture\\Users\\{sid_s}")
            .encode_utf16()
            .chain(Some(0))
            .collect();
        for name in ["Image448", "Image240", "Image192", "Image96"] {
            let v: Vec<u16> = name.encode_utf16().chain(Some(0)).collect();
            let mut out = [0u16; 520];
            let mut len = (out.len() * 2) as u32;
            if RegGetValueW(HKEY_LOCAL_MACHINE, PCWSTR(key.as_ptr()), PCWSTR(v.as_ptr()), RRF_RT_REG_SZ, None, Some(out.as_mut_ptr() as *mut _), Some(&mut len))
                .is_ok()
            {
                let n = out.iter().position(|c| *c == 0).unwrap_or(0);
                let p = String::from_utf16_lossy(&out[..n]);
                if Path::new(&p).exists() {
                    return Some(p);
                }
            }
        }
        None
    }
}

pub fn desktop_items(sort: crate::settings::DeskSort) -> Vec<DesktopItem> {
    let mut v = vec![
        DesktopItem {
            name: "This PC".into(),
            target: "shell:MyComputerFolder".into(),
            icon_src: "::{20D04FE0-3AEA-1069-A2D8-08002B30309D}".into(),
        },
        DesktopItem {
            name: "Recycle Bin".into(),
            target: "shell:RecycleBinFolder".into(),
            icon_src: "::{645FF040-5081-101B-9F08-00AA002F954E}".into(),
        },
    ];
    let mut files = Vec::new();
    for id in [&FOLDERID_Desktop, &FOLDERID_PublicDesktop] {
        let Some(dir) = known_folder(id) else { continue };
        let Ok(rd) = std::fs::read_dir(&dir) else { continue };
        for e in rd.flatten() {
            let p = e.path();
            let fname = e.file_name().to_string_lossy().into_owned();
            if fname.eq_ignore_ascii_case("desktop.ini") || fname.starts_with('~') || fname.starts_with('.') {
                continue;
            }
            if is_hidden(&p) {
                continue;
            }
            let ext = p.extension().and_then(|e| e.to_str()).unwrap_or("").to_lowercase();
            let name = if matches!(ext.as_str(), "lnk" | "url" | "appref-ms") {
                p.file_stem().and_then(|s| s.to_str()).unwrap_or(&fname).to_string()
            } else {
                fname.clone()
            };
            let t = p.to_string_lossy().into_owned();
            files.push(DesktopItem { name, target: t.clone(), icon_src: t });
        }
    }
    sort_items(&mut files, sort);
    v.extend(files);
    v
}

/// Sort desktop files as Explorer does: folders first for Size and Item type,
/// newest first for Date modified, name as the tie-break.
fn sort_items(files: &mut [DesktopItem], sort: crate::settings::DeskSort) {
    use crate::settings::DeskSort;
    struct K {
        dir: bool,
        len: u64,
        ext: String,
        mtime: std::time::SystemTime,
        name: String,
    }
    let key = |d: &DesktopItem| {
        let m = std::fs::metadata(&d.target).ok();
        let p = Path::new(&d.target);
        K {
            dir: m.as_ref().is_some_and(|m| m.is_dir()),
            len: m.as_ref().map(|m| m.len()).unwrap_or(0),
            ext: p.extension().and_then(|e| e.to_str()).unwrap_or("").to_lowercase(),
            mtime: m.and_then(|m| m.modified().ok()).unwrap_or(std::time::UNIX_EPOCH),
            name: d.name.to_lowercase(),
        }
    };
    let mut keyed: Vec<(K, DesktopItem)> = files.iter().map(|d| (key(d), d.clone())).collect();
    keyed.sort_by(|(a, _), (b, _)| {
        let by = match sort {
            DeskSort::Name => std::cmp::Ordering::Equal,
            DeskSort::Size => b.dir.cmp(&a.dir).then(a.len.cmp(&b.len)),
            DeskSort::Type => b.dir.cmp(&a.dir).then(a.ext.cmp(&b.ext)),
            DeskSort::Modified => b.mtime.cmp(&a.mtime),
        };
        by.then_with(|| a.name.cmp(&b.name))
    });
    for (slot, (_, d)) in files.iter_mut().zip(keyed) {
        *slot = d;
    }
}

fn is_hidden(p: &Path) -> bool {
    use std::os::windows::fs::MetadataExt;
    std::fs::metadata(p).map(|m| m.file_attributes() & 0x6 != 0).unwrap_or(false)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn terminals_are_found_by_the_names_people_type() {
        let progs: Vec<Program> = ["Command Prompt", "Developer PowerShell for VS 2022", "Git CMD", "PowerShell 7 (x64)", "Terminal", "Windows PowerShell"]
            .iter()
            .map(|n| Program { name: n.to_string(), lname: n.to_lowercase(), target: String::new(), extra: false })
            .collect();
        let find = |q: &str| search(&progs, q).into_iter().map(|i| progs[i].name.as_str()).collect::<Vec<_>>();
        assert_eq!(find("cmd"), ["Command Prompt", "Git CMD"]);
        assert_eq!(find("CM")[1], "Command Prompt");
        assert_eq!(find("powershell")[..2], ["Windows PowerShell", "PowerShell 7 (x64)"]);
        assert_eq!(find("power shell")[0], "Windows PowerShell");
        assert_eq!(find("wt"), ["Terminal"]);
    }
}
