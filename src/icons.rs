//! Real shell icons -> premultiplied BGRA buffers.
//!
//! Icon extraction (IShellItemImageFactory, WM_GETICON...) can block or pump
//! messages, so it never runs on the UI thread: requests go to a small worker
//! pool, results land in a shared cache and the UI is asked to repaint.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::sync::atomic::{AtomicIsize, AtomicU64, Ordering};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, Mutex, OnceLock};
use windows::core::*;
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::Graphics::Imaging::*;
use windows::Win32::System::Com::*;
use windows::Win32::System::Threading::*;
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::*;

pub struct Icon {
    pub id: u64,
    pub w: u32,
    pub h: u32,
    pub px: Vec<u8>,
}

struct Raw {
    w: u32,
    h: u32,
    px: Vec<u8>,
}

static NEXT_ID: AtomicU64 = AtomicU64::new(1);
/// Window that receives WM_ICONS_READY when results arrive.
pub static NOTIFY: AtomicIsize = AtomicIsize::new(0);
pub const WM_ICONS_READY: u32 = WM_APP + 10;

#[derive(Clone, Hash, PartialEq, Eq)]
enum Key {
    Path(String, u32),
    Window(isize, u32),
    /// A picture file, centre-cropped to a square (bool: cut to a circle).
    Image(String, u32, bool),
    /// A desktop picture cover-cropped to w×h; the last field changes when the file does.
    Photo(String, u32, u32, u64),
}

struct Shared {
    tx: Mutex<Sender<Key>>,
    done: Mutex<HashMap<Key, Option<Raw>>>,
}

fn shared() -> &'static Shared {
    static S: OnceLock<Shared> = OnceLock::new();
    S.get_or_init(|| {
        let (tx, rx) = channel::<Key>();
        let rx = Arc::new(Mutex::new(rx));
        for _ in 0..3 {
            let rx = rx.clone();
            std::thread::spawn(move || worker(rx));
        }
        Shared { tx: Mutex::new(tx), done: Mutex::new(HashMap::new()) }
    })
}

fn worker(rx: Arc<Mutex<Receiver<Key>>>) {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
    }
    loop {
        let key = match rx.lock().unwrap().recv() {
            Ok(k) => k,
            Err(_) => return,
        };
        let raw = unsafe {
            match &key {
                // Shell items (This PC especially) sometimes fail right after
                // start-up; a failure is cached for good, so try a few times.
                Key::Path(p, s) => {
                    let mut raw = load_path(p, *s);
                    for n in 1..=3 {
                        if raw.is_some() {
                            break;
                        }
                        std::thread::sleep(std::time::Duration::from_millis(300 * n));
                        raw = load_path(p, *s);
                    }
                    if raw.is_none() {
                        crate::safety::log(&format!("icons: no icon for {p} ({s} px)"));
                    }
                    raw
                }
                Key::Window(h, s) => load_window(HWND(*h as *mut _), *s),
                Key::Image(p, s, round) => load_image(p, *s, *round),
                Key::Photo(p, w, h, _) => {
                    let r = load_photo(p, *w, *h);
                    if r.is_none() {
                        crate::safety::log(&format!("wallpaper: can't load {p}"));
                    }
                    r
                }
            }
        };
        shared().done.lock().unwrap().insert(key, raw);
        let n = NOTIFY.load(Ordering::Relaxed);
        if n != 0 {
            unsafe {
                // Coalesced: the UI repaints once per burst via a short timer.
                let _ = PostMessageW(Some(HWND(n as *mut _)), WM_ICONS_READY, WPARAM(0), LPARAM(0));
            }
        }
    }
}

thread_local! {
    static READY: RefCell<HashMap<Key, Option<Rc<Icon>>>> = RefCell::new(HashMap::new());
    static PENDING: RefCell<HashSet<Key>> = RefCell::new(HashSet::new());
}

fn get(key: Key) -> Option<Rc<Icon>> {
    if let Some(v) = READY.with(|r| r.borrow().get(&key).cloned()) {
        return v;
    }
    // Finished by a worker?
    let raw = shared().done.lock().unwrap().remove(&key);
    if let Some(raw) = raw {
        let icon = raw.map(|r| Rc::new(Icon { id: NEXT_ID.fetch_add(1, Ordering::Relaxed), w: r.w, h: r.h, px: r.px }));
        READY.with(|r| r.borrow_mut().insert(key.clone(), icon.clone()));
        PENDING.with(|p| p.borrow_mut().remove(&key));
        return icon;
    }
    let first = PENDING.with(|p| p.borrow_mut().insert(key.clone()));
    if first {
        let _ = shared().tx.lock().unwrap().send(key);
    }
    None
}

