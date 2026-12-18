//! Keep a point as a new turn (#602, `Store::keep_point`): I4 (a keep
//! writes only what Contour last left; a file changed by hand, over 25 MB
//! or with no saved bytes is left and listed; a removal goes to the trash)
//! and I5 (Keep then Undo puts the project back byte for byte; Redo puts
//! the point again), plus a keep cut short and a keep's undo with no
//! message.

use super::*;

fn before(run: &str) -> Point {
    Point {
        run_id: run.to_owned(),
        side: PointSide::Before,
    }
}

fn after(run: &str) -> Point {
    Point {
        run_id: run.to_owned(),
        side: PointSide::After,
    }
}

/// The turn the keep tests start from: `a`, `b`, `c` changed, `d` added.
/// Its start is the point kept.
fn turned(c: &mut Case) -> String {
    for name in ["a.css", "b.css", "c.css"] {
        c.put(name, b"v0");
    }
    c.turn(|c| {
        for name in ["a.css", "b.css", "c.css"] {
            c.put(name, b"v1");
        }
        c.put("d.css", b"added");
    })
}

fn files(pairs: &[(&str, &[u8])]) -> BTreeMap<String, Vec<u8>> {
    pairs
        .iter()
        .map(|(n, b)| ((*n).to_owned(), b.to_vec()))
        .collect()
}

/// I4: a file changed by hand since the last turn (`b.css`) and one added
/// by hand (`e.css`) are left as they are and listed; the rest go to the
/// point, the file the turn added to the trash, not deleted for good.
#[test]
fn a_keep_leaves_files_changed_by_hand() {
    let mut c = Case::new();
    let run = turned(&mut c);
    c.put("b.css", b"by hand");
    c.put("e.css", b"new by hand");
    let plan = unwrap(c.store.keep_point_plan(&run, &before(&run)));
    let kept = unwrap(c.store.keep_point(&run, &before(&run), None));
    assert!(kept.run_id.starts_with(KEEP_PREFIX), "{}", kept.run_id);
    assert_eq!(
        c.skipped(&kept),
        vec![
            ("b.css".to_owned(), SkipReason::ChangedSince),
            ("e.css".to_owned(), SkipReason::ChangedSince),
        ]
    );
    assert_eq!(
        plan.left, kept.skipped,
        "the plan lists what the keep leaves"
    );
    assert_eq!(
        disk(&c),
        files(&[
            ("a.css", b"v0"),
            ("b.css", b"by hand"),
            ("c.css", b"v0"),
            ("e.css", b"new by hand"),
        ])
    );
    assert_eq!(c.trashed(), vec![b"added".to_vec()]);
    let record = unwrap(read_record(&c.ck(), &kept.run_id));
    assert_eq!(record.kept_from, Some(before(&run)));
    assert_eq!(record.state, CheckpointState::Done);
    assert!(record.ended_at.is_some());
    assert_eq!(point(&c, record.end_manifest.as_deref()), disk(&c));
}

/// I4: a file over 25 MB on either side is left (no bytes of it are kept,
/// so the keep could not be undone), and listed.
#[test]
fn a_keep_leaves_a_file_over_25_mb() {
    let mut c = Case::new();
    sized(&c, "big.bin", MAX_FILE_BYTES + 1);
    c.put("a.css", b"v0");
    let run = c.turn(|c| {
        sized(c, "big.bin", MAX_FILE_BYTES + 2);
        c.put("a.css", b"v1");
    });
    let kept = unwrap(c.store.keep_point(&run, &before(&run), None));
    assert_eq!(
        c.skipped(&kept),
        vec![("big.bin".to_owned(), SkipReason::TooLarge)]
    );
    let size = unwrap(fs::metadata(c.dir.join("big.bin"))).len();
    assert_eq!(size, MAX_FILE_BYTES + 2);
    assert_eq!(c.read("a.css").as_deref(), Some(&b"v0"[..]));
}

