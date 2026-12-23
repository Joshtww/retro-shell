//! Rendering of every surface for the three themes. Layout values follow the
//! approved mockups (logical px; the canvas transform applies the scale).

use windows::Win32::Foundation::*;
use windows::Win32::System::SystemInformation::GetLocalTime;
use windows::Win32::UI::WindowsAndMessaging::GetWindowRect;

use crate::app::{launcher_size, App, DeskGrid, Hit, Role};
use crate::gfx::*;
use crate::icons;
use crate::settings::{IconSize, ThemeKind};
use crate::theme::*;
use crate::tray::{self, TrayIcon};

pub struct Dc<'a> {
    pub cv: &'a mut Canvas,
    pub hits: Vec<(R, Hit)>,
    pub hover: Option<Hit>,
    pub scale: f32,
    /// Monitor index of the surface being drawn.
    pub mon: usize,
}

impl Dc<'_> {
    fn hit(&mut self, r: R, h: Hit) {
        self.hits.push((r, h));
    }
    fn hov(&self, h: &Hit) -> bool {
        self.hover.as_ref() == Some(h)
    }
    fn ui(&self) {
        self.cv.set_transform(self.scale, 0.0, 0.0);
    }
    fn logical(&self) -> (f32, f32) {
        (self.cv.size.0 as f32 / self.scale, self.cv.size.1 as f32 / self.scale)
    }
    fn px(&self, logical: f32) -> u32 {
        (logical * self.scale).round().max(16.0) as u32
    }
}

const DAYS: [&str; 7] = ["Sunday", "Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday"];
const MONTHS: [&str; 12] = [
    "January", "February", "March", "April", "May", "June", "July", "August", "September", "October", "November", "December",
];

fn now() -> SYSTEMTIME {
    unsafe { GetLocalTime() }
}
fn clock12(st: &SYSTEMTIME) -> String {
    let h = match st.wHour % 12 {
        0 => 12,
        h => h,
    };
    format!("{}:{:02} {}", h, st.wMinute, if st.wHour < 12 { "AM" } else { "PM" })
}
fn clock24(st: &SYSTEMTIME) -> String {
    format!("{:02}:{:02}", st.wHour, st.wMinute)
}
fn long_date(st: &SYSTEMTIME) -> String {
    format!("{}, {} {}", DAYS[st.wDayOfWeek as usize % 7], st.wDay, MONTHS[(st.wMonth as usize + 11) % 12])
}
fn short_date(st: &SYSTEMTIME) -> String {
    format!(
        "{} {} {}",
        &DAYS[st.wDayOfWeek as usize % 7][..3],
        st.wDay,
        &MONTHS[(st.wMonth as usize + 11) % 12][..3]
    )
}
fn ago(t: u64) -> String {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let d = now.saturating_sub(t);
    match d {
        0..=59 => "Just now".into(),
        60..=3599 => format!("{} min ago", d / 60),
        3600..=86399 => format!("{} h ago", d / 3600),
        86400..=172799 => "Yesterday".into(),
        _ => format!("{} days ago", d / 86400),
    }
}

// ---- tiny original vector glyphs -----------------------------------------

fn glyph_gear(cv: &Canvas, cx: f32, cy: f32, r: f32, c: C) {
    for i in 0..8 {
        let a = i as f32 * std::f32::consts::PI / 4.0;
        let (s, co) = a.sin_cos();
        cv.line(cx + co * r * 0.55, cy + s * r * 0.55, cx + co * r, cy + s * r, c, r * 0.32);
    }
    cv.stroke_circle(cx, cy, r * 0.62, c, r * 0.22);
    cv.stroke_circle(cx, cy, r * 0.22, c, r * 0.16);
}

fn glyph_power(cv: &Canvas, cx: f32, cy: f32, r: f32, c: C, w: f32) {
    // arc approximated with a path (gap at the top)
    let p = Path::new();
    let mut p = p;
    let steps = 24;
    for i in 0..=steps {
        let a = -std::f32::consts::FRAC_PI_2 + 0.6 + (2.0 * std::f32::consts::PI - 1.2) * i as f32 / steps as f32;
        let (s, co) = a.sin_cos();
        let (x, y) = (cx + co * r, cy + s * r);
        p = if i == 0 { p.m(x, y) } else { p.l(x, y) };
    }
    let p = p.done();
    cv.stroke_path(&p, c, w);
    cv.line(cx, cy - r - 1.5, cx, cy - r * 0.15, c, w);
}

fn glyph_search(cv: &Canvas, x: f32, y: f32, c: C) {
    cv.stroke_circle(x + 7.0, y + 7.0, 5.0, c, 1.5);
    cv.line(x + 10.8, y + 10.8, x + 14.0, y + 14.0, c, 1.6);
}

/// Rows the Quick Settings list of sound outputs shows at once.
pub const QUICK_DEV_ROWS: usize = 5;

/// A circular arc as a path (angles in degrees, clockwise on screen; at most 90° apart).
fn arc(cx: f32, cy: f32, r: f32, a0: f32, a1: f32) -> crate::gfx::Path {
    let (a0, a1) = (a0.to_radians(), a1.to_radians());
    let k = 4.0 / 3.0 * ((a1 - a0) / 4.0).tan();
    let (x0, y0) = (cx + r * a0.cos(), cy + r * a0.sin());
    let (x3, y3) = (cx + r * a1.cos(), cy + r * a1.sin());
    crate::gfx::Path::new()
        .m(x0, y0)
        .c(x0 - k * r * a0.sin(), y0 + k * r * a0.cos(), x3 + k * r * a1.sin(), y3 - k * r * a1.cos(), x3, y3)
        .done()
}

/// Wi-Fi fan: `lit` of its three arcs drawn in `c`, the rest faint.
fn glyph_wifi(cv: &Canvas, cx: f32, cy: f32, lit: usize, c: C) {
    let by = cy + 5.5;
    cv.fill_circle(cx, by, 1.6, c);
    for (i, r) in [4.5f32, 8.0, 11.5].iter().enumerate() {
        let col = if i < lit { c } else { c.with_a(c.a * 0.3) };
        cv.stroke_path(&arc(cx, by, *r, 225.0, 315.0), col, 1.7);
    }
}

/// Network cable plug.
fn glyph_ethernet(cv: &Canvas, cx: f32, cy: f32, c: C) {
    cv.stroke_rr(R::new(cx - 6.0, cy - 2.0, 12.0, 8.5), 1.5, c, 1.5);
    cv.line(cx, cy - 2.0, cx, cy - 7.5, c, 1.6);
    for dx in [-3.0, 0.0, 3.0] {
        cv.line(cx + dx, cy + 3.0, cx + dx, cy + 5.0, c, 1.2);
    }
}

/// Not connected: a globe, struck through.
fn glyph_no_net(cv: &Canvas, cx: f32, cy: f32, c: C) {
    cv.stroke_circle(cx, cy, 6.5, c, 1.4);
    cv.line(cx - 6.5, cy, cx + 6.5, cy, c.with_a(c.a * 0.6), 1.0);
    cv.stroke_path(&arc(cx + 6.0, cy, 8.5, 135.0, 225.0), c.with_a(c.a * 0.6), 1.0);
    cv.line(cx - 7.5, cy + 7.5, cx + 7.5, cy - 7.5, c, 1.6);
}

/// Speaker with sound waves for the level (0..1), or a cross when muted.
fn glyph_speaker(cv: &Canvas, cx: f32, cy: f32, level: f32, mute: bool, c: C) {
    let x = cx - 3.0;
    let body = crate::gfx::Path::new()
        .m(x - 6.0, cy - 2.6)
        .l(x - 3.0, cy - 2.6)
        .l(x + 1.5, cy - 6.5)
        .l(x + 1.5, cy + 6.5)
        .l(x - 3.0, cy + 2.6)
        .l(x - 6.0, cy + 2.6)
        .z()
        .done();
    cv.fill_path(&body, c);
    if mute {
        cv.line(x + 5.0, cy - 3.0, x + 11.0, cy + 3.0, c, 1.6);
        cv.line(x + 5.0, cy + 3.0, x + 11.0, cy - 3.0, c, 1.6);
        return;
    }
    let waves = if level <= 0.001 { 0 } else if level < 0.34 { 1 } else if level < 0.67 { 2 } else { 3 };
    for (i, r) in [4.5f32, 8.0, 11.5].iter().enumerate() {
        let col = if i < waves { c } else { c.with_a(c.a * 0.25) };
        cv.stroke_path(&arc(x + 1.5, cy, *r, -40.0, 40.0), col, 1.5);
    }
}

/// The Bluetooth rune.
fn glyph_bt(cv: &Canvas, cx: f32, cy: f32, c: C) {
    let p = crate::gfx::Path::new()
        .m(cx - 4.5, cy - 4.0)
        .l(cx + 4.0, cy + 3.5)
        .l(cx, cy + 7.5)
        .l(cx, cy - 7.5)
        .l(cx + 4.0, cy - 3.5)
        .l(cx - 4.5, cy + 4.0)
        .done();
    cv.stroke_path(&p, c, 1.6);
}

fn glyph_folder(cv: &Canvas, x: f32, y: f32, s: f32) {
    let k = s / 40.0;
    let p = Path::new()
        .m(x + 4.0 * k, y + 11.0 * k).l(x + 16.0 * k, y + 11.0 * k).l(x + 19.0 * k, y + 14.0 * k)
        .l(x + 36.0 * k, y + 14.0 * k).l(x + 36.0 * k, y + 34.0 * k).l(x + 4.0 * k, y + 34.0 * k).z().done();
    cv.fill_path(&p, hex(0xf6d06b));
    cv.fill(R::new(x + 4.0 * k, y + 17.0 * k, 32.0 * k, 17.0 * k), hex(0xfbe08f));
}

fn glyph_monitor(cv: &Canvas, x: f32, y: f32, s: f32) {
    let k = s / 40.0;
    cv.fill_rr(R::new(x + 4.0 * k, y + 8.0 * k, 32.0 * k, 24.0 * k), 3.0 * k, hex(0xdfe9f7));
    cv.stroke_rr(R::new(x + 4.0 * k, y + 8.0 * k, 32.0 * k, 24.0 * k), 3.0 * k, hex(0x5b7fb8), 1.0);
    cv.fill(R::new(x + 8.0 * k, y + 12.0 * k, 24.0 * k, 15.0 * k), hex(0x3a7bd5));
    cv.fill(R::new(x + 14.0 * k, y + 33.0 * k, 12.0 * k, 3.0 * k), hex(0x9aa8bd));
}

fn glyph_picture(cv: &Canvas, x: f32, y: f32, s: f32) {
    let k = s / 40.0;
    cv.fill(R::new(x + 5.0 * k, y + 9.0 * k, 30.0 * k, 22.0 * k), hex(0xffffff));
    cv.stroke_rr(R::new(x + 5.0 * k, y + 9.0 * k, 30.0 * k, 22.0 * k), 0.0, hex(0x6f8aa6), 1.0);
    let p = Path::new()
        .m(x + 8.0 * k, y + 28.0 * k).l(x + 16.0 * k, y + 18.0 * k).l(x + 22.0 * k, y + 25.0 * k)
        .l(x + 26.0 * k, y + 21.0 * k).l(x + 32.0 * k, y + 28.0 * k).z().done();
    cv.fill_path(&p, hex(0x3bb35a));
    cv.fill_circle(x + 27.0 * k, y + 14.0 * k, 2.2 * k, hex(0xf0a23a));
}

fn glyph_music(cv: &Canvas, x: f32, y: f32, s: f32) {
    let k = s / 40.0;
    let c = hex(0x3d6fd6);
    cv.fill_circle(x + 14.0 * k, y + 28.0 * k, 5.0 * k, c);
    cv.fill_circle(x + 27.0 * k, y + 24.0 * k, 4.0 * k, c);
    let p = Path::new()
        .m(x + 19.0 * k, y + 28.0 * k).l(x + 19.0 * k, y + 8.0 * k).l(x + 31.0 * k, y + 5.0 * k).l(x + 31.0 * k, y + 23.0 * k).done();
    cv.stroke_path(&p, c, 3.0 * k);
}

fn glyph_tile(cv: &Canvas, x: f32, y: f32, s: f32, bg: u32, kind: u8) {
    let k = s / 40.0;
    cv.fill_rr(R::new(x + 5.0 * k, y + 5.0 * k, 30.0 * k, 30.0 * k), 5.0 * k, hex(bg));
    let w = hex(0xffffff);
    match kind {
        0 => {
            for i in 0..3 {
                let yy = y + (14.0 + 6.0 * i as f32) * k;
                cv.line(x + 12.0 * k, yy, x + 28.0 * k, yy, w, 2.5 * k);
            }
        }
        1 => {
            let p = Path::new().m(x + 13.0 * k, y + 14.0 * k).l(x + 19.0 * k, y + 20.0 * k).l(x + 13.0 * k, y + 26.0 * k).done();
            cv.stroke_path(&p, w, 2.8 * k);
            cv.line(x + 21.0 * k, y + 27.0 * k, x + 28.0 * k, y + 27.0 * k, w, 2.5 * k);
        }
        _ => {
            cv.line(x + 20.0 * k, y + 11.0 * k, x + 20.0 * k, y + 25.0 * k, w, 3.0 * k);
            let p = Path::new().m(x + 14.0 * k, y + 19.0 * k).l(x + 20.0 * k, y + 25.0 * k).l(x + 26.0 * k, y + 19.0 * k).done();
            cv.stroke_path(&p, w, 3.0 * k);
            cv.line(x + 13.0 * k, y + 30.0 * k, x + 27.0 * k, y + 30.0 * k, w, 2.5 * k);
        }
    }
}

/// The Retro Shell start logo: white disc, green wave, orange sun dot (original).
/// Retro Shell's own mark (original artwork): a white disc with a green wave
/// and an orange sun, drawn `s` px wide with a soft drop shadow.
fn start_logo(cv: &Canvas, x: f32, y: f32, s: f32) {
    let k = s / 22.0;
    let (cx, cy, r) = (x + 11.0 * k, y + 11.0 * k, 10.0 * k);
    cv.fill_circle(cx + 1.2 * k, cy + 1.5 * k, r, hexa(0x0c3a0a, 0.45));
    cv.fill_circle(cx, cy, r, hex(0xffffff));
    let p = Path::new()
        .m(x + 4.0 * k, y + 12.0 * k)
        .q(x + 7.5 * k, y + 8.0 * k, x + 11.0 * k, y + 12.0 * k)
        .t(x + 18.0 * k, y + 12.0 * k)
        .done();
    cv.stroke_path(&p, hex(0x2f8a2f), 2.2 * k);
    cv.fill_circle(cx, y + 7.0 * k, 2.2 * k, hex(0xf0a23a));
}

/// Simple head-and-shoulders mark for an empty user picture.
fn glyph_person(cv: &Canvas, r: R, c: C) {
    let cx = r.x + r.w / 2.0;
    cv.fill_circle(cx, r.y + r.h * 0.38, r.w * 0.17, c);
    let sh = Path::new()
        .m(r.x + r.w * 0.2, r.bottom() - r.h * 0.1)
        .q(cx, r.y + r.h * 0.42, r.right() - r.w * 0.2, r.bottom() - r.h * 0.1)
        .z()
        .done();
    cv.fill_path(&sh, c);
}

pub(crate) fn icon_px(sz: IconSize) -> f32 {
    match sz {
        IconSize::Small => 32.0,
        IconSize::Medium => 40.0,
        IconSize::Large => 52.0,
    }
}

/// One icon of a bar: a pinned app with its open windows, or one window.
struct BarItem {
    hit: Hit,
    prog: Option<usize>,
    wins: Vec<isize>,
}

struct BarItems {
    items: Vec<BarItem>,
    /// Where the windows without a pin start, if a divider goes there.
    split: Option<usize>,
    /// Some windows did not fit (a "more" button comes last).
    more: bool,
    width: f32,
}

/// How many of `n` pins fit in `room` px at `step` px each.
fn fit_pins(n: usize, room: f32, step: f32) -> usize {
    ((room / step).floor().max(0.0) as usize).min(n)
}

impl App {
    fn icon_for(&self, src: &str, dc: &Dc, logical: f32) -> Option<std::rc::Rc<icons::Icon>> {
        let want = dc.px(logical);
        let size = if want <= 16 { 16 } else if want <= 24 { 24 } else if want <= 32 { 32 } else if want <= 48 { 48 } else if want <= 64 { 64 } else { 96 };
        icons::for_path(src, size)
    }

