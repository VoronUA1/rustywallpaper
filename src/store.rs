//! Built-in Store: searches free wallpaper catalogues without an API key.
//!
//! NASA Images, Wikimedia Commons and Openverse publish openly reusable
//! media; every search runs those sources and their previews in parallel.
//! Each result carries its author, licence and source page; installing one
//! puts the file in the library and writes a `.store.json` credit sidecar
//! beside it. Sucrose Store items were checked and left out: their metadata
//! has no licence and most point at MoeWalls/DesktopHut downloads.

use crate::state;
use serde::Serialize;
use serde_json::Value;
use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Mutex;

const USER_AGENT: &str = concat!(
    "RustyWallpaper/",
    env!("CARGO_PKG_VERSION"),
    " (store; https://github.com/pham-noah/rustywallpaper)"
);

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Source {
    Nasa,
    Commons,
    Openverse,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum SourceChoice {
    All,
    Nasa,
    Commons,
    Openverse,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum MediaFilter {
    All,
    Image,
    Video,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind {
    Image,
    Video,
}

#[derive(Clone, Debug)]
pub struct Item {
    pub id: String,
    pub source: Source,
    pub kind: Kind,
    pub title: String,
    pub author: String,
    pub license: String,
    pub description: String,
    pub source_url: String,
    pub preview_path: PathBuf,
    pub download_url: Option<String>,
    nasa_id: Option<String>,
    ext: String,
    pub width: u32,
    pub height: u32,
    preview_url: Option<String>,
}

impl Item {
    pub fn source_name(&self) -> &'static str {
        match self.source {
            Source::Nasa => "NASA",
            Source::Commons => "Wikimedia Commons",
            Source::Openverse => "Openverse",
        }
    }
}

fn curl_exe() -> PathBuf {
    let sys = std::env::var_os("SystemRoot")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(r"C:\Windows"))
        .join("System32");
    sys.join("curl.exe")
}

fn tail_line(text: &str) -> String {
    text.lines()
        .rev()
        .map(str::trim)
        .find(|l| !l.is_empty())
        .unwrap_or("")
        .chars()
        .take(180)
        .collect()
}

/// Curl is a console program; spawning it from the GUI must not create a
/// console window for every search or install.
fn hide_console(cmd: &mut Command) {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000);
    }
}

fn fetch_text(url: &str, max_time_secs: u32) -> Result<String, String> {
    let curl = curl_exe();
    if !curl.is_file() {
        return Err("curl.exe was not found in Windows".into());
    }
    let mut cmd = Command::new(&curl);
    cmd.args([
        "-sL",
        "--proto",
        "=https,http",
        "--proto-redir",
        "=https,http",
        "--max-filesize",
        "16777216",
        "--fail",
        "--show-error",
        "--retry",
        "1",
        "--retry-delay",
        "1",
        "--max-time",
        &max_time_secs.to_string(),
        "-A",
        USER_AGENT,
    ]);
    cmd.arg(safe_url(url));
    hide_console(&mut cmd);
    let out = cmd
        .output()
        .map_err(|e| format!("cannot start curl ({e})"))?;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr);
        let line = tail_line(&err);
        return Err(if line.is_empty() {
            format!("request failed (exit {})", out.status.code().unwrap_or(-1))
        } else {
            line
        });
    }
    if out.stdout.len() > 16 * 1024 * 1024 {
        return Err("catalogue answer is too large".into());
    }
    String::from_utf8(out.stdout).map_err(|_| "catalogue answer is not text".into())
}