/// I4: a file whose saved bytes at the point are gone, or no longer what
/// was saved, is left and listed: never other bytes written.
#[test]
fn a_keep_leaves_a_file_whose_blob_is_gone_or_changed() {
    let mut c = Case::new();
    c.put("a.css", b"a0");
    c.put("b.css", b"b0");
    let run = c.turn(|c| {
        c.put("a.css", b"a1");
        c.put("b.css", b"b1");
    });
    let digest = before_of(&c, &run, "a.css");
    unwrap(fs::write(c.ck().dir().join(OBJECTS).join(&digest), b"a9"));
    // Listed before any write, and never a change of the keep's turn.
    let plan = unwrap(c.store.keep_point_plan(&run, &before(&run)));
    let left: Vec<_> = plan
        .left
        .iter()
        .map(|s| (s.path.as_str(), s.reason))
        .collect();
    assert_eq!(left, vec![("a.css", SkipReason::MissingBlob)]);
    let kept = unwrap(c.store.keep_point(&run, &before(&run), None));
    assert_eq!(
        kinds(&kept),
        vec![("b.css".to_owned(), ChangeKind::Modified)]
    );
    assert_eq!(
        c.skipped(&kept),
        vec![("a.css".to_owned(), SkipReason::MissingBlob)]
    );
    assert_eq!(c.read("a.css").as_deref(), Some(&b"a1"[..]));
    assert_eq!(c.read("b.css").as_deref(), Some(&b"b0"[..]));
}

/// I5: the keep's turn has no message; its Undo puts back the project as
/// it was before the keep, byte for byte (the file changed by hand too,
/// never touched), and its Redo puts the point again.
#[test]
fn a_keep_undoes_and_redoes_with_no_message() {
    let mut c = Case::new();
    let run = turned(&mut c);
    c.put("b.css", b"by hand");
    let was = disk(&c);
    let kept = unwrap(c.store.keep_point(&run, &before(&run), None));
    let at_point = disk(&c);
    assert_eq!(unwrap(c.store.project_of_run(&kept.run_id)), c.project);
    unwrap(c.store.undo_turn(&kept.run_id, None));
    assert_eq!(disk(&c), was);
    unwrap(c.store.redo_turn(&kept.run_id, None));
    assert_eq!(disk(&c), at_point);
    // Read as any turn: its checkpoint and its points.
    let cp = unwrap(c.store.turn_checkpoint(&kept.run_id));
    assert_eq!(cp.state, CheckpointState::Done);
    let points = unwrap(c.store.turn_points(&run));
    assert_eq!(points[0].point, after(&kept.run_id));
    assert_eq!(points[0].unavailable, None);
}

/// An id that looks like a keep's but names no record of a project is
/// no run.
#[test]
fn a_keep_id_with_no_record_is_no_run() {
    let c = Case::new();
    assert!(matches!(
        c.store.project_of_run("keep-0000"),
        Err(StoreError::CheckpointNotFound)
    ));
    assert!(matches!(
        c.store.undo_turn("keep-0000", None),
        Err(StoreError::CheckpointNotFound)
    ));
}

/// A keep cut short (a crash after its first write) loses nothing: every
/// file it writes over was saved before, and the next keep finishes it;
/// its Undo then puts back the project as it was.
#[test]
fn a_keep_cut_short_finishes_on_keep_again() {
    let mut c = Case::new();
    let run = turned(&mut c);
    let was = disk(&c);
    APPLY_STOPS_AFTER.with(|n| n.set(Some(1)));
    let cut = c.store.keep_point(&run, &before(&run), None);
    APPLY_STOPS_AFTER.with(|n| n.set(None));
    assert!(cut.is_err(), "{cut:?}");
    let Folder::Turns(turns) = turns_folder(&c.ck()) else {
        panic!("no turns");
    };
    let records = records_in(&c.ck(), &turns).unwrap_or_else(|| panic!("not listed"));
    let (keep, record) = records
        .into_iter()
        .find(|(_, r)| r.kept_from.is_some())
        .unwrap_or_else(|| panic!("no keep record"));
    assert_eq!(record.state, CheckpointState::Redoing);
    assert_ne!(disk(&c), was, "nothing written before the stop");
    for change in &record.changes {
        if let Some(d) = &change.before {
            assert!(load(&c.ck(), d).is_some(), "{}: not saved", change.path);
        }
    }
    let kept = unwrap(c.store.keep_point(&run, &before(&run), None));
    assert_eq!(kept.run_id, keep, "a second keep turn was made");
    assert_eq!(
        disk(&c),
        files(&[("a.css", b"v0"), ("b.css", b"v0"), ("c.css", b"v0")])
    );
    unwrap(c.store.undo_turn(&keep, None));
    assert_eq!(disk(&c), was);
}

