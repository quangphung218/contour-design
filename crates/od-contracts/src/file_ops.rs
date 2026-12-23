//! Files panel operations beyond single files: folders, a ZIP of selected
//! files, and saving a project file as a user design template.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FoldersResponse {
    /// Project-relative folder paths, sorted; empty folders included.
    pub folders: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CreateFolderRequest {
    pub path: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FolderResponse {
    /// The folder as stored (sanitized).
    pub folder: String,
}

/// `POST move-folder`: folder `from` becomes exactly `to`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MoveFolderRequest {
    pub from: String,
    pub to: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MoveFolderResponse {
    pub folder: String,
    /// Listed files that moved with it.
    pub files: usize,
}

/// The most bytes of files the UI asks a ZIP of (`maxBytes`): it holds the
/// whole ZIP in memory to save it, and a browser's WASM memory ends the page
/// some way past this. `od export` has no such limit.
pub const UI_ZIP_MAX_BYTES: u64 = 1024 * 1024 * 1024;

/// `POST archive/selection`: a ZIP of these files and folders, paths kept.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ArchiveSelectionRequest {
    /// A folder ends with `/`: the ZIP takes all of it.
    pub files: Vec<String>,
    /// Refused (`ARCHIVE_TOO_LARGE`) when the files are larger together.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_bytes: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SaveTemplateRequest {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    /// The HTML file the template starts from (its `example.html`).
    pub file_name: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SaveTemplateResponse {
    /// Id of the new user design template.
    pub id: String,
}

/// `GET office-text/<path>`: the readable text of a docx, pptx or xlsx.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OfficeTextResponse {
    /// `document`, `presentation` or `spreadsheet`.
    pub kind: String,
    pub sections: Vec<OfficeSection>,
}

/// A slide, a sheet, or the whole document.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OfficeSection {
    pub title: String,
    pub text: String,
}
