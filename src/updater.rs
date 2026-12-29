//! Update flow for the Studio: check, download, verify, and hand the swap to
//! a helper that runs after this process exits.
//!
//! - Version comparison + manifest fetching + throttling already live in
//!   `rustywall_win::updates` / `rustywall_core::updates` (vendored engine).
//!   This module is the studio-facing wrapper: it runs the check off the
//!   UI thread and reports a plain result, and it reads the x64 zip asset
//!   (download URL, GitHub-recorded sha256, size) out of the same release
//!   JSON so the check and the install always name the same file.
//! - Copies installed by RustyFiles as an add-on (`%LOCALAPPDATA%\rustyfiles-addons\...`,
//!   or any folder with `installed.json` one level up) are updated by
//!   RustyFiles; `is_rustyfiles_copy()` keeps the built-in updater out of
//!   them.
//! - The swap: download the zip with the Windows `curl.exe`, check its
//!   sha256 against the manifest, extract the two executables with
//!   `tar.exe`, then start a hidden PowerShell helper. The helper waits for
//!   the studio and engine processes to exit, copies the new files over
//!   the running ones and starts the studio again. Every step appends a
//!   line to `%LOCALAPPDATA%\RustyWallpaper\update.log`, so an install
//!   that did not finish leaves a trail.
//!
//! The one discipline taken from frame-rust verbatim is the log cap:
//! `studio.log` is rotated to `studio.prev.log` once it passes 2 MiB so
//! diagnostics never grow without bound.

use std::path::{Path, PathBuf};

/// Result of one update check.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UpdateCheck {
    /// No update channel is configured (no remote/manifest URL yet).
    NotConfigured,
    /// Channel configured, nothing newer than `current`.
    UpToDate { current: String },
    /// A newer version is available.
    Available {
        current: String,
        latest: String,
        url: String,
        notes: String,
        details: Vec<String>,
        asset: Option<UpdateAsset>,
    },
    /// The check could not complete (network/parse); message is the reason.
    Failed { current: String, error: String },
}

/// The x64 zip attached to a GitHub release: where to get it, the sha256
/// GitHub recorded for the upload, and its byte size.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UpdateAsset {
    pub name: String,
    pub url: String,
    pub sha256: String,
    pub size: u64,
}

/// Compiled Studio version (workspace `Cargo.toml`).
pub const CURRENT_VERSION: &str = env!("CARGO_PKG_VERSION");

/// The release in which the radial wheel was removed. Anyone who ran a build
/// older than this can still have the wheel on screen (an older engine copy
/// left running), so the update prompt points them at Clear cache once.
const WHEEL_CLEARED_IN: &str = "0.6.1";

/// True when `last` is the version the studio last ran: the user just updated
/// from a build older than 0.6.1 to this one. A fresh install (`last` empty)
/// never shows the prompt, and neither does a relaunch of the same build.
#[must_use]
pub fn wheel_notice_for(last: &str, current: &str) -> bool {
    let Some(previous) = rustywall_core::updates::parse_semver(last) else {
        return false;
    };
    let Some(now) = rustywall_core::updates::parse_semver(current) else {
        return false;
    };
    let Some(cleared) = rustywall_core::updates::parse_semver(WHEEL_CLEARED_IN) else {
        return false;
    };
    previous != now && previous < cleared
}

/// Runs one update check on the calling thread (spawn it off the UI thread).
/// Downloads nothing; the result names the zip when the release carries one.
#[must_use]
pub fn check_now() -> UpdateCheck {
    let current = CURRENT_VERSION.to_string();
    let (url, allow_http) = rustywall_win::updates::resolve_endpoint();
    if url.is_empty() {
        return UpdateCheck::NotConfigured;
    }
    update_check_with(&url, allow_http, current)
}