/// A keep of a point not kept in the project (no such turn) is refused
/// before a keep cut short is finished: nothing is written, the cut keep
/// still waits (`redoing`), and its own keep finishes it.
#[test]
fn a_keep_of_an_unknown_point_finishes_no_keep_cut_short() {
    let mut c = Case::new();
    let run = turned(&mut c);
    APPLY_STOPS_AFTER.with(|n| n.set(Some(1)));
    let cut = c.store.keep_point(&run, &before(&run), None);
    APPLY_STOPS_AFTER.with(|n| n.set(None));
    assert!(cut.is_err(), "{cut:?}");
    let cut_short = disk(&c);
    let refused = c.store.keep_point(&run, &before("nope"), None);
    assert!(
        matches!(refused, Err(StoreError::CheckpointNotFound)),
        "{refused:?}"
    );
    assert_eq!(disk(&c), cut_short, "the keep cut short was finished");
    let Folder::Turns(turns) = turns_folder(&c.ck()) else {
        panic!("no turns");
    };
    let records = records_in(&c.ck(), &turns).unwrap_or_else(|| panic!("not listed"));
    assert!(
        records
            .iter()
            .any(|(_, r)| r.kept_from.is_some() && r.state == CheckpointState::Redoing),
        "the keep cut short no longer waits"
    );
    unwrap(c.store.keep_point(&run, &before(&run), None));
    assert_eq!(
        disk(&c),
        files(&[("a.css", b"v0"), ("b.css", b"v0"), ("c.css", b"v0")])
    );
}

/// The bytes a keep writes over are saved again before its first write:
/// a saved blob spoilt on disk since (same size) is made whole, and the
/// keep's Undo puts the file back.
#[test]
fn a_keep_saves_what_it_writes_over_first() {
    let mut c = Case::new();
    let run = turned(&mut c);
    let now = unwrap(read_record(&c.ck(), &run))
        .changes
        .iter()
        .find(|ch| ch.path == "a.css")
        .and_then(|ch| ch.after.clone())
        .unwrap_or_else(|| panic!("no change of a.css"));
    unwrap(fs::write(c.ck().dir().join(OBJECTS).join(&now), b"v9"));
    let was = disk(&c);
    let kept = unwrap(c.store.keep_point(&run, &before(&run), None));
    assert_eq!(c.read("a.css").as_deref(), Some(&b"v0"[..]));
    let undone = unwrap(c.store.undo_turn(&kept.run_id, None));
    assert_eq!(c.skipped(&undone), Vec::new());
    assert_eq!(disk(&c), was);
}

/// A keep cut short holds the only saved bytes of what it wrote over:
/// sweep keeps it whatever the limit, as a turn going.
#[test]
fn sweep_keeps_a_keep_cut_short() {
    let mut c = Case::new();
    let run = turned(&mut c);
    APPLY_STOPS_AFTER.with(|n| n.set(Some(1)));
    let cut = c.store.keep_point(&run, &before(&run), None);
    APPLY_STOPS_AFTER.with(|n| n.set(None));
    assert!(cut.is_err(), "{cut:?}");
    KEPT_LIMIT.with(|l| l.set(Some(1)));
    sweep(&c.ck());
    KEPT_LIMIT.with(|l| l.set(None));
    let Folder::Turns(turns) = turns_folder(&c.ck()) else {
        panic!("no turns");
    };
    let records = records_in(&c.ck(), &turns).unwrap_or_else(|| panic!("not listed"));
    assert!(
        records.iter().any(|(_, r)| r.kept_from.is_some()),
        "the keep went"
    );
}

