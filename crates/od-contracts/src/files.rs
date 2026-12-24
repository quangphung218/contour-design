use crate::{FollowedPlace, HeldPlace, SourceEdit};
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// The key under which two names of one folder are one file, on every
/// disk: NFC (macOS may send `mẫu` decomposed, and APFS takes both forms
/// as one name), then full case folding, then NFC again. That is how APFS
/// compares names: `ß` and `SS`, `ſ` and `s`, `ς` and `σ`, `µ` and `μ`
/// are one name there, which a lowercase key keeps apart
/// (`tests/name_key_prop.rs` checks every pair of U+0000–U+FFFF against
/// the disk on macOS). Linux tells them all apart, so a check by `==`
/// there lets a project hold two files that are one on a Mac or once
/// synced (#225, #242). NTFS folds fewer (`ß` is not `SS`): there the key
/// refuses a name the disk would take, never the other way. Every check
/// whether a user's file or folder name is taken goes through this key, on
/// the daemon and in the app (`od-store/tests/name_key.rs` refuses any
/// other). Works on whole paths: `/` stays itself.
#[must_use]
pub fn name_key(name: &str) -> String {
    use unicode_normalization::UnicodeNormalization as _;
    let mut folded = String::with_capacity(name.len());
    for c in name.nfc() {
        fold_into(&mut folded, c);
    }
    folded.nfc().collect()
}

/// `c` full case folded onto `out`. `caseless` folds by Unicode 16; a
/// letter cased since (U+A7CE and U+A7CF, U+A7D2…U+A7D5 in Unicode 17,
/// one name on APFS) it leaves as it is, so such a letter folds to its
/// lowercase, when that one folds to itself (not Cherokee, whose small
/// letters fold to the capitals).
fn fold_into(out: &mut String, c: char) {
    use caseless::Caseless as _;
    let start = out.len();
    out.extend(std::iter::once(c).default_case_fold());
    let left_as_is = out[start..].chars().eq(std::iter::once(c));
    if left_as_is && c.to_lowercase().default_case_fold().eq(c.to_lowercase()) {
        out.truncate(start);
        out.extend(c.to_lowercase());
    }
}