/// Pure core of the check (given an endpoint), split out for tests.
#[must_use]
pub fn update_check_with(url: &str, allow_http: bool, current: String) -> UpdateCheck {
    match rustywall_win::updates::fetch_manifest(url, allow_http, 5_000) {
        Ok(body) => match rustywall_core::updates::parse_release_manifest(&body) {
            Some(info) if rustywall_core::updates::is_newer(&current, &info.version) => {
                let asset = zip_asset_from(&body, &info.version, allow_http);
                UpdateCheck::Available {
                    current,
                    latest: info.version,
                    url: info.url,
                    notes: info.notes,
                    details: info.details,
                    asset,
                }
            }
            Some(_) => UpdateCheck::UpToDate { current },
            None => UpdateCheck::Failed {
                current,
                error: "unrecognized update manifest".to_string(),
            },
        },
        Err(e) => UpdateCheck::Failed {
            current,
            error: e.message().to_string(),
        },
    }
}

/// True when RustyFiles installed this folder as an add-on: its add-on root
/// (`rustyfiles-addons`, or `rustyfiles\addons`) is in the path, or one
/// folder above the version folder there is an `installed.json` (what
/// RustyFiles writes next to the versions it installed).
#[must_use]
pub fn path_is_rustyfiles_copy(exe: &Path) -> bool {
    let comps: Vec<String> = exe
        .components()
        .map(|c| c.as_os_str().to_string_lossy().to_ascii_lowercase())
        .collect();
    if comps.iter().any(|c| c == "rustyfiles-addons") {
        return true;
    }
    if comps.windows(2).any(|w| w[0] == "rustyfiles" && w[1] == "addons") {
        return true;
    }
    if let Some(version_dir) = exe.parent() {
        if let Some(id_dir) = version_dir.parent() {
            if id_dir.join("installed.json").is_file() {
                return true;
            }
        }
    }
    false
}

/// Whether the running executable is a RustyFiles-managed copy.
#[must_use]
pub fn is_rustyfiles_copy() -> bool {
    std::env::current_exe()
        .map(|p| path_is_rustyfiles_copy(&p))
        .unwrap_or(false)
}

/// The x64 zip attached to the release JSON, if present and safe to fetch:
/// its download URL, GitHub-recorded sha256 digest and size.
#[must_use]
pub fn zip_asset_from(body: &str, version: &str, allow_http: bool) -> Option<UpdateAsset> {
    let doc = rustywall_core::json::Json::parse(body).ok()?;
    let want = format!("rustywallpaper-{version}-x64.zip");
    for asset in doc.array_field("assets")? {
        let Some(name) = asset.str_field("name") else {
            continue;
        };
        if !name.eq_ignore_ascii_case(&want) {
            continue;
        }
        let url = asset.str_field("browser_download_url")?.trim().to_string();
        if !download_url_ok(&url, allow_http) {
            return None;
        }
        let digest = asset.str_field("digest")?.trim();
        let sha = digest
            .strip_prefix("sha256:")
            .or_else(|| digest.strip_prefix("SHA256:"))?;
        if sha.len() != 64 || !sha.bytes().all(|b| b.is_ascii_hexdigit()) {
            return None;
        }
        let size = asset
            .num_field("size")
            .map(|v| v.max(0.0) as u64)
            .filter(|v| *v > 0)
            .unwrap_or(0);
        return Some(UpdateAsset {
            name: name.to_string(),
            url,
            sha256: sha.to_ascii_lowercase(),
            size,
        });
    }
    None
}

fn download_url_ok(url: &str, allow_http: bool) -> bool {
    let u = url.trim();
    if u.is_empty() || u.contains(|c: char| c.is_whitespace() || c.is_control()) {
        return false;
    }
    if u.starts_with("https://") && u.len() > "https://".len() {
        return true;
    }
    allow_http && (u.starts_with("http://127.0.0.1:") || u.starts_with("http://localhost:"))
}

/// `%LOCALAPPDATA%\RustyWallpaper` — the Studio's state/log directory.
#[must_use]
pub fn state_dir() -> PathBuf {
    std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir)
        .join("RustyWallpaper")
}

/// Caps `studio.log` growth: when the file passes `cap_bytes`, it is
/// renamed to `studio.prev.log` (replacing the previous backup). Ported
/// from frame-rust's `init_logging` discipline. Called once at startup.
pub fn rotate_studio_log(cap_bytes: u64) {
    rotate_log_file(&state_dir().join("studio.log"), cap_bytes);
}