/// A keep while a run of the project goes is refused, nothing changed, as
/// an undo is.
#[test]
fn a_keep_while_a_run_goes_is_refused() {
    let mut c = Case::new();
    let run = turned(&mut c);
    let was = disk(&c);
    let next = c.begin();
    assert!(matches!(
        c.store.keep_point(&run, &before(&run), None),
        Err(StoreError::TurnNotUndoable("running"))
    ));
    assert_eq!(disk(&c), was);
    c.end(&next);
}

/// A turn that begins while a keep waits for the project's lock (past
/// its first check) refuses the keep once it holds the lock, nothing
/// changed.
#[test]
fn a_turn_begun_while_a_keep_waits_for_the_lock_refuses_it() {
    let mut c = Case::new();
    let run = turned(&mut c);
    let was = disk(&c);
    let next = c.message();
    let (project, begun) = (c.project.clone(), next.clone());
    BEFORE_LOCK.with(|h| {
        *h.borrow_mut() = Some(Box::new(move |store: &Store| {
            store.begin_checkpoint(&project, &begun);
        }));
    });
    let kept = c.store.keep_point(&run, &before(&run), None);
    assert!(
        BEFORE_LOCK.with(|h| h.borrow().is_none()),
        "the keep never got to its lock"
    );
    assert!(
        matches!(kept, Err(StoreError::TurnNotUndoable("running"))),
        "{kept:?}"
    );
    assert_eq!(disk(&c), was);
    c.end(&next);
}

/// A keep whose every file is changed by an agent between its plan and
/// its first write writes nothing (`changed_since`) and leaves no turn:
/// its record, saved before the writes, goes.
#[test]
fn a_keep_that_writes_nothing_leaves_no_turn() {
    let mut c = Case::new();
    let run = turned(&mut c);
    let dir = c.dir.clone();
    BEFORE_WRITES.with(|h| {
        *h.borrow_mut() = Some(Box::new(move |_: &Store| {
            for name in ["a.css", "b.css", "c.css", "d.css"] {
                unwrap(fs::write(dir.join(name), b"by the agent"));
            }
        }));
    });
    let kept = c.store.keep_point(&run, &before(&run), None);
    assert!(
        BEFORE_WRITES.with(|h| h.borrow().is_none()),
        "the keep never got to its writes"
    );
    assert!(
        matches!(kept, Err(StoreError::TurnNotUndoable("changed_since"))),
        "{kept:?}"
    );
    let ck = c.ck();
    let Folder::Turns(turns) = turns_folder(&ck) else {
        panic!("no turns");
    };
    let records = records_in(&ck, &turns).unwrap_or_default();
    assert!(
        records.iter().all(|(_, r)| r.kept_from.is_none()),
        "a keep turn was left"
    );
    assert!(
        unwrap(c.store.turn_points(&run))
            .iter()
            .all(|p| !p.point.run_id.starts_with(KEEP_PREFIX))
    );
}

/// A keep of the point the project is at writes nothing and makes no
/// turn.
#[test]
fn a_keep_of_the_project_as_it_is_makes_no_turn() {
    let mut c = Case::new();
    let run = turned(&mut c);
    assert!(matches!(
        c.store.keep_point(&run, &after(&run), None),
        Err(StoreError::TurnNotUndoable("same"))
    ));
    let turns = fs::read_dir(c.ck().dir().join(TURNS)).into_iter().flatten();
    assert_eq!(turns.count(), 1);
}

