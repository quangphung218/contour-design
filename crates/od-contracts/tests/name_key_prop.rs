//! `name_key` is one name exactly when APFS takes two names as one file.
//! Properties over the names of `od_testkit` (case, folding, NFD,
//! Windows reserved, 255 bytes), and every pair of U+0000–U+FFFF, against
//! the disk itself on macOS.

#![allow(clippy::unwrap_used)] // test helpers fail loudly by design

use od_contracts::files::name_key;
use proptest::prelude::*;
use unicode_normalization::UnicodeNormalization as _;

proptest! {
    #![proptest_config(od_testkit::config())]

    #[test]
    fn name_key_is_idempotent(s in od_testkit::hazard_name()) {
        prop_assert_eq!(name_key(&name_key(&s)), name_key(&s));
    }

    #[test]
    fn nfc_and_nfd_share_a_key(s in od_testkit::hazard_name()) {
        let nfd: String = s.nfd().collect();
        let nfc: String = s.nfc().collect();
        prop_assert_eq!(name_key(&nfd), name_key(&s));
        prop_assert_eq!(name_key(&nfc), name_key(&s));
    }

    /// `Straße` and `STRASSE`, `mẩu` and `MẨU` NFD: one key.
    #[test]
    fn names_alike_share_a_key((a, b) in od_testkit::alike_pair()) {
        prop_assert_eq!(name_key(&a), name_key(&b), "{:?} {:?}", a, b);
    }

    /// The key keeps whole paths: one `/` per `/`, at the same places.
    #[test]
    fn a_path_keeps_its_folders(parts in prop::collection::vec(od_testkit::stem(), 1..4)) {
        let path = parts.join("/");
        let keyed: Vec<String> = parts.iter().map(|p| name_key(p)).collect();
        prop_assert_eq!(name_key(&path), keyed.join("/"));
    }
}

/// The names one letter of U+0000–U+FFFF may be sent as: `x` and the
/// letter, in capitals, small, folded, NFD, NFKC.
fn spellings(c: char) -> Vec<String> {
    let a = format!("x{c}");
    let mut out = vec![
        a.to_uppercase(),
        a.to_lowercase(),
        caseless::default_case_fold_str(&a),
        a.nfd().collect(),
        a.nfkc().collect(),
    ];
    out.retain(|b| *b != a && !b.contains(['/', '\0']));
    out.dedup();
    out
}

/// Every pair of [`spellings`] shares a key exactly when Unicode full case
/// folding (`od_testkit::fold`) makes them one, on every OS. A key by
/// lowercase fails 177 pairs (`ß`/`SS`, `ſ`/`s`, `ς`/`σ`…).
#[test]
fn every_pair_of_the_bmp_shares_a_key_as_folding_says() {
    let mut wrong = Vec::new();
    for c in od_testkit::bmp().filter(|c| !matches!(c, '/' | '\0')) {
        let a = format!("x{c}");
        for b in spellings(c) {
            let one = od_testkit::fold(&a) == od_testkit::fold(&b);
            if (name_key(&a) == name_key(&b)) != one {
                wrong.push(format!("U+{:04X} {a:?} {b:?} one={one}", u32::from(c)));
            }
        }
    }
    assert!(
        wrong.is_empty(),
        "{} pairs:\n{}",
        wrong.len(),
        wrong.join("\n")
    );
}

/// The disk is the oracle: two names are one file on APFS exactly when
/// they share a key, for every pair of [`spellings`] of U+0000–U+FFFF.
/// macOS only, on a volume that ignores case (the default): NTFS folds
/// by its own table (`ß` is not `SS`), Linux not at all.
///
/// One file on disk under two keys is never allowed: Contour would take
/// them for two files and write one over the other. The other way, one
/// key for two files on disk, only refuses a second name; it comes from
/// case pairs newer than the volume's table (Unicode 16–17 in Rust 1.100,
/// e.g. `ɷ`/`꟝`, not folded by macOS 15's APFS), so a few are allowed.
#[cfg(target_os = "macos")]
#[test]
fn every_pair_of_the_bmp_is_one_file_on_apfs_exactly_when_one_key() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("x"), b"").unwrap();
    if !dir.path().join("X").exists() {
        eprintln!("skipped: {} tells case apart", dir.path().display());
        return;
    }
    std::fs::remove_file(dir.path().join("x")).unwrap();
    let (mut pairs, mut wrong, mut newer) = (0, Vec::new(), Vec::new());
    for c in od_testkit::bmp().filter(|c| !matches!(c, '/' | '\0')) {
        let others = spellings(c);
        if others.is_empty() {
            continue;
        }
        let a = format!("x{c}");
        let path = dir.path().join(&a);
        if std::fs::write(&path, b"").is_err() {
            continue;
        }
        for b in others {
            pairs += 1;
            let one_file = dir.path().join(&b).exists();
            let one_key = name_key(&a) == name_key(&b);
            if one_file && !one_key {
                wrong.push(format!("U+{:04X} {a:?} {b:?} disk=true", u32::from(c)));
            } else if one_key && !one_file {
                newer.push(format!("U+{:04X} {a:?} {b:?}", u32::from(c)));
            }
        }
        std::fs::remove_file(&path).unwrap();
    }
    assert!(pairs > 10_000, "{pairs} pairs");
    assert!(
        wrong.is_empty(),
        "one file on disk under two keys, {} of {pairs} pairs:\n{}",
        wrong.len(),
        wrong.join("\n")
    );
    if !newer.is_empty() {
        eprintln!(
            "one key, two files on this volume (newer case pairs):\n{}",
            newer.join("\n")
        );
    }
    assert!(
        newer.len() <= 16,
        "one key for two files on disk, {} of {pairs} pairs:\n{}",
        newer.len(),
        newer.join("\n")
    );
}

/// Pairs APFS takes as one file and a key by lowercase kept apart, and
/// the letters cased in Unicode 17 (`caseless` has Unicode 16; Rust's
/// `to_lowercase` folds them): one key on every OS.
#[test]
fn names_one_on_apfs_share_a_key() {
    for (a, b) in [
        ("Straße.html", "STRASSE.html"),
        ("ſtar", "STAR"),
        ("ὀδυσσεύς", "ὈΔΥΣΣΕΎΣ"),
        ("µm", "μm"),
        ("ﬁle", "FILE"),
        ("\u{A7CE}", "\u{A7CF}"),
        ("\u{A7D2}", "\u{A7D3}"),
        ("\u{A7D4}", "\u{A7D5}"),
    ] {
        assert_eq!(name_key(a), name_key(b), "{a:?} {b:?}");
    }
    // Cherokee small letters fold to the capitals, not the other way.
    assert_eq!(name_key("\u{AB70}"), name_key("\u{13A0}"));
    assert_eq!(name_key("\u{13A0}"), "\u{13A0}");
    // Two names on APFS: a dotless `ı` is no `I`, a dotted `İ` no `i`.
    assert_ne!(name_key("ı"), name_key("I"));
    assert_ne!(name_key("İ"), name_key("i"));
}
