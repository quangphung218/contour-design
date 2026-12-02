//! What the workspace's property tests (proptest) share: the run's
//! [`config`], and names of files and folders that one disk takes as one
//! and another as two, or refuses.
//!
//! A dev-dependency only. The names are built from Unicode's own data
//! ([`fold`]: NFC, full case folding, NFC), the way APFS compares names;
//! `od-contracts/tests/name_key_prop.rs` checks that rule against the disk
//! itself, so a test that takes names from here does not trust it blindly.

pub mod atomic;
pub mod slides;
pub mod tree;

use proptest::prelude::*;
use proptest::test_runner::Config;
use std::collections::BTreeMap;
use std::sync::LazyLock;
use unicode_normalization::UnicodeNormalization as _;

/// The name libtest knows a test by in the binary that runs it, for a test
/// that runs its own binary again on one test (`--exact`): `<file>::<test>`
/// in a crate's `tests/it.rs`, which takes each file as a module, `<test>`
/// in a binary of its own. Pass `module_path!()`.
#[must_use]
pub fn test_name(module_path: &str, test: &str) -> String {
    match module_path.split_once("::") {
        Some((_, module)) => format!("{module}::{test}"),
        None => test.to_owned(),
    }
}

/// Whether a child run on one test name ran exactly one test (libtest's
/// stdout): a name that matches nothing runs none and still exits 0.
#[must_use]
pub fn ran_one_test(stdout: &str) -> bool {
    stdout.lines().any(|l| l == "running 1 test")
}

/// The run of a property: `PROPTEST_CASES` cases, else proptest's 256,
/// and no `proptest-regressions` file written next to the test. A failure
/// prints its input, shrunk: keep it as an example test.
#[must_use]
pub fn config() -> Config {
    Config {
        failure_persistence: None,
        ..Config::default()
    }
}

/// [`config`] for a property whose cases are slow (a store opened, a disk
/// written): `cases`, unless `PROPTEST_CASES` asks for another number.
#[must_use]
pub fn config_cases(cases: u32) -> Config {
    let asked = std::env::var("PROPTEST_CASES")
        .ok()
        .and_then(|n| n.parse().ok());
    Config {
        cases: asked.unwrap_or(cases),
        ..config()
    }
}

/// `s` as APFS compares names: NFC, full case folding (`ß` and `SS`,
/// `ſ` and `s`, `ς` and `σ` are one), NFC again. A letter `caseless`
/// (Unicode 16) leaves as it is folds to its lowercase when that one folds
/// to itself: the letters cased in Unicode 17 (U+A7CE…). The rule of
/// `od_contracts::name_key`, kept apart so the replay of a fix from before
/// that function builds.
#[must_use]
pub fn fold(s: &str) -> String {
    use caseless::Caseless as _;
    let mut out = String::with_capacity(s.len());
    for c in s.nfc() {
        let start = out.len();
        out.extend(std::iter::once(c).default_case_fold());
        let left_as_is = out[start..].chars().eq(std::iter::once(c));
        if left_as_is && c.to_lowercase().default_case_fold().eq(c.to_lowercase()) {
            out.truncate(start);
            out.extend(c.to_lowercase());
        }
    }
    out.nfc().collect()
}

/// Every scalar value of the Basic Multilingual Plane, U+0000–U+FFFF
/// (surrogates are none).
pub fn bmp() -> impl Iterator<Item = char> {
    (0..=0xFFFF_u32).filter_map(char::from_u32)
}

/// A name a project may hold: letters, digits, marks, `-` and `_`
/// (`od_store::paths::sanitize_name` keeps them as they are).
fn keeps(s: &str) -> bool {
    !s.is_empty()
        && s.chars().all(|c| {
            c.is_alphanumeric()
                || unicode_normalization::char::is_combining_mark(c)
                || matches!(c, '-' | '_')
        })
}

