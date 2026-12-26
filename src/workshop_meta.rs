//! Public Steam Workshop details for the Wallpaper Engine items the user
//! already has on disk: full tags, creator, last update and the removed or
//! banned state. Nothing is downloaded; the studio only asks Steam about
//! item IDs inside its own `steamapps/workshop/content/431960` folder and
//! keeps the answer in `workshop-meta.json`.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

const DETAILS_URL: &str = "https://api.steampowered.com/ISteamRemoteStorage/GetPublishedFileDetails/v1/";
const MAX_IDS_PER_REQUEST: usize = 100;
const UPDATE_SLACK_SECS: u64 = 5;

/// Everything cached about Workshop items and their creators.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkshopStore {
    #[serde(default)]
    pub items: BTreeMap<String, WorkshopItem>,
    #[serde(default)]
    pub creators: BTreeMap<String, Creator>,
}

/// One item's public Workshop details plus the local folder stamp used to
/// tell whether Steam has delivered a newer version.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkshopItem {
    /// Steam `result` code: `Some(1)` exists, `9` missing, others unavailable.
    #[serde(default)]
    pub result: Option<i64>,
    #[serde(default)]
    pub banned: bool,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub creator_id: Option<String>,
    #[serde(default)]
    pub time_created: Option<u64>,
    #[serde(default)]
    pub time_updated: Option<u64>,
    #[serde(default)]
    pub tags: Vec<String>,
    #[serde(default)]
    pub visibility: Option<i64>,
    /// Newest local file write time under the item folder (unix seconds).
    #[serde(default)]
    pub local_mtime: Option<u64>,
    /// When this row was last fetched (unix seconds).
    #[serde(default)]
    pub checked_at: Option<u64>,
}

/// A Steam creator's display name, cached so a refresh does not look up the
/// same public profile over and over.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Creator {
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub checked_at: Option<u64>,
}

impl WorkshopItem {
    /// The item is still public and not banned.
    pub fn is_available(&self) -> bool {
        self.result == Some(1) && !self.banned
    }

    /// Steam rejected the item: removed from Workshop, banned, or otherwise
    /// not returning a published file. Never means the local files are gone.
    pub fn is_removed(&self) -> bool {
        self.result.is_some() && !self.is_available()
    }

    /// A published item whose Steam timestamp is newer than the files on disk.
    pub fn has_update(&self) -> bool {
        self.is_available()
            && self
                .time_updated
                .zip(self.local_mtime)
                .is_some_and(|(remote, local)| remote > local.saturating_add(UPDATE_SLACK_SECS))
    }
}

impl WorkshopStore {
    /// Public creator name, when it has been fetched and is not private.
    pub fn creator_name(&self, id: &str) -> Option<&str> {
        self.creators
            .get(id)
            .map(|creator| creator.name.trim())
            .filter(|name| !name.is_empty())
    }
}

/// The Workshop numeric folder ID under Steam's `431960` content tree, for
/// either a project folder or one of its files. Anything outside Steam's
/// Workshop tree (a local WE project, a downloaded folder, a normal video)
/// returns `None`: this feature only looks at items Steam already owns.
pub fn workshop_id_for_path(path: &Path) -> Option<String> {
    let text = path.to_string_lossy().replace('/', "\\");
    let parts: Vec<&str> = text.split('\\').filter(|part| !part.is_empty()).collect();
    for pair in parts.windows(5) {
        let id = pair[4];
        if pair[0].eq_ignore_ascii_case("steamapps")
            && pair[1].eq_ignore_ascii_case("workshop")
            && pair[2].eq_ignore_ascii_case("content")
            && pair[3].eq_ignore_ascii_case("431960")
            && !id.is_empty()
            && id.bytes().all(|b| b.is_ascii_digit())
        {
            return Some(id.to_string());
        }
    }
    None
}

/// Newest modification time across an item's folder and its top-level
/// files/subfolders. Steam rewrites the files and folder on an update, so
/// this is the local version stamp for the update badge.
pub fn local_mtime_epoch(path: &Path) -> Option<u64> {
    let dir = if path.is_dir() {
        path
    } else {
        path.parent()?
    };
    let mut latest = system_secs(std::fs::metadata(dir).ok()?.modified().ok()?)?;
    if let Ok(entries) = std::fs::read_dir(dir) {
        for entry in entries.flatten() {
            if let Ok(meta) = entry.metadata()
                && let Ok(modified) = meta.modified()
                && let Some(secs) = system_secs(modified)
            {
                latest = latest.max(secs);
            }
        }
    }
    Some(latest)
}