/// An undo puts in the baseline what it wrote: a keep after it reads the
/// files undone as Contour left them, not as changed by hand.
#[test]
fn a_keep_after_an_undo_writes_the_files_undone() {
    let mut c = Case::new();
    let run = turned(&mut c);
    let taken_at = read_baseline(&c.ck()).taken_at_ns;
    unwrap(c.store.undo_turn(&run, None));
    // The file undone, as it is now; the time the baseline was taken kept,
    // so the next start reads that file again.
    let last = read_baseline(&c.ck());
    assert_eq!(last.taken_at_ns, taken_at);
    let a = last.files.iter().find(|e| e.path == "a.css");
    assert_eq!(a.map(|e| e.digest.clone()), digest_of(Some(b"v0")));
    assert!(a.is_some_and(|e| !stamp_trusted(&e.stamp, &e.stamp, last.taken_at_ns)));
    assert!(!last.files.iter().any(|e| e.path == "d.css"));
    let kept = unwrap(c.store.keep_point(&run, &after(&run), None));
    assert_eq!(c.skipped(&kept), Vec::new());
    assert_eq!(c.read("a.css").as_deref(), Some(&b"v1"[..]));
    assert_eq!(c.read("d.css").as_deref(), Some(&b"added"[..]));
}

/// The plan of a keep only reads: nothing saved, no record.
#[test]
fn a_keeps_plan_only_reads() {
    let mut c = Case::new();
    let run = turned(&mut c);
    c.put("e.css", b"new by hand");
    let saved = blobs(&c).len();
    let plan = unwrap(c.store.keep_point_plan(&run, &before(&run)));
    let mut writes: Vec<_> = plan
        .writes
        .iter()
        .map(|w| (w.path.clone(), w.kind))
        .collect();
    writes.sort_by(|a, b| a.0.cmp(&b.0));
    assert_eq!(
        writes,
        vec![
            ("a.css".to_owned(), ChangeKind::Modified),
            ("b.css".to_owned(), ChangeKind::Modified),
            ("c.css".to_owned(), ChangeKind::Modified),
            ("d.css".to_owned(), ChangeKind::Deleted),
        ]
    );
    assert_eq!(blobs(&c).len(), saved, "the plan saved bytes");
    assert_eq!(c.read("a.css").as_deref(), Some(&b"v1"[..]));
}

/// A plan by name key: a name two files of the project share (a disk that
/// tells case apart) is left, both names listed.
#[test]
fn a_name_two_files_share_is_left() {
    let entry = |path: &str, digest: &str| Entry {
        path: path.to_owned(),
        stamp: Stamp {
            size: 1,
            mtime_ns: 0,
            ctime_ns: 0,
            ino: 0,
        },
        digest: digest.to_owned(),
        large: false,
    };
    let file = |path: &str, digest: &str| PointFile {
        path: path.to_owned(),
        digest: digest.to_owned(),
        large: false,
        stamp: None,
    };
    let now = [entry("A.css", "1"), entry("a.css", "2")];
    let (writes, left) = keep_plan(&now, &[file("a.css", "3")], &now, |_| true);
    assert!(writes.is_empty(), "{writes:?}");
    let left: Vec<_> = left.into_iter().map(|s| (s.path, s.reason)).collect();
    assert_eq!(
        left,
        vec![
            ("A.css".to_owned(), SkipReason::NameTaken),
            ("a.css".to_owned(), SkipReason::NameTaken),
        ]
    );
    // Spelled in another case alone, the same bytes: nothing to do.
    let (writes, left) = keep_plan(&[entry("A.css", "1")], &[file("a.css", "1")], &[], |_| true);
    assert!(writes.is_empty() && left.is_empty());
}

