//! The Library screens of the Contour UI (#581): plugins, design systems,
//! media and the manage lists. They use only `od-ui-core`, never the
//! Studio, so cargo builds this crate beside the rest of `od-ui`.
//! `super::api` and `crate::i18n` keep their paths from `od-ui/src/app`.

use od_ui_core::{
    Shell, ago, api, desktop, downloads, focus, icons, leave_guard, lib_ui, menu_scrim, tasks,
    visible,
};
use od_ui_model::{i18n, intent, markdown, media_error, settings};

pub mod ds_create;
pub mod ds_page;
pub mod manage;
pub mod media_page;
pub mod plugins_page;