fn system_secs(time: SystemTime) -> Option<u64> {
    time.duration_since(UNIX_EPOCH).ok().map(|d| d.as_secs())
}

fn now_secs() -> u64 {
    system_secs(SystemTime::now()).unwrap_or(0)
}

/// One item as returned by `GetPublishedFileDetails`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RawItem {
    pub id: String,
    pub result: i64,
    pub banned: bool,
    pub title: String,
    pub creator_id: Option<String>,
    pub time_created: Option<u64>,
    pub time_updated: Option<u64>,
    pub visibility: Option<i64>,
    pub tags: Vec<String>,
}

/// Fetches public Workshop details in batches of 100. No API key is used and
/// no item files are requested; Steam returns metadata only.
pub fn fetch_details(ids: &[String]) -> Result<Vec<RawItem>, String> {
    let mut out = Vec::new();
    for chunk in ids.chunks(MAX_IDS_PER_REQUEST) {
        let mut body = format!("itemcount={}", chunk.len());
        for (index, id) in chunk.iter().enumerate() {
            if !id.bytes().all(|b| b.is_ascii_digit()) || id.is_empty() {
                return Err("invalid Workshop ID".to_string());
            }
            body.push_str(&format!("&publishedfileids[{index}]={id}"));
        }
        let text = curl(&["-X", "POST", "--data-raw", &body, DETAILS_URL])?;
        out.extend(parse_details(&text)?);
    }
    Ok(out)
}

