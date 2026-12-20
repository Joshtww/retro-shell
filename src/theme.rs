//! Theme constants and the procedural (original) wallpapers.

use crate::gfx::*;
use crate::settings::ThemeKind;

pub const CALM_ACCENTS: [u32; 4] = [0x6e8b77, 0x7a8fa6, 0xb07d62, 0x8a7fa0];
pub const DUSK_ACCENTS: [u32; 4] = [0x9db4ff, 0x7fd1c7, 0xf2c27b, 0xe8a5b8];
pub const DAYLIGHT_ACCENTS: [u32; 4] = [0x2f6fde, 0x0f8f86, 0xb04a8c, 0xc2611f];
pub const MIDNIGHT_ACCENTS: [u32; 4] = [0x6fa8ff, 0x4fd1b0, 0xf08ac0, 0xf5b74f];

/// Colour schemes of the Classic theme: blue, olive, silver and plum.
pub struct ClassicScheme {
    /// taskbar gradient, top to bottom
    pub bar: [u32; 4],
    /// tray area gradient and its left edge
    pub tray: [u32; 3],
    pub tray_edge: u32,
    /// task buttons: normal, hovered, pressed (fill, edge)
    pub btn: (u32, u32),
    pub btn_hov: (u32, u32),
    pub btn_on: (u32, u32),
    /// text and glyphs on the taskbar
    pub fg: u32,
    /// Start menu: frame, header gradient, right column, its edge, selection, dark text, footer
    pub menu: u32,
    pub head: [u32; 3],
    pub side: u32,
    pub side_edge: u32,
    pub sel: u32,
    pub navy: u32,
    pub foot: [u32; 2],
}

pub const CLASSIC_SCHEMES: [ClassicScheme; 4] = [
    ClassicScheme {
        bar: [0x3f8cf0, 0x245edb, 0x2257d5, 0x1a48b8],
        tray: [0x18a0f0, 0x0f8ee0, 0x0b76cc],
        tray_edge: 0x0a3f9c,
        btn: (0x4d95f2, 0x2f6fe0),
        btn_hov: (0x6aaaf8, 0x3d7fea),
        btn_on: (0x1b4cb6, 0x0f3a9c),
        fg: 0xffffff,
        menu: 0x1c50c4,
        head: [0x1f6ae0, 0x1556cc, 0x0f47b5],
        side: 0xd3e5fa,
        side_edge: 0x95bdee,
        sel: 0x316ac5,
        navy: 0x0a246a,
        foot: [0x1f6ae0, 0x1046b8],
    },
    ClassicScheme {
        bar: [0xb4c98c, 0x93ab63, 0x89a259, 0x6c8540],
        tray: [0xa9c07e, 0x97af69, 0x7f984f],
        tray_edge: 0x5d7236,
        btn: (0xa6be78, 0x84a050),
        btn_hov: (0xbbd290, 0x92ad5e),
        btn_on: (0x5f7a36, 0x4a5f28),
        fg: 0xffffff,
        menu: 0x6c8742,
        head: [0x9ab26a, 0x7f9a50, 0x6a8540],
        side: 0xe9efd8,
        side_edge: 0xb7c897,
        sel: 0x6b8a3c,
        navy: 0x2f3d16,
        foot: [0x8aa25a, 0x5f7a36],
    },
    ClassicScheme {
        bar: [0xf2f2f7, 0xd6d6e1, 0xc8c8d6, 0xa9a9bd],
        tray: [0xf6f6fa, 0xe4e4ec, 0xd2d2de],
        tray_edge: 0x8f8fa6,
        btn: (0xfafafd, 0xdcdce6),
        btn_hov: (0xffffff, 0xe8e8f0),
        btn_on: (0xaeaec2, 0x80809a),
        fg: 0x1d1d2c,
        menu: 0x8a8aa4,
        head: [0xb9b9cc, 0x9d9db4, 0x88889f],
        side: 0xeeeef4,
        side_edge: 0xc6c6d6,
        sel: 0x5d6b9e,
        navy: 0x26263e,
        foot: [0xa0a0b6, 0x7a7a94],
    },
    ClassicScheme {
        bar: [0x9c6dd2, 0x7b48ba, 0x7343b1, 0x5c3396],
        tray: [0x8f61d2, 0x8052c4, 0x6b40af],
        tray_edge: 0x4a2580,
        btn: (0x9a72dc, 0x7c52c4),
        btn_hov: (0xb18be8, 0x8c62d2),
        btn_on: (0x55308f, 0x3f2270),
        fg: 0xffffff,
        menu: 0x5c3396,
        head: [0x8a5cd0, 0x7044b8, 0x5c3396],
        side: 0xede4f8,
        side_edge: 0xc4b0e6,
        sel: 0x7a4fc0,
        navy: 0x2e1650,
        foot: [0x7a4fc0, 0x55308f],
    },
];