/// A keep cut short before its first write, whose files were all changed
/// by hand since: the next keep ends it as it stands (`done`, nothing
/// written), and the keeps after it run.
#[test]
fn a_keep_cut_short_then_changed_by_hand_lets_the_next_keep_run() {
    let mut c = Case::new();
    let run = turned(&mut c);
    APPLY_STOPS_AFTER.with(|n| n.set(Some(0)));
    let cut = c.store.keep_point(&run, &before(&run), None);
    APPLY_STOPS_AFTER.with(|n| n.set(None));
    assert!(cut.is_err(), "{cut:?}");
    for name in ["a.css", "b.css", "c.css", "d.css"] {
        c.put(name, b"by hand");
    }
    let ended = unwrap(c.store.keep_point(&run, &before(&run), None));
    assert_eq!(ended.state, CheckpointState::Done);
    assert_eq!(ended.skipped.len(), 4, "{:?}", ended.skipped);
    assert!(
        ended
            .skipped
            .iter()
            .all(|s| s.reason == SkipReason::ChangedSince)
    );
    // Back as Contour left it: the next keep writes it.
    c.put("a.css", b"v1");
    let next = unwrap(c.store.keep_point(&run, &before(&run), None));
    assert_ne!(next.run_id, ended.run_id);
    assert_eq!(c.read("a.css").as_deref(), Some(&b"v0"[..]));
}

/// A project that cannot be read whole (a folder that cannot be listed)
/// is not kept: refused, no file written, no keep turn.
#[cfg(unix)]
#[test]
fn a_keep_of_a_project_not_read_whole_is_refused() {
    use std::os::unix::fs::PermissionsExt;
    let mut c = Case::new();
    let run = turned(&mut c);
    c.put("shut/x.css", b"x");
    let was = disk(&c);
    unwrap(fs::set_permissions(
        c.dir.join("shut"),
        fs::Permissions::from_mode(0o000),
    ));
    let res = c.store.keep_point(&run, &before(&run), None);
    unwrap(fs::set_permissions(
        c.dir.join("shut"),
        fs::Permissions::from_mode(0o755),
    ));
    assert!(
        matches!(res, Err(StoreError::TurnNotUndoable("error"))),
        "{res:?}"
    );
    assert_eq!(disk(&c), was);
    let turns = fs::read_dir(c.ck().dir().join(TURNS)).into_iter().flatten();
    assert_eq!(turns.count(), 1, "a keep turn was kept");
}

/// A file over 25 MB that only the project now holds (added by the turn)
/// or only the point holds (deleted by it) is left and listed: neither
/// sent to the trash nor made.
#[test]
fn a_keep_leaves_a_file_over_25_mb_on_one_side_only() {
    let mut c = Case::new();
    sized(&c, "gone.bin", MAX_FILE_BYTES + 1);
    c.put("a.css", b"v0");
    let run = c.turn(|c| {
        sized(c, "new.bin", MAX_FILE_BYTES + 1);
        unwrap(fs::remove_file(c.dir.join("gone.bin")));
        c.put("a.css", b"v1");
    });
    let kept = unwrap(c.store.keep_point(&run, &before(&run), None));
    assert_eq!(
        c.skipped(&kept),
        vec![
            ("gone.bin".to_owned(), SkipReason::TooLarge),
            ("new.bin".to_owned(), SkipReason::TooLarge),
        ]
    );
    assert!(c.dir.join("new.bin").is_file());
    assert!(!c.dir.join("gone.bin").exists());
    assert!(c.trashed().is_empty());
    assert_eq!(c.read("a.css").as_deref(), Some(&b"v0"[..]));
}

/// A baseline that cannot be read says nothing of what Contour left: every
/// file the project holds is left, none written over or trashed.
#[test]
fn a_keep_with_no_baseline_to_read_writes_over_nothing() {
    let mut c = Case::new();
    let run = turned(&mut c);
    unwrap(fs::write(c.ck().dir().join(BASELINE), b"not json"));
    let was = disk(&c);
    assert!(matches!(
        c.store.keep_point(&run, &before(&run), None),
        Err(StoreError::TurnNotUndoable("changed_since"))
    ));
    assert_eq!(disk(&c), was);
}

