//! Contour UI state with no browser (spec 5.3): the pure modules of od-ui.
//! No Leptos, `web_sys` or `wasm_bindgen` here, so `cargo test -p od-ui-model`
//! builds natively without the app. od-ui re-exports every module under its
//! old path (`od_ui::chat`, `crate::fuzzy` in `od-ui/src/app`).

pub mod brand_step;
pub mod byok;
pub mod chat;
pub mod comment_board;
pub mod element_name;
pub mod events;
pub mod file_tree;
pub mod fuzzy;
pub mod guide;
pub mod handoff;
pub mod highlight;
pub mod i18n;
pub mod intent;
pub mod jury_replay;
pub mod manual_model;
pub mod markdown;
pub mod media_error;
pub mod media_row;
pub mod memory_toast;
pub mod mention;
pub mod models;
pub mod names;
pub mod page_colors;
pub mod preview_bridge;
pub mod project_panel;
pub mod question_form;
pub mod ruler;
pub mod schedule;
pub mod scroll_follow;
pub mod settings;
pub mod sketch_model;
pub mod speaker_notes;
pub mod strip;
pub mod template_find;
pub mod toolbox;
pub mod turns;
pub mod usage;
pub mod workspace;
