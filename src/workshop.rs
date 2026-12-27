//! Steam Workshop browser for Wallpaper Engine wallpapers.
//!
//! Steam's public Workshop page for app 431960 renders its first page and
//! carries the search result set in the page's own server data
//! (`valve-ssr-data`), so the studio can list, filter and page through the
//! Workshop without an API key. Listing only: subscribing and downloading
//! stays with Steam and Wallpaper Engine, and anything subscribed lives in
//! the user's library through `we_library` already.

use crate::state;
use serde_json::Value;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};

const USER_AGENT: &str = concat!("RustyWallpaper/", env!("CARGO_PKG_VERSION"), " (workshop)");
const BROWSE_URL: &str = "https://steamcommunity.com/workshop/browse/";
const APP_ID: &str = "431960";
/// The item kinds the engine can play; Application projects are listed
/// nowhere because they would only fail on Apply.
pub const KIND_FILTERS: [&str; 3] = ["Scene", "Video", "Web"];

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Sort {
    Trend,
    Recent,
    TopRated,
    Subscribed,
}

impl Sort {
    /// The `browsesort` value Steam's browse page expects.
    pub fn query_value(self) -> &'static str {
        match self {
            Sort::Trend => "trend",
            Sort::Recent => "mostrecent",
            Sort::TopRated => "toprated",
            Sort::Subscribed => "totaluniquesubscribers",
        }
    }
}

#[derive(Clone, Debug)]
pub struct Item {
    pub id: String,
    pub title: String,
    pub preview_url: String,
    pub preview_path: PathBuf,
    pub description: String,
    /// The Wallpaper Engine type tag (Scene, Video, Web or Application), or
    /// empty when the uploader left it off.
    pub kind: String,
    pub tags: Vec<String>,
    pub size_bytes: u64,
    pub subscriptions: u64,
}

#[derive(Clone, Debug, Default)]
pub struct Listing {
    pub items: Vec<Item>,
    pub total_count: u64,
    pub page: u32,
    pub total_pages: u32,
}

fn curl_exe() -> PathBuf {
    let sys = std::env::var_os("SystemRoot")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(r"C:\Windows"))
        .join("System32");
    sys.join("curl.exe")
}

fn hide_console(cmd: &mut Command) {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000);
    }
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
        "8388608",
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
        url,
    ]);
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
    if out.stdout.len() > 8 * 1024 * 1024 {
        return Err("the Workshop page is too large".into());
    }
    String::from_utf8(out.stdout).map_err(|_| "the Workshop page is not text".into())
}

fn fetch_binary(url: &str, dest: &Path, max_time_secs: u32) -> Result<(), String> {
    if let Some(parent) = dest.parent() {
        std::fs::create_dir_all(parent).map_err(|e| format!("cannot make preview folder ({e})"))?;
    }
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
        "--max-time",
        &max_time_secs.to_string(),
        "-A",
        USER_AGENT,
        "-o",
    ])
    .arg(dest)
    .arg(url);
    hide_console(&mut cmd);
    let out = cmd
        .output()
        .map_err(|e| format!("cannot start curl ({e})"))?;
    if !out.status.success() || dest.metadata().map(|m| m.len()).unwrap_or(0) == 0 {
        let _ = std::fs::remove_file(dest);
        return Err("preview download failed".into());
    }
    Ok(())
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

/// The public Workshop browse URL for one page of results.
pub fn browse_url(sort: Sort, query: &str, kind: Option<&str>, page: u32) -> String {
    let mut url = format!(
        "{BROWSE_URL}?appid={APP_ID}&browsesort={}&section=readonly&p={}",
        sort.query_value(),
        page.max(1)
    );
    let query = query.trim();
    if !query.is_empty() {
        url.push_str("&searchtext=");
        url.push_str(&url_encode(query));
    }
    if let Some(kind) = kind {
        url.push_str("&requiredtags%5B%5D=");
        url.push_str(&url_encode(kind));
    }
    url
}

/// The body of the server-rendered data script Steam puts on the page.
pub fn ssr_data(html: &str) -> Option<&str> {
    let marker = r#"id="valve-ssr-data""#;
    let at = html.find(marker)?;
    let open = html[..at].rfind("<script")?;
    let body = html[open..].find('>')? + open + 1;
    let end = html[body..].find("</script>")? + body;
    Some(&html[body..end])
}