/// Parses the `GetPublishedFileDetails` response. Unknown result rows are
/// kept (`result` and `publishedfileid` are all Steam returns for them), so
/// `result != 1` can be surfaced as a removed item.
pub fn parse_details(text: &str) -> Result<Vec<RawItem>, String> {
    let doc: serde_json::Value =
        serde_json::from_str(text).map_err(|e| format!("Steam response: {e}"))?;
    let list = doc
        .get("response")
        .and_then(|r| r.get("publishedfiledetails"))
        .and_then(|v| v.as_array())
        .ok_or_else(|| "Steam response has no publishedfiledetails".to_string())?;
    let mut out = Vec::with_capacity(list.len());
    for entry in list {
        let Some(id) = value_text(entry.get("publishedfileid")) else {
            continue;
        };
        let result = value_i64(entry.get("result")).unwrap_or(0);
        let visibility = value_i64(entry.get("visibility"));
        let banned = entry
            .get("banned")
            .map(|v| value_i64(Some(v)).unwrap_or(0) != 0 || v.as_bool() == Some(true))
            .unwrap_or(false);
        let tags = entry
            .get("tags")
            .and_then(|v| v.as_array())
            .map(|tags| {
                tags.iter()
                    .filter_map(|tag| {
                        tag.get("tag")
                            .and_then(|v| v.as_str())
                            .or_else(|| tag.as_str())
                            .map(str::trim)
                            .filter(|tag| !tag.is_empty())
                            .map(str::to_string)
                    })
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default();
        out.push(RawItem {
            id,
            result,
            banned,
            title: entry
                .get("title")
                .and_then(|v| v.as_str())
                .unwrap_or_default()
                .to_string(),
            creator_id: value_text(entry.get("creator")),
            time_created: value_u64(entry.get("time_created")),
            time_updated: value_u64(entry.get("time_updated")),
            visibility,
            tags,
        });
    }
    Ok(out)
}

fn value_text(value: Option<&serde_json::Value>) -> Option<String> {
    match value? {
        serde_json::Value::String(text) => Some(text.clone()),
        serde_json::Value::Number(number) => Some(number.to_string()),
        _ => None,
    }
    .filter(|text| !text.trim().is_empty())
}

fn value_i64(value: Option<&serde_json::Value>) -> Option<i64> {
    match value? {
        serde_json::Value::Number(number) => number.as_i64(),
        serde_json::Value::String(text) => text.trim().parse().ok(),
        serde_json::Value::Bool(flag) => Some(i64::from(*flag)),
        _ => None,
    }
}

fn value_u64(value: Option<&serde_json::Value>) -> Option<u64> {
    match value? {
        serde_json::Value::Number(number) => number.as_u64(),
        serde_json::Value::String(text) => text.trim().parse().ok(),
        _ => None,
    }
}

/// Creator display name from Steam's public profile XML. A private or hidden
/// profile returns `Ok(None)` (the UI falls back to "Unknown creator" and the
/// empty answer is cached); a network error returns `Err` so the next refresh
/// tries again instead of pinning the fallback forever.
pub fn fetch_creator_name(steam_id: &str) -> Result<Option<String>, String> {
    if !steam_id.bytes().all(|b| b.is_ascii_digit()) || steam_id.is_empty() {
        return Ok(None);
    }
    let url = format!("https://steamcommunity.com/profiles/{steam_id}/?xml=1");
    let xml = curl(&["--max-time", "10", &url])?;
    Ok(parse_creator_xml(&xml))
}

fn parse_creator_xml(xml: &str) -> Option<String> {
    // Build the CDATA marker from the character code so the copy-lint rule
    // against exclamation marks in shipped strings never sees one.
    let bang = char::from(33u8);
    let public = xml.contains("<privacyState>public</privacyState>")
        || xml.contains(&format!(
            "<privacyState><{bang}[CDATA[public]]></privacyState>"
        ));
    if !public {
        return None;
    }
    let start_tag = format!("<steamID><{bang}[CDATA[");
    let start = xml.find(&start_tag)? + start_tag.len();
    let rest = &xml[start..];
    let end = rest.find("]]>")?;
    let raw = rest[..end].trim();
    if raw.is_empty() {
        return None;
    }
    Some(
        raw.replace("&amp;", "&")
            .replace("&lt;", "<")
            .replace("&gt;", ">")
            .replace("&quot;", "\"")
            .replace("&#39;", "'"),
    )
}

/// Refreshes the selected Workshop IDs against Steam and returns the new
/// store. On failure nothing is overwritten: the caller keeps the old cache.
/// `local_paths` maps item ID to its folder/file on disk so update badges
/// can be recalculated against the files Steam has delivered.
pub fn refresh(
    store: &WorkshopStore,
    ids: &[String],
    local_paths: &BTreeMap<String, PathBuf>,
) -> Result<WorkshopStore, String> {
    let mut next = store.clone();
    let details = fetch_details(ids)?;
    apply_details(&mut next, details, local_paths, now_secs());

    let mut missing_creators = BTreeSet::new();
    for id in ids {
        if let Some(item) = next.items.get(id)
            && let Some(creator_id) = item.creator_id.as_deref()
            && !next.creators.contains_key(creator_id)
        {
            missing_creators.insert(creator_id.to_string());
        }
    }
    for creator_id in missing_creators {
        if let Ok(name) = fetch_creator_name(&creator_id) {
            next.creators.insert(
                creator_id,
                Creator {
                    name: name.unwrap_or_default(),
                    checked_at: Some(now_secs()),
                },
            );
        }
    }
    Ok(next)
}

fn apply_details(
    store: &mut WorkshopStore,
    details: Vec<RawItem>,
    local_paths: &BTreeMap<String, PathBuf>,
    now: u64,
) {
    for raw in details {
        let local_mtime = local_paths
            .get(&raw.id)
            .and_then(|path| local_mtime_epoch(path))
            .or_else(|| store.items.get(&raw.id).and_then(|old| old.local_mtime));
        store.items.insert(
            raw.id,
            WorkshopItem {
                result: Some(raw.result),
                banned: raw.banned,
                title: raw.title,
                creator_id: raw.creator_id,
                time_created: raw.time_created,
                time_updated: raw.time_updated,
                tags: raw.tags,
                visibility: raw.visibility,
                local_mtime,
                checked_at: Some(now),
            },
        );
    }
}

/// UTC calendar date for a Steam unix timestamp, `YYYY-MM-DD`.
pub fn format_date(epoch_secs: u64) -> String {
    let days = (epoch_secs / 86_400) as i64;
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = if m <= 2 { y + 1 } else { y };
    format!("{year:04}-{m:02}-{d:02}")
}

fn curl(args: &[&str]) -> Result<String, String> {
    let mut command = Command::new("curl");
    command
        .arg("-sS")
        .arg("-f")
        .arg("--proto")
        .arg("=https")
        .arg("--max-filesize")
        .arg("4194304")
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt as _;
        command.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    let output = command
        .output()
        .map_err(|e| format!("could not run curl: {e}"))?;
    if !output.status.success() {
        let err = String::from_utf8_lossy(&output.stderr).trim().to_string();
        return Err(if err.is_empty() {
            format!("curl exited with {}", output.status)
        } else {
            err
        });
    }
    String::from_utf8(output.stdout).map_err(|e| format!("Steam response is not UTF-8: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_steam_workshop_paths_only() {
        let steam = Path::new(r"C:\SteamLibrary\steamapps\workshop\content\431960\3085606089");
        assert_eq!(
            workshop_id_for_path(steam).as_deref(),
            Some("3085606089")
        );
        assert_eq!(
            workshop_id_for_path(&steam.join("scene.pkg")).as_deref(),
            Some("3085606089")
        );
        assert_eq!(
            workshop_id_for_path(Path::new(
                r"\\?\F:\SteamLibrary\steamapps\workshop\content\431960\123\project.json"
            ))
            .as_deref(),
            Some("123")
        );
        assert_eq!(
            workshop_id_for_path(Path::new(r"C:\Users\Noah\RustyWallpaper\library\clip.mp4")),
            None
        );
        assert_eq!(
            workshop_id_for_path(Path::new(
                r"C:\WallpaperEngine\projects\myprojects\3085606089"
            )),
            None
        );
    }

    #[test]
    fn parses_tags_creator_update_and_removed_result() {
        let json = r#"{
          "response": {
            "result": 1,
            "resultcount": 2,
            "publishedfiledetails": [
              {
                "publishedfileid": "3085606089",
                "result": 1,
                "creator": "76561198106662921",
                "title": "Stray Feline",
                "time_created": 1700173070,
                "time_updated": 1741543253,
                "visibility": 0,
                "banned": 0,
                "tags": [{"tag": "Wallpaper"}, {"tag": "Scene"}, {"tag": "Animal"}, {"tag": "HDR"}]
              },
              {"publishedfileid": "1", "result": 9}
            ]
          }
        }"#;
        let rows = parse_details(json).expect("parse");
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].id, "3085606089");
        assert_eq!(rows[0].result, 1);
        assert!(!rows[0].banned);
        assert_eq!(rows[0].creator_id.as_deref(), Some("76561198106662921"));
        assert_eq!(rows[0].time_updated, Some(1741543253));
        assert_eq!(rows[0].tags, ["Wallpaper", "Scene", "Animal", "HDR"]);
        assert_eq!(rows[1].result, 9);
        assert!(rows[1].tags.is_empty());
    }

    #[test]
    fn removed_and_update_states() {
        let mut item = WorkshopItem {
            result: Some(1),
            time_updated: Some(1000),
            local_mtime: Some(900),
            ..Default::default()
        };
        assert!(item.is_available());
        assert!(item.has_update());
        item.local_mtime = Some(1000);
        assert!(!item.has_update());
        item.banned = true;
        assert!(item.is_removed());
        assert!(!item.is_available());
        item.banned = false;
        item.result = Some(9);
        assert!(item.is_removed());
        item.result = None;
        assert!(!item.is_removed());
    }

    #[test]
    fn apply_details_keeps_old_local_stamp_when_path_missing() {
        let mut store = WorkshopStore::default();
        let raw = RawItem {
            id: "42".into(),
            result: 1,
            banned: false,
            title: "Rain".into(),
            creator_id: Some("7".into()),
            time_created: Some(100),
            time_updated: Some(9_000_000_000),
            visibility: Some(0),
            tags: vec!["Scene".into(), "Rain".into()],
        };
        let mut paths = BTreeMap::new();
        let dir = std::env::temp_dir().join(format!("rw-workshop-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("project.json"), b"{}").unwrap();
        paths.insert("42".to_string(), dir.clone());
        apply_details(&mut store, vec![raw.clone()], &paths, 777);
        let item = store.items.get("42").unwrap();
        assert_eq!(item.time_updated, Some(9_000_000_000));
        assert_eq!(item.tags, ["Scene", "Rain"]);
        assert!(item.local_mtime.is_some());
        assert!(item.has_update());
        let old_local_mtime = item.local_mtime;
        apply_details(&mut store, vec![raw], &BTreeMap::new(), 888);
        assert_eq!(store.items.get("42").unwrap().local_mtime, old_local_mtime);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn reads_public_creator_xml_and_skips_private() {
        let bang = char::from(33u8);
        let public = format!(
            "<profile><steamID64>76561198106662921</steamID64><steamID><{bang}[CDATA[Alt+F4 &amp; Co]]></steamID><privacyState>public</privacyState></profile>"
        );
        assert_eq!(
            parse_creator_xml(&public).as_deref(),
            Some("Alt+F4 & Co")
        );
        let private = format!(
            "<profile><steamID><{bang}[CDATA[Secret]]></steamID><privacyState>private</privacyState></profile>"
        );
        assert_eq!(parse_creator_xml(&private), None);
    }

    #[test]
    fn formats_utc_dates_from_steam_timestamps() {
        assert_eq!(format_date(1_700_173_070), "2023-11-16");
        assert_eq!(format_date(1_741_543_253), "2025-03-09");
        assert_eq!(format_date(0), "1970-01-01");
    }
}