/// Swatches for the Classic schemes in Settings (each taskbar's main colour).
pub const CLASSIC_ACCENTS: [u32; 4] = [0x245edb, 0x93ab63, 0xc8c8d6, 0x7b48ba];

pub fn classic_scheme(i: usize) -> &'static ClassicScheme {
    &CLASSIC_SCHEMES[i % 4]
}
pub const MIST_ACCENTS: [u32; 4] = [0x5b63d6, 0x2f8f9d, 0xc2557a, 0x3f7d58];
pub const AURORA_ACCENTS: [u32; 4] = [0x3ee0b4, 0x5aa8ff, 0xff7ab8, 0xb89cff];

pub const CLASSIC_FONT: &str = "Tahoma|Verdana|Segoe UI";
pub const CALM_FONT: &str = "Inter|Segoe UI Variable Text|Segoe UI";
pub const DUSK_FONT: &str = "DM Sans|Segoe UI Variable Text|Segoe UI";
pub const MIST_FONT: &str = "Manrope|Segoe UI Variable Text|Segoe UI";
pub const AURORA_FONT: &str = "Sora|Segoe UI Variable Display|Segoe UI";
/// Daylight and Midnight: the Windows 11 look.
pub const ELEVEN_FONT: &str = "Segoe UI Variable Text|Segoe UI";

/// Colours of the dock-style themes (Calm, Mist, Aurora): their bottom dock,
/// launcher, calendar, tooltips and settings share one layout.
#[derive(Clone, Copy)]
pub struct Pal {
    pub dark: bool,
    /// Main and secondary text.
    pub ink: u32,
    pub ink2: u32,
    /// Panels (dock, tray pill) and how opaque they are over the wallpaper.
    pub panel: u32,
    pub panel_a: f32,
    /// Opaque window background (launcher, calendar, settings).
    pub window: u32,
    /// Search field and chips.
    pub field: u32,
    /// Selected row / active task.
    pub sel: u32,
    /// A chip under the mouse.
    pub chip_hov: u32,
    /// Corner radius of the dock and tray pill.
    pub radius: f32,
    /// Pinned tiles in the launcher.
    pub tiles: [u32; 4],
}

pub const CALM_PAL: Pal = Pal {
    dark: false,
    ink: CALM_INK,
    ink2: CALM_INK2,
    panel: CALM_PANEL,
    panel_a: 0.82,
    window: 0xf8f6f1,
    field: CALM_GROUND,
    sel: 0xe7e1d6,
    chip_hov: 0xdcd6ca,
    radius: 20.0,
    tiles: [0xdfe6dc, 0xe4e0ef, 0xefe4d8, 0xdde5ec],
};

pub const MIST_PAL: Pal = Pal {
    dark: false,
    ink: 0x1d2140,
    ink2: 0x4a4f72,
    panel: 0xffffff,
    panel_a: 0.62,
    window: 0xf5f6fc,
    field: 0xe9ebf7,
    sel: 0xe2e5f6,
    chip_hov: 0xdadef2,
    radius: 32.0,
    tiles: [0xe3e5fb, 0xfbe3ee, 0xdff2f3, 0xe7f2df],
};

pub const AURORA_PAL: Pal = Pal {
    dark: true,
    ink: 0xeef1fb,
    ink2: 0xb6bdd8,
    panel: 0x10152f,
    panel_a: 0.66,
    window: 0x121836,
    field: 0x1e2546,
    sel: 0x252d52,
    chip_hov: 0x2a3358,
    radius: 22.0,
    tiles: [0x1f3a4a, 0x2c2a55, 0x1e3350, 0x35284d],
};

pub const DAYLIGHT_PAL: Pal = Pal {
    dark: false,
    ink: 0x1b2433,
    ink2: 0x5a6478,
    panel: 0xf4f6fa,
    panel_a: 0.88,
    window: 0xf9fafc,
    field: 0xeef1f6,
    sel: 0xe3e9f3,
    chip_hov: 0xdde3ee,
    radius: 8.0,
    tiles: [0xe1eafb, 0xfbe4f0, 0xdcf1ee, 0xfbeadb],
};