/// The Workshop listing out of Steam's server data. `queryData` is itself a
/// JSON string inside the outer object, which is why it is parsed twice.
pub fn parse_page(html: &str) -> Result<Listing, String> {
    let raw = ssr_data(html).ok_or("Steam did not send the Workshop data")?;
    let outer: Value = serde_json::from_str(raw).map_err(|_| "Steam's Workshop data could not be read")?;
    let query_data = outer["renderContext"]["queryData"]
        .as_str()
        .ok_or("Steam's Workshop data had no result set")?;
    let cache: Value = serde_json::from_str(query_data).map_err(|_| "Steam's Workshop result set could not be read")?;
    let queries = cache["queries"].as_array().ok_or("Steam's Workshop result set was empty")?;
    let data = queries
        .iter()
        .find(|q| {
            q["queryKey"]
                .as_array()
                .and_then(|k| k.first())
                .and_then(Value::as_str)
                == Some("workshop_browse")
        })
        .map(|q| &q["state"]["data"])
        .ok_or("Steam did not return a Workshop listing")?;
    let results = data["results"].as_array().ok_or("Steam returned no Workshop items")?;
    let mut items = Vec::new();
    for raw in results {
        let Some(id) = raw["publishedfileid"].as_str().filter(|s| !s.is_empty()) else { continue };
        if raw["banned"].as_bool().unwrap_or(false) {
            continue;
        }
        let title = raw["title"].as_str().unwrap_or("").trim().to_string();
        if title.is_empty() {
            continue;
        }
        let mut tags: Vec<String> = raw["tags"]
            .as_array()
            .map(|list| {
                list.iter()
                    .filter_map(|t| t["tag"].as_str())
                    .map(str::to_string)
                    .collect()
            })
            .unwrap_or_default();
        let kind = ["Scene", "Video", "Web", "Application"]
            .iter()
            .find(|k| tags.iter().any(|t| t == *k))
            .map(|k| k.to_string())
            .unwrap_or_default();
        // The type tag is shown as the badge; keep the rest for the card.
        tags.retain(|t| t != &kind && !matches!(t.as_str(), "Approved" | "Everyone" | "Wallpaper"));
        tags.truncate(3);
        let preview_url = raw["preview_url"].as_str().unwrap_or("").to_string();
        items.push(Item {
            id: id.to_string(),
            title,
            preview_url: preview_url.clone(),
            preview_path: PathBuf::new(),
            description: crate::store::plain_text(raw["short_description"].as_str().unwrap_or("")),
            kind,
            tags,
            size_bytes: raw["file_size"].as_str().and_then(|s| s.parse().ok()).unwrap_or(0),
            subscriptions: raw["subscriptions"].as_u64().unwrap_or(0),
        });
    }
    Ok(Listing {
        items,
        total_count: data["total_count"].as_u64().unwrap_or(0),
        page: data["current_page"].as_u64().unwrap_or(1) as u32,
        total_pages: data["total_pages"].as_u64().unwrap_or(1) as u32,
    })
}

fn preview_dir() -> PathBuf {
    state::dir().join("workshop").join("thumbs")
}

fn preview_file(id: &str) -> PathBuf {
    let dir = preview_dir();
    let _ = std::fs::create_dir_all(&dir);
    dir.join(format!("{id}.jpg"))
}

/// One page of the Workshop listing. Blocking: call it from the background
/// executor. Cached thumbnails are attached; missing ones are left for
/// `preview_jobs` + `fetch_previews` so the grid shows without waiting on
/// thirty image downloads.
pub fn search(sort: Sort, query: &str, kind: Option<&str>, page: u32) -> Result<Listing, String> {
    let url = browse_url(sort, query, kind, page);
    let html = fetch_text(&url, 30)?;
    let mut listing = parse_page(&html)?;
    for item in &mut listing.items {
        let path = preview_file(&item.id);
        if path.is_file() {
            item.preview_path = path;
        }
    }
    Ok(listing)
}

