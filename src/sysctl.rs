//! System controls for the Quick Settings panel: speaker volume (Core Audio),
//! the Wi-Fi and Bluetooth radios (Windows.Devices.Radios) and the network in use
//! (Windows.Networking.Connectivity).
//!
//! Volume calls are quick and run on the UI thread. Radios and network status are
//! asynchronous WinRT calls: they run on a worker thread, which stores the result
//! here and posts WM_SYS_READY to the controller window.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;

use windows::Devices::Radios::{Radio, RadioKind, RadioState};
use windows::Networking::Connectivity::{NetworkConnectivityLevel, NetworkInformation};
use windows::Win32::Devices::FunctionDiscovery::PKEY_Device_FriendlyName;
use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::Media::Audio::Endpoints::IAudioEndpointVolume;
use windows::Win32::Media::Audio::{eConsole, eRender, IMMDeviceEnumerator, MMDeviceEnumerator};
use windows::Win32::System::Com::{CoCreateInstance, CoInitializeEx, CLSCTX_ALL, COINIT_MULTITHREADED, STGM_READ};
use windows::Win32::UI::WindowsAndMessaging::{PostMessageW, WM_APP};

/// Posted to the controller when a fresh network/radio reading is stored.
pub const WM_SYS_READY: u32 = WM_APP + 31;

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum NetKind {
    #[default]
    None,
    Wifi,
    Ethernet,
    Other,
}

#[derive(Clone, PartialEq, Debug, Default)]
pub struct Net {
    pub kind: NetKind,
    /// Wi-Fi network name, or the connection's name.
    pub name: String,
    /// Wi-Fi signal, 0..=5 bars.
    pub bars: u8,
    /// Reaches the internet (not just the local network).
    pub internet: bool,
}

/// What the worker thread reads.
#[derive(Clone, PartialEq, Debug, Default)]
pub struct Status {
    pub net: Net,
    /// None: the PC has no such radio.
    pub wifi: Option<bool>,
    pub bt: Option<bool>,
}

static STATUS: Mutex<Option<Status>> = Mutex::new(None);
static BUSY: AtomicBool = AtomicBool::new(false);

/// The latest reading, if one has arrived since the last call.
pub fn take() -> Option<Status> {
    STATUS.lock().ok()?.take()
}

fn post(ctrl: isize) {
    unsafe {
        let _ = PostMessageW(Some(HWND(ctrl as *mut _)), WM_SYS_READY, WPARAM(0), LPARAM(0));
    }
}

/// Read the network and radios in the background (skipped while a reading is under way).
pub fn refresh(ctrl: isize) {
    if BUSY.swap(true, Ordering::AcqRel) {
        return;
    }
    std::thread::spawn(move || {
        unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        }
        let s = std::panic::catch_unwind(read_status);
        match s {
            Ok(s) => {
                if let Ok(mut g) = STATUS.lock() {
                    *g = Some(s);
                }
            }
            Err(_) => crate::safety::log("sys: reading the network failed"),
        }
        BUSY.store(false, Ordering::Release);
        post(ctrl);
    });
}

/// Turn the Wi-Fi or Bluetooth radio on or off, then read everything again.
pub fn set_radio(wifi: bool, on: bool, ctrl: isize) {
    std::thread::spawn(move || {
        unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        }
        let r = (|| -> windows::core::Result<()> {
            let _ = Radio::RequestAccessAsync()?.join();
            let want = if wifi { RadioKind::WiFi } else { RadioKind::Bluetooth };
            let radios = Radio::GetRadiosAsync()?.join()?;
            for r in radios {
                if r.Kind()? == want {
                    let st = if on { RadioState::On } else { RadioState::Off };
                    let res = r.SetStateAsync(st)?.join()?;
                    crate::safety::log(&format!("radio {:?} -> {on}: {res:?}", want));
                }
            }
            Ok(())
        })();
        if let Err(e) = r {
            crate::safety::log(&format!("radio switch failed: {e}"));
        }
        // the radio takes a moment to settle
        std::thread::sleep(std::time::Duration::from_millis(400));
        while BUSY.swap(true, Ordering::AcqRel) {
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        let s = read_status();
        if let Ok(mut g) = STATUS.lock() {
            *g = Some(s);
        }
        BUSY.store(false, Ordering::Release);
        post(ctrl);
    });
}

