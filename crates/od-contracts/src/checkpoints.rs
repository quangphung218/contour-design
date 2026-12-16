//! A turn's checkpoint (#525): what one agent turn changed in its project,
//! and whether "Undo this turn" (or Redo) can take it back.

use serde::{Deserialize, Serialize};

/// Where a turn's checkpoint stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CheckpointState {
    /// The turn is still going: nothing to undo yet.
    Running,
    /// The turn ended; its changes are on disk (Undo).
    Done,
    /// An undo was cut short (the app stopped): Undo again finishes it.
    Undoing,
    /// Undone (Redo).
    Undone,
    /// A redo was cut short: Redo again finishes it.
    Redoing,
    /// No checkpoint was taken for this turn ([`TurnCheckpoint::reason`]).
    None,
}

/// What a turn did to one file.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ChangeKind {
    Added,
    Modified,
    Deleted,
}

/// Why an undo or redo left a file as it was.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SkipReason {
    /// The file changed since the turn (a later turn, an edit): never
    /// written over.
    ChangedSince,
    /// The app wrote it during the turn (an upload, a Save, a restore):
    /// not the agent's to take back.
    WrittenByApp,
    /// Its saved bytes are gone or no longer what was saved.
    MissingBlob,
    /// The record names no path of the project.
    BadPath,
    /// What is there is no file that can be read (a link, a FIFO).
    Unreadable,
    /// Another file now has its name (in another case).
    NameTaken,
    /// A page whose version could not be recorded: put back as it was.
    History,
    /// The trash could not take it.
    Trash,
    /// The disk refused the write.
    Failed,
    /// Over 25 MB: its bytes are not kept, so it cannot be undone (#565).
    TooLarge,
}

/// One file a turn changed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CheckpointChange {
    pub path: String,
    pub kind: ChangeKind,
    /// The app wrote it during the turn: an undo leaves it.
    #[serde(default)]
    pub app_written: bool,
    /// Over 25 MB on one side: its bytes are not kept, so undo and redo
    /// leave it (#565).
    #[serde(default)]
    pub too_large: bool,
    /// The file no longer holds the bytes of the side the turn stands on
    /// (after for `done`, before for `undone`): an undo or redo leaves it
    /// (#599). Set only when asked (`GET …/checkpoint?changed=1`).
    #[serde(default)]
    pub changed_since: bool,
    /// The bytes of the side the other keep goes to are not there to
    /// read (before for `done`, after for `undone`): that undo or redo
    /// would leave the file, so Compare offers no such keep (#599). Set
    /// only when asked (`GET …/checkpoint?changed=1`).
    #[serde(default)]
    pub missing_blob: bool,
}

/// A file an undo or redo left as it was.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SkippedFile {
    pub path: String,
    pub reason: SkipReason,
}

/// `GET /api/runs/{id}/checkpoint`, and the answer of its undo and redo.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TurnCheckpoint {
    pub run_id: String,
    pub project_id: String,
    pub state: CheckpointState,
    /// Why there is none (`slow`, `too_large`, `too_many`, `error`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    /// Another run of the project went at the same time: its changes
    /// cannot be told apart, so this turn cannot be undone.
    #[serde(default)]
    pub overlapped: bool,
    #[serde(default)]
    pub changes: Vec<CheckpointChange>,
    /// The files the last undo took back (what a redo puts again).
    #[serde(default)]
    pub undone: Vec<String>,
    /// The files the last undo or redo left as they were.
    #[serde(default)]
    pub skipped: Vec<SkippedFile>,
}

/// One side of a file a turn changed (#599: Compare).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TurnSide {
    /// The file before the turn (Keep A: Undo).
    Before,
    /// The file after the turn (Keep B).
    After,
}

/// What one side of a changed file is, as `GET
/// /api/runs/{id}/checkpoint/file` reads it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SideStatus {
    /// Its saved bytes, read and hashed again.
    Present,
    /// No file on that side (added: no before; deleted: no after).
    Absent,
    /// Its bytes are not there to read: never saved (over 25 MB), gone,
    /// a link or no file, or no longer what was saved.
    Unavailable,
}

/// `GET /api/runs/{id}/checkpoint/file?path=&side=`: one side of a file a
/// turn changed. Only reads.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TurnSideFile {
    pub path: String,
    pub side: TurnSide,
    pub status: SideStatus,
    /// The text, when `present` and UTF-8; a page with `compare=1` holds
    /// the compare script (linked scrolling). None for a page the turn did
    /// not change (#602): its frame reads it from `frame_url`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub content: Option<String>,
    /// The compare script went in (`compare=1` on a page).
    #[serde(default)]
    pub bridged: bool,
    /// Where Compare's frame loads the page from (`compare=1` on a page
    /// `present`, #602): under a preview scope, so its CSS, images, fonts
    /// and scripts load as the turn left them (or had them) beside it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub frame_url: Option<String>,
}

/// `GET /api/runs/{id}/checkpoint/diff?path=`: the line diff of a page
/// from before (A) to after (B) one turn, as Compare's Source tab shows it
/// (the fields of [`crate::VersionDiffResponse`] but the versions). A side
/// with no file is empty; a page the turn left is the same on both sides.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TurnDiffResponse {
    pub rows: Vec<crate::DiffRow>,
    pub added: u32,
    pub removed: u32,
    /// As [`crate::VersionDiffResponse::changed_slides`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub changed_slides: Option<Vec<u32>>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub approximate: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub truncated: bool,
}