/// Icon of a file system path or shell parsing name. Returns None until loaded.
pub fn for_path(path: &str, size: u32) -> Option<Rc<Icon>> {
    get(Key::Path(path.to_string(), size))
}

/// A picture file as a `size` px square, optionally cut to a circle.
/// Returns None until loaded (or if the file can't be read).
/// A desktop picture filling w×h pixels (cropped, not stretched). Pictures of
/// other files or older versions of this one are dropped from the cache.
pub fn photo(path: &str, w: u32, h: u32, stamp: u64) -> Option<Rc<Icon>> {
    let stale = |k: &Key| matches!(k, Key::Photo(p, _, _, s) if p != path || *s != stamp);
    READY.with(|r| r.borrow_mut().retain(|k, _| !stale(k)));
    shared().done.lock().unwrap().retain(|k, _| !stale(k));
    get(Key::Photo(path.to_string(), w, h, stamp))
}

pub fn picture(path: &str, size: u32, round: bool) -> Option<Rc<Icon>> {
    get(Key::Image(path.to_string(), size, round))
}

/// Icon for a top-level window. Returns None until loaded.
pub fn for_window(hwnd: isize, size: u32) -> Option<Rc<Icon>> {
    get(Key::Window(hwnd, size))
}

/// Forget a window's icon (window closed).
pub fn forget_window(hwnd: isize) {
    READY.with(|r| r.borrow_mut().retain(|k, _| !matches!(k, Key::Window(h, _) if *h == hwnd)));
}

// ---- extraction (worker threads) ------------------------------------------

fn premultiply(mut px: Vec<u8>) -> Vec<u8> {
    for p in px.chunks_exact_mut(4) {
        let a = p[3] as u32;
        p[0] = (p[0] as u32 * a / 255) as u8;
        p[1] = (p[1] as u32 * a / 255) as u8;
        p[2] = (p[2] as u32 * a / 255) as u8;
    }
    px
}

unsafe fn hbitmap_pixels(hbm: HBITMAP) -> Option<(u32, u32, Vec<u8>)> {
    let mut bm = BITMAP::default();
    if GetObjectW(HGDIOBJ(hbm.0), std::mem::size_of::<BITMAP>() as i32, Some(&mut bm as *mut _ as *mut _)) == 0 {
        return None;
    }
    let (w, h) = (bm.bmWidth as u32, bm.bmHeight.unsigned_abs());
    let mut bi = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: w as i32,
            biHeight: -(h as i32),
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
        },
        ..Default::default()
    };
    let mut px = vec![0u8; (w * h * 4) as usize];
    let dc = GetDC(None);
    let n = GetDIBits(dc, hbm, 0, h, Some(px.as_mut_ptr() as *mut _), &mut bi, DIB_RGB_COLORS);
    ReleaseDC(None, dc);
    if n == 0 {
        return None;
    }
    Some((w, h, px))
}

unsafe fn load_photo(path: &str, w: u32, h: u32) -> Option<Raw> {
    if w == 0 || h == 0 {
        return None;
    }
    let f: IWICImagingFactory = CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER).ok()?;
    let wp: Vec<u16> = path.encode_utf16().chain(Some(0)).collect();
    let dec = f.CreateDecoderFromFilename(PCWSTR(wp.as_ptr()), None, GENERIC_READ, WICDecodeMetadataCacheOnDemand).ok()?;
    let frame = dec.GetFrame(0).ok()?;
    let (mut iw, mut ih) = (0u32, 0u32);
    frame.GetSize(&mut iw, &mut ih).ok()?;
    if iw == 0 || ih == 0 {
        return None;
    }
    // largest centred piece with the screen's shape ("Fill")
    let (cw, ch) = if iw as u64 * h as u64 > ih as u64 * w as u64 {
        (((ih as u64 * w as u64) / h as u64).max(1) as u32, ih)
    } else {
        (iw, ((iw as u64 * h as u64) / w as u64).max(1) as u32)
    };
    let clip = f.CreateBitmapClipper().ok()?;
    let rc = WICRect { X: ((iw - cw) / 2) as i32, Y: ((ih - ch) / 2) as i32, Width: cw as i32, Height: ch as i32 };
    clip.Initialize(&frame, &rc).ok()?;
    let sc = f.CreateBitmapScaler().ok()?;
    sc.Initialize(&clip, w, h, WICBitmapInterpolationModeHighQualityCubic).ok()?;
    let conv = f.CreateFormatConverter().ok()?;
    conv.Initialize(&sc, &GUID_WICPixelFormat32bppPBGRA, WICBitmapDitherTypeNone, None, 0.0, WICBitmapPaletteTypeCustom).ok()?;
    let mut px = vec![0u8; (w as usize) * (h as usize) * 4];
    conv.CopyPixels(std::ptr::null(), w * 4, &mut px).ok()?;
    Some(Raw { w, h, px })
}

