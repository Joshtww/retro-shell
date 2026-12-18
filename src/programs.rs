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
        out.push(Program { name, lname, target: p.to_string_lossy().into_owned() });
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
            out.push(Program { name, lname, target: format!("shell:AppsFolder\\{id}") });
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

/// Most apps Start holds (what the launchers have room for).
pub const MAX_PINS: usize = 8;

/// The user's pins (targets, in order) as program indices; missing apps are skipped.
pub fn resolve_pins(progs: &[Program], saved: &Option<Vec<String>>) -> Vec<usize> {
    match saved {
        Some(targets) => targets
            .iter()
            .filter_map(|t| progs.iter().position(|p| p.target.eq_ignore_ascii_case(t)))
            .take(MAX_PINS)
            .collect(),
        None => default_pins(progs),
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

/// Ranked search: prefix match on the name or a word, then substring.
pub fn search(progs: &[Program], q: &str) -> Vec<usize> {
    let q = q.trim().to_lowercase();
    if q.is_empty() {
        return (0..progs.len()).collect();
    }
    let mut scored: Vec<(u32, usize)> = progs
        .iter()
        .enumerate()
        .filter_map(|(i, p)| {
            if p.lname.starts_with(&q) {
                Some((0, i))
            } else if p.lname.split(|c: char| !c.is_alphanumeric()).any(|w| w.starts_with(&q)) {
                Some((1, i))
            } else if p.lname.contains(&q) {
                Some((2, i))
            } else {
                None
            }
        })
        .collect();
    scored.sort();
    scored.into_iter().map(|(_, i)| i).collect()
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
