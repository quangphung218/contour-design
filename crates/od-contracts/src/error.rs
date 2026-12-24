use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// Machine-readable error code carried in every non-2xx JSON body.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
#[non_exhaustive]
pub enum ErrorCode {
    BadRequest,
    Unauthorized,
    Forbidden,
    NotFound,
    ProjectNotFound,
    FileNotFound,
    VersionNotFound,
    FileExists,
    Conflict,
    PathEscape,
    PayloadTooLarge,
    InternalError,
    RunNotFound,
    AgentNotFound,
    AgentUnavailable,
    ConversationNotFound,
    /// `clientRequestId` reused for a different request.
    IdempotencyConflict,
    /// Steer: the runtime has no steering channel.
    RuntimeUnsupported,
    /// Steer: the run already ended.
    RunTerminal,
    /// Steer: the stdin of the agent is already closed.
    StdinClosed,
    /// Export: the source cannot be bundled (missing dependency, bad HTML).
    ValidationFailed,
    /// Export: the entry file is not HTML.
    UnsupportedMediaType,
    /// MP4 export: the file is not a HyperFrames composition (no
    /// `[data-composition-id]` root), so the project is not a motion film.
    NotAComposition,
    /// Export: Chrome is missing or the render failed.
    UpstreamUnavailable,
    /// The OS refused a write (read-only folder or volume); the message
    /// names the folder when known.
    NoWritePermission,
    /// The OS refused a read (a file or folder the user cannot read).
    NoReadPermission,
    /// The disk is full.
    StorageFull,
    /// A delete the system's trash cannot take (none on this system or
    /// disk); nothing was deleted. The app asks, then sends it again with
    /// `?permanent=true` (#449).
    TrashUnavailable,
    // A refusal the user reads in their own language: the UI words it
    // from the code and `params`, never from the English `message` (#441).
    /// The file or folder name is not allowed (empty, `..`, a reserved or
    /// absolute path).
    InvalidFileName,
    /// The path is in a hidden folder or one of Contour's own
    /// (`.open-design`, `.file-versions`): not a file of the design (#514).
    ReservedFileName,
    /// The disk refuses the name: too long, or not allowed there;
    /// `params.name` when known (#514).
    FileNameTooLong,
    /// Not a ZIP archive, or one that cannot be read. No `params`: the
    /// zip library's own words stay in `message`.
    NotAnArchive,
    /// The ZIP archive is encrypted.
    ArchiveEncrypted,
    /// An entry of the ZIP cannot be taken (unsafe path, unsupported
    /// compression); `params.name`.
    ArchiveEntryRefused,
    /// The ZIP has more files than allowed; `params.max`.
    ArchiveTooManyFiles,
    /// The ZIP, or its files together, is larger than allowed;
    /// `params.maxMb`.
    ArchiveTooLarge,
    /// One file is larger than allowed; `params.name`, `params.maxMb`.
    FileTooLarge,
    /// Two files would land on one name (on a case-insensitive disk);
    /// `params.a`, `params.b`.
    NamesCollide,
    /// The ZIP has no HTML page to open the project on.
    NoHtmlEntry,
    /// An Office file (docx, pptx, xlsx) that cannot be read.
    OfficeUnreadable,
    /// An upload of a kind not taken there (a design system takes images
    /// and fonts); `params.name`.
    FileTypeRefused,
    /// "Undo this turn" (or Redo) cannot run now; `params.reason`:
    /// `running` (a run of the project is going), `overlapped` (another
    /// run went at the same time), `state` (already undone, not undone),
    /// `none` (no checkpoint taken), `linked` (its folder is a link) (#525).
    TurnNotUndoable,
    /// The page's source has no element where the preview shows this one
    /// (a script of the page makes it, or the browser reads the markup
    /// another way), so no edit by hand can be written (#692). Said only of
    /// the source the preview shows; an element that went out of the file
    /// since is a [`Self::Conflict`].
    ElementNotInSource,
    /// A design system with no tokens to export (no `tokens.css`, or one
    /// without a custom property).
    NoTokens,
    /// An imported token file (DTCG, Figma variables) that cannot be read:
    /// not that format, or a token whose name or value CSS cannot take;
    /// `params.name` when one token is at fault.
    TokensUnreadable,
    /// An imported token file with more tokens than allowed; `params.max`.
    TooManyTokens,
    /// Imported tokens without background, foreground and primary colours.
    TokensMissingColours,
    /// A project search's regular expression does not parse. No `params`:
    /// the regex library's own words stay in `message`.
    InvalidSearchPattern,
    /// A file a change would be written into is there but cannot be read
    /// (not the JSON expected, too large, not a regular file), so nothing
    /// was written over it; `params.name`.
    FileUnreadable,
    /// MP4 export: a project file the page needs is over the limit of one
    /// file, and the film would miss it; `params.name`, `params.maxMb`.
    FilmFileTooLarge,
    /// MP4 export: a project file the page needs is there and cannot be
    /// read, and the film would miss it; `params.name`.
    FilmFileUnreadable,
    /// MP4 export: the page waited for a file that did not load, and the
    /// film would miss it; `params.seconds`.
    FilmFileLate,
    /// Export: a project file the page needs is there and cannot be read;
    /// `params.name`.
    ExportFileUnreadable,
    /// Export: a page, stylesheet or script that is not UTF-8 text;
    /// `params.name`.
    ExportFileNotText,
    /// Export: the page loads more files than allowed; `params.max`.
    ExportTooManyFiles,
    /// Export: the page with its files is larger than allowed;
    /// `params.maxMb`.
    ExportTooLarge,
    /// Export: stylesheets that import each other in a circle;
    /// `params.files`, in the order of the imports.
    ExportStylesCircular,
}

/// Error payload: `{ "error": { "code": "...", "message": "...",
/// "params": { ... } } }`. `message` is English, for logs and the CLI;
/// `params` holds the values a client puts in its own words for `code`
/// (a file name, a limit), and is left out when empty.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ApiError {
    pub code: ErrorCode,
    pub message: String,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub params: BTreeMap<String, String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ApiErrorResponse {
    pub error: ApiError,
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A body without `params` (an older daemon) reads; empty `params`
    /// are left out; a new code goes as SCREAMING_SNAKE_CASE.
    #[test]
    fn params_are_optional_both_ways() {
        let old: ApiErrorResponse =
            serde_json::from_str(r#"{"error":{"code":"BAD_REQUEST","message":"no"}}"#).unwrap();
        assert!(old.error.params.is_empty());
        let out = serde_json::to_string(&old).unwrap();
        assert!(!out.contains("params"), "{out}");
        let coded = ApiError {
            code: ErrorCode::ArchiveTooManyFiles,
            message: "more than 5000 files".to_owned(),
            params: BTreeMap::from([("max".to_owned(), "5000".to_owned())]),
        };
        let json = serde_json::to_value(&coded).unwrap();
        assert_eq!(json["code"], "ARCHIVE_TOO_MANY_FILES");
        assert_eq!(json["params"]["max"], "5000");
    }
}