fn fetch_binary(url: &str, dest: &Path, max_time_secs: u32) -> Result<(), String> {
    if let Some(parent) = dest.parent() {
        std::fs::create_dir_all(parent).map_err(|e| format!("cannot make download folder ({e})"))?;
    }
    let _ = std::fs::remove_file(dest);
    let curl = curl_exe();
    if !curl.is_file() {
        return Err("curl.exe was not found in Windows".into());
    }
    let mut cmd = Command::new(&curl);
    cmd.args([
        "-sL",
        "--proto",
        "=https,http",
        "--proto-redir",
        "=https,http",
        "--fail",
        "--show-error",
        "--retry",
        "1",
        "--retry-delay",
        "1",
        "--max-time",
        &max_time_secs.to_string(),
        "-A",
        USER_AGENT,
        "-o",
    ])
    .arg(dest)
    .arg(safe_url(url));
    hide_console(&mut cmd);
    let out = cmd
        .output()
        .map_err(|e| format!("cannot start curl ({e})"))?;
    if !out.status.success() {
        let _ = std::fs::remove_file(dest);
        let err = String::from_utf8_lossy(&out.stderr);
        let line = tail_line(&err);
        return Err(if line.is_empty() {
            format!("download failed (exit {})", out.status.code().unwrap_or(-1))
        } else {
            line
        });
    }
    if dest.metadata().map(|m| m.len()).unwrap_or(0) == 0 {
        let _ = std::fs::remove_file(dest);
        return Err("download was empty".into());
    }
    Ok(())
}

/// Curl rejects spaces and raw non-ASCII in a URL (NASA asset paths contain
/// spaces). Encode just those bytes; keep existing escapes and delimiters.
fn safe_url(url: &str) -> String {
    let mut out = String::with_capacity(url.len() + 16);
    for b in url.bytes() {
        match b {
            b' ' | b'"' | b'<' | b'>' | b'\\' | b'^' | b'`' | b'{' | b'}' | b'|' => {
                out.push_str(&format!("%{b:02X}"));
            }
            0x00..=0x1f | 0x7f..=0xff => out.push_str(&format!("%{b:02X}")),
            _ => out.push(b as char),
        }
    }
    out
}

/// Downloads every result preview on a small worker pool so a slow image
/// host holds up only its own card, not the whole search.
fn fill_previews(items: &mut [Item]) {
    let jobs: Vec<(usize, String)> = items
        .iter_mut()
        .enumerate()
        .filter_map(|(i, item)| item.preview_url.take().map(|url| (i, url)))
        .collect();
    if jobs.is_empty() {
        return;
    }
    let next = AtomicUsize::new(0);
    let workers = jobs.len().min(6);
    let done: Mutex<Vec<(usize, PathBuf)>> = Mutex::new(Vec::with_capacity(jobs.len()));
    std::thread::scope(|scope| {
        for _ in 0..workers {
            scope.spawn(|| loop {
                let i = next.fetch_add(1, Ordering::Relaxed);
                if i >= jobs.len() {
                    break;
                }
                let (idx, url) = &jobs[i];
                if let Ok(path) = preview_file(url) {
                    if let Ok(mut list) = done.lock() {
                        list.push((*idx, path));
                    }
                }
            });
        }
    });
    if let Ok(list) = done.into_inner() {
        for (idx, path) in list {
            if let Some(item) = items.get_mut(idx) {
                item.preview_path = path;
            }
        }
    }
}

fn url_encode(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for b in text.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(b as char);
            }
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

fn url_ext(url: &str) -> String {
    let clean = url.split(['?', '#']).next().unwrap_or(url);
    clean
        .rsplit('/')
        .next()
        .and_then(|name| name.rsplit_once('.').map(|(_, ext)| ext.to_ascii_lowercase()))
        .filter(|ext| !ext.is_empty() && ext.len() <= 5 && ext.chars().all(|c| c.is_ascii_alphanumeric()))
        .unwrap_or_else(|| "jpg".into())
}

