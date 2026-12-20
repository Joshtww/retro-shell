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
use windows::core::{GUID, PCWSTR};
use windows::Win32::Media::Audio::{eCommunications, eConsole, eMultimedia, eRender, IMMDevice, IMMDeviceEnumerator, MMDeviceEnumerator, DEVICE_STATE_ACTIVE};
use windows::Win32::System::Com::{CoCreateInstance, CoInitializeEx, CoTaskMemFree, CLSCTX_ALL, COINIT_MULTITHREADED, STGM_READ};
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
    let (outs, cur) = outputs();
    for o in outs {
        out += &format!("output{} {}\n", if Some(&o.id) == cur.as_ref() { " *" } else { "" }, o.name);
    }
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

// --- output device ---------------------------------------------------------

/// A sound output: its endpoint id and name.
#[derive(Clone, PartialEq, Debug)]
pub struct Output {
    pub id: String,
    pub name: String,
}

fn dev_id(d: &IMMDevice) -> Option<String> {
    unsafe {
        let p = d.GetId().ok()?;
        let s = p.to_string().ok();
        CoTaskMemFree(Some(p.0 as *const _));
        s
    }
}

fn dev_name(d: &IMMDevice) -> String {
    unsafe {
        d.OpenPropertyStore(STGM_READ)
            .and_then(|ps| ps.GetValue(&PKEY_Device_FriendlyName))
            .map(|v| v.to_string())
            .unwrap_or_default()
    }
}

/// The active sound outputs, and the id of the default one.
pub fn outputs() -> (Vec<Output>, Option<String>) {
    let mut v = Vec::new();
    let mut cur = None;
    unsafe {
        let Ok(en) = CoCreateInstance::<_, IMMDeviceEnumerator>(&MMDeviceEnumerator, None, CLSCTX_ALL) else {
            return (v, None);
        };
        if let Ok(c) = en.EnumAudioEndpoints(eRender, DEVICE_STATE_ACTIVE) {
            for i in 0..c.GetCount().unwrap_or(0) {
                if let Ok(d) = c.Item(i) {
                    if let Some(id) = dev_id(&d) {
                        v.push(Output { id, name: dev_name(&d) });
                    }
                }
            }
        }
        if let Ok(d) = en.GetDefaultAudioEndpoint(eRender, eConsole) {
            cur = dev_id(&d);
        }
    }
    v.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()));
    (v, cur)
}

/// The interface Windows' own sound settings use to pick the default device
/// (not in the SDK; its layout has been stable since Windows 7).
mod policy {
    #![allow(non_snake_case, dead_code)]
    use windows::core::{HRESULT, PCWSTR};
    use windows::Win32::Media::Audio::ERole;

    #[windows::core::interface("f8679f50-850a-41cf-9c72-430f290290c8")]
    pub unsafe trait IPolicyConfig: windows::core::IUnknown {
        fn GetMixFormat(&self, id: PCWSTR, f: *mut *mut core::ffi::c_void) -> HRESULT;
        fn GetDeviceFormat(&self, id: PCWSTR, def: i32, f: *mut *mut core::ffi::c_void) -> HRESULT;
        fn ResetDeviceFormat(&self, id: PCWSTR) -> HRESULT;
        fn SetDeviceFormat(&self, id: PCWSTR, f: *mut core::ffi::c_void, m: *mut core::ffi::c_void) -> HRESULT;
        fn GetProcessingPeriod(&self, id: PCWSTR, def: i32, d: *mut i64, m: *mut i64) -> HRESULT;
        fn SetProcessingPeriod(&self, id: PCWSTR, p: *mut i64) -> HRESULT;
        fn GetShareMode(&self, id: PCWSTR, m: *mut core::ffi::c_void) -> HRESULT;
        fn SetShareMode(&self, id: PCWSTR, m: *mut core::ffi::c_void) -> HRESULT;
        fn GetPropertyValue(&self, id: PCWSTR, k: *const core::ffi::c_void, v: *mut core::ffi::c_void) -> HRESULT;
        fn SetPropertyValue(&self, id: PCWSTR, k: *const core::ffi::c_void, v: *mut core::ffi::c_void) -> HRESULT;
        fn SetDefaultEndpoint(&self, id: PCWSTR, role: ERole) -> HRESULT;
        fn SetEndpointVisibility(&self, id: PCWSTR, visible: i32) -> HRESULT;
    }

    /// (the interface's methods are private to this module)
    pub fn set_default(pc: &IPolicyConfig, id: PCWSTR, role: ERole) -> HRESULT {
        unsafe { pc.SetDefaultEndpoint(id, role) }
    }
}
use policy::IPolicyConfig;

const CLSID_POLICY_CONFIG: GUID = GUID::from_u128(0x870af99c_171d_4f9e_af0d_e63df40c2bc9);

/// Make `id` the default sound output (for all three roles, as Windows does).
pub fn set_output(id: &str) -> bool {
    let w = windows::core::HSTRING::from(id);
    unsafe {
        let Ok(pc) = CoCreateInstance::<_, IPolicyConfig>(&CLSID_POLICY_CONFIG, None, CLSCTX_ALL) else {
            crate::safety::log("audio: PolicyConfig not available");
            return false;
        };
        let mut ok = true;
        for role in [eConsole, eMultimedia, eCommunications] {
            ok &= policy::set_default(&pc, PCWSTR(w.as_ptr()), role).is_ok();
        }
        crate::safety::log(&format!("audio: output -> {id}: {ok}"));
        ok
    }
}