/// Everything Quick Settings reads, with the errors, as text (for `--sys-status`).
pub fn diagnose() -> String {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
    }
    let mut out = String::new();
    match Radio::GetRadiosAsync().and_then(|op| op.join()) {
        Ok(rs) => {
            for r in rs {
                out += &format!("radio {:?} {:?} {:?}\n", r.Name().unwrap_or_default(), r.Kind(), r.State());
            }
        }
        Err(e) => out += &format!("radios: {e}\n"),
    }
    out += &format!("net: {:?}\n", read_net());
    out += &format!("volume: {:?}\n", volume());
    out
}

fn read_status() -> Status {
    let mut s = Status::default();
    if let Ok(radios) = Radio::GetRadiosAsync().and_then(|op| op.join()) {
        for r in radios {
            let (Ok(k), Ok(st)) = (r.Kind(), r.State()) else { continue };
            let on = st == RadioState::On;
            match k {
                RadioKind::WiFi => s.wifi = Some(s.wifi.unwrap_or(false) || on),
                RadioKind::Bluetooth => s.bt = Some(s.bt.unwrap_or(false) || on),
                _ => {}
            }
        }
    }
    s.net = read_net().unwrap_or_default();
    s
}

fn read_net() -> windows::core::Result<Net> {
    let p = NetworkInformation::GetInternetConnectionProfile()?;
    let level = p.GetNetworkConnectivityLevel()?;
    if level == NetworkConnectivityLevel::None {
        return Ok(Net::default());
    }
    let mut n = Net { internet: level == NetworkConnectivityLevel::InternetAccess, ..Default::default() };
    n.name = p.ProfileName().map(|h| h.to_string()).unwrap_or_default();
    if p.IsWlanConnectionProfile().unwrap_or(false) {
        n.kind = NetKind::Wifi;
        if let Ok(ssid) = p.WlanConnectionProfileDetails().and_then(|d| d.GetConnectedSsid()) {
            if !ssid.is_empty() {
                n.name = ssid.to_string();
            }
        }
        n.bars = p.GetSignalBars().and_then(|b| b.Value()).unwrap_or(5).min(5);
    } else {
        let iana = p.NetworkAdapter().and_then(|a| a.IanaInterfaceType()).unwrap_or(0);
        n.kind = if iana == 6 { NetKind::Ethernet } else { NetKind::Other };
    }
    Ok(n)
}

// --- volume (UI thread) ---------------------------------------------------

fn endpoint() -> windows::core::Result<(IAudioEndpointVolume, String)> {
    unsafe {
        let en: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
        let dev = en.GetDefaultAudioEndpoint(eRender, eConsole)?;
        let vol: IAudioEndpointVolume = dev.Activate(CLSCTX_ALL, None)?;
        let name = dev
            .OpenPropertyStore(STGM_READ)
            .and_then(|ps| ps.GetValue(&PKEY_Device_FriendlyName))
            .map(|v| v.to_string())
            .unwrap_or_default();
        Ok((vol, name))
    }
}

/// Speaker level (0..1), muted, and the output device's name. None: no output device.
pub fn volume() -> Option<(f32, bool, String)> {
    let (v, name) = endpoint().ok()?;
    unsafe {
        let level = v.GetMasterVolumeLevelScalar().ok()?;
        let mute = v.GetMute().ok()?.as_bool();
        Some((level, mute, name))
    }
}

pub fn set_volume(level: f32) {
    if let Ok((v, _)) = endpoint() {
        unsafe {
            let _ = v.SetMasterVolumeLevelScalar(level.clamp(0.0, 1.0), std::ptr::null());
            // raising the level unmutes, as Windows does
            if level > 0.0 {
                let _ = v.SetMute(false, std::ptr::null());
            }
        }
    }
}

pub fn set_mute(m: bool) {
    if let Ok((v, _)) = endpoint() {
        unsafe {
            let _ = v.SetMute(m, std::ptr::null());
        }
    }
}