pub const MIDNIGHT_PAL: Pal = Pal {
    dark: true,
    ink: 0xe8ecf5,
    ink2: 0xaab3c8,
    panel: 0x101420,
    panel_a: 0.84,
    window: 0x1c2130,
    field: 0x272d3e,
    sel: 0x2c3449,
    chip_hov: 0x343c55,
    radius: 8.0,
    tiles: [0x24365a, 0x3a2448, 0x1d3f3a, 0x40331c],
};

/// The palette of a modern theme (Calm's for the others).
pub fn pal(t: ThemeKind) -> &'static Pal {
    match t {
        ThemeKind::Mist => &MIST_PAL,
        ThemeKind::Aurora => &AURORA_PAL,
        ThemeKind::Daylight => &DAYLIGHT_PAL,
        ThemeKind::Midnight => &MIDNIGHT_PAL,
        _ => &CALM_PAL,
    }
}

pub const CALM_GROUND: u32 = 0xece7dd;
pub const CALM_INK: u32 = 0x2b2f2c;
pub const CALM_INK2: u32 = 0x4d524e;
pub const CALM_PANEL: u32 = 0xfaf8f4;

pub const DUSK_GROUND: u32 = 0x141a2a;
pub const DUSK_TEXT: u32 = 0xe8ebf3;
pub const DUSK_TEXT2: u32 = 0xa9b1c6;

pub fn font_family(t: ThemeKind) -> &'static str {
    match t {
        ThemeKind::Classic => CLASSIC_FONT,
        ThemeKind::Calm => CALM_FONT,
        ThemeKind::Dusk => DUSK_FONT,
        ThemeKind::Mist => MIST_FONT,
        ThemeKind::Aurora => AURORA_FONT,
        ThemeKind::Daylight | ThemeKind::Midnight => ELEVEN_FONT,
    }
}

