//! Update check and self-update against the GitHub releases page.
//!
//! `curl.exe` (ships with Windows 11) does the HTTPS, so the app itself carries no network
//! stack. The release asset is not signed: the only integrity here is GitHub over TLS, the
//! asset size from the release API and the executable header.

use crate::{diag, notify};
use std::io::Read;
use std::path::Path;
use std::sync::Mutex;

const API: &str = "https://api.github.com/repos/otaviozanon/SETTMetter/releases/latest";
const ASSET: &str = "SETTMetter.exe";
const CREATE_NO_WINDOW: u32 = 0x0800_0000;
/// Guard against an HTML error page or a truncated download being swapped in.
const MIN_EXE: u64 = 300 * 1024;
const MAX_EXE: u64 = 30 * 1024 * 1024;

#[derive(Clone, Debug, PartialEq)]
struct Update {
    version: String,
    url: String,
    size: u64,
}

static FOUND: Mutex<Option<Update>> = Mutex::new(None);

/// Version of the update a check already found, for the menu label.
pub fn available() -> Option<String> {
    FOUND.lock().unwrap().as_ref().map(|u| u.version.clone())
}

/// Checks the releases page. `manual` is the menu click: it reports "up to date" and failures
/// in a toast, while the silent check at startup only speaks up when there is an update.
pub fn check(manual: bool) {
    match fetch() {
        Ok(Some(u)) => {
            let version = u.version.clone();
            *FOUND.lock().unwrap() = Some(u);
            if let Err(e) = notify::show(
                "SETTMetter update available",
                &format!("Version {version} is ready. Right-click the widget and choose \u{201c}Update to v{version}\u{201d}."),
            ) {
                diag::event("update", format!("toast failed: {e}"));
            }
        }
        Ok(None) if manual => {
            let _ = notify::show("SETTMetter", &format!("You are up to date (v{}).", env!("CARGO_PKG_VERSION")));
        }
        Ok(None) => {}
        Err(e) => {
            diag::event("update", &e);
            if manual {
                let _ = notify::show("Update check failed", &e);
            }
        }
    }
}

fn fetch() -> Result<Option<Update>, String> {
    let json = curl(&["-fsSL", "--max-time", "10", "-H", "Accept: application/vnd.github+json", API])?;
    parse_release(&json, env!("CARGO_PKG_VERSION"))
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

/// Downloads the release next to the running exe and puts it in place. The running image can
/// be renamed (Windows allows it), which is the whole trick: the exe path is the new file by
/// the time the caller relaunches it.
pub fn install() -> Result<(), String> {
    let update = FOUND.lock().unwrap().clone().ok_or("no update available")?;
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let dir = exe.parent().ok_or("exe has no directory")?.to_path_buf();
    let staged = dir.join("SETTMetter.new.exe");
    let old = dir.join("SETTMetter.old.exe");
    let _ = std::fs::remove_file(&staged);
    let _ = std::fs::remove_file(&old);
    let result = download(&update.url, &staged)
        .and_then(|()| {
            if is_exe(&staged, update.size) {
                Ok(())
            } else {
                Err("downloaded file is not the release executable".into())
            }
        })
        .and_then(|()| std::fs::rename(&exe, &old).map_err(|e| format!("cannot move the running exe: {e}")))
        .and_then(|()| {
            std::fs::rename(&staged, &exe).map_err(|e| {
                let _ = std::fs::rename(&old, &exe);
                format!("cannot put the new exe in place: {e}")
            })
        });
    if result.is_err() {
        let _ = std::fs::remove_file(&staged);
    }
    result
}

/// Removes the files a previous self-update left behind.
pub fn cleanup() {
    if let Ok(exe) = std::env::current_exe()
        && let Some(dir) = exe.parent()
    {
        for name in ["SETTMetter.old.exe", "SETTMetter.new.exe"] {
            let _ = std::fs::remove_file(dir.join(name));
        }
    }
}

fn download(url: &str, path: &Path) -> Result<(), String> {
    let target = path.to_string_lossy().into_owned();
    curl(&["-fsSL", "--max-time", "120", "-o", &target, url]).map(|_| ())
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

    const RELEASE: &str = r#"{"tag_name":"v1.6.3","assets":[{"name":"SETTMetter.exe","size":2186752,"browser_download_url":"https://example.invalid/SETTMetter.exe"}]}"#;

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
        let update = parse_release(RELEASE, "1.6.2").unwrap().expect("newer release");
        assert_eq!(
            update,
            Update {
                version: "1.6.3".into(),
                url: "https://example.invalid/SETTMetter.exe".into(),
                size: 2186752,
            }
        );
        assert!(parse_release(RELEASE, "1.6.3").unwrap().is_none());
        assert!(parse_release(&RELEASE.replace("SETTMetter.exe", "other.exe"), "1.6.2").is_err());
        assert!(parse_release(&RELEASE.replace("2186752", "10"), "1.6.2").is_err());
        assert!(parse_release("[]", "1.6.2").is_err());
    }
}