    fn draw_task_icon(&self, dc: &mut Dc, h: isize, r: R) {
        if let Some(ic) = self.task_icon(h) {
            dc.cv.icon(&ic, r);
        }
    }

    fn draw_prog_icon(&self, dc: &mut Dc, i: usize, r: R) {
        if let Some(p) = self.programs.get(i) {
            if let Some(ic) = self.icon_for(&p.target, dc, r.w) {
                dc.cv.icon(&ic, r);
            }
        }
    }

    fn draw_target_icon(&self, dc: &mut Dc, target: &str, r: R) {
        if let Some(ic) = self.icon_for(target, dc, r.w) {
            dc.cv.icon(&ic, r);
        }
    }

    // =====================================================================
    // Desktop

    pub fn draw_desktop(&self, dc: &mut Dc) {
        let t = self.settings.theme;
        let (w, h) = (dc.cv.size.0 as f32, dc.cv.size.1 as f32);
        self.paint_wall(dc.cv, w, h, 0.0, 0.0);
        dc.ui();
        let (lw, lh) = dc.logical();
        dc.hit(R::new(0.0, 0.0, lw, lh), Hit::Background);
        let st = now();
        let fam = font_family(t);

        // theme widgets
        match t {
            ThemeKind::Calm => {
                dc.cv.text(&clock24(&st), R::new(56.0, 50.0, 400.0, 96.0), &Font::new(fam, 88.0, 300), hex(CALM_INK), Align::Left);
                dc.cv.text(&long_date(&st), R::new(58.0, 146.0, 400.0, 26.0), &Font::new(fam, 18.0, 400), hex(CALM_INK2), Align::Left);
            }
            ThemeKind::Dusk => {
                self.draw_calendar(dc, lw - 40.0 - 280.0, 64.0, &st);
                let greet = match st.wHour {
                    5..=11 => "Good morning",
                    12..=17 => "Good afternoon",
                    18..=22 => "Good evening",
                    _ => "Good night",
                };
                dc.cv.text(greet, R::new(lw - 48.0 - 600.0, lh - 48.0 - 90.0, 600.0, 60.0), &Font::new(fam, 48.0, 300), hex(DUSK_TEXT), Align::Right);
                dc.cv.text(&long_date(&st), R::new(lw - 48.0 - 600.0, lh - 48.0 - 26.0, 600.0, 24.0), &Font::new(fam, 16.0, 400), hex(DUSK_TEXT2), Align::Right);
            }
            ThemeKind::Mist => {
                // a frosted card with the time and date
                let pl = pal(t);
                let card = R::new(48.0, 44.0, 300.0, 128.0);
                dc.cv.fill_rr(card, 24.0, hexa(pl.panel, 0.55));
                dc.cv.stroke_rr(card, 24.0, hexa(0xffffff, 0.8), 1.0);
                dc.cv.text(&clock24(&st), R::new(card.x + 22.0, card.y + 14.0, 260.0, 64.0), &Font::new(fam, 52.0, 500), hex(pl.ink), Align::Left);
                dc.cv.text(&long_date(&st), R::new(card.x + 24.0, card.y + 84.0, 260.0, 24.0), &Font::new(fam, 15.0, 500), hex(pl.ink2), Align::Left);
            }
            ThemeKind::Midnight => {
                // a large, light clock at the top left
                let pl = pal(t);
                dc.cv.text(&clock24(&st), R::new(40.0, 30.0, 400.0, 84.0), &Font::new("Segoe UI Variable Display|Segoe UI", 68.0, 300), hex(pl.ink), Align::Left);
                dc.cv.text(&long_date(&st), R::new(44.0, 112.0, 400.0, 24.0), &Font::new(fam, 16.0, 400), hex(pl.ink2), Align::Left);
            }
            ThemeKind::Classic | ThemeKind::Aurora | ThemeKind::Daylight => {}
        }

        // icons (column-major flow), on the primary monitor only
        if dc.mon != 0 {
            return;
        }
        let ip = icon_px(self.settings.icon_size);
        let cell_w = ip + 44.0;
        let cell_h = ip + 6.0 + 32.0 + 14.0;
        let (x0, y0, ymax) = match t {
            ThemeKind::Classic => (20.0, 20.0, lh - 40.0 - 8.0),
            ThemeKind::Calm => (50.0, 196.0, lh - 104.0),
            ThemeKind::Dusk => (100.0, 56.0, lh - 16.0),
            ThemeKind::Mist => (50.0, 196.0, lh - 104.0),
            ThemeKind::Aurora => (24.0, 56.0, lh - 104.0),
            ThemeKind::Daylight => (20.0, 20.0, lh - 48.0 - 8.0),
            ThemeKind::Midnight => (24.0, 160.0, lh - 48.0 - 8.0),
        };
        let rows = (((ymax - y0) / cell_h).floor() as usize).max(1);
        // right edge icons may use (Dusk keeps clear of its calendar)
        let xmax = match t {
            ThemeKind::Classic => lw - 20.0,
            ThemeKind::Calm => lw - 50.0,
            ThemeKind::Dusk => lw - 40.0 - 280.0 - 24.0,
            ThemeKind::Mist => lw - 50.0,
            ThemeKind::Aurora | ThemeKind::Midnight => lw - 24.0,
            ThemeKind::Daylight => lw - 20.0,
        };
        let cols = (((xmax - x0 + 6.0) / (cell_w + 6.0)).floor() as usize).max(1);
        // spread what's left over between the columns and rows, so the last
        // ones reach the edge margins (no dead strip at the right / bottom)
        let cw = if cols > 1 { (xmax - x0 - cell_w) / (cols - 1) as f32 } else { cell_w + 6.0 };
        let ch = if rows > 1 { (ymax - y0 - cell_h) / (rows - 1) as f32 } else { cell_h };
        let g = DeskGrid { x0, y0, cw: cw.max(cell_w + 6.0), ch: ch.max(cell_h), rows, cols };
        self.desk_grid.set(g);
        if self.settings.desk_icons_hidden {
            return;
        }
        let slots = self.desk_slots(&g);
        let drag = self.drag.as_ref().filter(|d| d.active && d.idx < self.desk_items.len());
        for (i, it) in self.desk_items.iter().enumerate() {
            let (x, y) = g.origin(slots[i]);
            let cell = R::new(x, y, cell_w, ip + 6.0 + 32.0 + 4.0);
            dc.hit(cell, Hit::DeskIcon(i));
            if drag.is_some_and(|d| d.idx == i) {
                continue; // drawn under the cursor below
            }
            let sel = self.desk_sel == Some(i);
            let hov = dc.hov(&Hit::DeskIcon(i));
            self.draw_desk_item(dc, it, x, y, cell_w, ip, if sel { 1.0 } else if hov { 0.55 } else { 0.0 });
        }
        if let Some(d) = drag {
            // target slot outline, then the icon itself following the cursor
            let (tx, ty) = g.origin(g.slot_at(d.at.0, d.at.1));
            let outline = match t {
                ThemeKind::Classic => hexa(0xffffff, 0.7),
                ThemeKind::Calm | ThemeKind::Mist | ThemeKind::Daylight => hexa(pal(t).ink, 0.35),
                ThemeKind::Dusk | ThemeKind::Aurora | ThemeKind::Midnight => hexa(0xffffff, 0.45),
            };
            dc.cv.stroke_rr(R::new(tx, ty, cell_w, ip + 6.0 + 32.0 + 4.0), 6.0, outline, 1.5);
            let it = &self.desk_items[d.idx];
            self.draw_desk_item(dc, it, d.at.0 - cell_w / 2.0, d.at.1 - ip / 2.0 - 4.0, cell_w, ip, 1.0);
        }
    }

    /// The grid slot of every desktop item. Items with a saved
    /// slot (inside the grid, not taken) keep it; the rest flow column by
    /// column into the free slots.
    pub fn desk_slots(&self, g: &DeskGrid) -> Vec<(usize, usize)> {
        let n = self.desk_items.len();
        let mut used = std::collections::HashSet::new();
        let mut out: Vec<Option<(usize, usize)>> = vec![None; n];
        for (i, it) in self.desk_items.iter().enumerate() {
            if let Some(&(c, r)) = self.settings.desk_pos.get(&it.target) {
                let s = (c as usize, r as usize);
                if s.0 < g.cols && s.1 < g.rows && used.insert(s) {
                    out[i] = Some(s);
                }
            }
        }
        let rows = g.rows.max(1);
        let mut k = 0;
        for o in out.iter_mut().filter(|o| o.is_none()) {
            loop {
                let s = (k / rows, k % rows);
                k += 1;
                if used.insert(s) {
                    *o = Some(s);
                    break;
                }
            }
        }
        out.into_iter().map(|o| o.unwrap_or((0, 0))).collect()
    }

    /// One desktop icon with its label; `hl` = highlight strength (0 = none).
    #[allow(clippy::too_many_arguments)]
    fn draw_desk_item(&self, dc: &mut Dc, it: &crate::programs::DesktopItem, x: f32, y: f32, cell_w: f32, ip: f32, hl: f32) {
        let t = self.settings.theme;
        let fam = font_family(t);
        let font = Font::new(fam, 12.0, 400);
        let cell = R::new(x, y, cell_w, ip + 6.0 + 32.0 + 4.0);
        if hl > 0.0 {
            match t {
                ThemeKind::Classic => dc.cv.fill_rr(cell, 3.0, self.accent().with_a(0.55 * hl)),
                ThemeKind::Calm | ThemeKind::Mist | ThemeKind::Daylight => dc.cv.fill_rr(cell, 10.0, hexa(pal(t).ink, 0.10 * hl)),
                ThemeKind::Dusk | ThemeKind::Aurora | ThemeKind::Midnight => dc.cv.fill_rr(cell, 10.0, hexa(0xffffff, 0.12 * hl)),
            }
        }
        if let Some(ic) = self.icon_for(&it.icon_src, dc, ip) {
            dc.cv.icon(&ic, R::new(x + (cell_w - ip) / 2.0, y + 4.0, ip, ip));
        }
        let lr = R::new(x + 2.0, y + ip + 8.0, cell_w - 4.0, 32.0);
        match t {
            ThemeKind::Classic => {
                dc.cv.text_wrap(&it.name, R::new(lr.x + 1.0, lr.y + 1.0, lr.w, lr.h), &font, hexa(0x000000, 0.9), Align::Center);
                dc.cv.text_wrap(&it.name, lr, &font, hex(0xffffff), Align::Center);
            }
            ThemeKind::Calm | ThemeKind::Mist | ThemeKind::Daylight => dc.cv.text_wrap(&it.name, lr, &Font::new(fam, 12.0, 500), hex(pal(t).ink), Align::Center),
            ThemeKind::Dusk | ThemeKind::Aurora | ThemeKind::Midnight => {
                dc.cv.text_wrap(&it.name, R::new(lr.x, lr.y + 1.0, lr.w, lr.h), &font, hexa(0x000000, 0.6), Align::Center);
                dc.cv.text_wrap(&it.name, lr, &font, hex(DUSK_TEXT), Align::Center);
            }
        }
    }

    fn draw_calendar(&self, dc: &mut Dc, x: f32, y: f32, st: &SYSTEMTIME) {
        let fam = DUSK_FONT;
        let accent = self.accent();
        let panel = R::new(x, y, 280.0, 300.0);
        dc.cv.fill_rr(panel, 18.0, hexa(0x1e2438, 0.7));
        dc.cv.stroke_rr(panel, 18.0, hexa(0xffffff, 0.08), 1.0);
        let title = format!("{} {}", MONTHS[(st.wMonth as usize + 11) % 12], st.wYear);
        dc.cv.text(&title, R::new(x + 18.0, y + 14.0, 244.0, 22.0), &Font::new(fam, 13.0, 600), hex(DUSK_TEXT), Align::Left);
        let cw = 244.0 / 7.0;
        for (i, d) in ["M", "T", "W", "T", "F", "S", "S"].iter().enumerate() {
            dc.cv.text(d, R::new(x + 18.0 + i as f32 * cw, y + 46.0, cw, 20.0), &Font::new(fam, 12.0, 400), hex(DUSK_TEXT2), Align::Center);
        }
        // weekday of the 1st (Monday-first): from today's weekday.
        let dow_today = (st.wDayOfWeek as i32 + 6) % 7; // Mon=0
        let first = ((dow_today - (st.wDay as i32 - 1) % 7) + 7) % 7;
        let dim = match st.wMonth {
            2 => {
                let y = st.wYear as i32;
                if (y % 4 == 0 && y % 100 != 0) || y % 400 == 0 { 29 } else { 28 }
            }
            4 | 6 | 9 | 11 => 30,
            _ => 31,
        };
        for d in 1..=dim {
            let idx = first + d - 1;
            let (c, r) = (idx % 7, idx / 7);
            let cx = x + 18.0 + c as f32 * cw;
            let cy = y + 70.0 + r as f32 * 32.0;
            let today = d == st.wDay as i32;
            if today {
                dc.cv.fill_circle(cx + cw / 2.0, cy + 14.0, 14.0, accent);
            }
            dc.cv.text(
                &d.to_string(),
                R::new(cx, cy, cw, 28.0),
                &Font::new(fam, 12.0, if today { 600 } else { 400 }),
                if today { hex(DUSK_GROUND) } else { hex(DUSK_TEXT) },
                Align::Center,
            );
        }
        dc.cv.text("No events today", R::new(x + 18.0, y + 268.0, 244.0, 20.0), &Font::new(fam, 12.0, 400), hex(DUSK_TEXT2), Align::Left);
    }

    // =====================================================================
    // Tray (notification area of other apps; primary monitor only)

    /// Icons to show in a bar with room for `max` slots; the last slot becomes
    /// an overflow chevron when there are more.
    /// The network glyph for the connection in use.
    fn draw_net_glyph(&self, cv: &Canvas, cx: f32, cy: f32, c: C) {
        use crate::sysctl::NetKind;
        let n = &self.sys.net;
        match n.kind {
            NetKind::Wifi => glyph_wifi(cv, cx, cy, ((n.bars as usize + 1) / 2).clamp(1, 3), c),
            NetKind::Ethernet | NetKind::Other => glyph_ethernet(cv, cx, cy, c),
            NetKind::None => glyph_no_net(cv, cx, cy, c),
        }
    }

    /// The bar's network and speaker icons: one button that opens Quick Settings.
    fn draw_sys_btn(&self, dc: &mut Dc, r: R, ink: C, hov: C, radius: f32) {
        if dc.hov(&Hit::Quick) || self.quick_open() {
            dc.cv.fill_rr(r, radius, hov);
        }
        let cy = r.y + r.h / 2.0;
        self.draw_net_glyph(dc.cv, r.x + r.w * 0.3, cy, ink);
        let (level, mute) = self.vol.as_ref().map_or((0.0, true), |v| (v.0, v.1));
        glyph_speaker(dc.cv, r.x + r.w * 0.72, cy, level, mute, ink);
        dc.hit(r, Hit::Quick);
    }

    fn tray_items(&self, dc: &Dc, max: usize) -> (Vec<TrayIcon>, bool) {
        if dc.mon != 0 {
            return (vec![], false);
        }
        let v = tray::visible();
        let over = v.len() > max;
        let shown: Vec<TrayIcon> = v.into_iter().take(if over { max - 1 } else { max }).collect();
        self.tray_shown.set(shown.len());
        (shown, over)
    }