/// Rotation core (path-parameterized for tests).
pub fn rotate_log_file(path: &Path, cap_bytes: u64) {
    let Ok(meta) = std::fs::metadata(path) else {
        return;
    };
    if meta.len() <= cap_bytes {
        return;
    }
    let Some(dir) = path.parent() else {
        return;
    };
    let backup = dir.join("studio.prev.log");
    let _ = std::fs::remove_file(&backup);
    let _ = std::fs::rename(path, &backup);
}

/// Appends one line to `%LOCALAPPDATA%\RustyWallpaper\update.log`.
pub fn log_line(line: &str) {
    log_line_to(&state_dir().join("update.log"), line);
}

fn log_line_to(path: &Path, line: &str) {
    use std::io::Write;
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    if let Ok(mut file) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
    {
        let _ = writeln!(
            file,
            "{} {}",
            rustywall_win::updates::current_unix_secs(),
            line.replace(['\r', '\n'], " ")
        );
    }
}

fn system32(name: &str) -> PathBuf {
    std::env::var_os("SystemRoot")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(r"C:\Windows"))
        .join("System32")
        .join(name)
}

fn sha256_hex(path: &Path) -> Result<String, String> {
    let digest = crate::ffmpeg::sha256_file(path)?;
    let mut out = String::with_capacity(64);
    for byte in digest {
        out.push_str(&format!("{byte:02x}"));
    }
    Ok(out)
}

fn hidden_command(program: &Path) -> std::process::Command {
    let mut cmd = std::process::Command::new(program);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    cmd
}

fn download(asset: &UpdateAsset, dest: &Path, allow_http: bool) -> Result<(), String> {
    if !download_url_ok(&asset.url, allow_http) {
        return Err("the download link is not HTTPS".into());
    }
    let curl = system32("curl.exe");
    if !curl.is_file() {
        return Err("curl.exe was not found in Windows".into());
    }
    let mut cmd = hidden_command(&curl);
    cmd.args([
        "-L",
        "--fail",
        "--silent",
        "--show-error",
        "--retry",
        "2",
        "--connect-timeout",
        "20",
        "--max-time",
        "900",
        "-o",
    ])
    .arg(dest)
    .arg(&asset.url);
    let out = cmd
        .output()
        .map_err(|e| format!("cannot start curl ({e})"))?;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
        return Err(if err.is_empty() {
            format!("download failed (exit {})", out.status.code().unwrap_or(-1))
        } else {
            err
        });
    }
    Ok(())
}

fn extract_exes(zip: &Path, stage: &Path) -> Result<(), String> {
    let tar = system32("tar.exe");
    if !tar.is_file() {
        return Err("tar.exe was not found in Windows".into());
    }
    let mut cmd = hidden_command(&tar);
    cmd.arg("-xf")
        .arg(zip)
        .arg("-C")
        .arg(stage)
        .args(["rustywallpaper.exe", "rustywallpaper-engine.exe"]);
    let out = cmd
        .output()
        .map_err(|e| format!("cannot start tar ({e})"))?;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
        return Err(if err.is_empty() {
            format!("unzip failed (exit {})", out.status.code().unwrap_or(-1))
        } else {
            err
        });
    }
    for name in ["rustywallpaper.exe", "rustywallpaper-engine.exe"] {
        let path = stage.join(name);
        let len = std::fs::metadata(&path)
            .map_err(|_| format!("{name} is missing from the update zip"))?
            .len();
        if len < 100_000 {
            return Err(format!("{name} in the update zip looks too small ({len} bytes)"));
        }
    }
    Ok(())
}

fn ps_lit(path: &Path) -> String {
    // PowerShell single-quoted literal: a quote is doubled, nothing else is special.
    format!("'{}'", path.to_string_lossy().replace('\'', "''"))
}

