//! Update check and self-update against the GitHub releases page.
//!
//! `curl.exe` (ships with Windows 11) does the HTTPS, so the app itself carries no network
//! stack. The release asset is not signed: the only integrity here is GitHub over TLS, the
//! asset size from the release API and the executable header. The next release is fetched
//! in the background and only swapped in when the user picks it from the menu.

use crate::{diag, notify};
use std::io;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, Instant};

const API: &str = "https://api.github.com/repos/otaviozanon/SETTMetter/releases/latest";
const ASSET: &str = "SETTMetter.exe";
const CREATE_NO_WINDOW: u32 = 0x0800_0000;
/// Guard against an HTML error page or a truncated download being swapped in.
const MIN_EXE: u64 = 300 * 1024;
const MAX_EXE: u64 = 30 * 1024 * 1024;
const FIRST_CHECK: Duration = Duration::from_secs(10);
const EVERY: Duration = Duration::from_secs(60 * 60);

#[derive(Clone, Debug, PartialEq)]
struct Update {
    version: String,
    url: String,
    size: u64,
}

static FOUND: Mutex<Option<Update>> = Mutex::new(None);
static NOTIFIED: Mutex<Option<String>> = Mutex::new(None);

/// Checks once shortly after startup and then once an hour while the app runs.
pub fn start() {
    let _ = std::thread::Builder::new()
        .name("settmetter-update-check".into())
        .spawn(|| {
            crate::init_com();
            std::thread::sleep(FIRST_CHECK);
            loop {
                check(false);
                std::thread::sleep(EVERY);
            }
        });
}

/// Version of the update already downloaded and waiting, for the menu label.
pub fn available() -> Option<String> {
    FOUND.lock().unwrap().as_ref().map(|u| u.version.clone())
}

/// Checks the releases page and fetches the newer executable. `manual` is the menu click: it
/// reports "up to date" and failures in a toast, while the hourly background check only
/// speaks up once a new version has been downloaded.
pub fn check(manual: bool) {
    match look() {
        Ok(Some(u)) => {
            let version = u.version.clone();
            *FOUND.lock().unwrap() = Some(u);
            let freshly_ready = {
                let mut notified = NOTIFIED.lock().unwrap_or_else(|e| e.into_inner());
                if notified.as_deref() != Some(version.as_str()) {
                    *notified = Some(version.clone());
                    true
                } else {
                    false
                }
            };
            if freshly_ready
                && let Err(e) = notify::show(
                    "SETTMetter update available",
                    &format!("Version {version} is ready. Right-click the widget and choose \u{201c}Update to v{version}\u{201d}."),
                )
            {
                diag::event("update", format!("toast failed: {e}"));
            }
        }
        Ok(None) => {
            if let Ok(path) = pending_path() {
                let _ = std::fs::remove_file(path);
            }
            *FOUND.lock().unwrap() = None;
            if manual {
                let _ = notify::show("SETTMetter", &format!("You are up to date (v{}).", env!("CARGO_PKG_VERSION")));
            }
        }
        Err(e) => {
            diag::event("update", &e);
            if manual {
                let _ = notify::show("Update check failed", &e);
            }
        }
    }
}

/// Looks at the newest release, fetching its executable if it is newer and not cached yet.
fn look() -> Result<Option<Update>, String> {
    let json = curl_retry(&[
        "-fsSL",
        "--connect-timeout",
        "10",
        "--max-time",
        "10",
        "-H",
        "Accept: application/vnd.github+json",
        API,
    ])?;
    let Some(update) = parse_release(&json, env!("CARGO_PKG_VERSION"))? else {
        return Ok(None);
    };
    let staged = pending_path()?;
    if is_exe(&staged, update.size) {
        return Ok(Some(update));
    }
    let temp = staged.with_file_name("SETTMetter.new.tmp");
    let _ = std::fs::remove_file(&temp);
    let result = download(&update.url, &temp).and_then(|()| {
        if is_exe(&temp, update.size) {
            std::fs::rename(&temp, &staged).map_err(|e| format!("cannot keep the downloaded update: {e}"))
        } else {
            Err("downloaded file is not the release executable".into())
        }
    });
    if result.is_err() {
        let _ = std::fs::remove_file(&temp);
    }
    result.map(|()| Some(update))
}

#[derive(serde::Deserialize)]
struct Release {
    tag_name: String,
    assets: Vec<Asset>,
}

#[derive(serde::Deserialize)]
struct Asset {
    name: String,
    size: u64,
    browser_download_url: String,
}

/// The newest release's executable, when its tag is newer than `current`.
fn parse_release(json: &str, current: &str) -> Result<Option<Update>, String> {
    let release: Release = serde_json::from_str(json).map_err(|e| format!("bad release json: {e}"))?;
    let version = release.tag_name.trim_start_matches(['v', 'V']).to_string();
    if !newer(&version, current) {
        return Ok(None);
    }
    let asset = release.assets.iter().find(|asset| asset.name == ASSET).ok_or("release has no SETTMetter.exe asset")?;
    if !(MIN_EXE..=MAX_EXE).contains(&asset.size) || asset.browser_download_url.is_empty() {
        return Err(format!("release asset {ASSET} has an implausible size"));
    }
    Ok(Some(Update { version, url: asset.browser_download_url.clone(), size: asset.size }))
}

/// Strict three-number version: `1.10.0` > `1.9.9`; anything else never wins.
fn version_of(text: &str) -> Option<[u64; 3]> {
    let parts: Vec<u64> = text.split('.').map(|part| part.parse().ok()).collect::<Option<_>>()?;
    parts.try_into().ok()
}

