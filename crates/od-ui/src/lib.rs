//! Contour UI (spec 5.3): a Leptos CSR app compiled to WASM by trunk and
//! served by the daemon. Pure state lives in the crate `od-ui-model` and is
//! tested natively there; the browser-only parts live under [`app`].
//! The model's modules keep their old paths (`crate::fuzzy`, `od_ui::chat`).

pub use od_ui_model::{
    brand_step, byok, chat, comment_board, element_name, events, file_tree, fuzzy, guide, handoff,
    highlight, i18n, intent, jury_replay, manual_model, markdown, media_error, media_row,
    memory_toast, mention, models, preview_bridge, project_panel, question_form, schedule,
    scroll_follow, settings, sketch_model, speaker_notes, template_find, toolbox, turns, usage,
    workspace,
};

pub mod app;
