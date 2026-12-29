//! Secure local custom-protocol asset server for WebView2 (`https://frame.localhost/...`),
//! avoiding `file://` CORS restrictions while blocking path traversal outside the wallpaper root.

use std::borrow::Cow;
use std::fs;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Component, Path, PathBuf};

use wry::http::{Method, Request, Response, StatusCode, header};

/// Custom URI scheme registered with WebView2 (`https://frame.localhost/...`).
pub const WALLPAPER_PROTOCOL_SCHEME: &str = "frame";

/// Builds the full entry URL for `relative_entry` (e.g. `"index.html"` -> `"https://frame.localhost/index.html"`).
#[must_use]
pub fn build_entry_url(relative_entry: &str) -> String {
    let clean = relative_entry
        .replace('\\', "/")
        .trim_start_matches("./")
        .trim_start_matches('/')
        .to_string();
    format!("https://{WALLPAPER_PROTOCOL_SCHEME}.localhost/{clean}")
}

/// Resolves an incoming HTTP request path safely under `root_dir` and returns an HTTP response.
/// `Range` requests are served as `206 Partial Content` so media elements inside a wallpaper can
/// seek their own files instead of buffering the whole file first.
#[must_use]
pub fn serve_local_asset(
    root_dir: &Path,
    request: &Request<Vec<u8>>,
) -> Response<Cow<'static, [u8]>> {
    let raw_path = request.uri().path();
    let decoded = percent_decode(raw_path);
    let trimmed = decoded.trim_start_matches('/');
    let rel = if trimmed.is_empty() {
        "index.html"
    } else {
        trimmed
    };

    let Some(safe_path) = resolve_safe_path(root_dir, rel) else {
        return text_response(StatusCode::FORBIDDEN, "Forbidden path");
    };
    let Some(safe_path) = canonical_asset_path(root_dir, &safe_path) else {
        return text_response(StatusCode::FORBIDDEN, "Forbidden path");
    };
    let Ok(meta) = fs::metadata(&safe_path) else {
        return text_response(StatusCode::NOT_FOUND, "Not found");
    };
    if !meta.is_file() {
        return text_response(StatusCode::NOT_FOUND, "Not found");
    }
    let total = meta.len();
    let mime = guess_mime_type(&safe_path);

    // Range and media probes send HEAD first; answer the headers without reading the body.
    if request.method() == Method::HEAD {
        return Response::builder()
            .status(StatusCode::OK)
            .header(header::CONTENT_TYPE, mime)
            .header(header::CONTENT_LENGTH, total.to_string())
            .header(header::ACCEPT_RANGES, "bytes")
            .header(header::ACCESS_CONTROL_ALLOW_ORIGIN, "*")
            .header(header::CACHE_CONTROL, "public, max-age=3600")
            .header("x-content-type-options", "nosniff")
            .body(Cow::Owned(Vec::new()))
            .unwrap_or_else(|_| {
                text_response(StatusCode::INTERNAL_SERVER_ERROR, "Response error")
            });
    }

    let range_header = request
        .headers()
        .get(header::RANGE)
        .and_then(|v| v.to_str().ok());
    let Some(range_header) = range_header else {
        return match fs::read(&safe_path) {
            Ok(bytes) => Response::builder()
                .status(StatusCode::OK)
                .header(header::CONTENT_TYPE, mime)
                .header(header::ACCEPT_RANGES, "bytes")
                .header(header::ACCESS_CONTROL_ALLOW_ORIGIN, "*")
                .header(header::CACHE_CONTROL, "public, max-age=3600")
                .header("x-content-type-options", "nosniff")
                .body(Cow::Owned(bytes))
                .unwrap_or_else(|_| {
                    text_response(StatusCode::INTERNAL_SERVER_ERROR, "Response error")
                }),
            Err(_) => text_response(StatusCode::NOT_FOUND, "Not found"),
        };
    };

    let Some((start, end)) = parse_byte_range(range_header, total) else {
        return Response::builder()
            .status(StatusCode::RANGE_NOT_SATISFIABLE)
            .header(header::CONTENT_RANGE, format!("bytes */{total}"))
            .header(header::ACCEPT_RANGES, "bytes")
            .body(Cow::Owned(Vec::new()))
            .unwrap_or_else(|_| {
                text_response(StatusCode::INTERNAL_SERVER_ERROR, "Response error")
            });
    };
    let mut file = match fs::File::open(&safe_path) {
        Ok(f) => f,
        Err(_) => return text_response(StatusCode::NOT_FOUND, "Not found"),
    };
    if file.seek(SeekFrom::Start(start)).is_err() {
        return text_response(StatusCode::INTERNAL_SERVER_ERROR, "Seek error");
    }
    let mut bytes = vec![0u8; (end - start + 1) as usize];
    if file.read_exact(&mut bytes).is_err() {
        return text_response(StatusCode::INTERNAL_SERVER_ERROR, "Read error");
    }
    Response::builder()
        .status(StatusCode::PARTIAL_CONTENT)
        .header(header::CONTENT_TYPE, mime)
        .header(header::ACCEPT_RANGES, "bytes")
        .header(header::CONTENT_RANGE, format!("bytes {start}-{end}/{total}"))
        .header(header::CONTENT_LENGTH, (end - start + 1).to_string())
        .header(header::ACCESS_CONTROL_ALLOW_ORIGIN, "*")
        .header(header::CACHE_CONTROL, "public, max-age=3600")
        .header("x-content-type-options", "nosniff")
        .body(Cow::Owned(bytes))
        .unwrap_or_else(|_| text_response(StatusCode::INTERNAL_SERVER_ERROR, "Response error"))
}