/// For each [`fold`] of one letter or digit, every spelling of it a
/// project may hold: the letters of that fold, the fold itself and its
/// capitals (`ß`, `ẞ`, `ss`, `SS`), each NFC and NFD.
static SPELLINGS: LazyLock<BTreeMap<String, Vec<String>>> = LazyLock::new(|| {
    let mut by_fold: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for c in bmp().filter(|c| c.is_alphanumeric()) {
        let one = c.to_string();
        let key = fold(&one);
        let upper = key.to_uppercase();
        let spellings = by_fold.entry(key.clone()).or_default();
        for s in [one, key.clone(), upper] {
            for form in [s.nfc().collect::<String>(), s.nfd().collect()] {
                if keeps(&form) && fold(&form) == key && !spellings.contains(&form) {
                    spellings.push(form);
                }
            }
        }
    }
    by_fold
});

/// The spellings of `c` (one at least: `c` itself).
fn spellings_of(c: char) -> Vec<String> {
    SPELLINGS
        .get(&fold(&c.to_string()))
        .filter(|s| !s.is_empty())
        .cloned()
        .unwrap_or_else(|| vec![c.to_string()])
}

/// The letters whose full case folding is not their lowercase: `ß`
/// (`ss`), `ſ` (`s`), `ς` (`σ`), `µ` (`μ`), `ﬁ` (`fi`), Cyrillic and
/// Cherokee variants… (177 pairs of letters and digits a key by lowercase missed).
pub static FOLDING_LETTERS: LazyLock<Vec<char>> = LazyLock::new(|| {
    bmp()
        .filter(|c| c.is_alphanumeric())
        .filter(|&c| {
            fold(&c.to_string())
                != c.to_lowercase()
                    .collect::<String>()
                    .nfc()
                    .collect::<String>()
        })
        .collect()
});

/// Vietnamese letters with one or two marks, NFC: macOS may send them NFD.
const VIETNAMESE: &str =
    "ăâđêôơưàảãáạằẳẵắặầẩẫấậèẻẽéẹềểễếệìỉĩíịòỏõóọồổỗốộờởỡớợùủũúụừửữứựỳỷỹýỵĐƠƯẨỆỘỮ";

/// Letters whose case is odd in some language or form.
const ODD_CASE: &str = "İıKÅΣσςǅǄǆϐϑϕϖϰϱϵẛᲀ";

/// One letter of a name: plain ASCII, or one that folds, decomposes or
/// changes case in an odd way.
pub fn letter() -> impl Strategy<Value = char> {
    let ascii: Vec<char> = ('a'..='z').chain('A'..='Z').chain('0'..='9').collect();
    let odd: Vec<char> = VIETNAMESE
        .chars()
        .chain(ODD_CASE.chars())
        .chain(FOLDING_LETTERS.iter().copied())
        .collect();
    prop_oneof![prop::sample::select(ascii), prop::sample::select(odd)]
}

/// A name of 1 to 8 [`letter`]s, NFC, as a project may hold it.
pub fn stem() -> impl Strategy<Value = String> {
    prop::collection::vec(letter(), 1..8)
        .prop_map(|v| v.into_iter().collect::<String>().nfc().collect())
}

/// `(a, b)`: a [`stem`] and another spelling of it that macOS takes as
/// the same name: each letter swapped for one of its spellings (`Straße`,
/// `STRASSE`; `mẩu`, `MẨU` NFD). Often `b` is `a`.
pub fn alike_pair() -> impl Strategy<Value = (String, String)> {
    stem().prop_flat_map(|a| {
        let letters: Vec<_> = a
            .chars()
            .map(|c| prop::sample::select(spellings_of(c)))
            .collect();
        (Just(a), letters.prop_map(|parts| parts.concat()))
    })
}

/// `(a, b)` of [`alike_pair`] where `b` differs from `a` after NFC: in
/// case or folding, so a disk that tells case apart keeps both.
pub fn case_pair() -> impl Strategy<Value = (String, String)> {
    alike_pair().prop_filter("b differs in case or folding", |(a, b)| a.nfc().ne(b.nfc()))
}