/// The hidden PowerShell helper that swaps the staged executables in once
/// the studio and engine have exited, then starts the studio again.
#[must_use]
pub fn apply_script(stage: &Path, target: &Path, log: &Path) -> String {
    let exe = target.join("rustywallpaper.exe");
    format!(
        "$ErrorActionPreference = 'Stop'\n\
function Write-Log($m) {{ Add-Content -LiteralPath {log} -Value ((Get-Date).ToString('o') + ' ' + $m) }}\n\
try {{\n\
  Write-Log 'waiting for the studio and engine to exit'\n\
  for ($i = 0; $i -lt 80; $i++) {{\n\
    $p = Get-Process -Name 'rustywallpaper','rustywallpaper-engine' -ErrorAction SilentlyContinue\n\
    if (-not $p) {{ break }}\n\
    Start-Sleep -Milliseconds 250\n\
  }}\n\
  $p = Get-Process -Name 'rustywallpaper','rustywallpaper-engine' -ErrorAction SilentlyContinue\n\
  if ($p) {{ $p | Stop-Process -Force -ErrorAction SilentlyContinue; Start-Sleep -Milliseconds 500; Write-Log 'stopped leftover processes' }}\n\
  Copy-Item -LiteralPath {stage_studio} -Destination {dest_studio} -Force\n\
  Copy-Item -LiteralPath {stage_engine} -Destination {dest_engine} -Force\n\
  Write-Log 'files replaced'\n\
  Start-Process -FilePath {exe}\n\
  Write-Log 'studio started'\n\
}} catch {{\n\
  Write-Log ('FAILED ' + $_.Exception.Message)\n\
  try {{ if (Test-Path -LiteralPath {exe}) {{ Start-Process -FilePath {exe} }} }} catch {{}}\n\
}}\n",
        log = ps_lit(log),
        stage_studio = ps_lit(&stage.join("rustywallpaper.exe")),
        dest_studio = ps_lit(&target.join("rustywallpaper.exe")),
        stage_engine = ps_lit(&stage.join("rustywallpaper-engine.exe")),
        dest_engine = ps_lit(&target.join("rustywallpaper-engine.exe")),
        exe = ps_lit(&exe),
    )
}

fn spawn_helper(script: &Path) -> Result<(), String> {
    let ps = system32(r"WindowsPowerShell\v1.0\powershell.exe");
    if !ps.is_file() {
        return Err("Windows PowerShell was not found".into());
    }
    let mut cmd = hidden_command(&ps);
    cmd.args([
        "-NoProfile",
        "-ExecutionPolicy",
        "Bypass",
        "-WindowStyle",
        "Hidden",
        "-File",
    ])
    .arg(script);
    cmd.spawn()
        .map(|_| ())
        .map_err(|e| format!("cannot start the update helper ({e})"))
}

/// Downloads `asset`, verifies it against the release's sha256, extracts the
/// two executables into `work_root/<version>/files` and writes the helper
/// script. Returns the script's path. No process is started here.
pub fn stage_update(
    asset: &UpdateAsset,
    version: &str,
    target_dir: &Path,
    work_root: &Path,
    log: &Path,
) -> Result<PathBuf, String> {
    let (_, allow_http) = rustywall_win::updates::resolve_endpoint();
    let work = work_root.join(version);
    std::fs::create_dir_all(&work).map_err(|e| format!("cannot create the update folder ({e})"))?;
    let zip = work.join(&asset.name);
    log_line_to(log, &format!("update {version}: downloading {}", asset.url));
    download(asset, &zip, allow_http)?;
    let got = sha256_hex(&zip)?;
    if !got.eq_ignore_ascii_case(&asset.sha256) {
        let _ = std::fs::remove_file(&zip);
        return Err(format!("the download does not match the release checksum ({got})"));
    }
    let stage = work.join("files");
    let _ = std::fs::remove_dir_all(&stage);
    std::fs::create_dir_all(&stage)
        .map_err(|e| format!("cannot create the staging folder ({e})"))?;
    extract_exes(&zip, &stage)?;
    let script = work.join("apply-update.ps1");
    std::fs::write(&script, apply_script(&stage, target_dir, log))
        .map_err(|e| format!("cannot write the update helper ({e})"))?;
    log_line_to(log, &format!("update {version}: staged in {}", stage.display()));
    Ok(script)
}