fn newer(candidate: &str, current: &str) -> bool {
    matches!((version_of(candidate), version_of(current)), (Some(candidate), Some(current)) if candidate > current)
}

fn pending_path() -> Result<PathBuf, String> {
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let dir = exe.parent().ok_or("exe has no directory")?;
    Ok(dir.join("SETTMetter.new.exe"))
}

/// Swaps the downloaded release next to the running exe. The running image can be renamed
/// (Windows allows it): the exe path is the new file by the time the caller relaunches it.
pub fn install() -> Result<(), String> {
    let update = FOUND.lock().unwrap().clone().ok_or("no update available")?;
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let dir = exe.parent().ok_or("exe has no directory")?.to_path_buf();
    let staged = dir.join("SETTMetter.new.exe");
    let old = dir.join("SETTMetter.old.exe");
    if !is_exe(&staged, update.size) {
        let _ = std::fs::remove_file(&staged);
        *FOUND.lock().unwrap() = None;
        return Err("downloaded update is missing; check again".into());
    }
    patiently(|| match std::fs::remove_file(&old) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        done => done,
    })
    .map_err(|e| format!("cannot remove the old exe: {e}"))?;
    let result = patiently(|| std::fs::rename(&exe, &old))
        .map_err(|e| format!("cannot move the running exe: {e}"))
        .and_then(|()| {
            patiently(|| std::fs::rename(&staged, &exe)).map_err(|e| {
                let _ = patiently(|| std::fs::rename(&old, &exe));
                format!("cannot put the new exe in place: {e}")
            })
        });
    if result.is_err() {
        let _ = std::fs::remove_file(&staged);
    } else {
        *FOUND.lock().unwrap() = None;
    }
    result
}

/// A scanner or the departing process can hold a file for a few ms mid-swap.
fn patiently<T>(mut step: impl FnMut() -> io::Result<T>) -> io::Result<T> {
    let started = Instant::now();
    loop {
        match step() {
            Err(_) if started.elapsed() < Duration::from_secs(5) => {
                std::thread::sleep(Duration::from_millis(200));
            }
            done => return done,
        }
    }
}

/// Removes the files a previous self-update left behind.
pub fn cleanup() {
    if let Ok(exe) = std::env::current_exe()
        && let Some(dir) = exe.parent()
    {
        for name in ["SETTMetter.old.exe", "SETTMetter.new.exe", "SETTMetter.new.tmp"] {
            let _ = std::fs::remove_file(dir.join(name));
        }
    }
}

fn download(url: &str, path: &Path) -> Result<(), String> {
    let target = path.to_string_lossy().into_owned();
    let mut last = String::new();
    for attempt in 0..3 {
        let _ = std::fs::remove_file(path);
        match curl(&[
            "-fsSL",
            "--connect-timeout",
            "10",
            "--max-time",
            "120",
            "-o",
            &target,
            url,
        ]) {
            Ok(_) => return Ok(()),
            Err(e) => {
                last = e;
                if attempt < 2 {
                    std::thread::sleep(Duration::from_secs(2));
                }
            }
        }
    }
    Err(last)
}

fn curl_retry(args: &[&str]) -> Result<String, String> {
    let mut last = String::new();
    for attempt in 0..3 {
        match curl(args) {
            Ok(out) => return Ok(out),
            Err(e) => {
                last = e;
                if attempt < 2 {
                    std::thread::sleep(Duration::from_secs(2));
                }
            }
        }
    }
    Err(last)
}

fn curl(args: &[&str]) -> Result<String, String> {
    use std::os::windows::process::CommandExt;
    let out = std::process::Command::new("curl.exe")
        .args(args)
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .map_err(|e| format!("curl unavailable: {e}"))?;
    if !out.status.success() {
        return Err(format!("curl exited with {}", out.status.code().unwrap_or(-1)));
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

fn is_exe(path: &Path, expected: u64) -> bool {
    let mut head = [0u8; 2];
    (MIN_EXE..=MAX_EXE).contains(&expected)
        && std::fs::metadata(path).is_ok_and(|m| m.len() == expected)
        && std::fs::File::open(path).is_ok_and(|mut f| f.read_exact(&mut head).is_ok())
        && &head == b"MZ"
}

#[cfg(test)]
mod tests {
    use super::*;

    const RELEASE: &str = r#"{"tag_name":"v1.6.4","assets":[{"name":"SETTMetter.exe","size":2186752,"browser_download_url":"https://example.invalid/SETTMetter.exe"}]}"#;

    #[test]
    fn version_order_is_numeric_and_strict() {
        assert!(newer("1.10.0", "1.9.9"));
        assert!(newer("2.0.0", "1.99.99"));
        assert!(newer("1.2.1", "1.2.0"));
        assert!(!newer("1.2.0", "1.2.0"));
        assert!(!newer("1.2", "1.2.0"));
        assert!(!newer("1.2.0-beta", "1.2.0"));
        assert!(!newer("garbage", "1.0.0"));
    }

    #[test]
    fn the_release_exe_is_offered_only_when_newer_and_plausible() {
        let update = parse_release(RELEASE, "1.6.3").unwrap().expect("newer release");
        assert_eq!(
            update,
            Update {
                version: "1.6.4".into(),
                url: "https://example.invalid/SETTMetter.exe".into(),
                size: 2186752,
            }
        );
        assert!(parse_release(RELEASE, "1.6.4").unwrap().is_none());
        assert!(parse_release(&RELEASE.replace("SETTMetter.exe", "other.exe"), "1.6.3").is_err());
        assert!(parse_release(&RELEASE.replace("2186752", "10"), "1.6.3").is_err());
        assert!(parse_release("[]", "1.6.3").is_err());
    }
}