/// Names Windows refuses as a file (`CON`, `com1.txt`, `Lpt9`), in any case.
pub fn windows_reserved() -> impl Strategy<Value = String> {
    let stems: Vec<String> = ["CON", "PRN", "AUX", "NUL"]
        .into_iter()
        .map(str::to_owned)
        .chain((1..=9).flat_map(|n| [format!("COM{n}"), format!("LPT{n}")]))
        .collect();
    (
        prop::sample::select(stems),
        any::<bool>(),
        prop::sample::select(vec!["", ".txt", ".html", ".png"]),
    )
        .prop_map(|(stem, lower, ext)| {
            let stem = if lower {
                stem.to_ascii_lowercase()
            } else {
                stem
            };
            format!("{stem}{ext}")
        })
}

/// A name of exactly 255 bytes in UTF-8 (the longest most disks take),
/// of one-, two- and three-byte letters.
pub fn long_name() -> impl Strategy<Value = String> {
    prop::collection::vec(prop::sample::select(vec!['a', 'é', 'ẩ', 'ß']), 85..=255).prop_map(
        |letters| {
            let mut name = String::new();
            for c in letters {
                if name.len() + c.len_utf8() > 255 {
                    break;
                }
                name.push(c);
            }
            while name.len() < 255 {
                name.push('a');
            }
            name
        },
    )
}

/// A name that is no file: `.`, `..`, empty, only spaces.
pub fn dot_name() -> impl Strategy<Value = String> {
    prop::sample::select(vec![
        ".".to_owned(),
        "..".to_owned(),
        String::new(),
        "  ".to_owned(),
    ])
}

/// Any name above: a [`stem`] (NFC or NFD), Windows reserved, 255 bytes,
/// `.`/`..`.
pub fn hazard_name() -> impl Strategy<Value = String> {
    prop_oneof![
        3 => stem(),
        2 => stem().prop_map(|s| s.nfd().collect()),
        1 => windows_reserved(),
        1 => long_name(),
        1 => dot_name(),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_test_in_it_rs_is_named_by_its_file() {
        assert_eq!(test_name("it::tmp_clean", "inner"), "tmp_clean::inner");
        assert_eq!(test_name("it::a::b", "inner"), "a::b::inner");
        assert_eq!(test_name("tmp_clean", "inner"), "inner");
    }

    #[test]
    fn only_one_test_run_counts() {
        assert!(ran_one_test("\nrunning 1 test\ntest a ... ok\n"));
        assert!(!ran_one_test(
            "\nrunning 0 tests\n\ntest result: ok. 0 passed"
        ));
        assert!(!ran_one_test("running 12 tests\n"));
    }

    #[test]
    fn the_letters_that_fold_are_those_a_lowercase_key_missed() {
        for c in ['ß', 'ſ', 'ς', 'µ', 'ﬁ', 'ẞ'] {
            assert!(FOLDING_LETTERS.contains(&c), "{c}");
        }
        for c in ['a', 'Z', 'é', 'ẩ', 'σ'] {
            assert!(!FOLDING_LETTERS.contains(&c), "{c}");
        }
    }

    #[test]
    fn the_spellings_of_a_letter_share_its_fold() {
        assert!(spellings_of('ß').contains(&"SS".to_owned()));
        assert!(spellings_of('ß').contains(&"ẞ".to_owned()));
        assert!(spellings_of('ẩ').contains(&"A\u{302}\u{309}".to_owned()));
        for c in bmp().filter(|c| c.is_alphanumeric()).step_by(7) {
            let key = fold(&c.to_string());
            for s in spellings_of(c) {
                assert_eq!(fold(&s), key, "{c:?} {s:?}");
            }
        }
    }

    #[test]
    fn a_long_name_is_255_bytes() {
        let mut runner = proptest::test_runner::TestRunner::new(config_cases(32));
        runner
            .run(&long_name(), |n| {
                prop_assert_eq!(n.len(), 255);
                Ok(())
            })
            .unwrap_or_else(|e| panic!("{e}"));
    }
}