/// Each cell of the plan: D (the project now), R (the baseline), T (the
/// point), by name key.
#[test]
fn the_plan_acts_by_each_cell_of_now_last_and_point() {
    let entry = |path: &str, digest: &str| Entry {
        path: path.to_owned(),
        stamp: Stamp {
            size: 1,
            mtime_ns: 0,
            ctime_ns: 0,
            ino: 0,
        },
        digest: digest.to_owned(),
        large: false,
    };
    let file = |path: &str, digest: &str| PointFile {
        path: path.to_owned(),
        digest: digest.to_owned(),
        large: false,
        stamp: None,
    };
    let plan = |now: &[Entry], last: &[Entry], target: &[PointFile]| {
        let (writes, left) = keep_plan(now, target, last, |_| true);
        let writes: Vec<_> = writes
            .into_iter()
            .map(|c| (c.path, c.before, c.after))
            .collect();
        let left: Vec<_> = left.into_iter().map(|s| (s.path, s.reason)).collect();
        (writes, left)
    };
    let some = |d: &str| Some(d.to_owned());
    // Deleted by hand (R has it, D not), T has it: not made again.
    assert_eq!(
        plan(&[], &[entry("a", "1")], &[file("a", "2")]),
        (vec![], vec![("a".to_owned(), SkipReason::ChangedSince)])
    );
    // Added by hand (D has it, R not), T not: left.
    assert_eq!(
        plan(&[entry("a", "1")], &[], &[]),
        (vec![], vec![("a".to_owned(), SkipReason::ChangedSince)])
    );
    // None has it but T: made.
    assert_eq!(
        plan(&[], &[], &[file("a", "2")]),
        (vec![("a".to_owned(), None, some("2"))], vec![])
    );
    // As Contour left it (D = R), T not: goes (to the trash).
    assert_eq!(
        plan(&[entry("a", "1")], &[entry("a", "1")], &[]),
        (vec![("a".to_owned(), some("1"), None)], vec![])
    );
    // D = R, T other bytes: written over.
    assert_eq!(
        plan(&[entry("a", "1")], &[entry("a", "1")], &[file("a", "2")]),
        (vec![("a".to_owned(), some("1"), some("2"))], vec![])
    );
    // A name in another case at T is the same file: written over once,
    // never trashed and made again.
    assert_eq!(
        plan(&[entry("A", "1")], &[entry("A", "1")], &[file("a", "2")]),
        (vec![("a".to_owned(), some("1"), some("2"))], vec![])
    );
    // Its blob gone at T: left.
    let (writes, left) = keep_plan(
        &[entry("a", "1")],
        &[file("a", "2")],
        &[entry("a", "1")],
        |_| false,
    );
    assert!(writes.is_empty());
    assert_eq!(left[0].reason, SkipReason::MissingBlob);
}

/// A keep is a turn of the points list: when done, its start is the
/// project it found and its end the one it left; one cut short is said to
/// go on, never "from an older Contour".
#[test]
fn a_keeps_points_are_listed() {
    let mut c = Case::new();
    let run = turned(&mut c);
    let found = disk(&c);
    let kept = unwrap(c.store.keep_point(&run, &before(&run), None));
    let record = unwrap(read_record(&c.ck(), &kept.run_id));
    assert_eq!(point(&c, record.start_manifest.as_deref()), found);
    assert_eq!(point(&c, record.end_manifest.as_deref()), disk(&c));
    let listed = points(&c, &run);
    assert_eq!(
        listed[..2],
        [
            (kept.run_id.clone(), PointSide::After, None, false),
            // The project the keep found is the turn's end: alike.
            (kept.run_id.clone(), PointSide::Before, None, true),
        ]
    );
    // Cut short: going on.
    c.put("a.css", b"v1");
    c.put("b.css", b"v1");
    APPLY_STOPS_AFTER.with(|n| n.set(Some(1)));
    let cut = c.store.keep_point(&run, &after(&run), None);
    APPLY_STOPS_AFTER.with(|n| n.set(None));
    assert!(cut.is_err(), "{cut:?}");
    let listed = points(&c, &run);
    assert_eq!(listed[0].2, Some(NoPoint::Running), "{listed:?}");
    assert_eq!(listed[1].2, Some(NoPoint::Running), "{listed:?}");
}

