//! Unit tests for the modules the studio binary is assembled from.
//!
//! Tests live beside their code (`#[cfg(test)] mod tests`), but building the
//! whole 48k-line GPUI binary as a `--test` target overflows rustc's default
//! thread stack (`0xc00000fd`) before any test runs. This integration target
//! includes the tested modules without `studio.rs` and the UI pages that need
//! `crate::Studio`; the modules keep their own tests.
#![allow(dead_code, unused_imports, unused_variables)]

// Modules reach the GPUI facade as `crate::gpui`. Import only that module:
// `use gpui_kit::*` would also bring in gpui-kit's `test` attribute macro,
// which shadows Rust's `#[test]` and makes every unit test expand through it.
pub use gpui_kit::gpui;
use state::file_name;

#[path = "../src/app_icon.rs"]
mod app_icon;
#[path = "../src/brand.rs"]
mod brand;
#[path = "../src/cache.rs"]
mod cache;
#[path = "../src/diagnostics.rs"]
mod diagnostics;
#[path = "../src/engine.rs"]
mod engine;
#[path = "../src/ffmpeg.rs"]
mod ffmpeg;
#[path = "../src/fit.rs"]
mod fit;
#[path = "../src/hotkey.rs"]
mod hotkey;
#[path = "../src/i18n.rs"]
mod i18n;
#[path = "../src/icon_art.rs"]
mod icon_art;
#[path = "../src/instance.rs"]
mod instance;
#[path = "../src/layout.rs"]
mod layout;
#[path = "../src/look_file.rs"]
mod look_file;
#[path = "../src/media_jobs.rs"]
mod media_jobs;
#[path = "../src/motion.rs"]
mod motion;
#[path = "../src/palette.rs"]
mod palette;
#[path = "../src/ui/preferences_nav.rs"]
mod preferences_nav;
#[path = "../src/ui/liquid.rs"]
mod ui_liquid;
#[path = "../src/ui/palette.rs"]
mod ui_palette;
#[path = "../src/resident.rs"]
mod resident;
#[path = "../src/social_links.rs"]
mod social_links;
#[path = "../src/state.rs"]
mod state;
#[path = "../src/store.rs"]
mod store;
#[path = "../src/tray.rs"]
mod tray;
#[path = "../src/tray_menu.rs"]
mod tray_menu;
#[path = "../src/updater.rs"]
mod updater;
#[path = "../src/we_library.rs"]
mod we_library;
#[path = "../src/we_props.rs"]
mod we_props;
#[path = "../src/workshop.rs"]
mod workshop;
#[path = "../src/workshop_meta.rs"]
mod workshop_meta;
