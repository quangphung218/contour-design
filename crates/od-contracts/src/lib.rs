//! Wire types shared by the daemon (`od-server`), the CLI (`od-cli`) and the UI.
//!
//! Field names follow the original app's JSON (camelCase) so existing clients
//! and fixtures keep working. Every type here is plain data: no I/O, no
//! validation beyond what serde enforces.

pub mod agent_w3;
pub mod artifact;
pub mod byok_presets;
pub mod c2;
pub mod checkpoints;
pub mod comments;
pub mod content;
pub mod error;
pub mod file_ops;
pub mod files;
pub mod glob;
pub mod late_content;
pub mod left_out;
pub mod missing_files;
pub mod name_order;
pub mod next_step;
pub mod page_fit;
pub mod preview_tools;
pub mod projects;
pub mod runs;
pub mod speaker_notes;
pub mod srcset;
pub mod system;
pub mod text_fold;
pub mod usage;

pub use agent_w3::*;
pub use c2::*;
pub use checkpoints::*;
pub use comments::*;
pub use content::*;
pub use error::*;
pub use file_ops::*;
pub use files::*;
pub use preview_tools::*;
pub use projects::*;
pub use runs::*;
pub use system::*;
pub use usage::*;

/// Deserializes a field that distinguishes "absent" from "explicit null".
///
/// Use with `#[serde(default, deserialize_with = "od_contracts::double_option")]`
/// on an `Option<Option<T>>`: absent → `None`, `null` → `Some(None)`,
/// value → `Some(Some(v))`. PATCH bodies need this to clear a column.
///
/// # Errors
/// Returns the inner deserializer's error when the value has the wrong type.
pub fn double_option<'de, T, D>(deserializer: D) -> Result<Option<Option<T>>, D::Error>
where
    T: serde::Deserialize<'de>,
    D: serde::Deserializer<'de>,
{
    serde::Deserialize::deserialize(deserializer).map(Some)
}
