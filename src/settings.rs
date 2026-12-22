use serde::{Deserialize, Serialize};
use windows::core::*;
use windows::Win32::System::Registry::*;

/// Order of desktop icons (desktop menu > Sort by).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum DeskSort {
    #[default]
    Name,
    Size,
    Type,
    Modified,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum ThemeKind {
    Classic,
    Calm,
    Dusk,
    Mist,
    Aurora,
    /// Windows 11 style, light.
    Daylight,
    /// Windows 11 style, dark.
    Midnight,
}

/// What the desktop shows.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Wallpaper {
    /// One of the built-in pictures, whatever the theme.
    Art(ThemeKind),
    /// The Windows desktop background (Personalize, "Set as desktop background", slideshows).
    Windows,
    /// A picture file.
    Picture(String),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum IconSize {
    Small,
    Medium,
    Large,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub theme: ThemeKind,
    /// Percent. 0 = automatic (Classic: 100 %, others: follow monitor DPI).
    pub scale: u32,
    pub icon_size: IconSize,
    /// Index into the theme's accent list.
    pub accent_calm: usize,
    pub accent_dusk: usize,
    #[serde(default)]
    pub accent_classic: usize,
    pub accent_mist: usize,
    pub accent_aurora: usize,
    #[serde(default)]
    pub accent_daylight: usize,
    #[serde(default)]
    pub accent_midnight: usize,
    pub start_with_windows: bool,
    /// Recently launched apps (most recent first).
    pub recent: Vec<RecentItem>,
    /// Desktop icon grid slots (column, row) by item target, set by dragging.
    /// Items without one flow into the free slots, column by column.
    pub desk_pos: std::collections::HashMap<String, (u32, u32)>,
    /// Pinned apps (program targets) in order; None = the built-in default set.
    pub pins: Option<Vec<String>>,
    /// Apps pinned to the taskbar / dock; None = those pinned to the Windows taskbar.
    #[serde(default)]
    pub bar_pins: Option<Vec<String>>,
    /// Tray icons hidden behind the arrow at the tray's left end.
    pub tray_collapsed: bool,
    pub desk_sort: DeskSort,
    /// Desktop menu > View > Show desktop icons, unticked.
    pub desk_icons_hidden: bool,
    /// Picture shown in the Start menu; None = the Windows account picture.
    pub avatar: Option<String>,
    /// Picture for the Classic start button; None = Retro Shell's logo.
    pub start_logo: Option<String>,
    /// None: the theme's own picture (and a background set through Windows is followed).
    pub wallpaper: Option<Wallpaper>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct RecentItem {
    pub target: String,
    pub name: String,
    pub time: u64,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            theme: ThemeKind::Classic,
            scale: 100,
            icon_size: IconSize::Medium,
            accent_calm: 0,
            accent_dusk: 0,
            accent_classic: 0,
            accent_mist: 0,
            accent_aurora: 0,
            accent_daylight: 0,
            accent_midnight: 0,
            start_with_windows: false,
            recent: Vec::new(),
            desk_pos: Default::default(),
            pins: None,
            bar_pins: None,
            tray_collapsed: false,
            desk_sort: DeskSort::Name,
            desk_icons_hidden: false,
            avatar: None,
            start_logo: None,
            wallpaper: None,
        }
    }
}

fn path() -> std::path::PathBuf {
    crate::safety::data_dir().join("settings.json")
}

impl Settings {
    pub fn load() -> Settings {
        std::fs::read_to_string(path())
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default()
    }

    pub fn save(&self) {
        if let Ok(s) = serde_json::to_string_pretty(self) {
            let tmp = path().with_extension("json.tmp");
            if std::fs::write(&tmp, s).is_ok() {
                let _ = std::fs::rename(&tmp, path());
            }
        }
    }

    pub fn effective_scale(&self, dpi: u32) -> f32 {
        if self.scale >= 100 {
            return self.scale.min(200) as f32 / 100.0;
        }
        match self.theme {
            ThemeKind::Classic => 1.0,
            _ => (dpi as f32 / 96.0).max(1.0),
        }
    }

    pub fn push_recent(&mut self, target: &str, name: &str) {
        self.recent.retain(|r| r.target != target);
        let time = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        self.recent.insert(0, RecentItem { target: target.into(), name: name.into(), time });
        self.recent.truncate(6);
    }
}

const RUN_KEY: PCWSTR = w!("Software\\Microsoft\\Windows\\CurrentVersion\\Run");
const RUN_VALUE: PCWSTR = w!("RetroShell");

pub fn apply_autostart(on: bool) {
    set_autostart_path(on, &std::env::current_exe().unwrap_or_default());
}

/// Start `exe` at sign-in (or stop doing so).
pub fn set_autostart_path(on: bool, exe: &std::path::Path) {
    unsafe {
        if on {
            let cmd = format!("\"{}\"", exe.display());
            let w: Vec<u16> = cmd.encode_utf16().chain(Some(0)).collect();
            let _ = RegSetKeyValueW(
                HKEY_CURRENT_USER,
                RUN_KEY,
                RUN_VALUE,
                REG_SZ.0,
                Some(w.as_ptr() as *const _),
                (w.len() * 2) as u32,
            );
        } else {
            let _ = RegDeleteKeyValueW(HKEY_CURRENT_USER, RUN_KEY, RUN_VALUE);
        }
    }
}