/// Draw the wallpaper for a `w`×`h` pixel screen. The canvas transform must map
/// screen pixels to the target (identity for the desktop window, a translation for bars).
pub fn draw_wallpaper(cv: &Canvas, t: ThemeKind, accent: C, w: f32, h: f32, tx: f32, ty: f32) {
    // Artwork is authored on a 1440×900 canvas and stretched (like SVG preserveAspectRatio=none).
    let sx = w / 1440.0;
    let sy = h / 900.0;
    let m = windows_numerics::Matrix3x2 { M11: sx, M12: 0.0, M21: 0.0, M22: sy, M31: tx, M32: ty };
    unsafe { cv.rt.SetTransform(&m) };
    let full = R::new(0.0, 0.0, 1440.0, 900.0);
    match t {
        ThemeKind::Classic => {
            cv.grad(full, 0.0, (0.0, 0.0), (0.0, 900.0), &[(0.0, hex(0x245fd0)), (0.55, hex(0x7fb2ee)), (0.8, hex(0xf4d3a4))]);
            // low sun
            cv.fill_circle(1050.0, 560.0, 70.0, hexa(0xfff4d8, 0.9));
            // violet mountain ranges
            let far = Path::new()
                .m(0.0, 600.0).l(180.0, 470.0).l(320.0, 560.0).l(520.0, 400.0).l(700.0, 540.0).l(880.0, 450.0)
                .l(1080.0, 580.0).l(1260.0, 470.0).l(1440.0, 560.0).l(1440.0, 640.0).l(0.0, 640.0).z().done();
            cv.fill_path(&far, hex(0x6e74c0));
            let near = Path::new()
                .m(0.0, 640.0).l(240.0, 540.0).l(420.0, 610.0).l(640.0, 520.0).l(860.0, 620.0).l(1100.0, 540.0)
                .l(1300.0, 610.0).l(1440.0, 570.0).l(1440.0, 660.0).l(0.0, 660.0).z().done();
            cv.fill_path(&near, hex(0x46509a));
            // lake
            cv.grad(R::new(0.0, 650.0, 1440.0, 250.0), 0.0, (0.0, 650.0), (0.0, 900.0), &[(0.0, hex(0x4f86cf)), (1.0, hex(0x1f4f9a))]);
            cv.fill_rr(R::new(990.0, 670.0, 120.0, 4.0), 2.0, hexa(0xfff4d8, 0.6));
            cv.fill_rr(R::new(1010.0, 690.0, 80.0, 3.0), 1.5, hexa(0xfff4d8, 0.45));
            // green shore
            let shore = Path::new()
                .m(0.0, 760.0).q(260.0, 720.0, 520.0, 770.0).t(1040.0, 760.0).t(1440.0, 750.0)
                .l(1440.0, 900.0).l(0.0, 900.0).z().done();
            cv.fill_path(&shore, hex(0x2f7a4a));
        }
        ThemeKind::Calm => {
            cv.fill(full, hex(CALM_GROUND));
            cv.fill_circle(1120.0, 300.0, 120.0, hex(0xf5f0e6));
            let d1 = Path::new()
                .m(0.0, 560.0).c(240.0, 500.0, 420.0, 520.0, 640.0, 560.0).s(1100.0, 600.0, 1440.0, 520.0)
                .l(1440.0, 900.0).l(0.0, 900.0).z().done();
            cv.fill_path(&d1, hex(0xddd4c5));
            let d2 = Path::new()
                .m(0.0, 650.0).c(300.0, 600.0, 520.0, 640.0, 760.0, 670.0).s(1180.0, 660.0, 1440.0, 620.0)
                .l(1440.0, 900.0).l(0.0, 900.0).z().done();
            cv.fill_path(&d2, hex(0xcbc1b0));
            let d3 = Path::new()
                .m(0.0, 740.0).c(260.0, 710.0, 560.0, 760.0, 860.0, 750.0).s(1240.0, 720.0, 1440.0, 740.0)
                .l(1440.0, 900.0).l(0.0, 900.0).z().done();
            // accent at ~33 % over the sand below it
            cv.fill_path(&d3, accent.with_a(0x55 as f32 / 255.0).over(hex(0xcbc1b0)));
        }
        ThemeKind::Dusk => {
            cv.grad(full, 0.0, (0.0, 0.0), (0.0, 900.0), &[(0.0, hex(0x121726)), (0.6, hex(0x232c48)), (0.75, hex(0x3a3f62))]);
            for (x, y, r, o) in [
                (220.0, 120.0, 1.4, 0.7), (420.0, 70.0, 1.0, 0.6), (760.0, 150.0, 1.2, 0.5), (980.0, 90.0, 1.0, 0.7),
                (1300.0, 200.0, 1.4, 0.5), (600.0, 260.0, 1.0, 0.4), (1180.0, 60.0, 1.1, 0.6), (120.0, 300.0, 1.0, 0.4),
                (870.0, 320.0, 0.9, 0.35), (1380.0, 110.0, 1.0, 0.5), (300.0, 40.0, 0.9, 0.5), (1120.0, 340.0, 1.0, 0.3),
            ] {
                cv.fill_circle(x, y, r, hexa(0xffffff, o));
            }
            // crescent moon: disc minus offset disc (painted in local sky colour)
            cv.fill_circle(1000.0, 250.0, 44.0, hexa(0xe9e6ff, 0.9));
            cv.fill_circle(1018.0, 240.0, 40.0, hex(0x1a2035));
            let m1 = Path::new()
                .m(0.0, 640.0).l(200.0, 520.0).l(360.0, 600.0).l(560.0, 470.0).l(760.0, 590.0).l(940.0, 500.0)
                .l(1160.0, 610.0).l(1320.0, 540.0).l(1440.0, 600.0).l(1440.0, 680.0).l(0.0, 680.0).z().done();
            cv.fill_path(&m1, hex(0x262d4a));
            let m2 = Path::new()
                .m(0.0, 680.0).l(260.0, 600.0).l(480.0, 660.0).l(700.0, 590.0).l(960.0, 670.0).l(1200.0, 610.0)
                .l(1440.0, 660.0).l(1440.0, 700.0).l(0.0, 700.0).z().done();
            cv.fill_path(&m2, hex(0x1c2238));
            cv.fill(R::new(0.0, 700.0, 1440.0, 200.0), hex(0x161c2e));
            cv.fill_rr(R::new(960.0, 730.0, 90.0, 2.0), 1.0, hexa(0xe9e6ff, 0.35));
            cv.fill_rr(R::new(975.0, 748.0, 60.0, 2.0), 1.0, hexa(0xe9e6ff, 0.25));
        }
        ThemeKind::Mist => {
            // pale ground with large soft colour glows
            cv.fill(full, hex(0xe8ebf7));
            cv.glow(260.0, 220.0, 520.0, 420.0, hexa(0xc4cbf6, 0.95));
            cv.glow(1180.0, 160.0, 480.0, 380.0, hexa(0xf3cde3, 0.9));
            cv.glow(900.0, 720.0, 620.0, 440.0, accent.with_a(0.42));
            cv.glow(260.0, 800.0, 460.0, 340.0, hexa(0xc8e8ef, 0.9));
        }
        ThemeKind::Aurora => {
            cv.grad(full, 0.0, (0.0, 0.0), (0.0, 900.0), &[(0.0, hex(0x050817)), (0.7, hex(0x0a1030)), (1.0, hex(0x070b1c))]);
            // the aurora: two soft bands of light
            for (x, y, rx, ry, a) in [(180.0, 420.0, 380.0, 120.0, 0.55), (560.0, 330.0, 420.0, 110.0, 0.65), (980.0, 250.0, 460.0, 120.0, 0.6), (1360.0, 310.0, 360.0, 110.0, 0.5)] {
                cv.glow(x, y, rx, ry, accent.with_a(a));
            }
            for (x, y, rx, ry, a) in [(300.0, 560.0, 420.0, 100.0, 0.45), (840.0, 500.0, 460.0, 110.0, 0.5), (1300.0, 470.0, 380.0, 100.0, 0.4)] {
                cv.glow(x, y, rx, ry, hexa(0x7b5cff, a));
            }
            for (x, y, r, o) in [
                (140.0, 90.0, 1.2, 0.7), (380.0, 150.0, 1.0, 0.6), (620.0, 70.0, 1.4, 0.7), (900.0, 120.0, 1.0, 0.6),
                (1180.0, 60.0, 1.3, 0.7), (1320.0, 180.0, 1.0, 0.5), (760.0, 200.0, 0.9, 0.5), (260.0, 240.0, 1.0, 0.5),
                (1040.0, 40.0, 1.0, 0.6), (480.0, 30.0, 0.9, 0.5),
            ] {
                cv.fill_circle(x, y, r, hexa(0xffffff, o));
            }
            let hills = Path::new()
                .m(0.0, 760.0).l(180.0, 700.0).l(320.0, 740.0).l(520.0, 680.0).l(720.0, 730.0).l(900.0, 690.0)
                .l(1100.0, 740.0).l(1280.0, 700.0).l(1440.0, 730.0).l(1440.0, 900.0).l(0.0, 900.0).z().done();
            cv.fill_path(&hills, hex(0x050815));
        }
        ThemeKind::Daylight => {
            // a pale sky and three soft ribbons, the top one in the accent
            cv.grad(full, 0.0, (0.0, 0.0), (0.0, 900.0), &[(0.0, hex(0xd9e6f6)), (1.0, hex(0xf3efe9))]);
            cv.glow(1180.0, 180.0, 620.0, 360.0, accent.with_a(0.16));
            let r1 = Path::new()
                .m(-40.0, 560.0).c(220.0, 470.0, 420.0, 640.0, 700.0, 560.0).c(980.0, 480.0, 1180.0, 380.0, 1480.0, 470.0)
                .l(1480.0, 900.0).l(-40.0, 900.0).z().done();
            cv.fill_path_grad(&r1, (0.0, 0.0), (1440.0, 0.0), &[(0.0, accent.with_a(0.10)), (1.0, accent.with_a(0.42))]);
            let r2 = Path::new()
                .m(-40.0, 650.0).c(260.0, 580.0, 520.0, 720.0, 820.0, 650.0).c(1120.0, 580.0, 1240.0, 520.0, 1480.0, 600.0)
                .l(1480.0, 900.0).l(-40.0, 900.0).z().done();
            cv.fill_path(&r2, hexa(0xffffff, 0.55));
            let r3 = Path::new()
                .m(-40.0, 730.0).c(300.0, 690.0, 560.0, 780.0, 900.0, 730.0).c(1240.0, 680.0, 1300.0, 660.0, 1480.0, 700.0)
                .l(1480.0, 900.0).l(-40.0, 900.0).z().done();
            cv.fill_path(&r3, accent.with_a(0.18));
        }
        ThemeKind::Midnight => {
            // deep blue night, an accent glow, a violet one and fine light lines
            cv.fill(full, hex(0x0d111c));
            cv.glow(1120.0, 270.0, 860.0, 540.0, accent.with_a(0.5));
            cv.glow(216.0, 765.0, 800.0, 500.0, hexa(0x3a2a6e, 0.8));
            for k in 0..4 {
                let d = k as f32 * 30.0;
                let p = Path::new()
                    .m(-50.0, 700.0 + d).c(300.0, 520.0 + d, 600.0, 760.0 + d, 900.0, 560.0 + d)
                    .c(1200.0, 360.0 + d, 1300.0, 300.0 + d, 1500.0, 360.0 + d)
                    .done();
                cv.stroke_path(&p, hexa(0xffffff, 0.06), 1.2);
            }
        }
    }
}
