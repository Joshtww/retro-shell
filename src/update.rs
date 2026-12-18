//! Updates from GitHub Releases.
//!
//! A release carries `retro-shell.exe` and `retro-shell.exe.sig`: an ed25519
//! signature over "retro-shell release <version>\n" + the exe bytes, made with
//! the project's release key. Only the public half is built in here; the
//! private half stays on the release PC (`%USERPROFILE%\.retro-shell\release.key`).
//! So an exe that wasn't signed by that key, or one signed for another
//! version, is never installed, even if the download host were compromised.
//!
//! Applying an update: download and verify into the install folder, rename
//! the running exe to `retro-shell.old.exe` (Windows allows renaming a running
//! exe), move the new one into place, start it with `--updated`, exit.

use std::path::PathBuf;
use windows::core::*;
use windows::Win32::Networking::WinHttp::*;

/// GitHub "owner/name" that releases come from.
pub const REPO: &str = "Joshtww/retro-shell";
/// ed25519 public key (hex) release files are signed with.
pub const PUBLIC_KEY: &str = "c67a15fab2f3f07cd6d7dfc5486263e1fcd041684a314d4e45f9725c2b88448d";
pub const VERSION: &str = env!("CARGO_PKG_VERSION");
const EXE_ASSET: &str = "retro-shell.exe";
const SIG_ASSET: &str = "retro-shell.exe.sig";

#[derive(Clone, Debug)]
pub struct Update {
    pub version: String,
    exe_url: String,
    sig_url: String,
}

/// "1.2.3" (optionally "v1.2.3") as numbers; missing parts are 0.
fn parse(v: &str) -> (u32, u32, u32) {
    let mut it = v.trim().trim_start_matches(['v', 'V']).split(['.', '-', '+']).map(|p| p.parse::<u32>().unwrap_or(0));
    (it.next().unwrap_or(0), it.next().unwrap_or(0), it.next().unwrap_or(0))
}

pub fn newer(candidate: &str, current: &str) -> bool {
    parse(candidate) > parse(current)
}

/// Ask GitHub for the latest release. Ok(None): up to date.
pub fn check() -> std::result::Result<Option<Update>, String> {
    // RS_UPDATE_TEST_DIR: a folder with latest.json (GitHub's shape) and the
    // files it names as file:/// URLs, for testing updates without GitHub.
    let feed = match std::env::var("RS_UPDATE_TEST_DIR") {
        Ok(d) => format!("file:///{d}/latest.json"),
        Err(_) => format!("https://api.github.com/repos/{REPO}/releases/latest"),
    };
    let body = fetch(&feed, true)?;
    let j: serde_json::Value = serde_json::from_slice(&body).map_err(|e| format!("bad reply from GitHub: {e}"))?;
    let tag = j["tag_name"].as_str().ok_or("no release found")?;
    let version = tag.trim_start_matches(['v', 'V']).to_string();
    if !newer(&version, VERSION) {
        return Ok(None);
    }
    let url = |name: &str| {
        j["assets"].as_array().and_then(|a| {
            a.iter().find(|x| x["name"].as_str() == Some(name)).and_then(|x| x["browser_download_url"].as_str()).map(String::from)
        })
    };
    let (Some(exe_url), Some(sig_url)) = (url(EXE_ASSET), url(SIG_ASSET)) else {
        return Err(format!("release {tag} is missing {EXE_ASSET} or its signature"));
    };
    Ok(Some(Update { version, exe_url, sig_url }))
}

fn message(version: &str, exe: &[u8]) -> Vec<u8> {
    let mut m = format!("retro-shell release {version}\n").into_bytes();
    m.extend_from_slice(exe);
    m
}

