#![allow(clippy::unwrap_used)]

use super::*;
use std::fs;

fn bin(tmp: &tempfile::TempDir) -> FolderBin {
    FolderBin::new(tmp.path().join("bin"))
}

fn project(tmp: &tempfile::TempDir) -> PathBuf {
    let p = tmp.path().join("project");
    fs::create_dir_all(p.join("pages")).unwrap();
    fs::write(p.join("pages/a.html"), "a").unwrap();
    p
}

#[test]
fn a_file_goes_to_the_bin_and_leaves_its_path() {
    let tmp = tempfile::tempdir().unwrap();
    let p = project(&tmp);
    let b = bin(&tmp);
    to_trash(&p, Path::new("pages/a.html"), &b).unwrap();
    assert!(!p.join("pages/a.html").exists());
    assert_eq!(fs::read_to_string(b.find("a.html").unwrap()).unwrap(), "a");
}

#[test]
fn a_folder_goes_whole() {
    let tmp = tempfile::tempdir().unwrap();
    let p = project(&tmp);
    let b = bin(&tmp);
    to_trash(&p, Path::new("pages"), &b).unwrap();
    assert!(!p.join("pages").exists());
    assert_eq!(
        fs::read_to_string(b.find("pages").unwrap().join("a.html")).unwrap(),
        "a"
    );
}

#[test]
fn two_entries_of_one_name_both_stay_in_the_bin() {
    let tmp = tempfile::tempdir().unwrap();
    let p = project(&tmp);
    let b = bin(&tmp);
    to_trash(&p, Path::new("pages/a.html"), &b).unwrap();
    fs::write(p.join("pages/a.html"), "second").unwrap();
    to_trash(&p, Path::new("pages/a.html"), &b).unwrap();
    assert_eq!(b.names(), vec![OsString::from("a.html"); 2]);
}

#[test]
fn no_bin_leaves_the_entry_and_says_unavailable() {
    let tmp = tempfile::tempdir().unwrap();
    let p = project(&tmp);
    let err = to_trash(&p, Path::new("pages/a.html"), &NoBin).unwrap_err();
    assert!(matches!(err, TrashError::Unavailable(_)), "{err}");
    assert!(p.join("pages/a.html").is_file());
}

#[test]
fn nothing_there_is_not_found() {
    let tmp = tempfile::tempdir().unwrap();
    let p = project(&tmp);
    match to_trash(&p, Path::new("pages/none.html"), &bin(&tmp)) {
        Err(TrashError::Failed(e)) => assert_eq!(e.kind(), std::io::ErrorKind::NotFound),
        other => panic!("{other:?}"),
    }
}

#[cfg(unix)]
#[test]
fn a_link_at_the_name_is_not_moved_and_what_it_points_to_stays() {
    let tmp = tempfile::tempdir().unwrap();
    let p = project(&tmp);
    let outside = tmp.path().join("outside.html");
    fs::write(&outside, "mine").unwrap();
    std::os::unix::fs::symlink(&outside, p.join("pages/link.html")).unwrap();
    let b = bin(&tmp);
    let err = to_trash(&p, Path::new("pages/link.html"), &b).unwrap_err();
    assert!(matches!(err, TrashError::Failed(_)), "{err}");
    assert!(fs::symlink_metadata(p.join("pages/link.html")).is_ok());
    assert_eq!(fs::read_to_string(&outside).unwrap(), "mine");
    assert!(b.names().is_empty());
}

#[cfg(unix)]
#[test]
fn a_folder_on_the_way_swapped_for_a_link_is_refused() {
    let tmp = tempfile::tempdir().unwrap();
    let p = project(&tmp);
    let outside = tmp.path().join("outside");
    fs::create_dir(&outside).unwrap();
    fs::write(outside.join("a.html"), "mine").unwrap();
    fs::remove_dir_all(p.join("pages")).unwrap();
    std::os::unix::fs::symlink(&outside, p.join("pages")).unwrap();
    let b = bin(&tmp);
    assert!(to_trash(&p, Path::new("pages/a.html"), &b).is_err());
    assert_eq!(fs::read_to_string(outside.join("a.html")).unwrap(), "mine");
    assert!(b.names().is_empty());
}