/// The preview downloads still missing for a listing page.
pub fn preview_jobs(items: &[Item]) -> Vec<(String, String, PathBuf)> {
    items
        .iter()
        .filter_map(|item| {
            let path = preview_file(&item.id);
            if path.is_file() {
                return None;
            }
            let url = thumb_url(item.preview_url.trim());
            if url.starts_with("https://") || url.starts_with("http://") {
                Some((item.id.clone(), url, path))
            } else {
                None
            }
        })
        .collect()
}

/// Steam serves the raw preview at full size unless asked to scale it. The
/// same `imw` query its own pages use cuts a 1024px JPEG from ~600 KB to
/// ~20 KB; animated GIF previews ignore it.
fn thumb_url(url: &str) -> String {
    if url.contains("images.steamusercontent.com/") && !url.contains("imw=") {
        let sep = if url.contains('?') { '&' } else { '?' };
        format!("{url}{sep}imw=512&ima=fit&impolicy=Letterbox&imcolor=%23000000&letterbox=false")
    } else {
        url.to_string()
    }
}

/// Downloads missing preview thumbnails on a small worker pool and returns
/// the ones that landed. Blocking: call it from the background executor.
pub fn fetch_previews(jobs: Vec<(String, String, PathBuf)>) -> Vec<(String, PathBuf)> {
    let next = AtomicUsize::new(0);
    let workers = jobs.len().min(8);
    let done: std::sync::Mutex<Vec<(String, PathBuf)>> =
        std::sync::Mutex::new(Vec::with_capacity(jobs.len()));
    std::thread::scope(|scope| {
        for _ in 0..workers {
            scope.spawn(|| loop {
                let at = next.fetch_add(1, Ordering::Relaxed);
                let Some((id, url, path)) = jobs.get(at) else { break };
                if fetch_binary(url, path, 20).is_err() {
                    let _ = std::fs::remove_file(path);
                } else if let Ok(mut list) = done.lock() {
                    list.push((id.clone(), path.clone()));
                }
            });
        }
    });
    done.into_inner().unwrap_or_default()
}

/// A compact size such as `25 MB` or `1.2 GB`.
pub fn format_size(bytes: u64) -> String {
    const KB: u64 = 1024;
    const MB: u64 = 1024 * 1024;
    if bytes >= 1024 * MB {
        format!("{:.1} GB", bytes as f64 / (1024 * MB) as f64)
    } else if bytes >= MB {
        format!("{:.0} MB", bytes as f64 / MB as f64)
    } else {
        format!("{:.0} KB", bytes as f64 / KB as f64)
    }
}

/// Subscription counts shortened the way the Workshop shows them.
pub fn format_count(n: u64) -> String {
    if n >= 1_000_000 {
        format!("{:.1}M", n as f64 / 1_000_000.0)
    } else if n >= 10_000 {
        format!("{:.0}k", n as f64 / 1_000.0)
    } else if n >= 1_000 {
        format!("{:.1}k", n as f64 / 1_000.0)
    } else {
        n.to_string()
    }
}

/// The Steam client URL for one item: opens its page in the Steam overlay
/// where the Subscribe button lives.
pub fn steam_url(id: &str) -> String {
    format!("steam://url/CommunityFilePage/{id}")
}