fn unhex<const N: usize>(s: &str) -> Option<[u8; N]> {
    let s = s.trim();
    if s.len() != N * 2 {
        return None;
    }
    let mut out = [0u8; N];
    for (i, b) in out.iter_mut().enumerate() {
        *b = u8::from_str_radix(&s[i * 2..i * 2 + 2], 16).ok()?;
    }
    Some(out)
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

pub fn verify(version: &str, exe: &[u8], sig_hex: &str) -> bool {
    use ed25519_dalek::{Signature, VerifyingKey};
    let (Some(pk), Some(sig)) = (unhex::<32>(PUBLIC_KEY), unhex::<64>(sig_hex)) else { return false };
    let Ok(vk) = VerifyingKey::from_bytes(&pk) else { return false };
    vk.verify_strict(&message(version, exe), &Signature::from_bytes(&sig)).is_ok()
}

/// Download, verify and put the new exe in place of the running one. The
/// caller then starts the new exe (`--updated`) and exits.
pub fn download_and_apply(u: &Update) -> std::result::Result<PathBuf, String> {
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    if !crate::install::is_installed_copy() {
        return Err("only an installed copy can update itself".into());
    }
    let bytes = fetch(&u.exe_url, false)?;
    let sig = fetch(&u.sig_url, false)?;
    if !verify(&u.version, &bytes, &String::from_utf8_lossy(&sig)) {
        return Err("the download's signature doesn't match: not installed".into());
    }
    let dir = exe.parent().ok_or("no install folder")?;
    let new = dir.join("retro-shell.new.exe");
    let old = dir.join("retro-shell.old.exe");
    std::fs::write(&new, &bytes).map_err(|e| format!("can't write the update: {e}"))?;
    let _ = std::fs::remove_file(&old);
    std::fs::rename(&exe, &old).map_err(|e| format!("can't move the running copy aside: {e}"))?;
    if let Err(e) = std::fs::rename(&new, &exe) {
        let _ = std::fs::rename(&old, &exe); // put it back
        return Err(format!("can't put the update in place: {e}"));
    }
    crate::safety::log(&format!("update: {} -> {} in place", VERSION, u.version));
    Ok(exe)
}

/// Remove the previous exe left behind by an update (it was still running then).
pub fn cleanup_old() {
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            let old = dir.join("retro-shell.old.exe");
            for _ in 0..20 {
                if !old.exists() || std::fs::remove_file(&old).is_ok() {
                    break;
                }
                std::thread::sleep(std::time::Duration::from_millis(250));
            }
        }
    }
}

// ---- release tools (run on the release PC only) ----------------------------

fn key_path() -> PathBuf {
    let home = std::env::var_os("USERPROFILE").map(PathBuf::from).unwrap_or_default();
    home.join(".retro-shell").join("release.key")
}

/// `--release-keygen`: make the release key pair (once). Prints the public key
/// to paste into PUBLIC_KEY.
pub fn keygen() -> std::result::Result<String, String> {
    use windows::Win32::Security::Cryptography::{BCryptGenRandom, BCRYPT_USE_SYSTEM_PREFERRED_RNG};
    let p = key_path();
    if p.exists() {
        return Err(format!("{} already exists; not overwriting it", p.display()));
    }
    let mut seed = [0u8; 32];
    unsafe { BCryptGenRandom(None, &mut seed, BCRYPT_USE_SYSTEM_PREFERRED_RNG) }.ok().map_err(|e| e.to_string())?;
    let sk = ed25519_dalek::SigningKey::from_bytes(&seed);
    std::fs::create_dir_all(p.parent().unwrap()).map_err(|e| e.to_string())?;
    std::fs::write(&p, hex(&seed)).map_err(|e| e.to_string())?;
    Ok(format!("private key: {}\npublic key:  {}", p.display(), hex(sk.verifying_key().as_bytes())))
}

/// `--release-sign <exe> <version>`: write `<exe>.sig`.
pub fn sign(exe: &str, version: &str) -> std::result::Result<String, String> {
    use ed25519_dalek::Signer;
    let seed = std::fs::read_to_string(key_path()).map_err(|e| format!("release key: {e}"))?;
    let seed = unhex::<32>(&seed).ok_or("release key is not 64 hex digits")?;
    let sk = ed25519_dalek::SigningKey::from_bytes(&seed);
    if hex(sk.verifying_key().as_bytes()) != PUBLIC_KEY {
        return Err("this release key doesn't match the PUBLIC_KEY built into this exe".into());
    }
    let bytes = std::fs::read(exe).map_err(|e| e.to_string())?;
    let sig = sk.sign(&message(version, &bytes));
    let out = format!("{exe}.sig");
    std::fs::write(&out, hex(&sig.to_bytes())).map_err(|e| e.to_string())?;
    if !verify(version, &bytes, &hex(&sig.to_bytes())) {
        return Err("signature failed to verify".into());
    }
    Ok(out)
}

