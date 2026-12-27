//! The app icon the studio shows everywhere it appears: window icons, the tray,
//! the sidebar tile and the selector header. `icon_art.rs` draws the four designs
//! (R1, R2, R4, R5) in the chosen colour; a user-supplied image, when set, is the
//! master instead. One 512 px master per style, cached and re-shared.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, OnceLock};

use gpui_kit::RenderImage;

use crate::icon_art::{self, IconDesign};
use crate::state::Settings;

pub const MASTER: u32 = icon_art::ART;

struct State {
    design: IconDesign,
    colour: Option<u32>,
    custom: Option<PathBuf>,
    master: Option<image::RgbaImage>,
    rendered: Option<Arc<RenderImage>>,
    previews: HashMap<(IconDesign, Option<u32>), Arc<RenderImage>>,
}

fn state() -> &'static Mutex<State> {
    static CELL: OnceLock<Mutex<State>> = OnceLock::new();
    CELL.get_or_init(|| {
        Mutex::new(State {
            design: IconDesign::parse(icon_art::DEFAULT_DESIGN),
            colour: None,
            custom: None,
            master: None,
            rendered: None,
            previews: HashMap::new(),
        })
    })
}

/// The master as GPUI's `RenderImage`. GPUI's frames are already BGRA.
fn render(img: &image::RgbaImage) -> Arc<RenderImage> {
    let (w, h) = img.dimensions();
    let mut bgra = image::RgbaImage::new(w, h);
    for (src, dst) in img.pixels().zip(bgra.pixels_mut()) {
        dst.0 = [src.0[2], src.0[1], src.0[0], src.0[3]];
    }
    Arc::new(RenderImage::new(vec![image::Frame::new(bgra)]))
}

/// Decodes a user image and centre-crops it to a square 512 px master.
fn load_custom(path: &std::path::Path) -> Option<image::RgbaImage> {
    let img = image::open(path).ok()?.into_rgba8();
    let (w, h) = img.dimensions();
    let side = w.min(h);
    let (x, y) = ((w - side) / 2, (h - side) / 2);
    let square = image::imageops::crop_imm(&img, x, y, side, side).to_image();
    Some(image::imageops::resize(
        &square,
        MASTER,
        MASTER,
        image::imageops::FilterType::Lanczos3,
    ))
}

fn build_master(design: IconDesign, colour: Option<u32>, custom: Option<&std::path::Path>) -> Option<image::RgbaImage> {
    if let Some(p) = custom {
        if let Some(img) = load_custom(p) {
            return Some(img);
        }
    }
    let raw = icon_art::render_rgba(design, colour);
    image::RgbaImage::from_raw(MASTER, MASTER, raw)
}

/// Sets the live style (design, tile colour, custom image), dropping the cached
/// renders so the next call draws the new one. True when the style changed.
pub fn set_style(design: IconDesign, colour: Option<u32>, custom: Option<PathBuf>) -> bool {
    let mut st = state().lock().unwrap_or_else(|e| e.into_inner());
    if st.design == design && st.colour == colour && st.custom == custom {
        return false;
    }
    st.design = design;
    st.colour = colour;
    st.custom = custom;
    st.master = None;
    st.rendered = None;
    st.previews.clear();
    true
}

/// Sets the live style from the studio settings (design name, `#RRGGBB` colour,
/// custom image file name under the state dir's `icons` folder).
pub fn apply_settings(s: &Settings) -> bool {
    let design = IconDesign::parse(&s.icon_design);
    let colour = crate::state::parse_hex_color(&s.icon_color);
    let custom = if s.icon_custom.trim().is_empty() {
        None
    } else {
        Some(crate::state::dir().join("icons").join(s.icon_custom.trim()))
    };
    set_style(design, colour, custom)
}

/// The current master (custom image when it loads, else the rendered design).
pub fn master() -> Option<image::RgbaImage> {
    let mut st = state().lock().unwrap_or_else(|e| e.into_inner());
    if let Some(m) = &st.master {
        return Some(m.clone());
    }
    let m = build_master(st.design, st.colour, st.custom.as_deref())?;
    st.master = Some(m.clone());
    Some(m)
}

/// The current master as a GPUI image (cached per style).
pub fn mark() -> Option<Arc<RenderImage>> {
    let mut st = state().lock().unwrap_or_else(|e| e.into_inner());
    if let Some(r) = &st.rendered {
        return Some(r.clone());
    }
    let m = match &st.master {
        Some(m) => m.clone(),
        None => {
            let m = build_master(st.design, st.colour, st.custom.as_deref())?;
            st.master = Some(m.clone());
            m
        }
    };
    let img = render(&m);
    st.rendered = Some(img.clone());
    Some(img)
}

/// The favicon-size tile (same master).
pub fn mark_small() -> Option<Arc<RenderImage>> {
    mark()
}

/// A design/colour preview for the App icon picker (cached).
pub fn preview(design: IconDesign, colour: Option<u32>) -> Option<Arc<RenderImage>> {
    let mut st = state().lock().unwrap_or_else(|e| e.into_inner());
    if let Some(hit) = st.previews.get(&(design, colour)) {
        return Some(hit.clone());
    }
    let m = build_master(design, colour, None)?;
    let img = render(&m);
    st.previews.insert((design, colour), img.clone());
    Some(img)
}

/// The current master as BGRA rows at `size`x`size` (native HICONs).
pub fn mark_bgra(size: u32) -> Option<(u32, u32, Vec<u8>)> {
    let master = master()?;
    let side = size.max(1);
    let scaled = image::imageops::resize(&master, side, side, image::imageops::FilterType::Lanczos3);
    let mut bgra = Vec::with_capacity((side * side * 4) as usize);
    for px in scaled.pixels() {
        bgra.extend_from_slice(&[px[2], px[1], px[0], px[3]]);
    }
    Some((side, side, bgra))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bgra_has_the_requested_size_and_alpha() {
        set_style(IconDesign::R5, None, None);
        let (w, h, bytes) = mark_bgra(32).expect("master");
        assert_eq!((w, h), (32, 32));
        assert_eq!(bytes.len(), 32 * 32 * 4);
        assert!(bytes.chunks_exact(4).any(|p| p[3] > 200));
        assert!(bytes.chunks_exact(4).any(|p| p[3] == 0));
    }

    #[test]
    fn previews_exist_for_every_design() {
        for d in IconDesign::ALL {
            assert!(preview(d, None).is_some(), "{d:?}");
        }
        assert!(preview(IconDesign::R1, Some(0xFFB020)).is_some());
    }
}