/// Coarse viewer bucket for a project file, derived from its extension.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum FileKind {
    Html,
    Sketch,
    Image,
    Video,
    Audio,
    Text,
    Code,
    Pdf,
    Document,
    Presentation,
    Spreadsheet,
    Binary,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectFile {
    /// Project-relative path with `/` separators.
    pub name: String,
    pub path: String,
    #[serde(rename = "type")]
    pub entry_type: String,
    pub size: u64,
    /// Modification time, Unix epoch milliseconds.
    pub mtime: f64,
    pub kind: FileKind,
    pub mime: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub artifact_kind: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub artifact_manifest: Option<Value>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FilesResponse {
    pub files: Vec<ProjectFile>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ContentEncoding {
    #[default]
    Utf8,
    Base64,
}

/// `POST /api/projects/:id/files` with a JSON body.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WriteFileRequest {
    pub name: String,
    pub content: String,
    #[serde(default)]
    pub encoding: ContentEncoding,
    /// Defaults to `true`; `false` returns 409 when the file exists.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub overwrite: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub artifact_manifest: Option<Value>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FileResponse {
    pub file: ProjectFile,
}

/// `POST /api/projects/:id/files/rename`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RenameFileRequest {
    pub from: String,
    pub to: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UploadedFile {
    pub name: String,
    pub path: String,
    pub size: u64,
    pub mtime: f64,
    pub original_name: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct UploadResponse {
    pub files: Vec<UploadedFile>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum VersionSource {
    Ai,
    Manual,
    Restore,
    Sync,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PromptSource {
    Message,
    Project,
    Manual,
    Restore,
}

/// One entry of a file's version history (HTML files only).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FileVersion {
    pub id: String,
    pub file_name: String,
    pub version: u32,
    pub label: String,
    pub created_at: i64,
    pub source: VersionSource,
    pub prompt: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prompt_source: Option<PromptSource>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub restore_from_version_id: Option<String>,
    pub size: u64,
    pub mime: String,
    pub kind: FileKind,
    pub current: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub content_digest: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent_version_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FileVersionsResponse {
    pub file: ProjectFile,
    pub versions: Vec<FileVersion>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CreateVersionRequest {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prompt: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<VersionSource>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct VersionResponse {
    pub version: FileVersion,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct VersionContentResponse {
    pub version: FileVersion,
    pub content: String,
    /// `?compare=1`: `content` carries the preview bridge and the compare
    /// script (linked scrolling, slides). False for a page too large for
    /// them, which then shows as it is.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub bridged: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RestoreVersionRequest {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prompt: Option<String>,
    /// Restore only while the file still holds this version's content
    /// (manual-edit undo and redo); otherwise 409.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expect_version_id: Option<String>,
    /// The elements changes not written yet are kept for, as in
    /// [`SourceEditRequest::held`](crate::SourceEditRequest::held). Followed
    /// only with `expect_version_id` (the page they are on) and `edits`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub held: Vec<HeldPlace>,
    /// The edits of the step undone or redone. When they moved no element
    /// (texts, styles, attributes) and do make one version of the other,
    /// the held elements are still the same ones.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub edits: Vec<SourceEdit>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RestoreVersionResponse {
    pub file: ProjectFile,
    pub version: FileVersion,
    /// The held elements that were still the same right before the restore,
    /// and where it left them. One not here keeps the place it had.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub followed: Vec<FollowedPlace>,
}

/// The most hits one project search answers by default
/// (`GET /api/projects/{id}/search`); `limit` takes up to
/// [`MAX_SEARCH_LIMIT`].
pub const DEFAULT_SEARCH_HITS: usize = 500;
/// The most `limit` a project search takes.
pub const MAX_SEARCH_LIMIT: usize = 1000;

/// One place a project search found its text (#529). `line` and `col` count
/// from 1, `col` and `len` in chars of the line; `preview` is the line cut
/// around the match, which starts at char `preview_start` of it.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SearchHit {
    pub path: String,
    pub line: usize,
    pub col: usize,
    pub len: usize,
    pub preview: String,
    pub preview_start: usize,
    /// For a page: the element holding the match, as the preview bridge
    /// names one (`od:mark`); none when the source cannot say it surely.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub selector: Option<String>,
}

/// `GET /api/projects/{id}/search`: the hits in path order (natural, as
/// the Files tree), then line;
/// `truncated` when more were there than `limit`; `files` the text files
/// searched.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SearchResponse {
    pub hits: Vec<SearchHit>,
    pub truncated: bool,
    pub files: usize,
}

/// What a row of a version diff shows (`GET …/versions/diff`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum DiffRowKind {
    /// A line both versions hold.
    Same,
    /// A line only A holds.
    Removed,
    /// A line only B holds.
    Added,
    /// `count` lines both hold, folded.
    Folded,
}

/// One row of a version diff. Line numbers count from 1; a folded row
/// carries the first line of the run on each side.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DiffRow {
    pub kind: DiffRowKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub a_line: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub b_line: Option<u32>,
    /// The line, without its line break; empty for a folded row.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub text: String,
    /// Lines folded (a folded row only).
    #[serde(default, skip_serializing_if = "is_zero")]
    pub count: u32,
}

fn is_zero(n: &u32) -> bool {
    *n == 0
}

/// `GET …/files/<file>/versions/diff?a=<vid>&b=<vid>`: the line diff of
/// version A to version B.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VersionDiffResponse {
    pub a: FileVersion,
    pub b: FileVersion,
    pub rows: Vec<DiffRow>,
    pub added: u32,
    pub removed: u32,
    /// The slide places (from 0) whose source differs between A and B, or
    /// that only one of them has; `None` unless both are decks.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub changed_slides: Option<Vec<u32>>,
    /// The diff gave up on the fewest changes to stay in its time budget:
    /// still a true diff, maybe with more lines marked than changed.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub approximate: bool,
    /// Rows past the most sent were left out; `added` and `removed` still
    /// count every line.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub truncated: bool,
}