// ---- HTTPS GET via WinHTTP --------------------------------------------------

struct H(*mut core::ffi::c_void);
impl Drop for H {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe {
                let _ = WinHttpCloseHandle(self.0);
            }
        }
    }
}

fn fetch(url: &str, api: bool) -> std::result::Result<Vec<u8>, String> {
    match url.strip_prefix("file:///") {
        Some(p) if std::env::var_os("RS_UPDATE_TEST_DIR").is_some() => std::fs::read(p).map_err(|e| format!("{p}: {e}")),
        _ => http_get(url, api),
    }
}

/// `--release-verify <exe> <version>`: check `<exe>.sig` against the built-in key.
pub fn verify_file(exe: &str, version: &str) -> bool {
    match (std::fs::read(exe), std::fs::read_to_string(format!("{exe}.sig"))) {
        (Ok(b), Ok(s)) => verify(version, &b, &s),
        _ => false,
    }
}

/// GET an https URL (redirects followed). `api`: send GitHub's JSON Accept header.
fn http_get(url: &str, api: bool) -> std::result::Result<Vec<u8>, String> {
    let rest = url.strip_prefix("https://").ok_or("only https URLs")?;
    let (host, path) = rest.split_once('/').map(|(h, p)| (h, format!("/{p}"))).unwrap_or((rest, "/".into()));
    let w = |s: &str| s.encode_utf16().chain(Some(0)).collect::<Vec<u16>>();
    let (wh, wp) = (w(host), w(&path));
    let err = |what: &str| format!("{what} failed: {}", windows::core::Error::from_thread().message());
    unsafe {
        let ses = H(WinHttpOpen(w!("RetroShell-Updater/1.0"), WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY, PCWSTR::null(), PCWSTR::null(), 0));
        if ses.0.is_null() {
            return Err(err("connecting"));
        }
        let _ = WinHttpSetTimeouts(ses.0, 10_000, 10_000, 20_000, 60_000);
        let con = H(WinHttpConnect(ses.0, PCWSTR(wh.as_ptr()), INTERNET_DEFAULT_HTTPS_PORT, 0));
        if con.0.is_null() {
            return Err(err("connecting"));
        }
        let req = H(WinHttpOpenRequest(con.0, w!("GET"), PCWSTR(wp.as_ptr()), PCWSTR::null(), PCWSTR::null(), std::ptr::null(), WINHTTP_FLAG_SECURE));
        if req.0.is_null() {
            return Err(err("request"));
        }
        if api {
            let hdr = w("Accept: application/vnd.github+json\r\nX-GitHub-Api-Version: 2022-11-28");
            let _ = WinHttpAddRequestHeaders(req.0, &hdr[..hdr.len() - 1], WINHTTP_ADDREQ_FLAG_ADD);
        }
        WinHttpSendRequest(req.0, None, None, 0, 0, 0).map_err(|e| format!("sending: {}", e.message()))?;
        WinHttpReceiveResponse(req.0, std::ptr::null_mut()).map_err(|e| format!("no answer: {}", e.message()))?;
        let mut code = 0u32;
        let mut len = 4u32;
        let _ = WinHttpQueryHeaders(
            req.0,
            WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
            PCWSTR::null(),
            Some(&mut code as *mut u32 as *mut _),
            &mut len,
            std::ptr::null_mut(),
        );
        let mut body = Vec::new();
        loop {
            let mut avail = 0u32;
            WinHttpQueryDataAvailable(req.0, &mut avail).map_err(|e| format!("reading: {}", e.message()))?;
            if avail == 0 {
                break;
            }
            let start = body.len();
            body.resize(start + avail as usize, 0);
            let mut got = 0u32;
            WinHttpReadData(req.0, body[start..].as_mut_ptr() as *mut _, avail, &mut got).map_err(|e| format!("reading: {}", e.message()))?;
            body.truncate(start + got as usize);
        }
        match code {
            200 => Ok(body),
            404 if api => Err("no release published yet".into()),
            c => Err(format!("server answered {c}")),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn versions() {
        assert!(newer("0.2.0", "0.1.9"));
        assert!(newer("v1.0.0", "0.9.9"));
        assert!(!newer("0.1.0", "0.1.0"));
        assert!(!newer("0.1.0", "0.2.0"));
        assert!(newer("0.10.0", "0.9.0"));
    }
}
