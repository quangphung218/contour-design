//! Persistent state for Contour: the SQLite database, the data
//! directory layout, project folders, file version history, and the safe
//! path resolution every file operation goes through.

#[cfg(test)]
mod agent_write_tests;
pub mod chat;
pub mod checkpoints;
pub mod comment_pages;
pub mod comments;
pub mod data_dir;
pub mod db;
pub mod drafts;
pub mod edit;
pub mod error;
pub mod files;
#[cfg(test)]
mod history_tests;
#[cfg(test)]
mod kept_tests;
mod leftover;
pub mod manage;
pub mod memory;
pub mod memory_index;
#[cfg(test)]
mod name_key_tests;
pub mod paths;
#[cfg(all(test, unix))]
mod race_tests;
pub mod search;
pub mod setup;
#[cfg(test)]
mod staged_tests;
pub mod store;
pub mod usage;
pub mod versions;

pub use chat::{AgentSession, NewTurn};
pub use checkpoints::{
    CompareFile, KeepPlan, NoPoint, Point, PointChange, PointSide, SideBytes, TurnPoint,
};
pub use comment_pages::{Rebase, Rebased, SlideFollow};
pub use data_dir::{
    DATA_DIR_ENV, DATA_DIR_NAME, DataDir, LEGACY_DATA_DIR_NAME, migrate_legacy_root,
};
pub use error::{Result, StoreError};
pub use files::ProjectRoot;
pub use memory::memory_from_message;
pub use store::{PROJECT_MANIFEST_PATH, Store, TEST_TRASH};

/// Current time as Unix epoch milliseconds.
#[must_use]
pub fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_millis()).unwrap_or(i64::MAX))
}