/// The browser page for one item.
pub fn page_url(id: &str) -> String {
    format!("https://steamcommunity.com/sharedfiles/filedetails/?id={id}")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_html() -> String {
        let results = serde_json::json!({
            "eresult": 1,
            "current_page": 2,
            "total_pages": 7,
            "total_count": 180,
            "results": [
                {
                    "publishedfileid": "111",
                    "creator": "76561198000000000",
                    "title": "Rainy Tokyo",
                    "preview_url": "https://images.example/1.jpg",
                    "short_description": "A wet street at night",
                    "tags": [
                        {"tag": "Scene"}, {"tag": "Wallpaper"}, {"tag": "Anime"},
                        {"tag": "1920 x 1080"}, {"tag": "Approved"}, {"tag": "Atmosphere"}
                    ],
                    "file_size": "26214400",
                    "subscriptions": 32000,
                    "favorited": 500,
                    "time_updated": 1700000000u64,
                    "banned": false
                },
                {
                    "publishedfileid": "222",
                    "creator": "76561198000000001",
                    "title": "Removed one",
                    "preview_url": "https://images.example/2.jpg",
                    "short_description": "",
                    "tags": [],
                    "file_size": "100",
                    "subscriptions": 0,
                    "favorited": 0,
                    "time_updated": 0u64,
                    "banned": true
                },
                {
                    "publishedfileid": "333",
                    "creator": "76561198000000002",
                    "title": "Aurora Video",
                    "preview_url": "",
                    "short_description": "<b>Northern</b> lights",
                    "tags": [{"tag": "Video"}, {"tag": "Audio responsive"}],
                    "file_size": "2097152",
                    "subscriptions": 950,
                    "favorited": 12,
                    "time_updated": 1700000100u64,
                    "banned": false
                }
            ]
        });
        let query_data = serde_json::json!({
            "mutations": [],
            "queries": [
                { "queryKey": ["app_admin_access", 431960], "state": { "data": {"bHasAppAdminAccess": false} } },
                { "queryKey": ["workshop_browse", {"appid": 431960}, 2], "state": { "data": results } }
            ]
        })
        .to_string();
        let outer = serde_json::json!({
            "route": "workshop",
            "renderContext": { "queryData": query_data },
            "loaderData": ["{}", "{}"]
        })
        .to_string();
        format!("<html><head><script type=\"application/json\" id=\"valve-ssr-data\" nonce=\"x\">{outer}</script></head><body></body></html>")
    }

    #[test]
    fn browse_url_carries_sort_search_tag_and_page() {
        let url = browse_url(Sort::Recent, " rainy 东京 ", Some("Scene"), 3);
        assert!(url.starts_with("https://steamcommunity.com/workshop/browse/?appid=431960&browsesort=mostrecent&section=readonly&p=3"));
        assert!(url.contains("&searchtext=rainy%20%E4%B8%9C%E4%BA%AC"));
        assert!(url.ends_with("&requiredtags%5B%5D=Scene"));
        let plain = browse_url(Sort::Trend, "", None, 0);
        assert_eq!(plain, "https://steamcommunity.com/workshop/browse/?appid=431960&browsesort=trend&section=readonly&p=1");
        assert_eq!(Sort::TopRated.query_value(), "toprated");
        assert_eq!(Sort::Subscribed.query_value(), "totaluniquesubscribers");
    }

    #[test]
    fn page_is_read_out_of_the_server_data() {
        let listing = parse_page(&sample_html()).unwrap();
        assert_eq!(listing.total_count, 180);
        assert_eq!(listing.page, 2);
        assert_eq!(listing.total_pages, 7);
        assert_eq!(listing.items.len(), 2, "the banned item is dropped");
        let first = &listing.items[0];
        assert_eq!(first.id, "111");
        assert_eq!(first.title, "Rainy Tokyo");
        assert_eq!(first.kind, "Scene");
        assert_eq!(first.tags, vec!["Anime", "1920 x 1080", "Atmosphere"]);
        assert_eq!(first.size_bytes, 26_214_400);
        assert_eq!(first.subscriptions, 32_000);
        let second = &listing.items[1];
        assert_eq!(second.kind, "Video");
        assert_eq!(second.description, "Northern lights");
    }

    #[test]
    fn a_page_without_the_data_script_is_an_error() {
        let err = parse_page("<html><body>Steam is down</body></html>").unwrap_err();
        assert!(err.contains("Steam did not send"));
        let broken = "<html><script id=\"valve-ssr-data\">{not json</script></html>";
        assert!(parse_page(broken).is_err());
    }

    #[test]
    fn sizes_and_counts_read_like_the_workshop() {
        assert_eq!(format_size(26_214_400), "25 MB");
        assert_eq!(format_size(1_300_000_000), "1.2 GB");
        assert_eq!(format_size(400_000), "391 KB");
        assert_eq!(format_count(950), "950");
        assert_eq!(format_count(3_200), "3.2k");
        assert_eq!(format_count(32_605), "33k");
        assert_eq!(format_count(1_250_000), "1.2M");
    }

    #[test]
    fn item_links_point_at_steam_and_the_browser_page() {
        assert_eq!(steam_url("111"), "steam://url/CommunityFilePage/111");
        assert_eq!(page_url("111"), "https://steamcommunity.com/sharedfiles/filedetails/?id=111");
    }
}
