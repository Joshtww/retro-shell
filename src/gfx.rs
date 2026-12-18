//! Thin Direct2D / DirectWrite wrapper. All drawing is in logical units; the
//! caller sets a scale transform. Colours are 0xRRGGBB + alpha.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use windows::core::*;
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Direct2D::Common::*;
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::DirectWrite::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::Win32::UI::WindowsAndMessaging::GetClientRect;
use windows_numerics::{Matrix3x2, Vector2};

use crate::icons::Icon;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct C {
    pub r: f32,
    pub g: f32,
    pub b: f32,
    pub a: f32,
}

pub const fn hex(v: u32) -> C {
    C {
        r: ((v >> 16) & 0xff) as f32 / 255.0,
        g: ((v >> 8) & 0xff) as f32 / 255.0,
        b: (v & 0xff) as f32 / 255.0,
        a: 1.0,
    }
}
pub const fn hexa(v: u32, a: f32) -> C {
    let c = hex(v);
    C { r: c.r, g: c.g, b: c.b, a }
}
impl C {
    pub fn with_a(self, a: f32) -> C {
        C { a, ..self }
    }
    fn d2d(self) -> D2D1_COLOR_F {
        D2D1_COLOR_F { r: self.r, g: self.g, b: self.b, a: self.a }
    }
    /// Composite self over an opaque background.
    pub fn over(self, bg: C) -> C {
        C {
            r: self.r * self.a + bg.r * (1.0 - self.a),
            g: self.g * self.a + bg.g * (1.0 - self.a),
            b: self.b * self.a + bg.b * (1.0 - self.a),
            a: 1.0,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct R {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}
impl R {
    pub const fn new(x: f32, y: f32, w: f32, h: f32) -> R {
        R { x, y, w, h }
    }
    pub fn contains(&self, px: f32, py: f32) -> bool {
        px >= self.x && py >= self.y && px < self.x + self.w && py < self.y + self.h
    }
    pub fn inset(&self, d: f32) -> R {
        R::new(self.x + d, self.y + d, self.w - 2.0 * d, self.h - 2.0 * d)
    }
    pub fn right(&self) -> f32 {
        self.x + self.w
    }
    pub fn bottom(&self) -> f32 {
        self.y + self.h
    }
    fn d2d(&self) -> D2D_RECT_F {
        D2D_RECT_F { left: self.x, top: self.y, right: self.x + self.w, bottom: self.y + self.h }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub enum Align {
    Left,
    Center,
    Right,
}

#[derive(Clone, Copy)]
pub struct Font {
    pub family: &'static str,
    pub size: f32,
    pub weight: u32,
    pub italic: bool,
}
impl Font {
    pub const fn new(family: &'static str, size: f32, weight: u32) -> Font {
        Font { family, size, weight, italic: false }
    }
    pub const fn italic(self) -> Font {
        Font { italic: true, ..self }
    }
}

pub struct Gfx {
    pub d2d: ID2D1Factory,
    pub dw: IDWriteFactory,
    families: RefCell<HashMap<&'static str, String>>,
}

thread_local! {
    static GFX: RefCell<Option<Rc<Gfx>>> = const { RefCell::new(None) };
}

pub fn gfx() -> Rc<Gfx> {
    GFX.with(|g| {
        let mut g = g.borrow_mut();
        if g.is_none() {
            unsafe {
                let d2d: ID2D1Factory =
                    D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None).expect("D2D factory");
                let dw: IDWriteFactory = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED).expect("DWrite factory");
                *g = Some(Rc::new(Gfx { d2d, dw, families: RefCell::new(HashMap::new()) }));
            }
        }
        g.as_ref().unwrap().clone()
    })
}

/// Release the D2D/DirectWrite factories before process exit (not from TLS
/// destructors while DLLs are being unloaded).
pub fn release() {
    GFX.with(|g| g.borrow_mut().take());
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(Some(0)).collect()
}

impl Gfx {
    /// "Inter|Segoe UI" -> first installed family.
    fn resolve_family(&self, spec: &'static str) -> String {
        if let Some(f) = self.families.borrow().get(spec) {
            return f.clone();
        }
        let mut chosen = "Segoe UI".to_string();
        unsafe {
            let mut coll: Option<IDWriteFontCollection> = None;
            if self.dw.GetSystemFontCollection(&mut coll, false).is_ok() {
                if let Some(coll) = coll {
                    for cand in spec.split('|') {
                        let w = wide(cand);
                        let mut idx = 0u32;
                        let mut exists = BOOL(0);
                        if coll.FindFamilyName(PCWSTR(w.as_ptr()), &mut idx, &mut exists).is_ok() && exists.as_bool() {
                            chosen = cand.to_string();
                            break;
                        }
                    }
                }
            }
        }
        self.families.borrow_mut().insert(spec, chosen.clone());
        chosen
    }
}

pub struct Canvas {
    pub hwnd: HWND,
    pub rt: ID2D1HwndRenderTarget,
    pub size: (u32, u32),
    brush: ID2D1SolidColorBrush,
    formats: HashMap<(String, u32, u32, bool, Align, bool), IDWriteTextFormat>,
    bitmaps: HashMap<u64, ID2D1Bitmap>,
    big: Vec<u64>,
}

pub fn client_size(hwnd: HWND) -> (u32, u32) {
    let mut rc = RECT::default();
    unsafe {
        let _ = GetClientRect(hwnd, &mut rc);
    }
    ((rc.right - rc.left).max(1) as u32, (rc.bottom - rc.top).max(1) as u32)
}

impl Canvas {
    pub fn new(hwnd: HWND) -> Option<Canvas> {
        let g = gfx();
        let size = client_size(hwnd);
        unsafe {
            let props = D2D1_RENDER_TARGET_PROPERTIES {
                r#type: D2D1_RENDER_TARGET_TYPE_DEFAULT,
                pixelFormat: D2D1_PIXEL_FORMAT {
                    format: DXGI_FORMAT_B8G8R8A8_UNORM,
                    alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
                },
                dpiX: 96.0,
                dpiY: 96.0,
                usage: D2D1_RENDER_TARGET_USAGE_NONE,
                minLevel: D2D1_FEATURE_LEVEL_DEFAULT,
            };
            let hprops = D2D1_HWND_RENDER_TARGET_PROPERTIES {
                hwnd,
                pixelSize: D2D_SIZE_U { width: size.0, height: size.1 },
                presentOptions: D2D1_PRESENT_OPTIONS_NONE,
            };
            let rt = g.d2d.CreateHwndRenderTarget(&props, &hprops).ok()?;
            rt.SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE);
            let brush = rt.CreateSolidColorBrush(&hex(0).d2d(), None).ok()?;
            Some(Canvas { hwnd, rt, size, brush, formats: HashMap::new(), bitmaps: HashMap::new(), big: Vec::new() })
        }
    }

    /// Returns false if the target must be recreated.
    pub fn begin(&mut self) {
        let sz = client_size(self.hwnd);
        if sz != self.size {
            unsafe {
                let _ = self.rt.Resize(&D2D_SIZE_U { width: sz.0, height: sz.1 });
            }
            self.size = sz;
        }
        unsafe {
            self.rt.BeginDraw();
            self.rt.SetTransform(&Matrix3x2::identity());
        }
    }

    pub fn end(&mut self) -> bool {
        unsafe { self.rt.EndDraw(None, None).is_ok() }
    }

    pub fn set_transform(&self, scale: f32, tx: f32, ty: f32) {
        // logical -> pixels: p * scale + t
        let m = Matrix3x2 { M11: scale, M12: 0.0, M21: 0.0, M22: scale, M31: tx, M32: ty };
        unsafe { self.rt.SetTransform(&m) }
    }

    pub fn clear(&self, c: C) {
        unsafe { self.rt.Clear(Some(&c.d2d())) }
    }

    fn b(&self, c: C) -> &ID2D1SolidColorBrush {
        unsafe { self.brush.SetColor(&c.d2d()) };
        &self.brush
    }

    pub fn fill(&self, r: R, c: C) {
        unsafe { self.rt.FillRectangle(&r.d2d(), self.b(c)) }
    }

    pub fn fill_rr(&self, r: R, rad: f32, c: C) {
        let rr = D2D1_ROUNDED_RECT { rect: r.d2d(), radiusX: rad, radiusY: rad };
        unsafe { self.rt.FillRoundedRectangle(&rr, self.b(c)) }
    }

    pub fn stroke_rr(&self, r: R, rad: f32, c: C, w: f32) {
        let rr = D2D1_ROUNDED_RECT { rect: r.inset(w / 2.0).d2d(), radiusX: rad, radiusY: rad };
        unsafe { self.rt.DrawRoundedRectangle(&rr, self.b(c), w, None::<&ID2D1StrokeStyle>) }
    }

    pub fn fill_circle(&self, cx: f32, cy: f32, rad: f32, c: C) {
        let e = D2D1_ELLIPSE { point: Vector2 { X: cx, Y: cy }, radiusX: rad, radiusY: rad };
        unsafe { self.rt.FillEllipse(&e, self.b(c)) }
    }

    pub fn stroke_circle(&self, cx: f32, cy: f32, rad: f32, c: C, w: f32) {
        let e = D2D1_ELLIPSE { point: Vector2 { X: cx, Y: cy }, radiusX: rad, radiusY: rad };
        unsafe { self.rt.DrawEllipse(&e, self.b(c), w, None::<&ID2D1StrokeStyle>) }
    }

    pub fn line(&self, x1: f32, y1: f32, x2: f32, y2: f32, c: C, w: f32) {
        unsafe {
            self.rt.DrawLine(
                Vector2 { X: x1, Y: y1 },
                Vector2 { X: x2, Y: y2 },
                self.b(c),
                w,
                None::<&ID2D1StrokeStyle>,
            )
        }
    }

    fn grad_brush(&self, p0: (f32, f32), p1: (f32, f32), stops: &[(f32, C)]) -> Option<ID2D1LinearGradientBrush> {
        unsafe {
            let st: Vec<D2D1_GRADIENT_STOP> =
                stops.iter().map(|(p, c)| D2D1_GRADIENT_STOP { position: *p, color: c.d2d() }).collect();
            let coll = self.rt.CreateGradientStopCollection(&st, D2D1_GAMMA_2_2, D2D1_EXTEND_MODE_CLAMP).ok()?;
            let props = D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES {
                startPoint: Vector2 { X: p0.0, Y: p0.1 },
                endPoint: Vector2 { X: p1.0, Y: p1.1 },
            };
            self.rt.CreateLinearGradientBrush(&props, None, &coll).ok()
        }
    }

    /// Vertical gradient filling a (rounded) rect.
    pub fn vgrad(&self, r: R, rad: f32, stops: &[(f32, C)]) {
        self.grad(r, rad, (r.x, r.y), (r.x, r.bottom()), stops)
    }

    pub fn grad(&self, r: R, rad: f32, p0: (f32, f32), p1: (f32, f32), stops: &[(f32, C)]) {
        if let Some(br) = self.grad_brush(p0, p1, stops) {
            unsafe {
                if rad > 0.0 {
                    let rr = D2D1_ROUNDED_RECT { rect: r.d2d(), radiusX: rad, radiusY: rad };
                    self.rt.FillRoundedRectangle(&rr, &br);
                } else {
                    self.rt.FillRectangle(&r.d2d(), &br);
                }
            }
        }
    }

    /// A soft glow: an ellipse of `c` fading to transparent at its edge.
    pub fn glow(&self, cx: f32, cy: f32, rx: f32, ry: f32, c: C) {
        unsafe {
            let st = [
                D2D1_GRADIENT_STOP { position: 0.0, color: c.d2d() },
                D2D1_GRADIENT_STOP { position: 0.55, color: c.with_a(c.a * 0.55).d2d() },
                D2D1_GRADIENT_STOP { position: 1.0, color: c.with_a(0.0).d2d() },
            ];
            let Ok(coll) = self.rt.CreateGradientStopCollection(&st, D2D1_GAMMA_2_2, D2D1_EXTEND_MODE_CLAMP) else { return };
            let props = D2D1_RADIAL_GRADIENT_BRUSH_PROPERTIES {
                center: Vector2 { X: cx, Y: cy },
                gradientOriginOffset: Vector2 { X: 0.0, Y: 0.0 },
                radiusX: rx,
                radiusY: ry,
            };
            if let Ok(br) = self.rt.CreateRadialGradientBrush(&props, None, &coll) {
                let e = D2D1_ELLIPSE { point: Vector2 { X: cx, Y: cy }, radiusX: rx, radiusY: ry };
                self.rt.FillEllipse(&e, &br);
            }
        }
    }

    pub fn clip(&self, r: R) {
        unsafe { self.rt.PushAxisAlignedClip(&r.d2d(), D2D1_ANTIALIAS_MODE_ALIASED) }
    }
    pub fn unclip(&self) {
        unsafe { self.rt.PopAxisAlignedClip() }
    }

    pub fn fill_path(&self, p: &Path, c: C) {
        if let Some(g) = &p.geo {
            unsafe { self.rt.FillGeometry(g, self.b(c), None::<&ID2D1Brush>) }
        }
    }
    pub fn fill_path_grad(&self, p: &Path, p0: (f32, f32), p1: (f32, f32), stops: &[(f32, C)]) {
        if let (Some(g), Some(br)) = (&p.geo, self.grad_brush(p0, p1, stops)) {
            unsafe { self.rt.FillGeometry(g, &br, None::<&ID2D1Brush>) }
        }
    }
    pub fn stroke_path(&self, p: &Path, c: C, w: f32) {
        if let Some(g) = &p.geo {
            unsafe { self.rt.DrawGeometry(g, self.b(c), w, None::<&ID2D1StrokeStyle>) }
        }
    }

    /// Width in logical px of one line of `s` (no render target needed).
    pub fn text_width(s: &str, f: &Font) -> f32 {
        let g = gfx();
        let fam = g.resolve_family(f.family);
        unsafe {
            let wf = wide(&fam);
            let Ok(tf) = g.dw.CreateTextFormat(
                PCWSTR(wf.as_ptr()),
                None,
                DWRITE_FONT_WEIGHT(f.weight as i32),
                if f.italic { DWRITE_FONT_STYLE_ITALIC } else { DWRITE_FONT_STYLE_NORMAL },
                DWRITE_FONT_STRETCH_NORMAL,
                f.size,
                w!("en-us"),
            ) else {
                return 0.0;
            };
            let ws: Vec<u16> = s.encode_utf16().collect();
            if let Ok(l) = g.dw.CreateTextLayout(&ws, &tf, 10000.0, 1000.0) {
                let mut m = DWRITE_TEXT_METRICS::default();
                if l.GetMetrics(&mut m).is_ok() {
                    return m.widthIncludingTrailingWhitespace;
                }
            }
        }
        0.0
    }

    fn format(&mut self, f: &Font, align: Align, wrap: bool) -> Option<IDWriteTextFormat> {
        let g = gfx();
        let fam = g.resolve_family(f.family);
        let key = (fam.clone(), (f.size * 10.0) as u32, f.weight, f.italic, align, wrap);
        if let Some(tf) = self.formats.get(&key) {
            return Some(tf.clone());
        }
        unsafe {
            let wf = wide(&fam);
            let tf = g
                .dw
                .CreateTextFormat(
                    PCWSTR(wf.as_ptr()),
                    None,
                    DWRITE_FONT_WEIGHT(f.weight as i32),
                    if f.italic { DWRITE_FONT_STYLE_ITALIC } else { DWRITE_FONT_STYLE_NORMAL },
                    DWRITE_FONT_STRETCH_NORMAL,
                    f.size,
                    w!("en-us"),
                )
                .ok()?;
            let _ = tf.SetTextAlignment(match align {
                Align::Left => DWRITE_TEXT_ALIGNMENT_LEADING,
                Align::Center => DWRITE_TEXT_ALIGNMENT_CENTER,
                Align::Right => DWRITE_TEXT_ALIGNMENT_TRAILING,
            });
            let _ = tf.SetParagraphAlignment(if wrap { DWRITE_PARAGRAPH_ALIGNMENT_NEAR } else { DWRITE_PARAGRAPH_ALIGNMENT_CENTER });
            let _ = tf.SetWordWrapping(if wrap { DWRITE_WORD_WRAPPING_WRAP } else { DWRITE_WORD_WRAPPING_NO_WRAP });
            if let Ok(sign) = g.dw.CreateEllipsisTrimmingSign(&tf) {
                let trim = DWRITE_TRIMMING {
                    granularity: DWRITE_TRIMMING_GRANULARITY_CHARACTER,
                    delimiter: 0,
                    delimiterCount: 0,
                };
                let _ = tf.SetTrimming(&trim, &sign);
            }
            self.formats.insert(key, tf.clone());
            Some(tf)
        }
    }

    /// Single line text, vertically centred in r, trimmed with ellipsis.
    pub fn text(&mut self, s: &str, r: R, f: &Font, c: C, align: Align) {
        self.text_ex(s, r, f, c, align, false)
    }

    /// Wrapped text starting at the top of r (clipped to r).
    pub fn text_wrap(&mut self, s: &str, r: R, f: &Font, c: C, align: Align) {
        self.text_ex(s, r, f, c, align, true)
    }

    fn text_ex(&mut self, s: &str, r: R, f: &Font, c: C, align: Align, wrap: bool) {
        let Some(tf) = self.format(f, align, wrap) else { return };
        let ws: Vec<u16> = s.encode_utf16().collect();
        unsafe {
            self.brush.SetColor(&c.d2d());
            self.rt.DrawText(
                &ws,
                &tf,
                &r.d2d(),
                &self.brush,
                D2D1_DRAW_TEXT_OPTIONS_CLIP,
                DWRITE_MEASURING_MODE_NATURAL,
            );
        }
    }

    pub fn measure(&mut self, s: &str, f: &Font) -> f32 {
        let Some(tf) = self.format(f, Align::Left, false) else { return 0.0 };
        let ws: Vec<u16> = s.encode_utf16().collect();
        unsafe {
            if let Ok(l) = gfx().dw.CreateTextLayout(&ws, &tf, 10000.0, 1000.0) {
                let mut m = DWRITE_TEXT_METRICS::default();
                if l.GetMetrics(&mut m).is_ok() {
                    return m.widthIncludingTrailingWhitespace;
                }
            }
        }
        0.0
    }

    pub fn icon(&mut self, ic: &Icon, r: R) {
        let bmp = match self.bitmaps.get(&ic.id) {
            Some(b) => b.clone(),
            None => unsafe {
                let props = D2D1_BITMAP_PROPERTIES {
                    pixelFormat: D2D1_PIXEL_FORMAT {
                        format: DXGI_FORMAT_B8G8R8A8_UNORM,
                        alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
                    },
                    dpiX: 96.0,
                    dpiY: 96.0,
                };
                match self.rt.CreateBitmap(
                    D2D_SIZE_U { width: ic.w, height: ic.h },
                    Some(ic.px.as_ptr() as *const _),
                    ic.w * 4,
                    &props,
                ) {
                    Ok(b) => {
                        if self.bitmaps.len() > 600 {
                            self.bitmaps.clear();
                        }
                        if ic.w * ic.h > 512 * 512 {
                            // desktop pictures: keep only the newest couple on the GPU
                            self.big.push(ic.id);
                            while self.big.len() > 2 {
                                let old = self.big.remove(0);
                                self.bitmaps.remove(&old);
                            }
                        }
                        self.bitmaps.insert(ic.id, b.clone());
                        b
                    }
                    Err(_) => return,
                }
            },
        };
        unsafe {
            self.rt.DrawBitmap(
                &bmp,
                Some(&r.d2d()),
                1.0,
                D2D1_BITMAP_INTERPOLATION_MODE_LINEAR,
                None,
            );
        }
    }
}

/// Path builder (SVG-like). Coordinates are in whatever space the caller draws in.
pub struct Path {
    geo: Option<ID2D1PathGeometry>,
    sink: Option<ID2D1GeometrySink>,
    open: bool,
    cur: (f32, f32),
    last_ctrl: (f32, f32),
}

fn v(x: f32, y: f32) -> Vector2 {
    Vector2 { X: x, Y: y }
}

impl Path {
    pub fn new() -> Path {
        let g = gfx();
        unsafe {
            let geo = g.d2d.CreatePathGeometry().ok();
            let sink = geo.as_ref().and_then(|g| g.Open().ok());
            if let Some(s) = &sink {
                s.SetFillMode(D2D1_FILL_MODE_WINDING);
            }
            Path { geo, sink, open: false, cur: (0.0, 0.0), last_ctrl: (0.0, 0.0) }
        }
    }
    pub fn m(mut self, x: f32, y: f32) -> Self {
        if let Some(s) = &self.sink {
            unsafe {
                if self.open {
                    s.EndFigure(D2D1_FIGURE_END_OPEN);
                }
                s.BeginFigure(v(x, y), D2D1_FIGURE_BEGIN_FILLED);
            }
        }
        self.open = true;
        self.cur = (x, y);
        self.last_ctrl = (x, y);
        self
    }
    pub fn l(mut self, x: f32, y: f32) -> Self {
        if let Some(s) = &self.sink {
            unsafe { s.AddLine(v(x, y)) }
        }
        self.cur = (x, y);
        self.last_ctrl = (x, y);
        self
    }
    /// Cubic bezier (absolute).
    pub fn c(mut self, x1: f32, y1: f32, x2: f32, y2: f32, x: f32, y: f32) -> Self {
        if let Some(s) = &self.sink {
            unsafe {
                s.AddBezier(&D2D1_BEZIER_SEGMENT { point1: v(x1, y1), point2: v(x2, y2), point3: v(x, y) })
            }
        }
        self.cur = (x, y);
        self.last_ctrl = (x2, y2);
        self
    }
    /// Smooth cubic (SVG "S"), absolute.
    pub fn s(self, x2: f32, y2: f32, x: f32, y: f32) -> Self {
        let (cx, cy) = self.cur;
        let (lx, ly) = self.last_ctrl;
        let x1 = 2.0 * cx - lx;
        let y1 = 2.0 * cy - ly;
        self.c(x1, y1, x2, y2, x, y)
    }
    /// Quadratic (absolute).
    pub fn q(mut self, x1: f32, y1: f32, x: f32, y: f32) -> Self {
        if let Some(s) = &self.sink {
            unsafe { s.AddQuadraticBezier(&D2D1_QUADRATIC_BEZIER_SEGMENT { point1: v(x1, y1), point2: v(x, y) }) }
        }
        self.cur = (x, y);
        self.last_ctrl = (x1, y1);
        self
    }
    /// Smooth quadratic (SVG "T"), absolute.
    pub fn t(self, x: f32, y: f32) -> Self {
        let (cx, cy) = self.cur;
        let (lx, ly) = self.last_ctrl;
        self.q(2.0 * cx - lx, 2.0 * cy - ly, x, y)
    }
    pub fn z(mut self) -> Self {
        if let Some(s) = &self.sink {
            unsafe { s.EndFigure(D2D1_FIGURE_END_CLOSED) }
        }
        self.open = false;
        self
    }
    pub fn done(mut self) -> Path {
        if let Some(s) = self.sink.take() {
            unsafe {
                if self.open {
                    s.EndFigure(D2D1_FIGURE_END_OPEN);
                }
                let _ = s.Close();
            }
        }
        self.open = false;
        self
    }
}

/// Rounded rect with individual corner radii (tl, tr, br, bl).
pub fn rr_path(r: R, tl: f32, tr: f32, br: f32, bl: f32) -> Path {
    let k = 0.5523;
    let (x, y, x2, y2) = (r.x, r.y, r.right(), r.bottom());
    Path::new()
        .m(x + tl, y)
        .l(x2 - tr, y)
        .c(x2 - tr + tr * k, y, x2, y + tr - tr * k, x2, y + tr)
        .l(x2, y2 - br)
        .c(x2, y2 - br + br * k, x2 - br + br * k, y2, x2 - br, y2)
        .l(x + bl, y2)
        .c(x + bl - bl * k, y2, x, y2 - bl + bl * k, x, y2 - bl)
        .l(x, y + tl)
        .c(x, y + tl - tl * k, x + tl - tl * k, y, x + tl, y)
        .z()
        .done()
}