unsafe fn load_image(path: &str, size: u32, round: bool) -> Option<Raw> {
    let f: IWICImagingFactory = CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER).ok()?;
    let w: Vec<u16> = path.encode_utf16().chain(Some(0)).collect();
    let dec = f
        .CreateDecoderFromFilename(PCWSTR(w.as_ptr()), None, GENERIC_READ, WICDecodeMetadataCacheOnDemand)
        .ok()?;
    let frame = dec.GetFrame(0).ok()?;
    let (mut iw, mut ih) = (0u32, 0u32);
    frame.GetSize(&mut iw, &mut ih).ok()?;
    if iw == 0 || ih == 0 {
        return None;
    }
    // centre square
    let side = iw.min(ih);
    let clip = f.CreateBitmapClipper().ok()?;
    let rc = WICRect { X: ((iw - side) / 2) as i32, Y: ((ih - side) / 2) as i32, Width: side as i32, Height: side as i32 };
    clip.Initialize(&frame, &rc).ok()?;
    let sc = f.CreateBitmapScaler().ok()?;
    sc.Initialize(&clip, size, size, WICBitmapInterpolationModeHighQualityCubic).ok()?;
    let conv = f.CreateFormatConverter().ok()?;
    conv.Initialize(&sc, &GUID_WICPixelFormat32bppPBGRA, WICBitmapDitherTypeNone, None, 0.0, WICBitmapPaletteTypeCustom)
        .ok()?;
    let mut px = vec![0u8; (size * size * 4) as usize];
    conv.CopyPixels(std::ptr::null(), size * 4, &mut px).ok()?;
    if round {
        // soft-edged circle (pixels are premultiplied: scale every channel)
        let c = size as f32 / 2.0;
        for y in 0..size {
            for x in 0..size {
                let d = ((x as f32 + 0.5 - c).powi(2) + (y as f32 + 0.5 - c).powi(2)).sqrt();
                let k = (c - d + 0.5).clamp(0.0, 1.0);
                if k < 1.0 {
                    let i = ((y * size + x) * 4) as usize;
                    for ch in &mut px[i..i + 4] {
                        *ch = (*ch as f32 * k) as u8;
                    }
                }
            }
        }
    }
    Some(Raw { w: size, h: size, px })
}

unsafe fn load_path(path: &str, size: u32) -> Option<Raw> {
    let w: Vec<u16> = path.encode_utf16().chain(Some(0)).collect();
    let f: IShellItemImageFactory = SHCreateItemFromParsingName(PCWSTR(w.as_ptr()), None).ok()?;
    let hbm = f
        .GetImage(SIZE { cx: size as i32, cy: size as i32 }, SIIGBF_ICONONLY | SIIGBF_BIGGERSIZEOK)
        .ok()?;
    let r = hbitmap_pixels(hbm);
    let _ = DeleteObject(HGDIOBJ(hbm.0));
    let (w, h, mut px) = r?;
    if px.chunks_exact(4).all(|p| p[3] == 0) {
        for p in px.chunks_exact_mut(4) {
            p[3] = 255;
        }
        return Some(Raw { w, h, px });
    }
    // Shell bitmaps are usually premultiplied; detect straight alpha.
    let straight = px.chunks_exact(4).any(|p| p[0] > p[3] || p[1] > p[3] || p[2] > p[3]);
    Some(Raw { w, h, px: if straight { premultiply(px) } else { px } })
}

/// Convert an icon handle right now (UI thread; used for tray icons, which
/// the sending app may destroy as soon as its call returns).
pub fn from_hicon(hi: HICON) -> Option<Rc<Icon>> {
    let r = unsafe { hicon_pixels(hi) }?;
    Some(Rc::new(Icon { id: NEXT_ID.fetch_add(1, Ordering::Relaxed), w: r.w, h: r.h, px: r.px }))
}