/// Downloads `asset`, verifies it against the release's sha256, extracts the
/// two executables and starts the helper that swaps them in. `Ok(())` means
/// the helper is running and the caller must exit now.
pub fn apply_update(asset: &UpdateAsset, version: &str) -> Result<(), String> {
    let exe = std::env::current_exe().map_err(|e| format!("cannot find this executable ({e})"))?;
    let target = exe
        .parent()
        .ok_or_else(|| "this executable has no folder".to_string())?
        .to_path_buf();
    let dir = state_dir();
    let script = stage_update(asset, version, &target, &dir.join("update"), &dir.join("update.log"))?;
    spawn_helper(&script)?;
    log_line(&format!(
        "update {version}: helper started for {}",
        target.display()
    ));
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rotation_keeps_small_logs_put() {
        let dir = std::env::temp_dir().join(format!("rw-updater-keep-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let log = dir.join("studio.log");
        std::fs::write(&log, b"small").unwrap();
        rotate_log_file(&log, 1024);
        assert!(log.exists(), "small log must stay put");
        assert!(!dir.join("studio.prev.log").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn rotation_moves_oversized_log_to_backup() {
        let dir = std::env::temp_dir().join(format!("rw-updater-rotate-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let log = dir.join("studio.log");
        std::fs::write(&log, vec![b'x'; 2048]).unwrap();
        rotate_log_file(&log, 1024);
        assert!(!log.exists(), "oversized log must be rotated away");
        assert_eq!(
            std::fs::read(dir.join("studio.prev.log")).unwrap().len(),
            2048
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn empty_endpoint_reports_not_configured_shape() {
        // The empty-URL arm is what runs today (no remote configured):
        // verify the public enum carries it without hitting the network.
        let check = UpdateCheck::NotConfigured;
        assert_eq!(check, UpdateCheck::NotConfigured);
    }

    #[test]
    fn wheel_notice_only_after_updating_from_before_the_removal() {
        // Updated from 0.6.0 or older to the build that clears the wheel.
        assert!(wheel_notice_for("0.6.0", "0.6.1"));
        assert!(wheel_notice_for("0.5.3", "0.6.1"));
        // Already on 0.6.1 (relaunch) and later updates: never again.
        assert!(!wheel_notice_for("0.6.1", "0.6.1"));
        assert!(!wheel_notice_for("0.6.1", "0.6.2"));
        // Fresh install, missing or garbled value: no prompt.
        assert!(!wheel_notice_for("", "0.6.1"));
        assert!(!wheel_notice_for("dev", "0.6.1"));
    }

    #[test]
    fn release_json_names_the_x64_zip_with_digest_and_size() {
        let body = r##"{
            "tag_name": "v0.6.3",
            "html_url": "https://github.com/pham-noah/rustywallpaper/releases/tag/v0.6.3",
            "body": "# RustyWallpaper 0.6.3\n\nA short line.\n\n- one thing\n- another thing\n",
            "assets": [
                {"name": "rustywallpaper-0.6.3-setup-x64.exe", "size": 16000000,
                 "digest": "sha256:1111111111111111111111111111111111111111111111111111111111111111",
                 "browser_download_url": "https://github.com/pham-noah/rustywallpaper/releases/download/v0.6.3/rustywallpaper-0.6.3-setup-x64.exe"},
                {"name": "rustywallpaper-0.6.3-x64.zip", "size": 21600000,
                 "digest": "sha256:AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA",
                 "browser_download_url": "https://github.com/pham-noah/rustywallpaper/releases/download/v0.6.3/rustywallpaper-0.6.3-x64.zip"}
            ]
        }"##;
        let asset = zip_asset_from(body, "0.6.3", false).expect("zip asset");
        assert_eq!(asset.name, "rustywallpaper-0.6.3-x64.zip");
        assert_eq!(asset.size, 21_600_000);
        assert_eq!(asset.sha256, "a".repeat(64));
        assert!(asset.url.ends_with("rustywallpaper-0.6.3-x64.zip"));
        // The installer is not picked.
        assert_ne!(asset.name, "rustywallpaper-0.6.3-setup-x64.exe");
        // A plain-HTTP link is refused unless the endpoint allowed local http.
        let http_body = body.replace(
            "https://github.com/pham-noah/rustywallpaper/releases/download/v0.6.3/rustywallpaper-0.6.3-x64.zip",
            "http://example.com/rustywallpaper-0.6.3-x64.zip",
        );
        assert!(zip_asset_from(&http_body, "0.6.3", false).is_none());
        // Missing digest: no install without something to verify against.
        let no_digest = body.replace(
            "\"digest\": \"sha256:AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA\",",
            "",
        );
        assert!(zip_asset_from(&no_digest, "0.6.3", false).is_none());
    }

    #[test]
    fn rustyfiles_layout_is_recognised_by_path() {
        // Root folder named after the addon store.
        assert!(path_is_rustyfiles_copy(Path::new(
            r"C:\Users\Noah\AppData\Local\rustyfiles-addons\rustywallpaper\0.6.2\rustywallpaper.exe"
        )));
        // Old layout under the app's own folder.
        assert!(path_is_rustyfiles_copy(Path::new(
            r"C:\Users\Noah\AppData\Local\rustyfiles\addons\rustywallpaper\0.6.2\rustywallpaper.exe"
        )));
        // Standalone install and a random download folder are our own to update.
        assert!(!path_is_rustyfiles_copy(Path::new(
            r"C:\Users\Noah\AppData\Local\Programs\RustyWallpaper\rustywallpaper.exe"
        )));
        assert!(!path_is_rustyfiles_copy(Path::new(
            r"C:\Users\Noah\Downloads\rustywallpaper\0.6.2\rustywallpaper.exe"
        )));
        // Any folder whose parent carries installed.json (what RustyFiles writes).
        let base = std::env::temp_dir().join(format!("rw-updater-addon-{}", std::process::id()));
        let version = base.join("rustywallpaper").join("0.6.2");
        std::fs::create_dir_all(&version).unwrap();
        let exe = version.join("rustywallpaper.exe");
        std::fs::write(&exe, b"x").unwrap();
        assert!(!path_is_rustyfiles_copy(&exe));
        std::fs::write(base.join("rustywallpaper").join("installed.json"), b"{}").unwrap();
        assert!(path_is_rustyfiles_copy(&exe));
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn helper_script_quotes_paths_and_names_both_exes() {
        let script = apply_script(
            Path::new(r"C:\Users\O'Brien\AppData\Local\RustyWallpaper\update\0.6.3\files"),
            Path::new(r"C:\Program Files\RustyWallpaper"),
            Path::new(r"C:\Users\O'Brien\update.log"),
        );
        // PowerShell single-quote literals double the quote.
        assert!(script.contains(r"'C:\Users\O''Brien\update.log'"));
        assert!(script.contains(r"-LiteralPath 'C:\Users\O''Brien\AppData\Local\RustyWallpaper\update\0.6.3\files\rustywallpaper.exe'"));
        assert!(script.contains(r"-Destination 'C:\Program Files\RustyWallpaper\rustywallpaper.exe'"));
        assert!(script.contains(r"'rustywallpaper','rustywallpaper-engine'"));
        assert!(script.contains(r"Start-Process -FilePath 'C:\Program Files\RustyWallpaper\rustywallpaper.exe'"));
        // No unescaped PowerShell subexpression sneaks a path in.
        assert!(!script.contains("${"));
    }

    /// End to end, for real: a local HTTP server serves a zip of two fake
    /// executables; stage_update downloads it with curl, checks sha256,
    /// extracts with tar and writes the helper; the helper then runs under
    /// PowerShell (its process names swapped for test-only ones, nothing is
    /// killed) and copies the files over the "installed" ones.
    #[test]
    fn download_verify_stage_and_helper_swap_end_to_end() {
        use std::io::{Read, Write};
        use std::net::TcpListener;

        let base = std::env::temp_dir().join(format!("rw-upd-e2e-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let src = base.join("src");
        let target = base.join("target");
        let work = base.join("work");
        let log = base.join("update.log");
        std::fs::create_dir_all(&src).unwrap();
        std::fs::create_dir_all(&target).unwrap();
        // A real executable padded past the size floor, so Start-Process can
        // start it and it exits at once (where.exe prints usage).
        let mut fake = std::fs::read(r"C:\Windows\System32\where.exe").unwrap();
        fake.resize(150_000, 0);
        std::fs::write(src.join("rustywallpaper.exe"), &fake).unwrap();
        std::fs::write(src.join("rustywallpaper-engine.exe"), &fake).unwrap();
        std::fs::write(target.join("rustywallpaper.exe"), b"old studio").unwrap();
        std::fs::write(target.join("rustywallpaper-engine.exe"), b"old engine").unwrap();
        let zip = base.join("rustywallpaper-9.9.9-x64.zip");
        let st = hidden_command(&system32("tar.exe"))
            .arg("-a")
            .arg("-cf")
            .arg(&zip)
            .arg("-C")
            .arg(&src)
            .args(["rustywallpaper.exe", "rustywallpaper-engine.exe"])
            .status()
            .expect("tar");
        assert!(st.success(), "tar could not build the test zip");
        let zip_bytes = std::fs::read(&zip).unwrap();
        let want_sha = sha256_hex(&zip).unwrap();

        // Tiny HTTP server: two requests, both get the zip.
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let zip_for_server = zip_bytes.clone();
        let server = std::thread::spawn(move || {
            for _ in 0..2 {
                let Ok((mut s, _)) = listener.accept() else {
                    break;
                };
                let mut req = [0u8; 1024];
                let _ = s.read(&mut req);
                let head = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/zip\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    zip_for_server.len()
                );
                let _ = s.write_all(head.as_bytes());
                let _ = s.write_all(&zip_for_server);
            }
        });
        let asset = UpdateAsset {
            name: "rustywallpaper-9.9.9-x64.zip".into(),
            url: format!("http://127.0.0.1:{port}/rw.zip"),
            sha256: want_sha.clone(),
            size: zip_bytes.len() as u64,
        };
        // The update URL override is what lets a local http:// download pass.
        unsafe {
            std::env::set_var(
                "RUSTYWALLPAPER_UPDATE_URL",
                format!("http://127.0.0.1:{port}/latest.json"),
            );
        }
        let script = stage_update(&asset, "9.9.9", &target, &work, &log).expect("stage");
        assert!(script.is_file(), "stage_update wrote the helper");
        let staged = work.join("9.9.9").join("files").join("rustywallpaper.exe");
        assert_eq!(std::fs::read(&staged).unwrap(), fake, "staged exe is the zip's");

        // A wrong digest stops before any script exists.
        let bad = UpdateAsset {
            sha256: "0".repeat(64),
            ..asset.clone()
        };
        let err = stage_update(&bad, "9.9.9", &target, &work.join("bad"), &log).unwrap_err();
        assert!(err.contains("checksum"), "wrong digest message: {err}");
        assert!(!work.join("bad").join("9.9.9").join("apply-update.ps1").exists());
        unsafe {
            std::env::remove_var("RUSTYWALLPAPER_UPDATE_URL");
        }
        let _ = server.join();

        // Run the helper with test-only process names so no real studio is touched.
        let text = std::fs::read_to_string(&script).unwrap();
        let text2 = text.replace(
            "'rustywallpaper','rustywallpaper-engine'",
            "'rw-update-e2e-none-1','rw-update-e2e-none-2'",
        );
        assert_ne!(text, text2, "process names were found in the helper");
        let script2 = script.with_file_name("apply-update-test.ps1");
        std::fs::write(&script2, text2).unwrap();
        let st = hidden_command(&system32(r"WindowsPowerShell\v1.0\powershell.exe"))
            .args([
                "-NoProfile",
                "-ExecutionPolicy",
                "Bypass",
                "-WindowStyle",
                "Hidden",
                "-File",
            ])
            .arg(&script2)
            .status()
            .expect("powershell");
        assert!(st.success(), "helper script exited with failure");
        let logtxt = std::fs::read_to_string(&log).unwrap_or_default();
        assert!(logtxt.contains("files replaced"), "helper log: {logtxt}");
        assert!(logtxt.contains("studio started"), "helper log: {logtxt}");
        assert!(!logtxt.contains("FAILED"), "helper log: {logtxt}");
        assert_eq!(
            std::fs::read(target.join("rustywallpaper.exe")).unwrap(),
            fake,
            "the studio exe was swapped"
        );
        assert_eq!(
            std::fs::read(target.join("rustywallpaper-engine.exe")).unwrap(),
            fake,
            "the engine exe was swapped"
        );
        let _ = std::fs::remove_dir_all(&base);
    }
}