    /// Width of the tray: the slide arrow plus the icons, as far as they are slid out.
    fn tray_width(&self, items: &[TrayIcon], over: bool, step: f32) -> f32 {
        if items.is_empty() && !over {
            return 0.0;
        }
        tray_arrow_w(step) + (items.len() + over as usize) as f32 * step * self.tray_open.get()
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_tray(&self, dc: &mut Dc, items: &[TrayIcon], over: bool, x: f32, cy: f32, size: f32, step: f32, hov: C, radius: f32, glyph: C) {
        if items.is_empty() && !over {
            return;
        }
        // slide arrow: '<' brings the icons out, '>' tucks them away (as in XP)
        let aw = tray_arrow_w(step);
        let ar = R::new(x + 1.0, cy - size / 2.0 - 4.0, aw - 2.0, size + 8.0);
        if dc.hov(&Hit::TrayToggle) {
            dc.cv.fill_rr(ar, radius, hov);
        }
        let open = self.tray_open.get();
        let (cx, d) = (ar.x + ar.w / 2.0, if self.settings.tray_collapsed { -1.0 } else { 1.0 });
        dc.cv.line(cx - 2.0 * d, cy - 4.5, cx + 2.0 * d, cy, glyph, 1.6);
        dc.cv.line(cx + 2.0 * d, cy, cx - 2.0 * d, cy + 4.5, glyph, 1.6);
        dc.hit(ar, Hit::TrayToggle);
        // icons sit against the right end and slide out from under the arrow
        let full = (items.len() + over as usize) as f32 * step;
        let region = R::new(x + aw, cy - size / 2.0 - 6.0, full * open, size + 12.0);
        if region.w < 1.0 {
            return;
        }
        let mut x = region.right() - full;
        let interactive = open >= 0.999;
        dc.cv.clip(region);
        let cell = |x: f32| R::new(x + 1.0, cy - size / 2.0 - 4.0, step - 2.0, size + 8.0);
        for t in items {
            let hr = cell(x);
            if dc.hov(&Hit::Tray(t.id)) {
                dc.cv.fill_rr(hr, radius, hov);
            }
            if let Some(ic) = &t.icon {
                dc.cv.icon(ic, R::new(x + (step - size) / 2.0, cy - size / 2.0, size, size));
            }
            if interactive {
                dc.hit(hr, Hit::Tray(t.id));
            }
            x += step;
        }
        if over {
            let hr = cell(x);
            if dc.hov(&Hit::TrayMore) {
                dc.cv.fill_rr(hr, radius, hov);
            }
            let cx = x + step / 2.0;
            dc.cv.line(cx - 4.5, cy + 2.5, cx, cy - 2.0, glyph, 1.6);
            dc.cv.line(cx, cy - 2.0, cx + 4.5, cy + 2.5, glyph, 1.6);
            if interactive {
                dc.hit(hr, Hit::TrayMore);
            }
        }
        dc.cv.unclip();
    }

    /// The desktop picture for a `w`×`h` pixel monitor, offset by (tx, ty) (bars).
    fn paint_wall(&self, cv: &mut Canvas, w: f32, h: f32, tx: f32, ty: f32) {
        use crate::app::WallSrc;
        match self.wall_src() {
            WallSrc::Art(k) => draw_wallpaper(cv, k, self.accent_of(k), w, h, tx, ty),
            WallSrc::Photo(p, stamp) => match icons::photo(&p, w as u32, h as u32, stamp) {
                Some(ic) => {
                    cv.set_transform(1.0, 0.0, 0.0);
                    cv.icon(&ic, R::new(tx, ty, w, h));
                }
                // still loading, or unreadable: the theme's picture meanwhile
                None => draw_wallpaper(cv, self.settings.theme, self.accent(), w, h, tx, ty),
            },
            WallSrc::Solid(c) => {
                cv.set_transform(1.0, 0.0, 0.0);
                cv.fill(R::new(tx, ty, w, h), hex(c));
            }
        }
    }

    /// The clock's calendar flyout.
    /// Quick Settings: Wi-Fi (or network) and Bluetooth tiles, the volume slider, links to settings.
    pub fn draw_quick(&self, dc: &mut Dc) {
        use crate::sysctl::NetKind;
        dc.ui();
        let t = self.settings.theme;
        let fam = font_family(t);
        let (lw, lh) = dc.logical();
        let accent = self.accent();
        let cs = classic_scheme(self.settings.accent_classic);
        // (bg, ink, dim ink, hover wash, border, tile, ink on an "on" tile)
        let (bg, ink, dim, hov, border, tile, on_ink) = match t {
            ThemeKind::Classic => (hex(0xffffff), hex(0x000000), hex(0x5a5a5a), hexa(cs.sel, 0.16), hex(cs.tray_edge), hex(0xeef1f7), hex(0xffffff)),
            ThemeKind::Dusk => (hex(0x1a2033), hex(DUSK_TEXT), hexa(DUSK_TEXT, 0.6), hexa(0xffffff, 0.08), hexa(0xffffff, 0.14), hexa(0xffffff, 0.06), hex(DUSK_GROUND)),
            _ => {
                let p = pal(t);
                let line = if p.dark { 0xffffff } else { p.ink };
                let on_ink = if p.dark { hex(0x0d111c) } else { hex(0xffffff) };
                (hex(p.window), hex(p.ink), hex(p.ink2), hexa(line, 0.08), hexa(line, 0.12), hex(p.field), on_ink)
            }
        };
        let (pad, rad): (f32, f32) = match t {
            ThemeKind::Classic => (12.0, 3.0),
            ThemeKind::Mist => (16.0, 16.0),
            _ => (16.0, 12.0),
        };
        dc.cv.fill(R::new(0.0, 0.0, lw, lh), bg);
        dc.cv.stroke_rr(R::new(0.5, 0.5, lw - 1.0, lh - 1.0), if t == ThemeKind::Classic { 0.0 } else { 8.0 }, border, 1.0);
        let f_name = Font::new(fam, 13.0, 600);
        let f_small = Font::new(fam, 11.5, 400);

        if let Some((outs, cur, top)) = &self.quick_devs {
            // the list of sound outputs
            let br = R::new(pad - 4.0, pad - 4.0, 32.0, 32.0);
            if dc.hov(&Hit::QDevBack) {
                dc.cv.fill_rr(br, rad.min(8.0), hov);
            }
            let (cx, cy) = (br.x + 15.0, br.y + 16.0);
            dc.cv.line(cx + 2.0, cy - 5.0, cx - 3.0, cy, ink, 1.6);
            dc.cv.line(cx - 3.0, cy, cx + 2.0, cy + 5.0, ink, 1.6);
            dc.hit(br, Hit::QDevBack);
            dc.cv.text("Sound output", R::new(br.right() + 6.0, br.y, lw - br.right() - pad, 32.0), &f_name, ink, Align::Left);
            let y0 = pad + 40.0;
            if outs.is_empty() {
                dc.cv.text("No sound outputs found", R::new(pad, y0, lw - 2.0 * pad, 34.0), &f_small, dim, Align::Left);
            }
            for (k, (i, o)) in outs.iter().enumerate().skip(*top).take(QUICK_DEV_ROWS).enumerate() {
                let r = R::new(pad - 4.0, y0 + k as f32 * 36.0, lw - 2.0 * pad + 8.0, 34.0);
                let on = cur.as_deref() == Some(o.id.as_str());
                if dc.hov(&Hit::QDev(i)) {
                    dc.cv.fill_rr(r, rad.min(8.0), hov);
                }
                if on {
                    dc.cv.fill_rr(R::new(r.x + 2.0, r.y + 9.0, 3.0, 16.0), 1.5, accent);
                }
                glyph_speaker(dc.cv, r.x + 24.0, r.y + 17.0, 0.5, false, if on { ink } else { dim });
                let f = if on { &f_name } else { &f_small };
                dc.cv.text(&o.name, R::new(r.x + 44.0, r.y, r.w - 52.0, r.h), f, ink, Align::Left);
                dc.hit(r, Hit::QDev(i));
            }
            if outs.len() > QUICK_DEV_ROWS {
                // more below / above: a thin scroll mark
                let h = lh - y0 - 8.0;
                let frac = QUICK_DEV_ROWS as f32 / outs.len() as f32;
                let pos = *top as f32 / outs.len() as f32;
                dc.cv.fill_rr(R::new(lw - 5.0, y0 + h * pos, 3.0, h * frac), 1.5, dim.with_a(0.5));
            }
            return;
        }

        // tiles
        let n = self.sys.net.clone();
        let wifi = self.sys.wifi;
        let net_name = match (wifi, n.kind) {
            (Some(_), _) => "Wi-Fi",
            (None, NetKind::Ethernet) => "Ethernet",
            _ => "Network",
        };
        let net_on = wifi.unwrap_or(n.kind != NetKind::None);
        let net_status = if wifi == Some(false) {
            "Off".to_string()
        } else if n.kind == NetKind::None {
            "Not connected".to_string()
        } else {
            let what = if n.kind == NetKind::Wifi && !n.name.is_empty() { n.name.clone() } else { "Connected".into() };
            if n.internet { what } else { format!("{what} · no internet") }
        };
        let bt = self.sys.bt;
        let bt_status = match bt {
            None => "Not available",
            Some(true) => "On",
            Some(false) => "Off",
        };
        let tw = (lw - 2.0 * pad - 10.0) / 2.0;
        let th = 72.0;
        let tiles = [
            (R::new(pad, pad, tw, th), net_name.to_string(), net_status, net_on, Hit::QNet, Hit::QNetMore, 0),
            (R::new(pad + tw + 10.0, pad, tw, th), "Bluetooth".to_string(), bt_status.to_string(), bt == Some(true), Hit::QBt, Hit::QBtMore, 1),
        ];
        for (r, name, status, on, main, more, which) in tiles {
            let fill = if on { accent } else { tile };
            dc.cv.fill_rr(r, rad, fill);
            if !on && t == ThemeKind::Classic {
                dc.cv.stroke_rr(r, rad, hex(cs.side_edge), 1.0);
            }
            let fg = if on { on_ink } else { ink };
            let mr = R::new(r.x, r.y, r.w - 30.0, r.h);
            let ar = R::new(r.right() - 30.0, r.y, 30.0, r.h);
            let wash = if on { hexa(if on_ink.r > 0.5 { 0xffffff } else { 0x000000 }, 0.14) } else { hov };
            let disabled = which == 1 && bt.is_none();
            if !disabled && dc.hov(&main) {
                dc.cv.fill_rr(mr, rad, wash);
            }
            if dc.hov(&more) {
                dc.cv.fill_rr(ar, rad, wash);
            }
            dc.cv.fill(R::new(ar.x, r.y + 14.0, 1.0, r.h - 28.0), fg.with_a(0.25));
            let (gx, gy) = (r.x + 22.0, r.y + 20.0);
            if which == 0 {
                match (wifi, n.kind) {
                    (Some(false), _) => glyph_wifi(dc.cv, gx, gy, 0, fg),
                    (Some(true), NetKind::None) => glyph_wifi(dc.cv, gx, gy, 0, fg),
                    _ => self.draw_net_glyph(dc.cv, gx, gy, fg),
                }
            } else {
                glyph_bt(dc.cv, gx, gy, if disabled { fg.with_a(0.4) } else { fg });
            }
            dc.cv.text(&name, R::new(r.x + 12.0, r.y + 32.0, r.w - 48.0, 18.0), &f_name, fg, Align::Left);
            dc.cv.text(&status, R::new(r.x + 12.0, r.y + 50.0, r.w - 48.0, 16.0), &f_small, fg.with_a(0.8), Align::Left);
            let (cx, cy) = (ar.x + 15.0, r.y + r.h / 2.0);
            dc.cv.line(cx - 2.0, cy - 4.0, cx + 2.0, cy, fg, 1.5);
            dc.cv.line(cx + 2.0, cy, cx - 2.0, cy + 4.0, fg, 1.5);
            if !disabled {
                dc.hit(mr, main);
            }
            dc.hit(ar, more);
        }

        // volume
        let vy = pad + th + 18.0;
        let (level, mute, dev) = match &self.vol {
            Some((l, m, d)) => (*l, *m, d.clone()),
            None => (0.0, true, "No sound output".to_string()),
        };
        let mb = R::new(pad, vy, 36.0, 36.0);
        if dc.hov(&Hit::QMute) {
            dc.cv.fill_rr(mb, rad.min(10.0), hov);
        }
        glyph_speaker(dc.cv, mb.x + 18.0, mb.y + 18.0, level, mute, ink);
        dc.hit(mb, Hit::QMute);
        let tx = pad + 50.0;
        let tr_w = lw - pad - 46.0 - tx;
        self.vol_track.set((tx, tr_w));
        let cy = vy + 18.0;
        let fillc = if mute { dim } else { accent };
        dc.cv.fill_rr(R::new(tx, cy - 2.0, tr_w, 4.0), 2.0, ink.with_a(0.18));
        let kx = tx + tr_w * level.clamp(0.0, 1.0);
        dc.cv.fill_rr(R::new(tx, cy - 2.0, kx - tx, 4.0), 2.0, fillc);
        let big = dc.hov(&Hit::QVol);
        dc.cv.fill_circle(kx, cy, if big { 9.0 } else { 8.0 }, fillc);
        dc.cv.stroke_circle(kx, cy, if big { 9.0 } else { 8.0 }, bg, 2.0);
        dc.hit(R::new(tx - 10.0, vy, tr_w + 20.0, 36.0), Hit::QVol);
        let pct = format!("{}", (level * 100.0).round() as i32);
        dc.cv.text(&pct, R::new(lw - pad - 38.0, vy, 38.0, 36.0), &Font::new(fam, 12.5, 500), ink, Align::Right);
        // the output in use: click for the list of outputs
        let dr = R::new(tx - 6.0, vy + 36.0, lw - pad - tx + 6.0, 22.0);
        if dc.hov(&Hit::QDevices) {
            dc.cv.fill_rr(dr, rad.min(6.0), hov);
        }
        dc.cv.text(&dev, R::new(dr.x + 6.0, dr.y, dr.w - 26.0, dr.h), &f_small, if dc.hov(&Hit::QDevices) { ink } else { dim }, Align::Left);
        let (cx, cy2) = (dr.right() - 10.0, dr.y + dr.h / 2.0);
        dc.cv.line(cx - 2.0, cy2 - 3.5, cx + 1.5, cy2, dim, 1.4);
        dc.cv.line(cx + 1.5, cy2, cx - 2.0, cy2 + 3.5, dim, 1.4);
        if self.vol.is_some() {
            dc.hit(dr, Hit::QDevices);
        }

        // footer: the connection, and sound settings
        let fy = lh - 44.0;
        dc.cv.fill(R::new(0.0, fy, lw, 1.0), border);
        if t == ThemeKind::Classic {
            dc.cv.fill(R::new(1.0, fy + 1.0, lw - 2.0, lh - fy - 2.0), hex(cs.side));
        }
        let fr = R::new(lw - pad - 120.0, fy + 8.0, 120.0, 28.0);
        if dc.hov(&Hit::QSound) {
            dc.cv.fill_rr(fr, rad.min(8.0), hov);
        }
        dc.cv.text("Sound settings  ›", fr, &f_small, ink, Align::Center);
        dc.hit(fr, Hit::QSound);
        self.draw_net_glyph(dc.cv, pad + 9.0, fy + 22.0, dim);
        let summary = match n.kind {
            NetKind::None => "No internet connection".to_string(),
            NetKind::Wifi => format!("Wi-Fi{}", if n.name.is_empty() { String::new() } else { format!(": {}", n.name) }),
            NetKind::Ethernet => if n.internet { "Ethernet: connected".into() } else { "Ethernet: no internet".into() },
            NetKind::Other => n.name.clone(),
        };
        dc.cv.text(&summary, R::new(pad + 24.0, fy, fr.x - pad - 28.0, 44.0), &f_small, dim, Align::Left);
    }

    pub fn draw_cal_flyout(&self, dc: &mut Dc) {
        use crate::calendar;
        dc.ui();
        let t = self.settings.theme;
        let fam = font_family(t);
        let (lw, lh) = dc.logical();
        let accent = self.accent();
        let st = now();
        // (bg, ink, dim ink, header ink, hover, today ink, border)
        let (bg, ink, dim, band_ink, hov, today_ink, border) = match t {
            ThemeKind::Classic => (hex(0xffffff), hex(0x000000), hex(0xa0a0a0), hex(0xffffff), hex(0xc1d2ee), hex(0xffffff), hex(0x0a3f9c)),
            ThemeKind::Dusk => (hex(0x1a2033), hex(DUSK_TEXT), hexa(DUSK_TEXT, 0.35), hex(DUSK_TEXT), hexa(0xffffff, 0.08), hex(DUSK_GROUND), hexa(0xffffff, 0.14)),
            _ => {
                let p = pal(t);
                let line = if p.dark { 0xffffff } else { p.ink };
                (hex(p.window), hex(p.ink), hexa(p.ink, 0.35), hex(p.ink), hexa(line, 0.08), hex(p.window), hexa(line, 0.12))
            }
        };
        let (pad, head_h, time_px, cell_h) = match t {
            ThemeKind::Classic => (12.0, 86.0, 30.0, 34.0),
            ThemeKind::Calm | ThemeKind::Mist => (20.0, 104.0, 40.0, 38.0),
            ThemeKind::Dusk | ThemeKind::Aurora | ThemeKind::Daylight | ThemeKind::Midnight => (18.0, 100.0, 38.0, 37.0),
        };
        let full = R::new(0.0, 0.0, lw, lh);
        dc.cv.fill(full, bg);

        // header: live time and today's date
        let time = if t == ThemeKind::Classic {
            let h = match st.wHour % 12 {
                0 => 12,
                h => h,
            };
            format!("{}:{:02}:{:02} {}", h, st.wMinute, st.wSecond, if st.wHour < 12 { "AM" } else { "PM" })
        } else {
            format!("{:02}:{:02}:{:02}", st.wHour, st.wMinute, st.wSecond)
        };
        let date = format!(
            "{}, {} {}, {}",
            DAYS[st.wDayOfWeek as usize % 7],
            MONTHS[(st.wMonth as usize + 11) % 12],
            st.wDay,
            st.wYear
        );
        let head = R::new(0.0, 0.0, lw, head_h);
        if t == ThemeKind::Classic {
            dc.cv.vgrad(head, 0.0, &[(0.0, hex(0x3d8af7)), (0.12, hex(0x2a6fe8)), (1.0, hex(0x1554d0))]);
            dc.cv.line(0.0, head_h - 0.5, lw, head_h - 0.5, hex(0x0a3f9c), 1.0);
        }
        let tw = if t == ThemeKind::Classic { 400 } else { 300 };
        dc.cv.text(&time, R::new(pad + 4.0, 12.0, lw - 2.0 * pad, time_px + 10.0), &Font::new(fam, time_px, tw), band_ink, Align::Left);
        let date_c = if t == ThemeKind::Classic { hexa(0xffffff, 0.9) } else { accent };
        dc.cv.text(&date, R::new(pad + 4.0, head_h - 34.0, lw - 2.0 * pad, 20.0), &Font::new(fam, 13.0, if t == ThemeKind::Classic { 400 } else { 600 }), date_c, Align::Left);
        if t != ThemeKind::Classic {
            dc.cv.line(pad, head_h - 0.5, lw - pad, head_h - 0.5, border, 1.0);
        }

        // month title and arrows
        let (y, m) = self.cal_month;
        let my = head_h + 12.0;
        let title = format!("{} {}", MONTHS[(m as usize + 11) % 12], y);
        let tf = Font::new(fam, 14.0, 600);
        let ttw = dc.cv.measure(&title, &tf) + 16.0;
        let tr = R::new(pad - 4.0, my, ttw, 30.0);
        let this_month = (y, m) == (st.wYear as i32, st.wMonth as u32);
        if !this_month && dc.hov(&Hit::CalToday) {
            dc.cv.fill_rr(tr, 4.0, hov);
        }
        dc.cv.text(&title, R::new(tr.x + 8.0, tr.y, tr.w, tr.h), &tf, ink, Align::Left);
        if !this_month {
            dc.hit(tr, Hit::CalToday); // back to today
        }
        for (i, h) in [(0, Hit::CalPrev), (1, Hit::CalNext)] {
            let r = R::new(lw - pad - 64.0 + i as f32 * 34.0, my, 30.0, 30.0);
            if dc.hov(&h) {
                dc.cv.fill_rr(r, if t == ThemeKind::Classic { 3.0 } else { 8.0 }, hov);
            }
            let (cx, cy) = (r.x + 15.0, r.y + 15.0);
            let d = if i == 0 { 1.0 } else { -1.0 };
            dc.cv.line(cx + 2.5 * d, cy - 5.0, cx - 2.5 * d, cy, ink, 1.6);
            dc.cv.line(cx - 2.5 * d, cy, cx + 2.5 * d, cy + 5.0, ink, 1.6);
            dc.hit(r, h);
        }

        // weekday initials and the 6-week grid
        let first = calendar::first_day_of_week();
        let cw = (lw - 2.0 * pad) / 7.0;
        let wy = my + 38.0;
        let wf = Font::new(fam, 11.5, 600);
        for c in 0..7u32 {
            let wd = (first + c) % 7;
            dc.cv.text(&DAYS[wd as usize][..2], R::new(pad + c as f32 * cw, wy, cw, 18.0), &wf, dim, Align::Center);
        }
        let gy = wy + 22.0;
        let df = Font::new(fam, 13.0, 400);
        let bold = Font::new(fam, 13.0, 700);
        for (i, (cy_, cm, cd)) in calendar::grid(y, m, first).iter().enumerate() {
            let r = R::new(pad + (i % 7) as f32 * cw, gy + (i / 7) as f32 * cell_h, cw, cell_h);
            let today = (*cy_, *cm, *cd) == (st.wYear as i32, st.wMonth as u32, st.wDay as u32);
            let other = *cm != m;
            let (cx, cyy) = (r.x + r.w / 2.0, r.y + r.h / 2.0);
            let rad = (cell_h.min(cw) / 2.0 - 2.0).max(10.0);
            if today {
                match t {
                    ThemeKind::Classic => dc.cv.fill_rr(R::new(r.x + 2.0, r.y + 2.0, r.w - 4.0, r.h - 4.0), 2.0, accent),
                    _ => dc.cv.fill_circle(cx, cyy, rad, accent),
                }
            }
            let c = if today { today_ink } else if other { dim } else { ink };
            dc.cv.text(&cd.to_string(), r, if today { &bold } else { &df }, c, Align::Center);
        }

        dc.cv.stroke_rr(R::new(0.5, 0.5, lw - 1.0, lh - 1.0), 0.0, border, 1.0);
    }

    pub fn draw_tip(&self, dc: &mut Dc) {
        use crate::app::{TIP_FONT_SIZE, TIP_LINE, TIP_PAD};
        dc.ui();
        let (lw, lh) = dc.logical();
        let t = self.settings.theme;
        let r = R::new(0.0, 0.0, lw, lh);
        let (bg, border, ink, radius) = match t {
            ThemeKind::Classic => (hex(0xffffe1), hex(0x767676), hex(0x000000), 0.0),
            ThemeKind::Dusk => (hex(0x1e2438), hexa(0xffffff, 0.16), hex(DUSK_TEXT), 0.0),
            _ => {
                let p = pal(t);
                (hex(p.window), hexa(if p.dark { 0xffffff } else { p.ink }, 0.18), hex(p.ink), 0.0)
            }
        };
        dc.cv.fill_rr(r, radius, bg);
        dc.cv.stroke_rr(R::new(0.5, 0.5, lw - 1.0, lh - 1.0), radius, border, 1.0);
        let font = Font::new(font_family(t), TIP_FONT_SIZE, 400);
        for (i, line) in self.tip_lines.iter().enumerate() {
            let y = TIP_PAD.1 + i as f32 * TIP_LINE;
            dc.cv.text(line, R::new(TIP_PAD.0, y, lw - 2.0 * TIP_PAD.0, TIP_LINE), &font, ink, Align::Left);
        }
    }

    // =====================================================================
    // Bars

    pub fn draw_bar(&self, dc: &mut Dc, role: Role, hwnd: HWND) {
        let mut wr = RECT::default();
        unsafe {
            let _ = GetWindowRect(hwnd, &mut wr);
        }
        if role != Role::ClassicTaskbar {
            // the wallpaper continues under the translucent bar: draw it in monitor coordinates
            let m = self.mons.get(dc.mon).map_or(RECT::default(), |m| m.rect);
            let (mw, mh) = ((m.right - m.left) as f32, (m.bottom - m.top) as f32);
            self.paint_wall(dc.cv, mw, mh, -(wr.left - m.left) as f32, -(wr.top - m.top) as f32);
        }
        dc.ui();
        match role {
            Role::ClassicTaskbar => self.draw_classic_taskbar(dc),
            Role::CalmDock => self.draw_calm_dock(dc),
            Role::DuskTop => self.draw_dusk_top(dc),
            Role::DuskDock => self.draw_dusk_dock(dc),
            Role::AuroraTop => self.draw_aurora_top(dc),
            Role::ElevenBar => self.draw_eleven_bar(dc),
        }
    }

    fn draw_classic_taskbar(&self, dc: &mut Dc) {
        let tasks = self.tasks_on(dc.mon);
        let (lw, lh) = dc.logical();
        let fam = CLASSIC_FONT;
        let cs = classic_scheme(self.settings.accent_classic);
        dc.cv.vgrad(R::new(0.0, 0.0, lw, lh), 0.0, &[(0.0, hex(cs.bar[0])), (0.1, hex(cs.bar[1])), (0.5, hex(cs.bar[2])), (1.0, hex(cs.bar[3]))]);

        // start button
        // glossy green pill: square on the left, round on the right; lighter
        // on hover, darker while Start is open
        let sr = R::new(0.0, 0.0, 118.0, lh);
        let open = self.launcher_visible;
        let hov = dc.hov(&Hit::Start);
        let stops: [(f32, C); 5] = if open {
            [(0.0, hex(0x2a7a22)), (0.1, hex(0x23701c)), (0.5, hex(0x1f6a18)), (0.9, hex(0x1b5f15)), (1.0, hex(0x174f12))]
        } else if hov {
            [(0.0, hex(0x8fe07a)), (0.1, hex(0x5cc248)), (0.5, hex(0x45ab33)), (0.9, hex(0x369a26)), (1.0, hex(0x2b7e1f))]
        } else {
            [(0.0, hex(0x7bd166)), (0.1, hex(0x4db23a)), (0.5, hex(0x3a9a2b)), (0.9, hex(0x2e8a22)), (1.0, hex(0x23701a))]
        };
        let rad = (lh * 0.46).min(20.0);
        let p = rr_path(sr, 0.0, rad, rad, 0.0);
        dc.cv.fill_path_grad(&p, (0.0, 0.0), (0.0, lh), &stops);
        // gloss on the upper half, and a dark rim that deepens round the right end
        let gloss_a = if open { 0.10 } else { 0.28 };
        dc.cv.fill_path_grad(&p, (0.0, 0.0), (0.0, lh), &[(0.0, hexa(0xffffff, gloss_a)), (0.42, hexa(0xffffff, gloss_a * 0.35)), (0.5, hexa(0xffffff, 0.0)), (1.0, hexa(0xffffff, 0.0))]);
        dc.cv.fill_path_grad(&p, (sr.right() - rad * 1.6, 0.0), (sr.right(), 0.0), &[(0.0, hexa(0x000000, 0.0)), (1.0, hexa(0x0b3a08, 0.45))]);
        dc.cv.stroke_path(&p, hexa(0x0e4a0a, 0.55), 1.0);
        dc.cv.line(1.0, 1.0, sr.right() - rad, 1.0, hexa(0xffffff, if open { 0.15 } else { 0.45 }), 1.0);
        let dy = if open { 1.0 } else { 0.0 };
        let ls = (lh * 0.6).min(24.0);
        // Retro Shell's mark, or a picture the user chose (right-click Start)
        let fs_ = ls * 1.2;
        let custom = self.settings.start_logo.as_deref().and_then(|p| icons::picture(p, dc.px(fs_) as u32, false));
        match custom {
            Some(ic) => dc.cv.icon(&ic, R::new(7.0, (lh - fs_) / 2.0 + dy, fs_, fs_)),
            None => start_logo(dc.cv, 7.0 + (fs_ - ls) / 2.0, (lh - ls) / 2.0 + dy, ls),
        }
        let sf = Font::new(fam, (lh * 0.55).min(22.0), 700).italic();
        let tr = R::new(14.0 + ls * 1.2, dy, sr.w - ls * 1.2 - 14.0, lh);
        dc.cv.text("start", R::new(tr.x + 1.5, tr.y + 1.5, tr.w, tr.h), &sf, hexa(0x0c3a0a, 0.85), Align::Left);
        dc.cv.text("start", tr, &sf, hex(0xffffff), Align::Left);
        dc.hit(sr, Hit::Start);

        // tray
        let st = now();
        let clock = clock12(&st);
        let cf = Font::new(fam, 12.0, 400);
        let tw = dc.cv.measure(&clock, &cf);
        let (items, over) = self.tray_items(dc, 12);
        let iw = self.tray_width(&items, over, 22.0);
        let tray_w = 14.0 + iw + 44.0 + 18.0 + 10.0 + tw + 14.0;
        let tr = R::new(lw - tray_w, 0.0, tray_w, lh);
        dc.cv.vgrad(tr, 0.0, &[(0.0, hex(cs.tray[0])), (0.1, hex(cs.tray[1])), (1.0, hex(cs.tray[2]))]);
        dc.cv.line(tr.x + 0.5, 0.0, tr.x + 0.5, lh, hex(cs.tray_edge), 1.0);
        self.draw_tray(dc, &items, over, tr.x + 8.0, lh / 2.0, 16.0, 22.0, hexa(cs.fg, 0.2), 3.0, hex(cs.fg));
        self.draw_sys_btn(dc, R::new(tr.x + 8.0 + iw, (lh - 26.0) / 2.0, 42.0, 26.0), hex(cs.fg), hexa(cs.fg, 0.2), 3.0);
        let iw = iw + 44.0;
        let gr = R::new(tr.x + 10.0 + iw, (lh - 24.0) / 2.0, 24.0, 24.0);
        if dc.hov(&Hit::SettingsBtn) {
            dc.cv.fill_rr(gr, 4.0, hexa(cs.fg, 0.2));
        }
        glyph_gear(dc.cv, gr.x + 12.0, gr.y + 12.0, 7.0, hex(cs.fg));
        if self.update_available() {
            dc.cv.fill_circle(gr.right() - 3.0, gr.y + 4.0, 3.5, hex(0xff8c1a)); // update waiting
        }
        dc.hit(gr, Hit::SettingsBtn);
        let cr = R::new(tr.x + 38.0 + iw, 4.0, tw + 12.0, lh - 8.0);
        if dc.hov(&Hit::Clock) || self.cal_open() {
            dc.cv.fill_rr(cr, 3.0, hexa(cs.fg, if self.cal_open() { 0.22 } else { 0.14 }));
        }
        dc.cv.text(&clock, R::new(tr.x + 42.0 + iw, 0.0, tw + 4.0, lh), &cf, hex(cs.fg), Align::Left);
        dc.hit(cr, Hit::Clock);

        // quick launch: the taskbar pins (up to a third of the free room)
        let mut x0 = 124.0;
        // (an open app has its button instead, with its title)
        let shut: Vec<usize> = self.bar_pins.iter().copied().filter(|&p| self.pin_windows(Some(dc.mon), p).is_empty()).collect();
        let ql = &shut[..fit_pins(shut.len(), (tr.x - 6.0 - x0) / 3.0, 24.0)];
        if !ql.is_empty() {
            for &pn in ql {
                let r = R::new(x0, (lh - 24.0) / 2.0, 24.0, 24.0);
                if dc.hov(&Hit::BarPin(pn)) {
                    dc.cv.fill_rr(r, 3.0, hexa(cs.fg, 0.2));
                    dc.cv.stroke_rr(r, 3.0, hexa(cs.fg, 0.35), 1.0);
                }
                self.draw_prog_icon(dc, pn, R::new(r.x + 4.0, r.y + 4.0, 16.0, 16.0));
                dc.hit(r, Hit::BarPin(pn));
                x0 += 24.0;
            }
            x0 += 4.0;
            dc.cv.line(x0 + 0.5, 6.0, x0 + 0.5, lh - 6.0, hexa(0x000000, 0.25), 1.0);
            dc.cv.line(x0 + 1.5, 6.0, x0 + 1.5, lh - 6.0, hexa(0xffffff, 0.3), 1.0);
            x0 += 6.0;
        }

        // task buttons
        let avail = tr.x - 6.0 - x0;
        let n = tasks.len();
        let gap = 4.0;
        let (k, more) = fit(n, avail, CLASSIC_MIN_BTN + gap, 24.0 + gap);
        self.task_rest.borrow_mut().insert(dc.mon, tasks.iter().skip(k).map(|t| t.hwnd).collect());
        if let Some(mx) = more {
            let r = R::new(x0 + mx, (lh - 30.0) / 2.0, 24.0, 30.0);
            let (a, b) = if dc.hov(&Hit::TaskMore(dc.mon)) { cs.btn_hov } else { cs.btn };
            dc.cv.vgrad(r, 3.0, &[(0.0, hex(a)), (1.0, hex(b))]);
            dc.cv.stroke_rr(r, 3.0, hexa(0xffffff, if cs.fg == 0xffffff { 0.25 } else { 0.7 }), 1.0);
            let (cx, cy) = (r.x + 12.0, r.y + 15.0);
            for dx in [-4.0, 1.0] {
                dc.cv.line(cx + dx - 2.0, cy - 4.0, cx + dx + 2.0, cy, hex(cs.fg), 1.6);
                dc.cv.line(cx + dx + 2.0, cy, cx + dx - 2.0, cy + 4.0, hex(cs.fg), 1.6);
            }
            dc.hit(r, Hit::TaskMore(dc.mon));
        }
        if k > 0 {
            let room = more.map(|m| m - gap).unwrap_or(avail);
            let bw = ((room - gap * (k as f32 - 1.0)) / k as f32).min(170.0).max(CLASSIC_MIN_BTN);
            for (i, tk) in tasks.iter().take(k).enumerate() {
                let x = x0 + i as f32 * (bw + gap);
                let r = R::new(x, (lh - 30.0) / 2.0, bw, 30.0);
                let active = self.is_fg(tk.hwnd);
                let hov = dc.hov(&Hit::Task(tk.hwnd));
                if active {
                    dc.cv.fill_rr(r, 3.0, hex(cs.btn_on.0));
                    dc.cv.fill_rr(R::new(r.x, r.y, r.w, 3.0), 1.5, hexa(0x000000, 0.25));
                    dc.cv.stroke_rr(r, 3.0, hex(cs.btn_on.1), 1.0);
                } else {
                    let (a, b) = if hov { cs.btn_hov } else { cs.btn };
                    dc.cv.vgrad(r, 3.0, &[(0.0, hex(a)), (1.0, hex(b))]);
                    dc.cv.stroke_rr(r, 3.0, hexa(0xffffff, if cs.fg == 0xffffff { 0.25 } else { 0.7 }), 1.0);
                }
                self.draw_task_icon(dc, tk.hwnd, R::new(r.x + 7.0, r.y + 7.0, 16.0, 16.0));
                if bw > 50.0 {
                    dc.cv.text(&tk.title, R::new(r.x + 29.0, r.y, r.w - 35.0, r.h), &cf, hex(cs.fg), Align::Left);
                }
                dc.hit(r, Hit::Task(tk.hwnd));
            }
        }
    }

    /// The bar's apps on monitor `mon`, for `room` px at `step` px each: the pins
    /// that fit (each with its open windows), then the windows with no pin there.
    /// `sep` is the width of a divider between the two.
    fn bar_items(&self, mon: usize, room: f32, step: f32, sep: f32) -> BarItems {
        // pins leave one slot for the other windows
        let pins = &self.bar_pins[..fit_pins(self.bar_pins.len(), room - sep - step, step)];
        let mut items: Vec<BarItem> = pins
            .iter()
            .map(|&p| BarItem { hit: Hit::BarPin(p), prog: Some(p), wins: self.pin_windows(Some(mon), p) })
            .collect();
        let n_pins = items.len();
        let rest: Vec<isize> = self
            .tasks_on(mon)
            .iter()
            .map(|t| t.hwnd)
            .filter(|&h| !items.iter().any(|i| i.wins.contains(&h)))
            .collect();
        let split = n_pins > 0 && !rest.is_empty();
        let left = room - n_pins as f32 * step - if split { sep } else { 0.0 };
        let (shown, more) = fit(rest.len(), left, step, step);
        items.extend(rest[..shown].iter().map(|&h| BarItem { hit: Hit::Task(h), prog: None, wins: vec![h] }));
        self.task_rest.borrow_mut().insert(mon, rest[shown..].to_vec());
        let width = (items.len() + more.is_some() as usize) as f32 * step + if split { sep } else { 0.0 };
        BarItems { items, split: split.then_some(n_pins), more: more.is_some(), width }
    }

    fn draw_bar_icon(&self, dc: &mut Dc, it: &BarItem, r: R) {
        match it.prog {
            Some(p) => self.draw_prog_icon(dc, p, r),
            None => self.draw_task_icon(dc, it.wins[0], r),
        }
    }

    /// The bottom dock of Calm, Mist and Aurora (their palettes differ).
    fn draw_calm_dock(&self, dc: &mut Dc) {
        let t = self.settings.theme;
        let p = pal(t);
        let (lw, lh) = dc.logical();
        let fam = font_family(t);
        let accent = self.accent();
        let ink = hex(p.ink);
        // hover wash and dividers: ink on light panels, white on dark ones
        let wash = if p.dark { 0xffffff } else { p.ink };
        let hov = hexa(wash, if p.dark { 0.08 } else { 0.06 });
        let irad = if t == ThemeKind::Mist { 16.0 } else { 12.0 };
        // Aurora's tray and clock live in its top bar
        let tray_here = t != ThemeKind::Aurora;
        let item = 46.0;
        let gap = 6.0;
        let max_w = (lw - 2.0 * if tray_here { 220.0 } else { 40.0 }).max(200.0);
        let mut w = 10.0 + item + gap + 9.0 + gap;
        let bar = self.bar_items(dc.mon, max_w - (w - gap + 10.0), item + gap, 9.0 + gap);
        w += bar.width;
        w = w - gap + 10.0;
        let w = w.min(max_w);
        let dock = R::new((lw - w) / 2.0, lh - 20.0 - 64.0, w, 64.0);
        let rad = p.radius;
        let shade = if p.dark { 0x000000 } else if t == ThemeKind::Mist { 0x283270 } else { p.ink };
        for (d, a) in [(10.0, 0.035), (5.0, 0.05), (2.0, 0.06)] {
            let a = if p.dark { a * 3.0 } else { a };
            dc.cv.fill_rr(R::new(dock.x - d * 0.3, dock.y + d * 0.6, dock.w + d * 0.6, dock.h + d * 0.4), rad + d * 0.3, hexa(shade, a));
        }
        dc.cv.fill_rr(dock, rad, hexa(p.panel, p.panel_a));
        let edge = if p.dark { hexa(0xffffff, 0.10) } else if t == ThemeKind::Mist { hexa(0xffffff, 0.9) } else { hexa(p.ink, 0.08) };
        dc.cv.stroke_rr(dock, rad, edge, 1.0);
        dc.cv.clip(dock);
        let iy = dock.y + 9.0;
        let mut x = dock.x + 10.0;
        // launcher
        let lr = R::new(x, iy, item, item);
        let on = dc.hov(&Hit::Start) || self.launcher_visible;
        let lc = if on { accent.with_a(0.85).over(if p.dark { hex(0xffffff) } else { ink }) } else { accent };
        match t {
            ThemeKind::Aurora => {
                // search first: a magnifier on the accent
                dc.cv.fill_rr(lr, 15.0, lc);
                glyph_search(dc.cv, lr.x + 15.0, lr.y + 15.0, hex(0x070b1c));
            }
            ThemeKind::Mist => {
                dc.cv.fill_rr(lr, item / 2.0, lc);
                let (cx, cy) = (lr.x + item / 2.0, lr.y + item / 2.0);
                let white = hex(0xffffff);
                dc.cv.stroke_circle(cx, cy, 3.6, white, 2.0);
                for (dx, dy) in [(0.0, -1.0), (0.0, 1.0), (-1.0, 0.0), (1.0, 0.0)] {
                    dc.cv.line(cx + dx * 7.5, cy + dy * 7.5, cx + dx * 10.5, cy + dy * 10.5, white, 2.0);
                }
            }
            _ => {
                dc.cv.fill_rr(lr, 12.0, lc);
                let (ox, oy) = (lr.x + 13.0, lr.y + 13.0);
                let k = 20.0 / 24.0;
                for (a, b) in [(4.0, 4.0), (14.0, 4.0), (4.0, 14.0), (14.0, 14.0)] {
                    dc.cv.stroke_rr(R::new(ox + a * k - 1.0, oy + b * k - 1.0, 6.0 * k + 2.0, 6.0 * k + 2.0), 1.5, hex(p.panel), 1.6);
                }
            }
        }
        dc.hit(lr, Hit::Start);
        x += item + gap;
        dc.cv.fill(R::new(x + 4.0, dock.y + 18.0, 1.0, 28.0), hexa(wash, 0.12));
        x += 9.0 + gap;
        for (i, it) in bar.items.iter().enumerate() {
            if bar.split == Some(i) {
                dc.cv.fill(R::new(x + 4.0, dock.y + 18.0, 1.0, 28.0), hexa(wash, 0.12));
                x += 9.0 + gap;
            }
            let r = R::new(x, iy, item, item);
            let active = it.wins.iter().any(|&h| self.is_fg(h));
            if active {
                let c = if t == ThemeKind::Mist { hexa(0xffffff, 0.92) } else { hex(p.sel) };
                dc.cv.fill_rr(r, irad, c);
            } else if dc.hov(&it.hit) {
                dc.cv.fill_rr(r, irad, hov);
            }
            self.draw_bar_icon(dc, it, R::new(r.x + 10.0, r.y + if it.wins.is_empty() { 8.0 } else { 7.0 }, 26.0, 26.0));
            // open: a dot (two for several windows)
            let mid = r.x + item / 2.0;
            let many = it.wins.len() > 1;
            if active && t == ThemeKind::Mist {
                let cx = if many { mid - 3.0 } else { mid };
                dc.cv.fill_rr(R::new(cx - 7.0, r.y + item - 6.0, 14.0, 3.0), 1.5, accent);
                if many {
                    dc.cv.fill_circle(mid + 8.0, r.y + item - 4.5, 1.8, accent);
                }
            } else if many {
                dc.cv.fill_circle(mid - 3.5, r.y + item - 5.0, 2.0, accent);
                dc.cv.fill_circle(mid + 3.5, r.y + item - 5.0, 2.0, accent);
            } else if !it.wins.is_empty() {
                dc.cv.fill_circle(mid, r.y + item - 5.0, 2.0, accent);
            }
            dc.hit(r, it.hit.clone());
            x += item + gap;
        }
        if bar.more {
            let r = R::new(x, iy, item, item);
            if dc.hov(&Hit::TaskMore(dc.mon)) {
                dc.cv.fill_rr(r, irad, hov);
            }
            for d in [-8.0, 0.0, 8.0] {
                dc.cv.fill_circle(r.x + item / 2.0 + d, r.y + item / 2.0 - 2.0, 2.4, ink);
            }
            dc.hit(r, Hit::TaskMore(dc.mon));
        }
        dc.cv.unclip();
        if !tray_here {
            return;
        }

        // tray pill (Mist: time over date)
        let st = now();
        let clock = clock24(&st);
        let cf = Font::new(fam, 13.0, if t == ThemeKind::Mist { 600 } else { 500 });
        let date = short_date(&st);
        let df = Font::new(fam, 11.5, 400);
        let mut tw = dc.cv.measure(&clock, &cf);
        if t == ThemeKind::Mist {
            tw = tw.max(dc.cv.measure(&date, &df));
        }
        let (items, over) = self.tray_items(dc, 10);
        let iw = self.tray_width(&items, over, 32.0);
        let pw = 18.0 + iw + 60.0 + 24.0 + 12.0 + tw + 18.0;
        let pill = R::new(lw - 20.0 - pw, lh - 20.0 - 64.0, pw, 64.0);
        dc.cv.fill_rr(pill, rad, hexa(p.panel, p.panel_a));
        dc.cv.stroke_rr(pill, rad, edge, 1.0);
        self.draw_tray(dc, &items, over, pill.x + 12.0, pill.y + 32.0, 20.0, 32.0, hov, 10.0, ink);
        self.draw_sys_btn(dc, R::new(pill.x + 12.0 + iw, pill.y + 14.0, 58.0, 36.0), ink, hov, 10.0);
        let iw = iw + 60.0;
        let gr = R::new(pill.x + 12.0 + iw, pill.y + 14.0, 36.0, 36.0);
        if dc.hov(&Hit::SettingsBtn) {
            dc.cv.fill_rr(gr, 10.0, hov);
        }
        glyph_gear(dc.cv, gr.x + 18.0, gr.y + 18.0, 8.0, ink);
        if self.update_available() {
            dc.cv.fill_circle(gr.right() - 3.0, gr.y + 4.0, 3.5, hex(0xff8c1a)); // update waiting
        }
        dc.hit(gr, Hit::SettingsBtn);
        let cr = R::new(pill.x + 50.0 + iw, pill.y + 10.0, tw + 14.0, 44.0);
        if dc.hov(&Hit::Clock) || self.cal_open() {
            dc.cv.fill_rr(cr, 10.0, hov);
        }
        if t == ThemeKind::Mist {
            dc.cv.text(&clock, R::new(pill.x + 54.0 + iw, pill.y + 12.0, tw + 4.0, 20.0), &cf, ink, Align::Right);
            dc.cv.text(&date, R::new(pill.x + 54.0 + iw, pill.y + 32.0, tw + 4.0, 18.0), &df, hex(p.ink2), Align::Right);
        } else {
            dc.cv.text(&clock, R::new(pill.x + 54.0 + iw, pill.y, tw + 4.0, 64.0), &cf, ink, Align::Left);
        }
        dc.hit(cr, Hit::Clock);
    }

    /// Daylight / Midnight: a full-width taskbar, Start, search and the apps centered,
    /// tray, Quick Settings and the clock at the right (Windows 11 style).
    fn draw_eleven_bar(&self, dc: &mut Dc) {
        let t = self.settings.theme;
        let p = pal(t);
        let (lw, lh) = dc.logical();
        let fam = font_family(t);
        let accent = self.accent();
        let ink = hex(p.ink);
        let wash = if p.dark { 0xffffff } else { p.ink };
        let hov = hexa(wash, if p.dark { 0.08 } else { 0.06 });
        let active_bg = if p.dark { hexa(0xffffff, 0.10) } else { hexa(0xffffff, 0.92) };
        dc.cv.fill(R::new(0.0, 0.0, lw, lh), hexa(p.panel, p.panel_a));
        dc.cv.fill(R::new(0.0, 0.0, lw, 1.0), hexa(wash, if p.dark { 0.07 } else { 0.08 }));

        // right: tray, Quick Settings, settings, clock (two lines)
        let st = now();
        let (clock, date) = (clock24(&st), format!("{:02}/{:02}/{}", st.wDay, st.wMonth, st.wYear));
        let cf = Font::new(fam, 12.0, 400);
        let tw = dc.cv.measure(&clock, &cf).max(dc.cv.measure(&date, &cf));
        let cr = R::new(lw - 6.0 - (tw + 20.0), 6.0, tw + 20.0, lh - 12.0);
        if dc.hov(&Hit::Clock) || self.cal_open() {
            dc.cv.fill_rr(cr, 6.0, hov);
        }
        dc.cv.text(&clock, R::new(cr.x, cr.y + 3.0, cr.w - 10.0, 16.0), &cf, ink, Align::Right);
        dc.cv.text(&date, R::new(cr.x, cr.y + 19.0, cr.w - 10.0, 16.0), &cf, ink, Align::Right);
        dc.hit(cr, Hit::Clock);
        let gr = R::new(cr.x - 4.0 - 34.0, 6.0, 34.0, lh - 12.0);
        if dc.hov(&Hit::SettingsBtn) {
            dc.cv.fill_rr(gr, 6.0, hov);
        }
        glyph_gear(dc.cv, gr.x + 17.0, gr.y + 18.0, 7.0, ink);
        if self.update_available() {
            dc.cv.fill_circle(gr.right() - 6.0, gr.y + 7.0, 3.5, hex(0xff8c1a)); // update waiting
        }
        dc.hit(gr, Hit::SettingsBtn);
        let qr = R::new(gr.x - 4.0 - 56.0, 6.0, 56.0, lh - 12.0);
        self.draw_sys_btn(dc, qr, ink, hov, 6.0);
        let (items, over) = self.tray_items(dc, 12);
        let iw = self.tray_width(&items, over, 30.0);
        let tray_x = qr.x - 4.0 - iw;
        self.draw_tray(dc, &items, over, tray_x, lh / 2.0, 18.0, 30.0, hov, 6.0, ink);

        // middle: Start, search, pinned apps, open windows
        let item = 40.0;
        let gap = 4.0;
        let search_w = 180.0;
        let room = (tray_x - 16.0 - 16.0).max(item * 3.0);
        let lead = item + gap + search_w + gap;
        let bar = self.bar_items(dc.mon, room - lead, item + gap, 0.0);
        let total = lead + bar.width - gap;
        let mut x = ((lw - total) / 2.0).min(tray_x - 16.0 - total).max(16.0);
        let iy = (lh - item) / 2.0;

        let sr = R::new(x, iy, item, item);
        if dc.hov(&Hit::Start) || self.launcher_visible {
            dc.cv.fill_rr(sr, 6.0, if self.launcher_visible { active_bg } else { hov });
        }
        let (cx, cy) = (sr.x + item / 2.0, sr.y + item / 2.0);
        dc.cv.fill_circle(cx, cy, 3.2, accent);
        for (a0, a1) in [(180.0, 270.0), (270.0, 318.0), (0.0, 90.0), (90.0, 138.0)] {
            dc.cv.stroke_path(&arc(cx, cy, 7.5, a0, a1), accent, 2.2);
        }
        dc.hit(sr, Hit::Start);
        x += item + gap;

        // search: opens Start, ready to type
        let pr = R::new(x, iy + 3.0, search_w, item - 6.0);
        let pill_bg = if p.dark { hexa(0xffffff, 0.07) } else { hexa(0xffffff, 0.9) };
        dc.cv.fill_rr(pr, pr.h / 2.0, if dc.hov(&Hit::Search) { pill_bg.over(hov) } else { pill_bg });
        dc.cv.stroke_rr(pr, pr.h / 2.0, hexa(wash, 0.08), 1.0);
        glyph_search(dc.cv, pr.x + 12.0, pr.y + pr.h / 2.0 - 8.0, hex(p.ink2));
        dc.cv.text("Search", R::new(pr.x + 34.0, pr.y, pr.w - 40.0, pr.h), &Font::new(fam, 12.5, 400), hex(p.ink2), Align::Left);
        dc.hit(pr, Hit::Search);
        x += search_w + gap;

        for it in &bar.items {
            let r = R::new(x, iy, item, item);
            let active = it.wins.iter().any(|&h| self.is_fg(h));
            if active {
                dc.cv.fill_rr(r, 6.0, active_bg);
                if !p.dark {
                    dc.cv.stroke_rr(r, 6.0, hexa(wash, 0.06), 1.0);
                }
            } else if dc.hov(&it.hit) {
                dc.cv.fill_rr(r, 6.0, hov);
            }
            self.draw_bar_icon(dc, it, R::new(r.x + 9.0, r.y + 8.0, 22.0, 22.0));
            if !it.wins.is_empty() {
                // open: a mark below the icon, and a second one for several windows
                let (pw, pc) = if active { (16.0, accent) } else { (6.0, hex(p.ink2)) };
                let extra = if it.wins.len() > 1 { 3.0 + 6.0 } else { 0.0 };
                let px = r.x + (item - pw - extra) / 2.0;
                dc.cv.fill_rr(R::new(px, r.bottom() - 4.0, pw, 3.0), 1.5, pc);
                if extra > 0.0 {
                    dc.cv.fill_rr(R::new(px + pw + 3.0, r.bottom() - 4.0, 6.0, 3.0), 1.5, pc);
                }
            }
            dc.hit(r, it.hit.clone());
            x += item + gap;
        }
        if bar.more {
            let r = R::new(x, iy, item, item);
            if dc.hov(&Hit::TaskMore(dc.mon)) {
                dc.cv.fill_rr(r, 6.0, hov);
            }
            for d in [-7.0, 0.0, 7.0] {
                dc.cv.fill_circle(r.x + item / 2.0 + d, r.y + item / 2.0, 2.0, ink);
            }
            dc.hit(r, Hit::TaskMore(dc.mon));
        }
    }

    /// Aurora's top bar: the active window's title, then tray, settings and the clock.
    fn draw_aurora_top(&self, dc: &mut Dc) {
        let (lw, lh) = dc.logical();
        let p = pal(ThemeKind::Aurora);
        let fam = AURORA_FONT;
        let ink = hex(p.ink);
        dc.cv.fill(R::new(0.0, 0.0, lw, lh), hexa(0x0a0e22, 0.55));
        dc.cv.fill(R::new(0.0, lh - 1.0, lw, 1.0), hexa(0xffffff, 0.06));
        let active = self
            .tasks_on(dc.mon)
            .into_iter()
            .find(|t| self.is_fg(t.hwnd))
            .map(|t| t.title.clone())
            .unwrap_or_else(|| "Desktop".into());
        let st = now();
        let clock = format!("{}   {}", short_date(&st), clock24(&st));
        let cfont = Font::new(fam, 13.0, 500);
        let cw = dc.cv.measure(&clock, &cfont) + 20.0;
        let cr = R::new(lw - 8.0 - cw, (lh - 28.0) / 2.0, cw, 28.0);
        if dc.hov(&Hit::Clock) || self.cal_open() {
            dc.cv.fill_rr(cr, 8.0, hexa(0xffffff, 0.12));
        }
        dc.cv.text(&clock, cr, &cfont, ink, Align::Center);
        dc.hit(cr, Hit::Clock);
        let gr = R::new(cr.x - 6.0 - 28.0, (lh - 28.0) / 2.0, 28.0, 28.0);
        if dc.hov(&Hit::SettingsBtn) {
            dc.cv.fill_rr(gr, 8.0, hexa(0xffffff, 0.12));
        }
        glyph_gear(dc.cv, gr.x + 14.0, gr.y + 14.0, 7.0, ink);
        if self.update_available() {
            dc.cv.fill_circle(gr.right() - 3.0, gr.y + 4.0, 3.5, hex(0xff8c1a)); // update waiting
        }
        dc.hit(gr, Hit::SettingsBtn);
        let qr = R::new(gr.x - 4.0 - 52.0, (lh - 28.0) / 2.0, 52.0, 28.0);
        self.draw_sys_btn(dc, qr, ink, hexa(0xffffff, 0.12), 8.0);
        let (items, over) = self.tray_items(dc, 14);
        let iw = self.tray_width(&items, over, 30.0);
        self.draw_tray(dc, &items, over, qr.x - 8.0 - iw, lh / 2.0, 18.0, 30.0, hexa(0xffffff, 0.12), 8.0, ink);
        let title_w = (qr.x - 8.0 - iw - 32.0).max(80.0);
        dc.cv.text(&active, R::new(16.0, 0.0, title_w, lh), &Font::new(fam, 13.0, 600), ink, Align::Left);
    }

    fn draw_dusk_top(&self, dc: &mut Dc) {
        let (lw, lh) = dc.logical();
        let fam = DUSK_FONT;
        dc.cv.fill(R::new(0.0, 0.0, lw, lh), hexa(0x0e121e, 0.55));
        let active = self
            .tasks_on(dc.mon)
            .into_iter()
            .find(|t| self.is_fg(t.hwnd))
            .map(|t| t.title.clone())
            .unwrap_or_else(|| "Desktop".into());
        let st = now();
        let center = format!("{}  ·  {}", short_date(&st), clock24(&st));
        dc.cv.text(&active, R::new(16.0, 0.0, (lw / 2.0 - 140.0).max(80.0), lh), &Font::new(fam, 13.0, 600), hex(DUSK_TEXT), Align::Left);
        let cfont = Font::new(fam, 13.0, 500);
        let cw = dc.cv.measure(&center, &cfont) + 20.0;
        let cr = R::new(lw / 2.0 - cw / 2.0, (lh - 28.0) / 2.0, cw, 28.0);
        if dc.hov(&Hit::Clock) || self.cal_open() {
            dc.cv.fill_rr(cr, 8.0, hexa(0xffffff, 0.12));
        }
        dc.cv.text(&center, R::new(lw / 2.0 - 150.0, 0.0, 300.0, lh), &cfont, hex(DUSK_TEXT), Align::Center);
        dc.hit(cr, Hit::Clock);
        let gr = R::new(lw - 16.0 - 28.0, (lh - 28.0) / 2.0, 28.0, 28.0);
        let qr = R::new(gr.x - 4.0 - 52.0, (lh - 28.0) / 2.0, 52.0, 28.0);
        self.draw_sys_btn(dc, qr, hex(DUSK_TEXT), hexa(0xffffff, 0.12), 8.0);
        let (items, over) = self.tray_items(dc, 14);
        let iw = self.tray_width(&items, over, 30.0);
        self.draw_tray(dc, &items, over, qr.x - 8.0 - iw, lh / 2.0, 18.0, 30.0, hexa(0xffffff, 0.12), 8.0, hex(DUSK_TEXT));
        if dc.hov(&Hit::SettingsBtn) {
            dc.cv.fill_rr(gr, 8.0, hexa(0xffffff, 0.12));
        }
        glyph_gear(dc.cv, gr.x + 14.0, gr.y + 14.0, 7.0, hex(DUSK_TEXT));
        if self.update_available() {
            dc.cv.fill_circle(gr.right() - 3.0, gr.y + 4.0, 3.5, hex(0xff8c1a)); // update waiting
        }
        dc.hit(gr, Hit::SettingsBtn);
    }

    fn draw_dusk_dock(&self, dc: &mut Dc) {
        let (_lw, lh) = dc.logical();
        let accent = self.accent();
        let item = 48.0;
        let gap = 6.0;
        let lead = 10.0 + item + gap + 9.0 + gap;
        let bar = self.bar_items(dc.mon, (lh - 24.0) - (lead - gap + 10.0), item + gap, 9.0 + gap);
        let hgt = lead + bar.width - gap + 10.0;
        let hgt = hgt.min(lh - 24.0);
        let dock = R::new(16.0, ((lh - hgt) / 2.0).max(12.0), 64.0, hgt);
        dc.cv.fill_rr(dock, 22.0, hexa(0x1e2438, 0.7));
        dc.cv.stroke_rr(dock, 22.0, hexa(0xffffff, 0.08), 1.0);
        let ix = dock.x + 8.0;
        let mut y = dock.y + 10.0;
        let lr = R::new(ix, y, item, item);
        let lc = if dc.hov(&Hit::Start) || self.launcher_visible { accent.with_a(0.8).over(hex(0xffffff)) } else { accent };
        dc.cv.fill_rr(lr, 16.0, lc);
        let k = 20.0 / 24.0;
        for a in [6.0, 12.0, 18.0] {
            for b in [6.0, 12.0, 18.0] {
                dc.cv.fill_circle(lr.x + 14.0 + a * k, lr.y + 14.0 + b * k, 1.6, hex(DUSK_GROUND));
            }
        }
        dc.hit(lr, Hit::Start);
        y += item + gap;
        dc.cv.fill(R::new(dock.x + 18.0, y + 4.0, 28.0, 1.0), hexa(0xffffff, 0.12));
        y += 9.0 + gap;
        dc.cv.clip(R::new(0.0, dock.y, 96.0, dock.h - 8.0));
        for (i, it) in bar.items.iter().enumerate() {
            if bar.split == Some(i) {
                dc.cv.fill(R::new(dock.x + 18.0, y + 4.0, 28.0, 1.0), hexa(0xffffff, 0.12));
                y += 9.0 + gap;
            }
            let r = R::new(ix, y, item, item);
            let active = it.wins.iter().any(|&h| self.is_fg(h));
            if active {
                dc.cv.fill_rr(r, 16.0, hexa(0xffffff, 0.10));
            } else if dc.hov(&it.hit) {
                dc.cv.fill_rr(r, 16.0, hexa(0xffffff, 0.07));
            }
            // open: a mark at the edge (two for several windows)
            let c = if active { accent } else { hexa(0xffffff, 0.35) };
            if it.wins.len() > 1 {
                dc.cv.fill_rr(R::new(r.x - 8.0, r.y + 14.0, 3.0, 9.0), 1.5, c);
                dc.cv.fill_rr(R::new(r.x - 8.0, r.y + 25.0, 3.0, 9.0), 1.5, c);
            } else if !it.wins.is_empty() {
                let h = if active { 16.0 } else { 12.0 };
                dc.cv.fill_rr(R::new(r.x - 8.0, r.y + 24.0 - h / 2.0, 3.0, h), 1.5, c);
            }
            self.draw_bar_icon(dc, it, R::new(r.x + 12.0, r.y + 12.0, 24.0, 24.0));
            dc.hit(r, it.hit.clone());
            y += item + gap;
        }
        if bar.more {
            let r = R::new(ix, y, item, item);
            if dc.hov(&Hit::TaskMore(dc.mon)) {
                dc.cv.fill_rr(r, 16.0, hexa(0xffffff, 0.07));
            }
            for d in [-8.0, 0.0, 8.0] {
                dc.cv.fill_circle(r.x + item / 2.0 + d, r.y + item / 2.0, 2.4, hex(DUSK_TEXT));
            }
            dc.hit(r, Hit::TaskMore(dc.mon));
        }
        dc.cv.unclip();
    }

    // =====================================================================
    // Launcher

    pub fn draw_launcher(&self, dc: &mut Dc) {
        dc.ui();
        match self.settings.theme {
            ThemeKind::Classic => self.draw_start_classic(dc),
            t => self.draw_launcher_modern(dc, t),
        }
    }

    fn draw_start_classic(&self, dc: &mut Dc) {
        let (lw, lh) = launcher_size(ThemeKind::Classic);
        let fam = CLASSIC_FONT;
        let cs = classic_scheme(self.settings.accent_classic);
        let f12 = Font::new(fam, 12.0, 400);
        let f12b = Font::new(fam, 12.0, 700);
        dc.cv.clear(hex(cs.menu));
        // header
        let hr = R::new(2.0, 2.0, lw - 4.0, 62.0);
        dc.cv.vgrad(hr, 6.0, &[(0.0, hex(cs.head[0])), (0.6, hex(cs.head[1])), (1.0, hex(cs.head[2]))]);
        dc.cv.fill(R::new(2.0, 56.0, lw - 4.0, 8.0), hex(cs.head[2]));
        dc.cv.fill(R::new(2.0, 62.0, lw - 4.0, 2.0), hex(0xf0a23a));
        let av = R::new(12.0, 11.0, 44.0, 44.0);
        let pic = self.avatar_path().and_then(|p| icons::picture(p, dc.px(44.0) as u32, false));
        if let Some(ic) = pic {
            dc.cv.icon(&ic, av);
        } else {
            dc.cv.grad(av, 4.0, (av.x, av.y), (av.right(), av.bottom()), &[(0.0, hex(0xffcf6e)), (1.0, hex(0xe2762b))]);
            glyph_person(dc.cv, av, hexa(0xffffff, 0.9));
        }
        if dc.hov(&Hit::Avatar) {
            dc.cv.fill_rr(av, 4.0, hexa(0xffffff, 0.18));
        }
        dc.cv.stroke_rr(av, 4.0, hex(0xffffff), 2.0);
        dc.hit(av, Hit::Avatar);
        let uf = Font::new(fam, 16.0, 700);
        dc.cv.text(&self.user, R::new(67.0, 3.0, 300.0, 62.0), &uf, hex(cs.navy), Align::Left);
        dc.cv.text(&self.user, R::new(66.0, 2.0, 300.0, 62.0), &uf, hex(0xffffff), Align::Left);

        // body
        let body_y = 64.0;
        let foot_y = lh - 2.0 - 44.0;
        let colw = (lw - 4.0) / 2.0;
        dc.cv.fill(R::new(2.0, body_y, colw, foot_y - body_y), hex(0xffffff));
        dc.cv.fill(R::new(2.0 + colw, body_y, colw, foot_y - body_y), hex(cs.side));
        dc.cv.fill(R::new(2.0 + colw, body_y, 1.0, foot_y - body_y), hex(cs.side_edge));

        // search box
        let sb = R::new(8.0, body_y + 8.0, colw - 12.0, 26.0);
        dc.cv.fill(sb, hex(0xffffff));
        dc.cv.stroke_rr(sb, 0.0, hex(0x7f9db9), 1.0);
        glyph_search(dc.cv, sb.x + 5.0, sb.y + 5.0, hex(0x3d6fd6));
        if self.query.is_empty() {
            dc.cv.text("Type to search programs", R::new(sb.x + 24.0, sb.y, sb.w - 28.0, sb.h), &f12, hex(0x8a8a8a), Align::Left);
        } else {
            let q = format!("{}|", self.query);
            dc.cv.text(&q, R::new(sb.x + 24.0, sb.y, sb.w - 28.0, sb.h), &f12, hex(0x000000), Align::Left);
        }
        dc.hit(sb, Hit::Search);

        let lx = 6.0;
        let lwid = colw - 8.0;
        let top = sb.bottom() + 6.0;
        if !self.show_list() {
            // pinned (scrolls with the wheel when there are more than fit)
            let sep_y = foot_y - 40.0;
            let per = (((sep_y - 4.0 - top) / 34.0).floor() as usize).max(1);
            self.pin_view.set((per, 1));
            let grid = crate::app::PinGrid { x: lx, y: top, cw: lwid, ch: 34.0, gap: 0.0, cols: 1, rows: per };
            self.pin_grid.set(grid);
            let off = self.pin_first();
            let mut y = top;
            if self.pins.len() > per {
                let track = per as f32 * 34.0;
                let th = (track * per as f32 / self.pins.len() as f32).max(16.0);
                let ty = top + (track - th) * off as f32 / (self.pins.len() - per) as f32;
                dc.cv.fill_rr(R::new(lx + lwid - 3.0, ty, 3.0, th), 1.5, hexa(0x000000, 0.25));
            }
            if self.pins.is_empty() && !self.programs.is_empty() {
                dc.cv.text("Drag apps here to pin them", R::new(lx + 8.0, top, lwid, 30.0), &f12, hex(0x555555), Align::Left);
            }
            for &p in self.pins.iter().skip(off).take(per) {
                let r = R::new(lx, y, lwid - 4.0, 34.0);
                let h = Hit::Pin(p);
                let hov = dc.hov(&h);
                if hov {
                    dc.cv.fill(r, hex(cs.sel));
                }
                self.draw_prog_icon(dc, p, R::new(r.x + 6.0, r.y + 3.0, 28.0, 28.0));
                let name = self.programs.get(p).map(|p| p.name.as_str()).unwrap_or("");
                dc.cv.text(name, R::new(r.x + 42.0, r.y, r.w - 46.0, r.h), &f12b, if hov { hex(0xffffff) } else { hex(0x000000) }, Align::Left);
                dc.hit(r, h);
                y += 34.0;
            }
            if self.programs.is_empty() {
                dc.cv.text("Loading programs…", R::new(lx + 8.0, top, lwid, 30.0), &f12, hex(0x555555), Align::Left);
            }
            self.draw_pin_drag(dc, &grid, off, hex(cs.sel), hex(0xffffff));
            dc.cv.fill(R::new(lx + 6.0, sep_y, lwid - 12.0, 1.0), hex(0xd6d3c4));
            let ar = R::new(lx, sep_y + 4.0, lwid, 32.0);
            let hov = dc.hov(&Hit::AllPrograms);
            if hov {
                dc.cv.fill(ar, hex(cs.sel));
            }
            let tc = if hov { hex(0xffffff) } else { hex(0x000000) };
            dc.cv.text("All Programs", R::new(ar.x, ar.y, ar.w - 30.0, ar.h), &f12b, tc, Align::Center);
            let aw = dc.cv.measure("All Programs", &f12b);
            let cx = ar.x + (ar.w - 30.0) / 2.0 + aw / 2.0 + 14.0;
            dc.cv.fill_circle(cx, ar.y + 16.0, 8.0, hex(0x3aa23a));
            let p = Path::new().m(cx - 2.0, ar.y + 12.0).l(cx + 2.0, ar.y + 16.0).l(cx - 2.0, ar.y + 20.0).done();
            dc.cv.stroke_path(&p, hex(0xffffff), 2.0);
            dc.hit(ar, Hit::AllPrograms);
        } else {
            let row_h = 26.0;
            let show_back = self.all_programs;
            let bottom = if show_back { foot_y - 32.0 } else { foot_y - 4.0 };
            let rows = ((bottom - top) / row_h).floor() as usize;
            self.list_rows.set(rows.max(1));
            let mut y = top;
            for (k, &p) in self.results.iter().enumerate().skip(self.scroll).take(rows) {
                let r = R::new(lx, y, lwid, row_h);
                let h = Hit::Prog(p);
                let on = dc.hov(&h) || k == self.sel;
                if on {
                    dc.cv.fill(r, hex(cs.sel));
                }
                self.draw_prog_icon(dc, p, R::new(r.x + 5.0, r.y + 3.0, 20.0, 20.0));
                dc.cv.text(&self.programs[p].name, R::new(r.x + 32.0, r.y, r.w - 36.0, r.h), &f12, if on { hex(0xffffff) } else { hex(0x000000) }, Align::Left);
                dc.hit(r, h);
                y += row_h;
            }
            if self.results.is_empty() {
                dc.cv.text("No matching programs", R::new(lx + 8.0, top, lwid, 30.0), &f12, hex(0x555555), Align::Left);
            }
            if show_back {
                let br = R::new(lx, foot_y - 30.0, lwid, 28.0);
                let hov = dc.hov(&Hit::BackFromAll);
                if hov {
                    dc.cv.fill(br, hex(cs.sel));
                }
                dc.cv.text("◂  Back", br.inset(2.0), &f12b, if hov { hex(0xffffff) } else { hex(0x000000) }, Align::Center);
                dc.hit(br, Hit::BackFromAll);
            }
        }

        // right column
        let rx = 2.0 + colw + 4.0;
        let rw = colw - 8.0;
        let mut y = body_y + 8.0;
        let navy = hex(cs.navy);
        let places: [(&str, &'static str, u8); 4] = [
            ("My Documents", "shell:Personal", 0),
            ("My Pictures", "shell:My Pictures", 1),
            ("My Music", "shell:My Music", 2),
            ("My Computer", "shell:MyComputerFolder", 3),
        ];
        for (name, target, g) in places {
            let r = R::new(rx, y, rw, 34.0);
            let h = Hit::Place(target);
            let hov = dc.hov(&h);
            if hov {
                dc.cv.fill(r, hex(cs.sel));
            }
            match g {
                0 => glyph_folder(dc.cv, r.x + 5.0, r.y + 5.0, 24.0),
                1 => glyph_picture(dc.cv, r.x + 5.0, r.y + 5.0, 24.0),
                2 => glyph_music(dc.cv, r.x + 5.0, r.y + 5.0, 24.0),
                _ => glyph_monitor(dc.cv, r.x + 5.0, r.y + 5.0, 24.0),
            }
            dc.cv.text(name, R::new(r.x + 36.0, r.y, r.w - 40.0, r.h), &f12b, if hov { hex(0xffffff) } else { navy }, Align::Left);
            dc.hit(r, h);
            y += 34.0;
        }
        dc.cv.fill(R::new(rx + 6.0, y + 4.0, rw - 12.0, 1.0), hex(cs.side_edge));
        y += 10.0;
        let items: [(&str, Hit, u32, u8); 3] = [
            ("Settings", Hit::SettingsBtn, 0x7aa7e0, 0),
            ("Run…", Hit::RunDialog, 0x5b86c9, 1),
            ("Back to Windows 11", Hit::BackToWindows, 0x3d6fd6, 2),
        ];
        for (name, h, bg, g) in items {
            let r = R::new(rx, y, rw, 34.0);
            let hov = dc.hov(&h);
            if hov {
                dc.cv.fill(r, hex(cs.sel));
            }
            glyph_tile(dc.cv, r.x + 5.0, r.y + 5.0, 24.0, bg, g);
            dc.cv.text(name, R::new(r.x + 36.0, r.y, r.w - 40.0, r.h), &f12, if hov { hex(0xffffff) } else { navy }, Align::Left);
            dc.hit(r, h);
            y += 34.0;
        }

        // footer
        let fr = R::new(2.0, foot_y, lw - 4.0, 44.0);
        dc.cv.vgrad(fr, 0.0, &[(0.0, hex(cs.foot[0])), (1.0, hex(cs.foot[1]))]);
        let ff = Font::new(fam, 12.0, 400);
        let exit_w = 34.0 + dc.cv.measure("Turn off", &ff) + 8.0;
        let log_w = 34.0 + dc.cv.measure("Log off", &ff) + 8.0;
        let er = R::new(fr.right() - 10.0 - exit_w, fr.y + 6.0, exit_w, 32.0);
        let lr = R::new(er.x - 10.0 - log_w, fr.y + 6.0, log_w, 32.0);
        for (r, h, label, col) in [(lr, Hit::LogOff, "Log off", 0xf0a23a), (er, Hit::Power, "Turn off", 0xd9401f)] {
            if dc.hov(&h) {
                dc.cv.fill_rr(r, 3.0, hexa(0xffffff, 0.15));
            }
            let ic = R::new(r.x + 4.0, r.y + 4.0, 24.0, 24.0);
            dc.cv.fill_rr(ic, 4.0, hex(col));
            dc.cv.stroke_rr(ic, 4.0, hex(0xffffff), 1.0);
            if h == Hit::LogOff {
                dc.cv.line(ic.x + 7.0, ic.y + 12.0, ic.x + 17.0, ic.y + 12.0, hex(0xffffff), 2.0);
                let p = Path::new().m(ic.x + 13.0, ic.y + 8.0).l(ic.x + 17.0, ic.y + 12.0).l(ic.x + 13.0, ic.y + 16.0).done();
                dc.cv.stroke_path(&p, hex(0xffffff), 2.0);
            } else {
                glyph_power(dc.cv, ic.x + 12.0, ic.y + 13.0, 5.5, hex(0xffffff), 2.0);
            }
            dc.cv.text(label, R::new(r.x + 34.0, r.y, r.w - 34.0, r.h), &ff, hex(0xffffff), Align::Left);
            dc.hit(r, h);
        }
    }

    /// The launcher of Calm, Dusk, Mist and Aurora.
    fn draw_launcher_modern(&self, dc: &mut Dc, t: ThemeKind) {
        let dusk = t == ThemeKind::Dusk;
        let p = pal(t);
        let (lw, lh) = launcher_size(t);
        let fam = font_family(t);
        let accent = self.accent();
        let wash = if p.dark { 0xffffff } else { p.ink };
        let (bg, fg, fg2, field, sel_bg, hov_bg) = if dusk {
            (hex(0x1d2337), hex(DUSK_TEXT), hex(DUSK_TEXT2), hexa(0xffffff, 0.06), hexa(0xffffff, 0.09), hexa(0xffffff, 0.06))
        } else {
            (hex(p.window), hex(p.ink), hex(p.ink2), hex(p.field), hex(p.sel), hexa(wash, if p.dark { 0.07 } else { 0.05 }))
        };
        dc.cv.clear(bg);
        dc.cv.stroke_rr(R::new(0.0, 0.0, lw, lh), 8.0, hexa(if dusk { 0xffffff } else { wash }, 0.08), 1.0);
        let pad = if t == ThemeKind::Mist { 22.0 } else { 20.0 };
        let inner = lw - 2.0 * pad;
        // search (Aurora's is the big one: search first)
        let aurora = t == ThemeKind::Aurora;
        let sh = if aurora { 56.0 } else { 44.0 };
        let sb = R::new(pad, pad, inner, sh);
        let srad = match t {
            ThemeKind::Mist => sh / 2.0,
            ThemeKind::Dusk | ThemeKind::Aurora => 14.0,
            _ => 12.0,
        };
        dc.cv.fill_rr(sb, srad, field);
        glyph_search(dc.cv, sb.x + 14.0, sb.y + sh / 2.0 - 8.0, fg2);
        let sf = Font::new(fam, if aurora { 17.0 } else { 13.0 }, if aurora { 300 } else { 400 });
        let f13 = Font::new(fam, 13.0, 400);
        let hint = match t {
            ThemeKind::Dusk => "Type to search",
            ThemeKind::Aurora => "Search or run…",
            ThemeKind::Mist => "Search apps, files and settings",
            _ => "Search apps and files",
        };
        if self.query.is_empty() {
            dc.cv.text(hint, R::new(sb.x + 40.0, sb.y, sb.w - 52.0, sb.h), &sf, fg2, Align::Left);
        } else {
            dc.cv.text(&format!("{}|", self.query), R::new(sb.x + 40.0, sb.y, sb.w - 52.0, sb.h), &sf, fg, Align::Left);
        }
        if aurora {
            let er = R::new(sb.right() - 52.0, sb.y + (sh - 24.0) / 2.0, 40.0, 24.0);
            dc.cv.stroke_rr(er, 6.0, hexa(0xffffff, 0.16), 1.0);
            dc.cv.text("Esc", er, &Font::new(fam, 11.0, 400), fg2, Align::Center);
        }
        dc.hit(sb, Hit::Search);
        let label = Font::new(fam, 12.0, 600);
        let f12 = Font::new(fam, 12.0, 400);
        let foot_h = if dusk { 40.0 } else { 36.0 };
        let foot_y = lh - pad - foot_h;
        let mut y = sb.bottom() + if dusk { 16.0 } else { 18.0 };

        if self.show_list() {
            let row_h = 38.0;
            let bottom = foot_y - 14.0;
            let rows = ((bottom - y) / row_h).floor() as usize;
            self.list_rows.set(rows.max(1));
            for (k, &p) in self.results.iter().enumerate().skip(self.scroll).take(rows) {
                let r = R::new(pad, y, inner, row_h - 2.0);
                let h = Hit::Prog(p);
                if k == self.sel {
                    dc.cv.fill_rr(r, if dusk { 12.0 } else { 10.0 }, sel_bg);
                } else if dc.hov(&h) {
                    dc.cv.fill_rr(r, 10.0, hov_bg);
                }
                self.draw_prog_icon(dc, p, R::new(r.x + 10.0, r.y + 6.0, 24.0, 24.0));
                dc.cv.text(&self.programs[p].name, R::new(r.x + 46.0, r.y, r.w - 56.0, r.h), &f13, fg, Align::Left);
                dc.hit(r, h);
                y += row_h;
            }
            if self.results.is_empty() {
                dc.cv.text("No matching apps", R::new(pad + 12.0, y, inner, 30.0), &f13, fg2, Align::Left);
            }
        } else {
            if !dusk {
                dc.cv.text("PINNED", R::new(pad, y, 200.0, 16.0), &label, fg2, Align::Left);
                y += 22.0;
            }
            // Daylight and Midnight show three rows of six, the others two of four;
            // more pins go on further pages (the dots, or the mouse wheel)
            let eleven = matches!(t, ThemeKind::Daylight | ThemeKind::Midnight);
            let (ncols, nrows) = if eleven { (6usize, 3usize) } else { (4, 2) };
            let per = ncols * nrows;
            self.pin_view.set((per, ncols));
            let cols = ncols as f32;
            let gap = if dusk { 6.0 } else { 8.0 };
            let cw = (inner - gap * (cols - 1.0)) / cols;
            let ch = if dusk { 92.0 } else { 88.0 };
            let grid = crate::app::PinGrid { x: pad, y, cw, ch, gap, cols: ncols, rows: nrows };
            self.pin_grid.set(grid);
            let off = self.pin_first();
            let soft = p.tiles;
            if self.pins.is_empty() && !self.programs.is_empty() {
                dc.cv.text("Drag apps here to pin them", R::new(pad, y, inner, 30.0), &f13, fg2, Align::Left);
            }
            for (i, &p) in self.pins.iter().skip(off).take(per).enumerate() {
                let (c, r) = (i % ncols, i / ncols);
                let i = off + i;
                let cell = R::new(pad + c as f32 * (cw + gap), y + r as f32 * (ch + gap), cw, ch);
                let h = Hit::Pin(p);
                if dc.hov(&h) {
                    dc.cv.fill_rr(cell, if dusk { 14.0 } else { 12.0 }, hov_bg);
                }
                let cx = cell.x + cw / 2.0;
                if dusk {
                    let ring = if i % 2 == 1 { hexa(0xffffff, 0.18) } else { accent };
                    dc.cv.stroke_circle(cx, cell.y + 10.0 + 25.0, 25.0, ring, 1.5);
                    self.draw_prog_icon(dc, p, R::new(cx - 13.0, cell.y + 22.0, 26.0, 26.0));
                } else {
                    let tr = if t == ThemeKind::Mist { 16.0 } else { 14.0 };
                    dc.cv.fill_rr(R::new(cx - 24.0, cell.y + 10.0, 48.0, 48.0), tr, hex(soft[i % 4]));
                    self.draw_prog_icon(dc, p, R::new(cx - 14.0, cell.y + 20.0, 28.0, 28.0));
                }
                let name = self.programs.get(p).map(|p| p.name.as_str()).unwrap_or("");
                let ny = if dusk { cell.y + 66.0 } else { cell.y + 64.0 };
                dc.cv.text(name, R::new(cell.x + 2.0, ny, cw - 4.0, 18.0), &f12, fg, Align::Center);
                dc.hit(cell, h);
            }
            if self.programs.is_empty() {
                dc.cv.text("Loading apps…", R::new(pad, y, inner, 30.0), &f13, fg2, Align::Left);
            }
            let pages = self.pins.len().div_ceil(per);
            if pages > 1 {
                let dy = y + nrows as f32 * (ch + gap) + 2.0;
                let x0 = pad + inner / 2.0 - pages as f32 * 8.0;
                for k in 0..pages {
                    let r = R::new(x0 + k as f32 * 16.0, dy, 16.0, 14.0);
                    let on = k == off / per;
                    let c = if on { accent } else if dc.hov(&Hit::PinPage(k)) { fg2 } else { fg2.with_a(0.4) };
                    dc.cv.fill_circle(r.x + 8.0, r.y + 7.0, if on { 3.5 } else { 3.0 }, c);
                    dc.hit(r, Hit::PinPage(k));
                }
            }
            self.draw_pin_drag(dc, &grid, off, accent, bg);
            y += nrows as f32 * ch + (nrows as f32 - 1.0) * gap + if dusk { 16.0 } else { 18.0 };
            if dusk {
                dc.cv.fill(R::new(pad, y - 4.0, inner, 1.0), hexa(0xffffff, 0.08));
                y += 8.0;
            }
            dc.cv.text("RECENT", R::new(pad + if dusk { 12.0 } else { 0.0 }, y, 200.0, 16.0), &label, fg2, Align::Left);
            y += 22.0;
            let max_rows = ((foot_y - 14.0 - y) / 40.0).floor() as usize;
            if self.settings.recent.is_empty() {
                dc.cv.text("Apps you open will appear here", R::new(pad + 12.0, y, inner, 36.0), &f13, fg2, Align::Left);
            }
            for (i, rc) in self.settings.recent.iter().enumerate().take(max_rows) {
                let r = R::new(pad, y, inner, 38.0);
                let h = Hit::Recent(i);
                if dc.hov(&h) || (dusk && i == 0) {
                    dc.cv.fill_rr(r, if dusk { 12.0 } else { 10.0 }, if dc.hov(&h) { sel_bg } else { hexa(0xffffff, 0.05) });
                }
                self.draw_target_icon(dc, &rc.target, R::new(r.x + 10.0, r.y + 9.0, 20.0, 20.0));
                let name = if rc.name.is_empty() { rc.target.rsplit('\\').next().unwrap_or("").to_string() } else { rc.name.clone() };
                dc.cv.text(&name, R::new(r.x + 40.0, r.y, r.w - 150.0, r.h), &f13, fg, Align::Left);
                dc.cv.text(&ago(rc.time), R::new(r.right() - 112.0, r.y, 100.0, r.h), &f13, fg2, Align::Right);
                dc.hit(r, h);
                y += 40.0;
            }
        }

        // footer
        if !dusk {
            dc.cv.fill(R::new(pad, foot_y - 14.0, inner, 1.0), hexa(wash, 0.08));
        }
        let fy = foot_y + (foot_h - 32.0) / 2.0;
        let avr = R::new(pad, fy, 32.0, 32.0);
        if let Some(ic) = self.avatar_path().and_then(|p| icons::picture(p, dc.px(32.0) as u32, true)) {
            dc.cv.icon(&ic, avr);
        } else {
            dc.cv.fill_circle(pad + 16.0, fy + 16.0, 16.0, accent);
            let initial: String = self.user.chars().next().map(|c| c.to_uppercase().collect()).unwrap_or_default();
            dc.cv.text(&initial, avr, &Font::new(fam, 14.0, 600), if dusk { hex(DUSK_GROUND) } else { hex(0xffffff) }, Align::Center);
        }
        if dc.hov(&Hit::Avatar) {
            dc.cv.stroke_circle(pad + 16.0, fy + 16.0, 17.0, accent, 2.0);
        }
        dc.hit(avr, Hit::Avatar);
        dc.cv.text(&self.user, R::new(pad + 42.0, fy, 200.0, 32.0), &Font::new(fam, 13.0, 500), fg, Align::Left);
        let bs = foot_h;
        let pr = R::new(lw - pad - bs, foot_y, bs, bs);
        let gr = R::new(pr.x - 8.0 - bs, foot_y, bs, bs);
        for (r, h) in [(gr, Hit::SettingsBtn), (pr, Hit::Power)] {
            let base = if dusk || p.dark { hexa(0xffffff, 0.06) } else { C { r: 0.0, g: 0.0, b: 0.0, a: 0.0 } };
            let c = if dc.hov(&h) { if dusk || p.dark { hexa(0xffffff, 0.14) } else { hexa(wash, 0.08) } } else { base };
            dc.cv.fill_rr(r, if dusk { 12.0 } else { 10.0 }, c);
            if h == Hit::SettingsBtn {
                glyph_gear(dc.cv, r.x + bs / 2.0, r.y + bs / 2.0, 8.0, fg);
            } else {
                glyph_power(dc.cv, r.x + bs / 2.0, r.y + bs / 2.0 + 1.0, 7.0, fg, 1.6);
            }
            dc.hit(r, h);
        }
    }

    /// While an app is dragged in Start: where it would go, and the app under the cursor.
    fn draw_pin_drag(&self, dc: &mut Dc, grid: &crate::app::PinGrid, _off: usize, mark: C, chip: C) {
        let Some(d) = self.pin_drag.as_ref().filter(|d| d.active) else { return };
        if let Some((x, y, w, h)) = grid.mark(d.at) {
            dc.cv.fill_rr(R::new(x, y, w, h), 1.5, mark);
        }
        let r = R::new(d.at.0 - 20.0, d.at.1 - 20.0, 40.0, 40.0);
        dc.cv.fill_rr(r, 10.0, chip.with_a(0.92));
        dc.cv.stroke_rr(r, 10.0, mark.with_a(0.6), 1.0);
        self.draw_prog_icon(dc, d.prog, R::new(r.x + 6.0, r.y + 6.0, 28.0, 28.0));
    }

    // =====================================================================
    // Settings window

    pub fn draw_settings(&self, dc: &mut Dc) {
        dc.ui();
        let t = self.settings.theme;
        let fam = font_family(t);
        let (lw, _lh) = dc.logical();
        let accent = self.accent();
        let (bg, fg, fg2, chip, chip_border, sel, sel_fg) = match t {
            ThemeKind::Classic => (hex(0xece9d8), hex(0x000000), hex(0x444444), hex(0xffffff), hex(0x7f9db9), accent, hex(0xffffff)),
            ThemeKind::Dusk => (hex(0x1d2337), hex(DUSK_TEXT), hex(DUSK_TEXT2), hexa(0xffffff, 0.06), hexa(0xffffff, 0.10), accent, hex(DUSK_GROUND)),
            _ => {
                let p = pal(t);
                let sel_fg = if t == ThemeKind::Aurora { hex(0x070b1c) } else { hex(p.window) };
                (hex(p.window), hex(p.ink), hex(p.ink2), hex(p.field), hexa(if p.dark { 0xffffff } else { p.ink }, 0.10), accent, sel_fg)
            }
        };
        // a chip under the mouse
        let chip_hov = match t {
            ThemeKind::Dusk => hex(0x2a3150),
            ThemeKind::Classic => hex(0xdcd6ca),
            _ => hex(pal(t).chip_hov),
        };
        let rad = if t == ThemeKind::Classic { 3.0 } else { 10.0 };
        dc.cv.clear(bg);
        dc.cv.text("Retro Shell", R::new(24.0, 14.0, 300.0, 30.0), &Font::new(fam, 18.0, 600), fg, Align::Left);
        let lf = Font::new(fam, 12.0, 600);
        let cf = Font::new(fam, 13.0, 400);
        let mut y = 56.0;

        // a titled row of chips; wraps onto more lines when needed (returns the extra height)
        let row = |dc: &mut Dc, y: f32, title: &str, chips: &[(String, Hit, bool)]| -> f32 {
            dc.cv.text(title, R::new(24.0, y, 300.0, 18.0), &lf, fg2, Align::Left);
            let mut x = 24.0;
            let mut cy = y + 24.0;
            for (label, h, on) in chips {
                let w = dc.cv.measure(label, &cf) + 28.0;
                if x > 24.0 && x + w > lw - 24.0 {
                    x = 24.0;
                    cy += 40.0;
                }
                let r = R::new(x, cy, w, 32.0);
                if *on {
                    dc.cv.fill_rr(r, rad, sel);
                } else {
                    let c = if dc.hov(h) { chip.over(chip_hov) } else { chip };
                    dc.cv.fill_rr(r, rad, c);
                    dc.cv.stroke_rr(r, rad, chip_border, 1.0);
                }
                dc.cv.text(label, r, &cf, if *on { sel_fg } else { fg }, Align::Center);
                dc.hit(r, h.clone());
                x += w + 8.0;
            }
            cy - (y + 24.0)
        };

        let themes = [ThemeKind::Classic, ThemeKind::Calm, ThemeKind::Dusk, ThemeKind::Mist, ThemeKind::Aurora, ThemeKind::Daylight, ThemeKind::Midnight];
        let chips: Vec<_> = themes.iter().map(|k| (format!("{k:?}"), Hit::SetTheme(*k), *k == t)).collect();
        y += row(dc, y, "THEME", &chips) + 72.0;
        let sc = self.settings.scale;
        let auto_label = if t == ThemeKind::Classic { "Auto (100%)".to_string() } else { format!("Auto ({}%)", (self.dpi * 100 / 96)) };
        let mut chips = vec![(auto_label, Hit::SetScale(0), sc < 100)];
        for v in [100, 125, 150, 175, 200] {
            chips.push((format!("{v}%"), Hit::SetScale(v), sc == v));
        }
        y += row(dc, y, "SCALE", &chips) + 72.0;
        let chips: Vec<_> = [IconSize::Small, IconSize::Medium, IconSize::Large]
            .iter()
            .map(|k| (format!("{k:?}"), Hit::SetIcon(*k), *k == self.settings.icon_size))
            .collect();
        y += row(dc, y, "DESKTOP ICONS", &chips) + 72.0;

        dc.cv.text("ACCENT", R::new(24.0, y, 300.0, 18.0), &lf, fg2, Align::Left);
        match t {
            _ => {
                let (list, cur) = match t {
                    ThemeKind::Classic => (CLASSIC_ACCENTS, self.settings.accent_classic),
                    ThemeKind::Calm => (CALM_ACCENTS, self.settings.accent_calm),
                    ThemeKind::Mist => (MIST_ACCENTS, self.settings.accent_mist),
                    ThemeKind::Aurora => (AURORA_ACCENTS, self.settings.accent_aurora),
                    ThemeKind::Daylight => (DAYLIGHT_ACCENTS, self.settings.accent_daylight),
                    ThemeKind::Midnight => (MIDNIGHT_ACCENTS, self.settings.accent_midnight),
                    _ => (DUSK_ACCENTS, self.settings.accent_dusk),
                };
                for (i, c) in list.iter().enumerate() {
                    let cx = 24.0 + 16.0 + i as f32 * 44.0;
                    let cy = y + 24.0 + 16.0;
                    if i == cur % 4 {
                        dc.cv.stroke_circle(cx, cy, 16.0, fg, 2.0);
                    }
                    dc.cv.fill_circle(cx, cy, 12.0, hex(*c));
                    dc.hit(R::new(cx - 16.0, cy - 16.0, 32.0, 32.0), Hit::SetAccent(i));
                }
            }
        }
        y += 72.0;
        let cur = crate::app::wall_current(&self.settings);
        let chips: Vec<_> = crate::app::WALL_CHOICES.iter().map(|(id, _, chip)| (chip.to_string(), Hit::SetWall(*id), *id == cur)).collect();
        y += row(dc, y, "DESKTOP BACKGROUND", &chips) + 72.0;
        let on = self.settings.start_with_windows;
        y += row(dc, y, "START WITH WINDOWS", &[("Off".into(), Hit::Autostart(false), !on), ("On".into(), Hit::Autostart(true), on)]) + 72.0;

        // updates: status text, then one button
        use crate::app::UpdState;
        let v = crate::update::VERSION;
        let installed = crate::install::is_installed_copy();
        let (status, button): (String, Option<(String, Hit)>) = match &self.upd {
            UpdState::Idle => (format!("Version {v}"), Some(("Check for updates".into(), Hit::CheckUpdates))),
            UpdState::Checking => (format!("Version {v} · checking…"), None),
            UpdState::UpToDate => (format!("Version {v} · up to date"), Some(("Check again".into(), Hit::CheckUpdates))),
            UpdState::Available(u) if installed => (format!("Version {v} · {} is available", u.version), Some((format!("Install {}", u.version), Hit::InstallUpdate))),
            UpdState::Available(u) => (format!("Version {v} · {} is out (this copy isn't installed)", u.version), Some(("Download page".into(), Hit::ReleasesPage))),
            UpdState::Installing => (format!("Version {v} · installing the update…"), None),
            UpdState::Failed(e) => (format!("Version {v} · {e}"), Some(("Try again".into(), Hit::CheckUpdates))),
        };
        dc.cv.text("UPDATES", R::new(24.0, y, 300.0, 18.0), &lf, fg2, Align::Left);
        let mut bx = 24.0;
        if let Some((label, h)) = button {
            let w = dc.cv.measure(&label, &cf) + 28.0;
            let r = R::new(bx, y + 24.0, w, 32.0);
            let primary = h == Hit::InstallUpdate;
            if primary {
                dc.cv.fill_rr(r, rad, sel);
            } else {
                let c = if dc.hov(&h) { chip.over(chip_hov) } else { chip };
                dc.cv.fill_rr(r, rad, c);
                dc.cv.stroke_rr(r, rad, chip_border, 1.0);
            }
            dc.cv.text(&label, r, &cf, if primary { sel_fg } else { fg }, Align::Center);
            dc.hit(r, h);
            bx += w + 12.0;
        }
        dc.cv.text(&status, R::new(bx, y + 24.0, lw - bx - 24.0, 32.0), &cf, fg2, Align::Left);
        y += 80.0;
        dc.cv.fill(R::new(24.0, y - 8.0, lw - 48.0, 1.0), chip_border);
        dc.cv.text_wrap(
            "Ctrl+Win+T switches between Retro Shell and normal Windows.\nIf the taskbar is ever missing: run  retro-shell.exe --restore",
            R::new(24.0, y, lw - 48.0, 40.0),
            &Font::new(fam, 11.5, 400),
            fg2,
            Align::Left,
        );
        y += 44.0;
        // switch to normal Windows and back (also Ctrl+Win+T)
        let label = if self.shell_on { "Back to Windows" } else { "Use Retro Shell" };
        let br = R::new(24.0, y, dc.cv.measure(label, &cf) + 28.0, 32.0);
        let c = if dc.hov(&Hit::BackToWindows) { chip.over(chip_hov) } else { chip };
        dc.cv.fill_rr(br, rad, c);
        dc.cv.stroke_rr(br, rad, chip_border, 1.0);
        dc.cv.text(label, br, &cf, fg, Align::Center);
        dc.hit(br, Hit::BackToWindows);
        let er = R::new(lw - 24.0 - 110.0, y, 110.0, 32.0);
        let hov = dc.hov(&Hit::ExitShell);
        dc.cv.fill_rr(er, rad, if hov { hex(0xc0392b) } else { hex(0xd9401f) });
        dc.cv.text("Exit shell", er, &cf, hex(0xffffff), Align::Center);
        dc.hit(er, Hit::ExitShell);
    }
}

/// Narrowest Classic task button (title still readable); more go to the overflow menu.
const CLASSIC_MIN_BTN: f32 = 110.0;

/// How many of `n` items of `step` fit in `avail`. When not all do, room is
/// kept for a "more" button of `more_step`: returns (shown, Some(offset of
/// the more button from the start of the area)).
fn fit(n: usize, avail: f32, step: f32, more_step: f32) -> (usize, Option<f32>) {
    if n as f32 * step <= avail + 0.5 {
        return (n, None);
    }
    let k = ((avail - more_step).max(0.0) / step).floor() as usize;
    let k = k.min(n);
    (k, Some(k as f32 * step))
}

/// Width of the tray's slide arrow for a tray of `step` px per icon.
fn tray_arrow_w(step: f32) -> f32 {
    (step * 0.8).round()
}