/// Parses a single `bytes=` range against a file of `total` bytes into an inclusive
/// `(start, end)` pair. Returns `None` when the range is malformed or unsatisfiable.
#[must_use]
pub fn parse_byte_range(value: &str, total: u64) -> Option<(u64, u64)> {
    let spec = value.trim().strip_prefix("bytes=")?;
    // Only the first range of a multi-range request is served.
    let spec = spec.split(',').next()?.trim();
    if spec.is_empty() || total == 0 {
        return None;
    }
    let (from, to) = spec.split_once('-')?;
    let (start, end) = if from.is_empty() {
        // Suffix range: last N bytes.
        let n: u64 = to.parse().ok()?;
        if n == 0 {
            return None;
        }
        (total.saturating_sub(n), total - 1)
    } else {
        let start: u64 = from.parse().ok()?;
        if start >= total {
            return None;
        }
        let end = if to.is_empty() {
            total - 1
        } else {
            let e: u64 = to.parse().ok()?;
            if e < start {
                return None;
            }
            e.min(total - 1)
        };
        (start, end)
    };
    Some((start, end))
}

fn text_response(status: StatusCode, body: &'static str) -> Response<Cow<'static, [u8]>> {
    Response::builder()
        .status(status)
        .header(header::CONTENT_TYPE, "text/plain; charset=utf-8")
        .body(Cow::Borrowed(body.as_bytes()))
        .expect("static HTTP response is valid")
}

/// Resolves `relative` under `root_dir`, rejecting any `..`, drive prefix, or root component.
#[must_use]
/// Resolves `candidate` to its real location and returns it only when it still lives under
/// `root_dir` after following links. Keeps a symlink or junction inside a wallpaper folder from
/// serving files elsewhere on the machine.
pub fn canonical_asset_path(root_dir: &Path, candidate: &Path) -> Option<PathBuf> {
    let root = fs::canonicalize(root_dir).ok()?;
    let real = fs::canonicalize(candidate).ok()?;
    real.starts_with(&root).then_some(real)
}

pub fn resolve_safe_path(root_dir: &Path, relative: &str) -> Option<PathBuf> {
    let mut clean = PathBuf::new();
    for comp in Path::new(relative).components() {
        match comp {
            Component::Normal(seg) => clean.push(seg),
            Component::CurDir => {}
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => return None,
        }
    }
    if clean.as_os_str().is_empty() {
        return None;
    }
    Some(root_dir.join(clean))
}

/// Minimal percent-decoder for URL paths (handles `%20` spaces and UTF-8 sequences).
#[must_use]
pub fn percent_decode(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && i + 2 < bytes.len()
            && let (Some(hi), Some(lo)) = (hex_val(bytes[i + 1]), hex_val(bytes[i + 2]))
        {
            out.push((hi << 4) | lo);
            i += 3;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn hex_val(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

/// Maps common web wallpaper file extensions to accurate MIME types.
#[must_use]
pub fn guess_mime_type(path: &Path) -> &'static str {
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .map(str::to_ascii_lowercase);
    match ext.as_deref() {
        Some("html" | "htm") => "text/html; charset=utf-8",
        Some("js" | "mjs") => "application/javascript; charset=utf-8",
        Some("css") => "text/css; charset=utf-8",
        Some("json") => "application/json; charset=utf-8",
        Some("svg") => "image/svg+xml",
        Some("png") => "image/png",
        Some("jpg" | "jpeg") => "image/jpeg",
        Some("gif") => "image/gif",
        Some("webp") => "image/webp",
        Some("ico") => "image/x-icon",
        Some("woff") => "font/woff",
        Some("woff2") => "font/woff2",
        Some("ttf") => "font/ttf",
        Some("otf") => "font/otf",
        Some("mp3") => "audio/mpeg",
        Some("ogg") => "audio/ogg",
        Some("wav") => "audio/wav",
        Some("mp4") => "video/mp4",
        Some("webm") => "video/webm",
        Some("wasm") => "application/wasm",
        Some("glsl" | "vert" | "frag" | "txt") => "text/plain; charset=utf-8",
        _ => "application/octet-stream",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blocks_path_traversal_and_decodes_spaces() {
        let root = Path::new("C:/wallpapers/web1");
        assert_eq!(
            resolve_safe_path(root, "assets/bg image.png"),
            Some(PathBuf::from("C:/wallpapers/web1/assets/bg image.png"))
        );
        assert_eq!(resolve_safe_path(root, "../../Windows/win.ini"), None);
        assert_eq!(percent_decode("/my%20file%20name.js"), "/my file name.js");
        assert_eq!(
            build_entry_url(r".\sub\index.html"),
            "https://frame.localhost/sub/index.html"
        );
    }

    #[test]
    fn maps_common_web_mime_types() {
        assert_eq!(
            guess_mime_type(Path::new("index.html")),
            "text/html; charset=utf-8"
        );
        assert_eq!(
            guess_mime_type(Path::new("app.mjs")),
            "application/javascript; charset=utf-8"
        );
        assert_eq!(
            guess_mime_type(Path::new("shader.wasm")),
            "application/wasm"
        );
    }

    #[test]
    fn parses_byte_ranges_against_file_size() {
        assert_eq!(parse_byte_range("bytes=0-99", 1000), Some((0, 99)));
        assert_eq!(parse_byte_range("bytes=900-", 1000), Some((900, 999)));
        assert_eq!(parse_byte_range("bytes=-100", 1000), Some((900, 999)));
        assert_eq!(parse_byte_range("bytes=0-99999", 1000), Some((0, 999)));
        assert_eq!(parse_byte_range("bytes=10-20, 30-40", 1000), Some((10, 20)));
        assert_eq!(parse_byte_range("bytes=1000-", 1000), None);
        assert_eq!(parse_byte_range("bytes=50-10", 1000), None);
        assert_eq!(parse_byte_range("bytes=0-10", 0), None);
        assert_eq!(parse_byte_range("items=0-10", 1000), None);
    }

    #[test]
    fn serves_partial_content_for_range_requests() {
        let dir = std::env::temp_dir().join("frame-web-range-test");
        let _ = fs::create_dir_all(&dir);
        let file = dir.join("clip.bin");
        fs::write(&file, b"0123456789").unwrap();
        let req = Request::builder()
            .uri("https://frame.localhost/clip.bin")
            .header(header::RANGE, "bytes=2-5")
            .body(Vec::new())
            .unwrap();
        let resp = serve_local_asset(&dir, &req);
        assert_eq!(resp.status(), StatusCode::PARTIAL_CONTENT);
        assert_eq!(resp.headers()[header::CONTENT_RANGE], "bytes 2-5/10");
        assert_eq!(&resp.body()[..], b"2345");

        let full = Request::builder()
            .uri("https://frame.localhost/clip.bin")
            .body(Vec::new())
            .unwrap();
        let resp = serve_local_asset(&dir, &full);
        assert_eq!(resp.status(), StatusCode::OK);
        assert_eq!(resp.headers()[header::ACCEPT_RANGES], "bytes");
        assert_eq!(&resp.body()[..], b"0123456789");

        let bad = Request::builder()
            .uri("https://frame.localhost/clip.bin")
            .header(header::RANGE, "bytes=99-")
            .body(Vec::new())
            .unwrap();
        let resp = serve_local_asset(&dir, &bad);
        assert_eq!(resp.status(), StatusCode::RANGE_NOT_SATISFIABLE);
        assert_eq!(resp.headers()[header::CONTENT_RANGE], "bytes */10");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn canonical_asset_path_rejects_files_outside_the_root() {
        let base = std::env::temp_dir().join("frame-web-bound-test");
        let _ = fs::remove_dir_all(&base);
        let root = base.join("wall");
        fs::create_dir_all(&root).unwrap();
        fs::write(root.join("page.html"), b"ok").unwrap();
        fs::write(base.join("secret.txt"), b"no").unwrap();

        let inside = canonical_asset_path(&root, &root.join("page.html"));
        assert!(inside.is_some());
        let outside = canonical_asset_path(&root, &base.join("secret.txt"));
        assert!(outside.is_none());
        let sneaky = canonical_asset_path(&root, &root.join("..").join("secret.txt"));
        assert!(sneaky.is_none());
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn head_requests_return_headers_without_a_body() {
        let base = std::env::temp_dir().join("frame-web-head-test");
        let _ = fs::remove_dir_all(&base);
        fs::create_dir_all(&base).unwrap();
        fs::write(base.join("page.html"), b"hello head").unwrap();
        let req = Request::builder()
            .method("HEAD")
            .uri("/page.html")
            .body(Vec::new())
            .unwrap();
        let res = serve_local_asset(&base, &req);
        assert_eq!(res.status(), StatusCode::OK);
        assert_eq!(res.headers().get(header::CONTENT_LENGTH).unwrap(), "10");
        assert!(res.body().is_empty());
        let _ = fs::remove_dir_all(&base);
    }
}
