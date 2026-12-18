//! Real shell icons -> premultiplied BGRA buffers (device independent, cached).

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::atomic::{AtomicU64, Ordering};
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

static NEXT_ID: AtomicU64 = AtomicU64::new(1);

thread_local! {
    static CACHE: RefCell<HashMap<String, Option<Rc<Icon>>>> = RefCell::new(HashMap::new());
}

fn make(w: u32, h: u32, mut px: Vec<u8>, premultiplied: bool) -> Rc<Icon> {
    if !premultiplied {
        for p in px.chunks_exact_mut(4) {
            let a = p[3] as u32;
            p[0] = (p[0] as u32 * a / 255) as u8;
            p[1] = (p[1] as u32 * a / 255) as u8;
            p[2] = (p[2] as u32 * a / 255) as u8;
        }
    }
    Rc::new(Icon { id: NEXT_ID.fetch_add(1, Ordering::Relaxed), w, h, px })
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

/// Icon of a file system path or shell parsing name (e.g. "shell:AppsFolder\\..." or "::{CLSID}").
pub fn for_path(path: &str, size: u32) -> Option<Rc<Icon>> {
    let key = format!("{path}|{size}");
    if let Some(v) = CACHE.with(|c| c.borrow().get(&key).cloned()) {
        return v;
    }
    let r = unsafe { load_path(path, size) };
    CACHE.with(|c| c.borrow_mut().insert(key, r.clone()));
    r
}

unsafe fn load_path(path: &str, size: u32) -> Option<Rc<Icon>> {
    let w: Vec<u16> = path.encode_utf16().chain(Some(0)).collect();
    let f: IShellItemImageFactory = SHCreateItemFromParsingName(PCWSTR(w.as_ptr()), None).ok()?;
    let hbm = f
        .GetImage(SIZE { cx: size as i32, cy: size as i32 }, SIIGBF_ICONONLY | SIIGBF_BIGGERSIZEOK)
        .ok()?;
    let r = hbitmap_pixels(hbm);
    let _ = DeleteObject(HGDIOBJ(hbm.0));
    let (w, h, px) = r?;
    // Shell bitmaps are usually premultiplied; detect straight alpha.
    let straight = px.chunks_exact(4).any(|p| p[0] > p[3] || p[1] > p[3] || p[2] > p[3]);
    let all_zero_alpha = px.chunks_exact(4).all(|p| p[3] == 0);
    let mut px = px;
    if all_zero_alpha {
        for p in px.chunks_exact_mut(4) {
            p[3] = 255;
        }
    }
    Some(make(w, h, px, !straight || all_zero_alpha))
}

fn wic() -> Option<IWICImagingFactory> {
    thread_local! { static W: RefCell<Option<IWICImagingFactory>> = const { RefCell::new(None) }; }
    W.with(|w| {
        let mut w = w.borrow_mut();
        if w.is_none() {
            *w = unsafe { CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER).ok() };
        }
        w.clone()
    })
}

unsafe fn hicon_pixels(hi: HICON) -> Option<Rc<Icon>> {
    let f = wic()?;
    let b = f.CreateBitmapFromHICON(hi).ok()?;
    let conv = f.CreateFormatConverter().ok()?;
    conv.Initialize(&b, &GUID_WICPixelFormat32bppPBGRA, WICBitmapDitherTypeNone, None, 0.0, WICBitmapPaletteTypeCustom)
        .ok()?;
    let (mut w, mut h) = (0u32, 0u32);
    conv.GetSize(&mut w, &mut h).ok()?;
    let mut px = vec![0u8; (w * h * 4) as usize];
    conv.CopyPixels(std::ptr::null(), w * 4, &mut px).ok()?;
    Some(make(w, h, px, true))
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

/// Icon for a top-level window. Not cached here (window icons can change); the
/// caller caches per hwnd.
pub fn for_window(hwnd: HWND, size: u32) -> Option<Rc<Icon>> {
    unsafe {
        // UWP apps: the frame window belongs to ApplicationFrameHost; use the
        // hosted CoreWindow's process icon instead.
        let mut cls = [0u16; 64];
        let n = GetClassNameW(hwnd, &mut cls);
        let class = String::from_utf16_lossy(&cls[..n as usize]);
        if class == "ApplicationFrameWindow" {
            if let Ok(core) = FindWindowExW(Some(hwnd), None, w!("Windows.UI.Core.CoreWindow"), PCWSTR::null()) {
                if let Some(p) = process_path(core) {
                    if let Some(i) = for_path(&p, size) {
                        return Some(i);
                    }
                }
            }
        }
        if size > 24 {
            // Prefer the exe's large icon for crispness.
            if let Some(p) = process_path(hwnd) {
                if !p.to_lowercase().ends_with("applicationframehost.exe") {
                    if let Some(i) = for_path(&p, size) {
                        return Some(i);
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
                100,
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
        process_path(hwnd).and_then(|p| for_path(&p, size))
    }
}