fn strip_html(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut in_tag = false;
    for ch in raw.chars() {
        match ch {
            '<' => in_tag = true,
            '>' => in_tag = false,
            _ if !in_tag => out.push(ch),
            _ => {}
        }
    }
    let out = out
        .replace("&amp;", "&")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&apos;", "'")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&nbsp;", " ");
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn short(text: &str, limit: usize) -> String {
    if text.chars().count() <= limit {
        return text.trim().to_string();
    }
    let mut out: String = text.chars().take(limit).collect();
    out.push('…');
    out.trim().to_string()
}

/// Tag-stripped, whitespace-collapsed text for another page's card copy
/// (the Workshop browser reuses the card layout).
pub fn plain_text(raw: &str) -> String {
    short(&strip_html(raw), 220)
}

fn hash_text(text: &str) -> u64 {
    let mut h = DefaultHasher::new();
    text.hash(&mut h);
    h.finish()
}

fn preview_file(url: &str) -> Result<PathBuf, String> {
    let dir = state::dir().join("store").join("thumbs");
    std::fs::create_dir_all(&dir).map_err(|e| format!("cannot make the preview folder ({e})"))?;
    let ext = url_ext(url);
    let ext = if matches!(ext.as_str(), "jpg" | "jpeg" | "png" | "webp" | "gif") {
        ext
    } else {
        "jpg".into()
    };
    let path = dir.join(format!("{:016x}.{ext}", hash_text(url)));
    if path.metadata().map(|m| m.len()).unwrap_or(0) > 0 {
        return Ok(path);
    }
    fetch_binary(url, &path, 25)?;
    Ok(path)
}

/// Search every selected source in parallel. A source that errors does not
/// hide the others; the error only surfaces when every source failed or was
/// empty.
pub fn search(choice: SourceChoice, filter: MediaFilter, query: &str) -> Result<Vec<Item>, String> {
    let query = query.trim();
    let query = if query.is_empty() { "space" } else { query };
    let sources: Vec<Source> = match choice {
        SourceChoice::All => vec![Source::Nasa, Source::Commons, Source::Openverse],
        SourceChoice::Nasa => vec![Source::Nasa],
        SourceChoice::Commons => vec![Source::Commons],
        SourceChoice::Openverse => vec![Source::Openverse],
    };
    let outcomes: Vec<Result<Vec<Item>, String>> = std::thread::scope(|scope| {
        let handles: Vec<_> = sources
            .iter()
            .map(|source| {
                let source = *source;
                scope.spawn(move || match source {
                    Source::Nasa => nasa_search(query, filter),
                    Source::Commons => commons_search(query, filter),
                    Source::Openverse => openverse_search(query, filter),
                })
            })
            .collect();
        handles
            .into_iter()
            .map(|h| h.join().unwrap_or_else(|_| Err("source stopped".into())))
            .collect()
    });
    let mut out = Vec::new();
    let mut errors = Vec::new();
    for outcome in outcomes {
        match outcome {
            Ok(mut items) => out.append(&mut items),
            Err(e) => errors.push(e),
        }
    }
    fill_previews(&mut out);
    if out.is_empty() && !errors.is_empty() {
        Err(errors.join(" · "))
    } else {
        Ok(out)
    }
}

fn nasa_search(query: &str, filter: MediaFilter) -> Result<Vec<Item>, String> {
    let media = match filter {
        MediaFilter::All => "image,video",
        MediaFilter::Image => "image",
        MediaFilter::Video => "video",
    };
    let url = format!(
        "https://images-api.nasa.gov/search?media_type={media}&page_size=12&q={}",
        url_encode(query)
    );
    let text = fetch_text(&url, 20)?;
    let root: Value = serde_json::from_str(&text).map_err(|e| format!("bad NASA answer ({e})"))?;
    let raw_items = root["collection"]["items"].as_array().cloned().unwrap_or_default();
    let mut out = Vec::new();
    for raw in raw_items {
        let Some(data) = raw["data"].as_array().and_then(|a| a.first()) else { continue };
        let Some(nasa_id) = data["nasa_id"].as_str().filter(|s| !s.trim().is_empty()) else { continue };
        let media = data["media_type"].as_str().unwrap_or("image");
        let kind = if media == "video" { Kind::Video } else { Kind::Image };
        if filter == MediaFilter::Image && kind != Kind::Image { continue; }
        if filter == MediaFilter::Video && kind != Kind::Video { continue; }
        let links = raw["links"].as_array().cloned().unwrap_or_default();
        let Some(preview_url) = nasa_preview_url(&links) else { continue };
        let (download_url, ext) = if kind == Kind::Image {
            match nasa_image_download(&links) {
                Some((u, ext)) => (Some(u), ext),
                None => (None, "jpg".into()),
            }
        } else {
            (None, "mp4".into())
        };
        if kind == Kind::Image && download_url.is_none() {
            continue;
        }
        let title = data["title"]
            .as_str()
            .filter(|s| !s.trim().is_empty())
            .map(|s| short(&strip_html(s), 110))
            .unwrap_or_else(|| nasa_id.to_string());
        let author = ["photographer", "secondary_creator", "center"]
            .iter()
            .filter_map(|key| data[*key].as_str())
            .map(str::trim)
            .find(|s| !s.is_empty())
            .map(str::to_string)
            .unwrap_or_else(|| "NASA".into());
        let description = short(&strip_html(data["description"].as_str().unwrap_or("")), 260);
        let (width, height) = if kind == Kind::Image {
            nasa_image_dims(&links)
        } else {
            let p = nasa_link_dims(&links, &preview_url);
            p
        };
        out.push(Item {
            id: format!("nasa:{nasa_id}"),
            source: Source::Nasa,
            kind,
            title,
            author: short(&author, 110),
            license: "NASA media guidelines".into(),
            description,
            source_url: format!("https://images.nasa.gov/details/{}", url_encode(nasa_id)),
            preview_path: PathBuf::new(),
            download_url,
            nasa_id: (kind == Kind::Video).then(|| nasa_id.to_string()),
            ext,
            width,
            height,
            preview_url: Some(preview_url),
        });
    }
    Ok(out)
}

fn nasa_preview_url(links: &[Value]) -> Option<String> {
    let mut smallest: Option<(u32, String)> = None;
    let mut largest_small: Option<(u32, String)> = None;
    for link in links {
        let Some(href) = link["href"].as_str() else { continue };
        if link["rel"].as_str() == Some("preview") {
            return Some(href.to_string());
        }
        if link["render"].as_str() == Some("image") {
            let w = link["width"].as_u64().unwrap_or(0) as u32;
            if w >= 300 {
                if smallest.as_ref().map(|(best, _)| w < *best).unwrap_or(true) {
                    smallest = Some((w, href.to_string()));
                }
            } else if largest_small.as_ref().map(|(best, _)| w > *best).unwrap_or(true) {
                largest_small = Some((w, href.to_string()));
            }
        }
    }
    smallest.or(largest_small).map(|(_, u)| u)
}

fn nasa_link_dims(links: &[Value], href: &str) -> (u32, u32) {
    links
        .iter()
        .find(|l| l["href"].as_str() == Some(href))
        .and_then(|l| {
            Some((
                l["width"].as_u64()? as u32,
                l["height"].as_u64()? as u32,
            ))
        })
        .unwrap_or((0, 0))
}

fn nasa_image_download(links: &[Value]) -> Option<(String, String)> {
    let mut best_small: Option<(u32, String, String)> = None;
    let mut best_any: Option<(u32, String, String)> = None;
    for link in links {
        if link["render"].as_str() != Some("image") {
            continue;
        }
        let Some(href) = link["href"].as_str() else { continue };
        let lower = href.to_ascii_lowercase();
        if !(lower.ends_with(".jpg") || lower.ends_with(".jpeg") || lower.ends_with(".png")) {
            continue;
        }
        let w = link["width"].as_u64().unwrap_or(0) as u32;
        let ext = url_ext(href);
        if w <= 3840 && best_small.as_ref().map(|(bw, _, _)| w > *bw).unwrap_or(true) {
            best_small = Some((w, href.to_string(), ext.clone()));
        }
        if best_any.as_ref().map(|(bw, _, _)| w > *bw).unwrap_or(true) {
            best_any = Some((w, href.to_string(), ext));
        }
    }
    best_small.or(best_any).map(|(_, url, ext)| (url, ext))
}

fn nasa_image_dims(links: &[Value]) -> (u32, u32) {
    let mut best: Option<(u32, u32, u32)> = None;
    for link in links {
        let href = link["href"].as_str().unwrap_or("");
        let lower = href.to_ascii_lowercase();
        if link["render"].as_str() != Some("image")
            || !(lower.ends_with(".jpg") || lower.ends_with(".jpeg") || lower.ends_with(".png"))
        {
            continue;
        }
        let w = link["width"].as_u64().unwrap_or(0) as u32;
        let h = link["height"].as_u64().unwrap_or(0) as u32;
        if w == 0 || h == 0 {
            continue;
        }
        if w <= 3840 && best.map(|(bw, _, _)| w > bw).unwrap_or(true) {
            best = Some((w, h, w));
        }
    }
    best.map(|(w, h, _)| (w, h)).unwrap_or((0, 0))
}

fn commons_search(query: &str, filter: MediaFilter) -> Result<Vec<Item>, String> {
    let mut kinds: Vec<&str> = Vec::new();
    match filter {
        MediaFilter::All => {
            kinds.push("bitmap");
            kinds.push("video");
        }
        MediaFilter::Image => kinds.push("bitmap"),
        MediaFilter::Video => kinds.push("video"),
    }
    let limit = if filter == MediaFilter::All { 8 } else { 14 };
    // One generator search per media kind returns the file metadata with
    // the results, so a query costs at most two Wikimedia requests.
    let parts: Vec<Result<Vec<Value>, String>> = std::thread::scope(|scope| {
        let handles: Vec<_> = kinds
            .iter()
            .map(|ft| {
                let ft = *ft;
                scope.spawn(move || commons_kind_search(query, ft, limit))
            })
            .collect();
        handles
            .into_iter()
            .map(|h| h.join().unwrap_or_else(|_| Err("Commons search stopped".into())))
            .collect()
    });
    let mut pages: Vec<Value> = Vec::new();
    let mut errors: Vec<String> = Vec::new();
    for part in parts {
        match part {
            Ok(found) => pages.extend(found),
            Err(e) => errors.push(e),
        }
    }
    if pages.is_empty() {
        return if errors.is_empty() {
            Ok(Vec::new())
        } else {
            Err(errors.join(" · "))
        };
    }
    let mut out = Vec::new();
    for page in pages {
        let Some(info) = page["imageinfo"].as_array().and_then(|a| a.first()) else { continue };
        let mime = info["mime"].as_str().unwrap_or("");
        let (kind, ext) = match mime {
            "image/jpeg" => (Kind::Image, "jpg"),
            "image/png" => (Kind::Image, "png"),
            "image/gif" => (Kind::Image, "gif"),
            "image/webp" => (Kind::Image, "webp"),
            "video/webm" => (Kind::Video, "webm"),
            "video/mp4" => (Kind::Video, "mp4"),
            _ => continue,
        };
        if filter == MediaFilter::Image && kind != Kind::Image {
            continue;
        }
        if filter == MediaFilter::Video && kind != Kind::Video {
            continue;
        }
        let Some(download) = info["url"].as_str().filter(|s| !s.is_empty()) else { continue };
        let Some(preview_url) = info["thumburl"].as_str().filter(|s| !s.is_empty()) else { continue };
        let em = &info["extmetadata"];
        let meta = |key: &str| -> String {
            em[key]["value"]
                .as_str()
                .map(strip_html)
                .unwrap_or_default()
        };
        let page_title = page["title"].as_str().unwrap_or("");
        let raw_title = page_title.strip_prefix("File:").unwrap_or(page_title).replace('_', " ");
        let short_title = raw_title
            .rsplit_once('.')
            .map(|(stem, _)| stem.to_string())
            .unwrap_or(raw_title);
        let title = short(&short_title, 110);
        let author = meta("Artist");
        let author = if author.trim().is_empty() { meta("Credit") } else { author };
        let author = if author.trim().is_empty() {
            "Wikimedia Commons".into()
        } else {
            short(&author, 110)
        };
        let license = meta("LicenseShortName");
        let license = if license.trim().is_empty() { meta("UsageTerms") } else { license };
        let license = if license.trim().is_empty() {
            "See file page".into()
        } else {
            short(&license, 70)
        };
        let page_id = page["pageid"].as_u64().map(|n| n.to_string()).unwrap_or_else(|| {
            format!("{:016x}", hash_text(page_title))
        });
        let source_url = info["descriptionurl"]
            .as_str()
            .map(str::to_string)
            .unwrap_or_else(|| {
                format!("https://commons.wikimedia.org/wiki/{}", url_encode(page_title.replace(' ', "_").as_str()))
            });
        out.push(Item {
            id: format!("commons:{page_id}"),
            source: Source::Commons,
            kind,
            title,
            author,
            license,
            description: short(&meta("ImageDescription"), 260),
            source_url,
            preview_path: PathBuf::new(),
            download_url: Some(download.to_string()),
            nasa_id: None,
            ext: ext.into(),
            width: info["width"].as_u64().unwrap_or(0) as u32,
            height: info["height"].as_u64().unwrap_or(0) as u32,
            preview_url: Some(preview_url.to_string()),
        });
    }
    Ok(out)
}

fn commons_kind_search(query: &str, filetype: &str, limit: usize) -> Result<Vec<Value>, String> {
    let url = format!(
        "https://commons.wikimedia.org/w/api.php?action=query&format=json&formatversion=2&generator=search&gsrnamespace=6&gsrsearch={}%20filetype:{}&gsrlimit={limit}&prop=imageinfo&iiprop=url%7Cextmetadata%7Cmime%7Csize&iiurlwidth=640",
        url_encode(query),
        filetype
    );
    let text = fetch_text(&url, 20)?;
    let v: Value = serde_json::from_str(&text).map_err(|e| format!("bad Commons answer ({e})"))?;
    if let Some(code) = v["error"]["code"].as_str() {
        let info = v["error"]["info"].as_str().unwrap_or(code);
        return Err(format!("Commons: {}", short(info, 120)));
    }
    Ok(v["query"]["pages"].as_array().cloned().unwrap_or_default())
}

fn openverse_search(query: &str, filter: MediaFilter) -> Result<Vec<Item>, String> {
    if filter == MediaFilter::Video {
        return Ok(Vec::new());
    }
    let url = format!(
        "https://api.openverse.org/v1/images/?q={}&page_size=14&mature=false",
        url_encode(query)
    );
    let text = fetch_text(&url, 20)?;
    let root: Value = serde_json::from_str(&text).map_err(|e| format!("bad Openverse answer ({e})"))?;
    if let Some(detail) = root["detail"].as_str() {
        return Err(format!("Openverse: {}", short(detail, 120)));
    }
    Ok(parse_openverse(&root, filter))
}

fn parse_openverse(root: &Value, filter: MediaFilter) -> Vec<Item> {
    if filter == MediaFilter::Video {
        return Vec::new();
    }
    let mut out = Vec::new();
    for raw in root["results"].as_array().cloned().unwrap_or_default() {
        if raw["mature"].as_bool().unwrap_or(false) {
            continue;
        }
        let Some(download) = raw["url"].as_str().filter(|s| !s.is_empty()) else { continue };
        let ext = url_ext(download);
        if !matches!(ext.as_str(), "jpg" | "jpeg" | "png" | "webp" | "gif") {
            continue;
        }
        let Some(id) = raw["id"].as_str().filter(|s| !s.is_empty()) else { continue };
        let preview_url = raw["thumbnail"]
            .as_str()
            .filter(|s| !s.is_empty())
            .unwrap_or(download)
            .to_string();
        let title = raw["title"]
            .as_str()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(|s| short(&strip_html(s), 110))
            .unwrap_or_else(|| "Openverse image".into());
        let author = raw["creator"]
            .as_str()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .unwrap_or_else(|| "Openverse".into());
        let lic = raw["license"].as_str().unwrap_or("").trim();
        let ver = raw["license_version"].as_str().unwrap_or("").trim();
        let license = match lic.to_ascii_lowercase().as_str() {
            "cc0" => "CC0".to_string(),
            "pdm" => "Public Domain Mark".to_string(),
            "" => "See source page".to_string(),
            other => {
                let label = other.to_ascii_uppercase();
                if ver.is_empty() {
                    format!("CC {label}")
                } else {
                    format!("CC {label} {ver}")
                }
            }
        };
        let source_url = raw["foreign_landing_url"]
            .as_str()
            .filter(|s| !s.is_empty())
            .or_else(|| raw["detail_url"].as_str().filter(|s| !s.is_empty()))
            .unwrap_or(download)
            .to_string();
        let tags: Vec<String> = raw["tags"]
            .as_array()
            .map(|tags| {
                tags.iter()
                    .filter_map(|t| t["name"].as_str())
                    .take(6)
                    .map(str::to_string)
                    .collect()
            })
            .unwrap_or_default();
        let description = short(&tags.join(", "), 260);
        out.push(Item {
            id: format!("openverse:{id}"),
            source: Source::Openverse,
            kind: Kind::Image,
            title,
            author: short(&author, 110),
            license,
            description,
            source_url,
            preview_path: PathBuf::new(),
            download_url: Some(download.to_string()),
            nasa_id: None,
            ext,
            width: raw["width"].as_u64().unwrap_or(0) as u32,
            height: raw["height"].as_u64().unwrap_or(0) as u32,
            preview_url: Some(preview_url),
        });
    }
    out
}

/// Resolve the actual downloadable MP4 for a NASA video, or return the
/// direct file URL a Commons item already carries.
fn resolve_download(item: &Item) -> Result<String, String> {
    if let Some(url) = &item.download_url {
        return Ok(url.clone());
    }
    let id = item.nasa_id.as_deref().unwrap_or("");
    if id.is_empty() {
        return Err("no download link".into());
    }
    let url = format!("https://images-api.nasa.gov/asset/{}", url_encode(id));
    let text = fetch_text(&url, 20)?;
    let v: Value = serde_json::from_str(&text).map_err(|e| format!("bad NASA answer ({e})"))?;
    let hrefs: Vec<String> = v["collection"]["items"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .into_iter()
        .filter_map(|it| it["href"].as_str().map(str::to_string))
        .collect();
    for needle in ["~large.mp4", "~medium.mp4", "~orig.mp4", "~mobile.mp4", "~small.mp4", "~preview.mp4"] {
        if let Some(href) = hrefs.iter().find(|h| h.to_ascii_lowercase().ends_with(needle)) {
            return Ok(href.replacen("http://", "https://", 1));
        }
    }
    hrefs
        .iter()
        .find(|h| h.to_ascii_lowercase().split(['?', '#']).next().unwrap_or("").ends_with(".mp4"))
        .map(|h| h.replacen("http://", "https://", 1))
        .ok_or_else(|| "NASA has no MP4 for this item".into())
}

fn slug_file(title: &str) -> String {
    let mut out = String::new();
    let mut dash = false;
    for ch in title.chars() {
        if ch.is_ascii_alphanumeric() || ch == '_' {
            out.push(ch.to_ascii_lowercase());
            dash = false;
        } else if !dash && !out.is_empty() {
            out.push('-');
            dash = true;
        }
        if out.len() >= 64 {
            break;
        }
    }
    let out = out.trim_matches('-').to_string();
    if out.is_empty() { "store-wallpaper".into() } else { out }
}

fn unique_library_path(dir: &Path, base: &str, ext: &str) -> PathBuf {
    let mut n = 1u32;
    loop {
        let stem = if n == 1 { base.to_string() } else { format!("{base}-{n}") };
        let path = dir.join(format!("{stem}.{ext}"));
        if !path.exists() {
            return path;
        }
        n += 1;
    }
}

#[derive(Serialize)]
struct Credit<'a> {
    title: &'a str,
    author: &'a str,
    license: &'a str,
    source: &'a str,
    source_url: &'a str,
    download_url: &'a str,
    installed_at: u64,
}

fn credit_path(media: &Path) -> PathBuf {
    let ext = media.extension().and_then(|e| e.to_str()).unwrap_or("");
    media.with_extension(format!("{ext}.store.json"))
}

/// Download one store item into the library, leave its attribution beside
/// it, and return the library path. Runs off the UI thread.
pub fn install(item: &Item) -> Result<PathBuf, String> {
    let url = resolve_download(item)?;
    let ext = if item.ext.is_empty() { url_ext(&url) } else { item.ext.clone() };
    let work = state::dir().join("store").join("downloads");
    std::fs::create_dir_all(&work).map_err(|e| format!("cannot make the download folder ({e})"))?;
    let tmp = work.join(format!("{:016x}.part", hash_text(&item.id)));
    fetch_binary(&url, &tmp, 900)?;
    let dir = state::library_dir();
    let target = unique_library_path(&dir, &slug_file(&item.title), &ext);
    if std::fs::rename(&tmp, &target).is_err() {
        if let Err(e) = std::fs::copy(&tmp, &target) {
            let _ = std::fs::remove_file(&tmp);
            return Err(format!("cannot move the download into the library ({e})"));
        }
        let _ = std::fs::remove_file(&tmp);
    }
    let credit = Credit {
        title: &item.title,
        author: &item.author,
        license: &item.license,
        source: item.source_name(),
        source_url: &item.source_url,
        download_url: &url,
        installed_at: std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0),
    };
    let sidecar = credit_path(&target);
    if let Err(e) = serde_json::to_string_pretty(&credit)
        .map_err(|e| e.to_string())
        .and_then(|text| std::fs::write(&sidecar, text).map_err(|e| e.to_string()))
    {
        let _ = std::fs::remove_file(&target);
        return Err(format!("cannot write the credit file ({e})"));
    }
    let _ = state::poster_for(&target);
    Ok(target)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encodes_query() {
        assert_eq!(url_encode("a b+c/é"), "a%20b%2Bc%2F%C3%A9");
    }

    #[test]
    fn strips_html_and_entities() {
        assert_eq!(
            strip_html("<a href=\"x\">Pavel</a> &amp;  co\n"),
            "Pavel & co"
        );
    }

    #[test]
    fn extension_comes_from_url_not_query() {
        assert_eq!(url_ext("https://x.test/a_FILE.JPG?raw=1#x"), "jpg");
        assert_eq!(url_ext("https://x.test/noext"), "jpg");
    }

    #[test]
    fn title_becomes_safe_file_stem() {
        assert_eq!(slug_file(" Aurora over Eielson AFB, Alaska "), "aurora-over-eielson-afb-alaska");
        assert_eq!(slug_file("???"), "store-wallpaper");
    }

    #[test]
    fn preview_choice_is_bounded() {
        let links = vec![
            serde_json::json!({"render": "image", "width": 200, "href": "a.jpg"}),
            serde_json::json!({"render": "image", "width": 1200, "href": "b.jpg"}),
            serde_json::json!({"render": "image", "width": 400, "href": "c.jpg"}),
        ];
        assert_eq!(nasa_preview_url(&links).as_deref(), Some("c.jpg"));
        let small = vec![
            serde_json::json!({"render": "image", "width": 120, "href": "a.jpg"}),
            serde_json::json!({"render": "image", "width": 200, "href": "b.jpg"}),
        ];
        assert_eq!(nasa_preview_url(&small).as_deref(), Some("b.jpg"));
        let explicit = vec![
            serde_json::json!({"rel": "preview", "href": "p.jpg"}),
            serde_json::json!({"render": "image", "width": 400, "href": "c.jpg"}),
        ];
        assert_eq!(nasa_preview_url(&explicit).as_deref(), Some("p.jpg"));
    }

    #[test]
    fn curl_url_encodes_spaces_but_keeps_escapes() {
        assert_eq!(
            safe_url("https://x.test/a b~c.jpg?x=1&y=%20#z"),
            "https://x.test/a%20b~c.jpg?x=1&y=%20#z"
        );
    }

    #[test]
    fn openverse_skips_mature_and_unsupported_files() {
        let root = serde_json::json!({
            "results": [
                {
                    "id": "11111111-1111-1111-1111-111111111111",
                    "title": "Aurora over a lake",
                    "creator": "Ada",
                    "license": "by-sa",
                    "license_version": "4.0",
                    "url": "https://x.test/a.jpg",
                    "thumbnail": "https://x.test/a-thumb.jpg",
                    "foreign_landing_url": "https://x.test/page/a",
                    "mature": false,
                    "width": 1920,
                    "height": 1080,
                    "tags": [{"name": "aurora"}]
                },
                {
                    "id": "22222222-2222-2222-2222-222222222222",
                    "title": "Nope",
                    "url": "https://x.test/b.jpg",
                    "mature": true
                },
                {
                    "id": "33333333-3333-3333-3333-333333333333",
                    "title": "Vector",
                    "url": "https://x.test/c.svg",
                    "mature": false
                }
            ]
        });
        let items = parse_openverse(&root, MediaFilter::Image);
        assert_eq!(items.len(), 1);
        let item = &items[0];
        assert_eq!(item.source_name(), "Openverse");
        assert_eq!(item.license, "CC BY-SA 4.0");
        assert_eq!(item.ext, "jpg");
        assert_eq!(item.preview_url.as_deref(), Some("https://x.test/a-thumb.jpg"));
        assert_eq!(item.download_url.as_deref(), Some("https://x.test/a.jpg"));
        assert!(parse_openverse(&root, MediaFilter::Video).is_empty());
    }

    #[test]
    fn short_counts_characters_not_bytes() {
        assert_eq!(short("ééééé", 3), "ééé…");
        assert_eq!(short("abc", 3), "abc");
        assert_eq!(short("  padded  ", 10), "padded");
    }
}