#[cfg(unix)]
#[test]
fn a_link_in_a_folder_goes_as_a_link() {
    let tmp = tempfile::tempdir().unwrap();
    let p = project(&tmp);
    let outside = tmp.path().join("outside.html");
    fs::write(&outside, "mine").unwrap();
    std::os::unix::fs::symlink(&outside, p.join("pages/link.html")).unwrap();
    let b = bin(&tmp);
    to_trash(&p, Path::new("pages"), &b).unwrap();
    let moved = b.find("pages").unwrap().join("link.html");
    assert!(
        fs::symlink_metadata(&moved)
            .unwrap()
            .file_type()
            .is_symlink()
    );
    assert_eq!(fs::read_to_string(&outside).unwrap(), "mine");
}

#[cfg(unix)]
#[test]
fn the_checked_path_names_the_entry_opened_or_is_refused() {
    let tmp = tempfile::tempdir().unwrap();
    let p = project(&tmp);
    let (dir, name) = Dir::parent_of(&p, Path::new("pages/a.html")).unwrap();
    let path = checked_path(&dir, name).unwrap();
    assert_eq!(
        fs::canonicalize(&path).unwrap(),
        fs::canonicalize(p.join("pages/a.html")).unwrap()
    );
    // The folder opened is moved away and another put at its path: the
    // path read from the descriptor follows the folder opened, never the
    // one now at the old path.
    fs::rename(p.join("pages"), p.join("moved")).unwrap();
    fs::create_dir(p.join("pages")).unwrap();
    fs::write(p.join("pages/a.html"), "other").unwrap();
    let path = checked_path(&dir, name).unwrap();
    assert_eq!(fs::read_to_string(&path).unwrap(), "a");
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
mod freedesktop {
    use super::*;

    fn home(tmp: &tempfile::TempDir) -> Freedesktop {
        Freedesktop::new(tmp.path().join("share"))
    }

    #[test]
    fn a_file_goes_to_files_with_its_record() {
        let tmp = tempfile::tempdir().unwrap();
        let p = project(&tmp);
        to_trash(&p, Path::new("pages/a.html"), &home(&tmp)).unwrap();
        let trash = tmp.path().join("share/Trash");
        assert_eq!(fs::read_to_string(trash.join("files/a.html")).unwrap(), "a");
        let info = fs::read_to_string(trash.join("info/a.html.trashinfo")).unwrap();
        let real = fs::canonicalize(&p).unwrap();
        assert!(info.starts_with("[Trash Info]\nPath="), "{info}");
        assert!(
            info.contains(&format!("Path={}/pages/a.html\n", real.display())),
            "{info}"
        );
        assert!(info.contains("\nDeletionDate=2"), "{info}");
        assert!(!p.join("pages/a.html").exists());
    }

    #[test]
    fn an_entry_in_files_with_no_record_is_never_replaced() {
        let tmp = tempfile::tempdir().unwrap();
        let p = project(&tmp);
        let files = tmp.path().join("share/Trash/files");
        fs::create_dir_all(&files).unwrap();
        fs::write(files.join("a.html"), "left by another app").unwrap();
        to_trash(&p, Path::new("pages/a.html"), &home(&tmp)).unwrap();
        assert_eq!(
            fs::read_to_string(files.join("a.html")).unwrap(),
            "left by another app"
        );
        assert_eq!(fs::read_to_string(files.join("a.html.2")).unwrap(), "a");
        let info = tmp.path().join("share/Trash/info");
        assert!(!info.join("a.html.trashinfo").exists());
        assert!(info.join("a.html.2.trashinfo").exists());
    }

    #[test]
    fn a_name_whose_record_is_taken_takes_the_next() {
        let tmp = tempfile::tempdir().unwrap();
        let p = project(&tmp);
        let info = tmp.path().join("share/Trash/info");
        fs::create_dir_all(&info).unwrap();
        fs::write(info.join("a.html.trashinfo"), "another").unwrap();
        to_trash(&p, Path::new("pages/a.html"), &home(&tmp)).unwrap();
        assert_eq!(
            fs::read_to_string(info.join("a.html.trashinfo")).unwrap(),
            "another"
        );
        let files = tmp.path().join("share/Trash/files");
        assert_eq!(fs::read_to_string(files.join("a.html.2")).unwrap(), "a");
    }

    #[test]
    fn a_folder_goes_whole_and_its_links_as_links() {
        let tmp = tempfile::tempdir().unwrap();
        let p = project(&tmp);
        let outside = tmp.path().join("outside.html");
        fs::write(&outside, "mine").unwrap();
        std::os::unix::fs::symlink(&outside, p.join("pages/link.html")).unwrap();
        to_trash(&p, Path::new("pages"), &home(&tmp)).unwrap();
        let moved = tmp.path().join("share/Trash/files/pages");
        assert_eq!(fs::read_to_string(moved.join("a.html")).unwrap(), "a");
        assert!(
            fs::symlink_metadata(moved.join("link.html"))
                .unwrap()
                .file_type()
                .is_symlink()
        );
        assert_eq!(fs::read_to_string(&outside).unwrap(), "mine");
    }

    #[test]
    fn a_trash_that_cannot_be_made_is_unavailable_and_moves_nothing() {
        let tmp = tempfile::tempdir().unwrap();
        let p = project(&tmp);
        // `share` is a file: no `Trash` can be made under it.
        fs::write(tmp.path().join("share"), "").unwrap();
        let err = to_trash(&p, Path::new("pages/a.html"), &home(&tmp)).unwrap_err();
        assert!(matches!(err, TrashError::Unavailable(_)), "{err}");
        assert!(p.join("pages/a.html").is_file());
    }

    #[test]
    fn a_trash_that_is_a_link_is_not_written_through() {
        let tmp = tempfile::tempdir().unwrap();
        let p = project(&tmp);
        let elsewhere = tmp.path().join("elsewhere");
        fs::create_dir_all(elsewhere.join("files")).unwrap();
        fs::create_dir_all(elsewhere.join("info")).unwrap();
        fs::create_dir_all(tmp.path().join("share")).unwrap();
        std::os::unix::fs::symlink(&elsewhere, tmp.path().join("share/Trash")).unwrap();
        let err = to_trash(&p, Path::new("pages/a.html"), &home(&tmp)).unwrap_err();
        assert!(matches!(err, TrashError::Unavailable(_)), "{err}");
        assert!(p.join("pages/a.html").is_file());
        assert_eq!(fs::read_dir(elsewhere.join("files")).unwrap().count(), 0);
    }

    #[test]
    fn the_record_escapes_the_path() {
        let info = trash_info(Path::new("/home/u/My Site/ý%.html"), "2026-12-03T01:02:03");
        assert_eq!(
            info,
            "[Trash Info]\nPath=/home/u/My%20Site/%C3%BD%25.html\nDeletionDate=2026-12-03T01:02:03\n"
        );
    }

    #[test]
    fn dates_are_civil() {
        assert_eq!(utc_date(0), "1970-01-01T00:00:00");
        assert_eq!(utc_date(951_782_400), "2000-02-29T00:00:00");
        assert_eq!(utc_date(1_796_259_723), "2026-12-03T01:02:03");
    }
}

/// The real Trash (it puts a file there): `cargo test -p od-fs --lib
/// os_trash -- --ignored`. Checks Finder's Put Back record (`ptbL`) in
/// `~/.Trash/.DS_Store` (the terminal needs Full Disk Access to read it).
#[cfg(target_os = "macos")]
#[test]
#[ignore = "moves a file to the user's Trash"]
fn os_trash_keeps_put_back() {
    let home = PathBuf::from(std::env::var_os("HOME").unwrap());
    let tmp = tempfile::tempdir_in(home.join("Documents")).unwrap();
    let name = format!("contour-trash-probe-{}.txt", crate::nofollow::random_tag());
    fs::write(tmp.path().join(&name), "probe").unwrap();
    to_trash(tmp.path(), Path::new(&name), &OsTrash).unwrap();
    assert!(!tmp.path().join(&name).exists());
    let store = fs::read(home.join(".Trash/.DS_Store")).unwrap();
    let utf16: Vec<u8> = name.encode_utf16().flat_map(u16::to_be_bytes).collect();
    let at = store
        .windows(utf16.len())
        .position(|w| w == utf16.as_slice())
        .expect("a record of the file");
    assert_eq!(&store[at + utf16.len()..at + utf16.len() + 4], b"ptbL");
}
