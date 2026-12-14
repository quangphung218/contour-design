//! The part of the Contour UI every screen uses (#581): the shared
//! [`Shell`] context, the daemon API and its events, tasks, icons, menus,
//! focus and the leave guard. The screens live in `od-ui-library` and
//! `od-ui`; this crate knows none of them.
//! The model's modules keep their paths here too (`crate::i18n`).

use od_ui_model::{events, i18n, preview_bridge, settings, turns};

pub mod api;
pub mod bridge;
pub mod desktop;
pub mod downloads;
pub mod drafts;
pub mod focus;
pub mod icons;
pub mod lazy_frame;
pub mod leave_guard;
pub mod lib_ui;
pub mod menu_scrim;
pub mod native_shell;
mod shell;
pub mod sse;
pub mod tasks;
pub mod visible;

pub use shell::Shell;

/// The sources of the UI, from `crates/`: this crate and the crates of the
/// screens. The scans in the tests (`tasks`, `focus`) read them all.
#[cfg(test)]
const UI_SRC: [&str; 4] = [
    "od-ui-core/src",
    "od-ui-library/src",
    "od-ui-studio/src",
    "od-ui/src",
];

use i18n::{T, t, tf};

/// Product name shown in the UI (docs/brand.md).
pub const APP_NAME: &str = "Contour";

/// Relative "x min ago" from epoch milliseconds.
pub fn ago(ms: i64) -> String {
    let now = js_sys::Date::now() as i64;
    let mins = (now - ms).max(0) / 60_000;
    match mins {
        0 => t(T::JustNow).to_owned(),
        1..=59 => tf(T::MinAgo, &[&mins.to_string()]),
        60..=1439 => tf(T::HoursAgo, &[&(mins / 60).to_string()]),
        _ => tf(T::DaysAgo, &[&(mins / 1440).to_string()]),
    }
}

/// A yes/no the user chose, kept in `localStorage` under `key`.
pub fn stored_flag(key: &str) -> Option<bool> {
    let storage = web_sys::window()?.local_storage().ok()??;
    storage.get_item(key).ok()?.map(|v| v == "1")
}

/// Keeps a yes/no under `key` in `localStorage`.
pub fn store_flag(key: &str, on: bool) {
    if let Some(Ok(Some(storage))) = web_sys::window().map(|w| w.local_storage()) {
        let _ = storage.set_item(key, if on { "1" } else { "0" });
    }
}
