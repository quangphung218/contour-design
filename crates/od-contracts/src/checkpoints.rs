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

/// `POST /api/runs/{id}/keep?point=` (#602): the keep turn's checkpoint,
/// and the row it added to the chat (`MessageRole::Keep`), for the chat
/// to show it at once; none when no chat got one.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct KeepAnswer {
    #[serde(flatten)]
    pub checkpoint: TurnCheckpoint,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<crate::Message>,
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
/// turn changed; with `?point=` instead (#602), a file at a point of the
/// project's turns. Only reads.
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
    /// The point read (`?point=`, #602): `side` is then that point's side
    /// of its own turn. None for a side of this turn (`?side=`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub point: Option<String>,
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

/// Why a point cannot be shown (#602), as `GET
/// /api/runs/{id}/checkpoint/points` lists it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PointUnavailable {
    /// The turn still goes: its points are kept when it ends.
    Running,
    /// Reading the project took longer than 5 s.
    Slow,
    /// The project was over 512 MB.
    TooLarge,
    /// The project had more than 20,000 files.
    TooMany,
    /// Contour stopped while the turn went.
    Interrupted,
    /// An error while the turn's start or end was read.
    Error,
    /// Kept by a Contour from before #602: only the turn's own changes.
    NoManifest,
    /// Its saved list of files is not there, or not what was saved.
    Gone,
}

/// The name of a point on the wire: `<run id>:before` or `<run id>:after`
/// (a run id holds no `:`). Queries name a point by it.
#[must_use]
pub fn point_id(run_id: &str, side: TurnSide) -> String {
    let side = match side {
        TurnSide::Before => "before",
        TurnSide::After => "after",
    };
    format!("{run_id}:{side}")
}

/// The run and side a point's name ([`point_id`]) stands for; `None` for
/// anything else. The run id is not checked here.
#[must_use]
pub fn parse_point_id(id: &str) -> Option<(&str, TurnSide)> {
    let (run, side) = id.rsplit_once(':')?;
    let side = match side {
        "before" => TurnSide::Before,
        "after" => TurnSide::After,
        _ => return None,
    };
    (!run.is_empty() && !run.contains(':')).then_some((run, side))
}

/// One point of a project's turns (#602): the project before or after one
/// turn.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TurnPointInfo {
    /// Its name in the queries ([`point_id`]).
    pub id: String,
    pub run_id: String,
    pub side: TurnSide,
    /// When the turn started (ms).
    pub started_at: i64,
    /// Another turn ran at the same time: the point is the project as it
    /// was, whoever wrote it.
    #[serde(default)]
    pub overlapped: bool,
    /// Why it cannot be shown; none: it can.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unavailable: Option<PointUnavailable>,
    /// The project here is the one the next point of the list (older)
    /// shows: no file changed between them.
    #[serde(default)]
    pub same_as_older: bool,
}

/// `GET /api/runs/{id}/checkpoint/points`: every point of the turns kept
/// in the run's project, the newest turn first, each turn's after side
/// first. Only reads.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TurnPoints {
    pub points: Vec<TurnPointInfo>,
}

/// One file two points differ by.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PointChangeInfo {
    pub path: String,
    /// From `from` to `to`.
    pub kind: ChangeKind,
    /// Over 25 MB at a point: its bytes are not kept there.
    #[serde(default)]
    pub too_large: bool,
}

/// `GET /api/runs/{id}/checkpoint/compare?from=&to=`: the files two points
/// differ by, from their saved lists of files (no project file is read).
/// Only reads.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PointsCompare {
    pub from: String,
    pub to: String,
    #[serde(default)]
    pub changes: Vec<PointChangeInfo>,
    /// Why a point cannot be shown (`from`'s first): then no change is
    /// listed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unavailable: Option<PointUnavailable>,
}