unsafe fn hicon_pixels(hi: HICON) -> Option<Raw> {
    let f: IWICImagingFactory = CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER).ok()?;
    let b = f.CreateBitmapFromHICON(hi).ok()?;
    let conv = f.CreateFormatConverter().ok()?;
    conv.Initialize(&b, &GUID_WICPixelFormat32bppPBGRA, WICBitmapDitherTypeNone, None, 0.0, WICBitmapPaletteTypeCustom)
        .ok()?;
    let (mut w, mut h) = (0u32, 0u32);
    conv.GetSize(&mut w, &mut h).ok()?;
    let mut px = vec![0u8; (w * h * 4) as usize];
    conv.CopyPixels(std::ptr::null(), w * 4, &mut px).ok()?;
    Some(Raw { w, h, px })
}

pub fn process_path(hwnd: HWND) -> Option<String> {
    unsafe {
        let mut pid = 0u32;
        GetWindowThreadProcessId(hwnd, Some(&mut pid));
        if pid == 0 {
            return None;
        }
        let hp = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let mut buf = [0u16; 1024];
        let mut n = buf.len() as u32;
        let r = QueryFullProcessImageNameW(hp, PROCESS_NAME_WIN32, PWSTR(buf.as_mut_ptr()), &mut n);
        let _ = CloseHandle(hp);
        r.ok()?;
        Some(String::from_utf16_lossy(&buf[..n as usize]))
    }
}

/// Store/UWP windows: the AppUserModelID gives the real app icon.
pub unsafe fn window_aumid(hwnd: HWND) -> Option<String> {
    use windows::Win32::Storage::EnhancedStorage::PKEY_AppUserModel_ID;
    use windows::Win32::UI::Shell::PropertiesSystem::{IPropertyStore, SHGetPropertyStoreForWindow};
    let store: IPropertyStore = SHGetPropertyStoreForWindow(hwnd).ok()?;
    let v = store.GetValue(&PKEY_AppUserModel_ID).ok()?;
    let s = v.to_string();
    if s.is_empty() {
        None
    } else {
        Some(s)
    }
}

unsafe fn load_window(hwnd: HWND, size: u32) -> Option<Raw> {
    let mut cls = [0u16; 64];
    let n = GetClassNameW(hwnd, &mut cls);
    let class = String::from_utf16_lossy(&cls[..n as usize]);
    if class == "ApplicationFrameWindow" {
        // UWP frame: ask the hosted CoreWindow / the frame for its AUMID.
        let core = FindWindowExW(Some(hwnd), None, w!("Windows.UI.Core.CoreWindow"), PCWSTR::null()).ok();
        for h in [core, Some(hwnd)].into_iter().flatten() {
            if let Some(id) = window_aumid(h) {
                if let Some(r) = load_path(&format!("shell:AppsFolder\\{id}"), size) {
                    return Some(r);
                }
            }
        }
        if let Some(core) = core {
            if let Some(p) = process_path(core) {
                if let Some(r) = load_path(&p, size) {
                    return Some(r);
                }
            }
        }
    }
    if let Some(id) = window_aumid(hwnd) {
        if id.contains('!') {
            if let Some(r) = load_path(&format!("shell:AppsFolder\\{id}"), size) {
                return Some(r);
            }
        }
    }
    if size > 24 {
        // The exe's large icon is crisper than WM_GETICON's.
        if let Some(p) = process_path(hwnd) {
            if !p.to_lowercase().ends_with("applicationframehost.exe") {
                if let Some(r) = load_path(&p, size) {
                    return Some(r);
                }
            }
        }
    }
    let mut res: usize = 0;
    for which in [ICON_BIG, ICON_SMALL2, ICON_SMALL] {
        let r = SendMessageTimeoutW(
            hwnd,
            WM_GETICON,
            WPARAM(which as usize),
            LPARAM(0),
            SMTO_ABORTIFHUNG | SMTO_BLOCK,
            200,
            Some(&mut res),
        );
        if r.0 != 0 && res != 0 {
            if let Some(i) = hicon_pixels(HICON(res as *mut _)) {
                return Some(i);
            }
        }
    }
    for idx in [GCLP_HICON, GCLP_HICONSM] {
        let h = GetClassLongPtrW(hwnd, idx);
        if h != 0 {
            if let Some(i) = hicon_pixels(HICON(h as *mut _)) {
                return Some(i);
            }
        }
    }
    process_path(hwnd).and_then(|p| load_path(&p, size))
}
