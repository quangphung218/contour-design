//! The Studio of the Contour UI (#581): chat, composer, preview and its
//! tools, files, comments, edit mode. It uses only `od-ui-core`, never
//! the Library screens, so cargo builds it beside them.
//! `super::api` and `crate::i18n` keep their paths from `od-ui/src/app`.

use leptos::prelude::*;
use od_ui_core::{
    Shell, ago, api, bridge, desktop, downloads, drafts, focus, icons, lazy_frame, leave_guard,
    lib_ui, menu_scrim, native_shell, sse, store_flag, stored_flag, tasks, visible,
};
use od_ui_model::{
    chat, comment_board, element_name, events, file_tree, fuzzy, guide, handoff, highlight, i18n,
    jury_replay, manual_model, markdown, media_row, mention, models, names, page_colors,
    preview_bridge, question_form, ruler, scroll_follow, settings, sketch_model, speaker_notes,
    strip, toolbox, workspace,
};

pub mod agent_w3;
mod capture;
mod chat_ops;
mod chat_view;
mod comments_panel;
mod compare;
mod compare_frames;
pub mod composer;
mod deck;
mod doc_view;
mod edit_cards;
mod edit_colors;
mod edit_font;
mod edit_handles;
mod edit_menu;
mod edit_names;
mod edit_picture;
mod edit_preview;
mod edit_ruler;
mod edit_strip;
mod export_extra;
pub mod export_menu;
mod file_state;
mod files_panel;
mod find_panel;
mod follow;
mod keep_row;
pub mod library_picker;
mod manual_edit;
mod media_rows;
pub mod presenter;
mod preview_comments;
mod preview_tools;
mod project_actions;
mod recovery_tip;
pub mod shortcuts;
mod sketch;
pub mod studio;
pub mod switcher;
pub mod terminal;
mod turn_card;
mod turn_compare;
mod undo_turn;
mod versions;

/// App-wide state of the Studio, beside [`Shell`]: its types are not
/// known to `od-ui-core` (#581). `od-ui` provides it with the shell.
#[derive(Clone, Copy)]
pub struct AppSlots {
    /// The open Studio, whose commands the palette adds.
    pub studio: RwSignal<Option<studio::StudioCtx>>,
    /// Exports still running, whichever screen shows (QA-075).
    pub exports: export_menu::Exports,
}

impl AppSlots {
    pub fn get() -> Self {
        expect_context::<Self>()
    }
}