/// `GET /api/runs/{id}/checkpoint/keep?point=`: what `POST
/// /api/runs/{id}/keep?point=` would do now (#602), for Keep to list the
/// files it leaves before it writes ("Keep, leave these files"). Only
/// reads: the project is hashed, never saved.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct KeepPointPlan {
    /// The point the keep puts the project at ([`point_id`]).
    pub point: String,
    /// The files it writes, from the project now to the point.
    #[serde(default)]
    pub writes: Vec<PointChangeInfo>,
    /// The files it leaves as they are, with why: changed by hand since
    /// Contour last took the project (`changed_since`), over 25 MB
    /// (`too_large`), no saved bytes at the point (`missing_blob`), a name
    /// two files share (`name_taken`).
    #[serde(default)]
    pub left: Vec<SkippedFile>,
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The plan of a keep (#602 PR 6): its point, what it writes and what
    /// it leaves; an empty plan still names both lists.
    #[test]
    fn a_keep_plan_names_its_point_writes_and_left_files() {
        let plan = KeepPointPlan {
            point: "r1:before".into(),
            writes: vec![PointChangeInfo {
                path: "index.html".into(),
                kind: ChangeKind::Modified,
                too_large: false,
            }],
            left: vec![SkippedFile {
                path: "hand.css".into(),
                reason: SkipReason::ChangedSince,
            }],
        };
        let v = serde_json::to_value(&plan).unwrap();
        assert_eq!(
            v,
            serde_json::json!({"point": "r1:before",
                "writes": [{"path": "index.html", "kind": "modified", "tooLarge": false}],
                "left": [{"path": "hand.css", "reason": "changed_since"}]})
        );
        assert_eq!(serde_json::from_value::<KeepPointPlan>(v).unwrap(), plan);
        let empty = KeepPointPlan {
            point: "r1:after".into(),
            writes: Vec::new(),
            left: Vec::new(),
        };
        assert_eq!(
            serde_json::to_value(&empty).unwrap(),
            serde_json::json!({"point": "r1:after", "writes": [], "left": []})
        );
        let back: KeepPointPlan = serde_json::from_str(r#"{"point":"r1:after"}"#).unwrap();
        assert_eq!(back, empty);
    }

    #[test]
    fn a_point_is_named_by_its_run_and_side() {
        for side in [TurnSide::Before, TurnSide::After] {
            let id = point_id("run-1.a_b", side);
            assert_eq!(parse_point_id(&id), Some(("run-1.a_b", side)), "{id}");
        }
        assert_eq!(point_id("r1", TurnSide::After), "r1:after");
        for bad in [
            "",
            "r1",
            "r1:",
            ":after",
            "r1:sideways",
            "r1:After",
            "a:b:after",
            "r1:after:",
        ] {
            assert_eq!(parse_point_id(bad), None, "{bad}");
        }
    }

    #[test]
    fn wire_shapes() {
        let points = TurnPoints {
            points: vec![
                TurnPointInfo {
                    id: "r2:after".into(),
                    run_id: "r2".into(),
                    side: TurnSide::After,
                    started_at: 7,
                    overlapped: false,
                    unavailable: Some(PointUnavailable::TooMany),
                    same_as_older: false,
                },
                TurnPointInfo {
                    id: "r2:before".into(),
                    run_id: "r2".into(),
                    side: TurnSide::Before,
                    started_at: 7,
                    overlapped: true,
                    unavailable: None,
                    same_as_older: true,
                },
            ],
        };
        assert_eq!(
            serde_json::to_value(&points).unwrap(),
            serde_json::json!({"points": [
                {"id": "r2:after", "runId": "r2", "side": "after", "startedAt": 7,
                 "overlapped": false, "unavailable": "too_many", "sameAsOlder": false},
                {"id": "r2:before", "runId": "r2", "side": "before", "startedAt": 7,
                 "overlapped": true, "sameAsOlder": true},
            ]})
        );
        for (reason, wire) in [
            (PointUnavailable::Running, "running"),
            (PointUnavailable::Slow, "slow"),
            (PointUnavailable::TooLarge, "too_large"),
            (PointUnavailable::TooMany, "too_many"),
            (PointUnavailable::Interrupted, "interrupted"),
            (PointUnavailable::Error, "error"),
            (PointUnavailable::NoManifest, "no_manifest"),
            (PointUnavailable::Gone, "gone"),
        ] {
            assert_eq!(serde_json::to_value(reason).unwrap(), wire);
        }
        let compare = PointsCompare {
            from: "r1:before".into(),
            to: "r2:after".into(),
            changes: vec![PointChangeInfo {
                path: "big.png".into(),
                kind: ChangeKind::Modified,
                too_large: true,
            }],
            unavailable: None,
        };
        let v = serde_json::to_value(&compare).unwrap();
        assert_eq!(
            v,
            serde_json::json!({"from": "r1:before", "to": "r2:after", "changes": [
                {"path": "big.png", "kind": "modified", "tooLarge": true}]})
        );
        let back: PointsCompare =
            serde_json::from_str(r#"{"from":"a:after","to":"b:after","unavailable":"gone"}"#)
                .unwrap();
        assert_eq!(back.unavailable, Some(PointUnavailable::Gone));
        assert!(back.changes.is_empty());
    }

    /// A side's answer reads and writes as before #602 (PR 3); a point's
    /// names it.
    #[test]
    fn a_side_file_without_a_point_reads_and_writes_as_before() {
        let old = r#"{"path":"a.html","side":"after","status":"present","bridged":false}"#;
        let file: TurnSideFile = serde_json::from_str(old).unwrap();
        assert_eq!(file.point, None);
        assert_eq!(serde_json::to_string(&file).unwrap(), old);
        let at = TurnSideFile {
            point: Some("r1:before".into()),
            ..file
        };
        assert_eq!(
            serde_json::to_value(&at).unwrap()["point"],
            serde_json::json!("r1:before")
        );
    }
}