mod keep_prop {
    //! I5: whatever turns and edits by hand came before, Keep of any
    //! point leaves each file it lists as it was and puts every other
    //! one at the point; Undo then puts back the project byte for byte,
    //! and Redo the project as the keep left it.
    use super::*;
    use proptest::prelude::*;

    const NAMES: [&str; 4] = ["a.html", "b/c.css", "d.txt", "b/e.png"];

    #[derive(Debug, Clone)]
    enum Op {
        Write(usize, u8),
        Delete(usize),
    }

    fn op() -> impl Strategy<Value = Op> {
        prop_oneof![
            3 => (0..NAMES.len(), any::<u8>()).prop_map(|(i, v)| Op::Write(i, v)),
            1 => (0..NAMES.len()).prop_map(Op::Delete),
        ]
    }

    fn apply(c: &Case, op: &Op) {
        match *op {
            // Text: a page that is no UTF-8 is never written back (its
            // version cannot be kept), as an undo leaves it.
            Op::Write(i, v) => c.put(NAMES[i], &vec![b'a' + v % 26; usize::from(v % 5) + 1]),
            Op::Delete(i) => {
                let _ = fs::remove_file(c.dir.join(NAMES[i]));
            }
        }
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(32))]

        #[test]
        fn keep_then_undo_puts_back_the_project_byte_for_byte(
            steps in prop::collection::vec(
                (any::<bool>(), prop::collection::vec(op(), 0..4)),
                1..6,
            ),
            by_hand in prop::collection::vec(op(), 0..3),
            pick in any::<prop::sample::Index>(),
        ) {
            let mut c = Case::new();
            c.put("a.html", b"<p>0</p>");
            let mut runs = Vec::new();
            for (hand, ops) in steps {
                if hand {
                    for op in &ops {
                        apply(&c, op);
                    }
                    continue;
                }
                runs.push(c.turn(|c| {
                    for op in &ops {
                        apply(c, op);
                    }
                }));
            }
            for op in &by_hand {
                apply(&c, op);
            }
            let asked = c.message();
            let shown: Vec<TurnPoint> = unwrap(c.store.turn_points(&asked))
                .into_iter()
                .filter(|p| p.unavailable.is_none())
                .collect();
            if shown.is_empty() {
                return Ok(());
            }
            let target = shown[pick.index(shown.len())].point.clone();
            let record = unwrap(read_record(&c.ck(), &target.run_id));
            let digest = match target.side {
                PointSide::Before => record.start_manifest.clone(),
                PointSide::After => record.end_manifest.clone(),
            };
            let at_point = point(&c, digest.as_deref());
            let was = disk(&c);
            let kept = match c.store.keep_point(&asked, &target, None) {
                Ok(kept) => kept,
                Err(StoreError::TurnNotUndoable("same" | "changed_since" | "skipped")) => {
                    prop_assert_eq!(disk(&c), was, "a keep refused changed files");
                    return Ok(());
                }
                Err(e) => panic!("{e}"),
            };
            let left: BTreeSet<String> = kept.skipped.iter().map(|s| s.path.clone()).collect();
            for s in &kept.skipped {
                prop_assert_eq!(s.reason, SkipReason::ChangedSince, "{:?}", s);
            }
            let kept_disk = disk(&c);
            for name in was.keys().chain(at_point.keys()) {
                let want = if left.contains(name) { was.get(name) } else { at_point.get(name) };
                prop_assert_eq!(kept_disk.get(name), want, "{}", name);
            }
            unwrap(c.store.undo_turn(&kept.run_id, None));
            prop_assert_eq!(disk(&c), was.clone(), "Undo did not put the project back");
            unwrap(c.store.redo_turn(&kept.run_id, None));
            prop_assert_eq!(disk(&c), kept_disk, "Redo did not put the keep again");
        }
    }
}
