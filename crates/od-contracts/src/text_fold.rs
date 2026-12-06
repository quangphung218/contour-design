//! Text as search compares it: lower case, without diacritics, whether it
//! was typed precomposed (NFC) or with combining marks (NFD). "cai dat",
//! "CÀI ĐẶT" and "Cài đặt" fold alike (#448). The UI's searches and the
//! daemon's `/api/search` (SQLite function `od_fold`) share it.

use unicode_normalization::char::decompose_canonical;

/// Combining marks dropped: the diacritics of Latin, Greek and Cyrillic
/// letters. Marks of other scripts (Thai vowels, the kana voicing marks)
/// change the letter and stay.
fn is_diacritic(c: char) -> bool {
    matches!(c,
        '\u{300}'..='\u{36f}'
        | '\u{1ab0}'..='\u{1aff}'
        | '\u{1dc0}'..='\u{1dff}'
        | '\u{20d0}'..='\u{20ff}'
        | '\u{fe20}'..='\u{fe2f}')
}

/// Letters with no decomposition that a search still reads as their base.
fn base_of(c: char) -> char {
    match c {
        'đ' | 'ð' => 'd',
        'ø' => 'o',
        'ł' => 'l',
        'ı' => 'i',
        'ħ' => 'h',
        'ŧ' => 't',
        other => other,
    }
}

/// Calls `out` with each folded char of `c`. Only chars below U+2000
/// (Latin, Greek, Cyrillic, Vietnamese) are decomposed: a Hangul syllable
/// stays one char.
fn fold_char(c: char, mut out: impl FnMut(char)) {
    if c.is_ascii() {
        out(c.to_ascii_lowercase());
        return;
    }
    let mut push = |d: char| {
        if !is_diacritic(d) {
            for l in d.to_lowercase() {
                out(base_of(l));
            }
        }
    };
    if c < '\u{2000}' {
        decompose_canonical(c, &mut push);
    } else {
        push(c);
    }
}

/// `text` folded: lower case, without diacritics.
#[must_use]
pub fn fold(text: &str) -> String {
    if text
        .bytes()
        .all(|b| b.is_ascii() && !b.is_ascii_uppercase())
    {
        return text.to_owned();
    }
    let mut out = String::with_capacity(text.len());
    fold_into(text, &mut out);
    out
}

/// First chars with a table entry: Latin-1 to Latin Extended-B, and
/// Latin Extended Additional (the precomposed Vietnamese letters).
const TABLE_RANGES: [(u32, u32); 2] = [(0xc0, 0x250), (0x1e00, 0x1f00)];

/// The fold of each char of [`TABLE_RANGES`] that folds to exactly one
/// char (`0`: another count, folded the slow way). A search scans every
/// message (`od_contains`), so the common letters skip decomposing.
fn table() -> &'static [Vec<u32>; 2] {
    static TABLE: std::sync::OnceLock<[Vec<u32>; 2]> = std::sync::OnceLock::new();
    TABLE.get_or_init(|| {
        TABLE_RANGES.map(|(from, to)| {
            (from..to)
                .map(|u| {
                    let Some(c) = char::from_u32(u) else { return 0 };
                    let mut one = None;
                    let mut n = 0;
                    fold_char(c, |f| {
                        one = Some(f);
                        n += 1;
                    });
                    match (n, one) {
                        (1, Some(f)) => u32::from(f),
                        _ => 0,
                    }
                })
                .collect()
        })
    })
}

/// Appends `text` folded to `out`, as [`fold`] gives it. Chars of
/// [`TABLE_RANGES`] go through [`table`].
pub fn fold_into(text: &str, out: &mut String) {
    let [latin, viet] = table();
    let mut rest = text;
    while !rest.is_empty() {
        // A run of ASCII is copied and lowercased whole: most of a page,
        // even a Vietnamese one, is ASCII (a project search folds 50 MB).
        let run = rest
            .bytes()
            .position(|b| !b.is_ascii())
            .unwrap_or(rest.len());
        if run > 0 {
            let start = out.len();
            out.push_str(&rest[..run]);
            if let Some(copied) = out.get_mut(start..) {
                copied.make_ascii_lowercase();
            }
            rest = &rest[run..];
            continue;
        }
        let Some(c) = rest.chars().next() else { break };
        rest = &rest[c.len_utf8()..];
        let u = u32::from(c);
        let entry = match u {
            0..0x80 => {
                out.push(c.to_ascii_lowercase());
                continue;
            }
            0xc0..0x250 => latin[(u - 0xc0) as usize],
            0x1e00..0x1f00 => viet[(u - 0x1e00) as usize],
            _ => 0,
        };
        match char::from_u32(entry).filter(|f| *f != '\0') {
            Some(f) => out.push(f),
            None => fold_char(c, |f| out.push(f)),
        }
    }
}

/// Whether `text` folded holds `folded`, a needle folded already
/// ([`fold`]); `buf` is reused between calls. What `od_contains` runs for
/// every row a search scans.
pub fn holds_folded(text: &str, folded: &str, buf: &mut String) -> bool {
    if folded.is_empty() {
        return true;
    }
    buf.clear();
    fold_into(text, buf);
    buf.contains(folded)
}

/// `text` folded, each folded char with the index (in chars) of the char
/// of `text` it came from, so a match found in the folded text points
/// back into the original one.
#[must_use]
pub fn fold_indexed(text: &str) -> Vec<(char, usize)> {
    let mut out = Vec::with_capacity(text.len());
    for (i, c) in text.chars().enumerate() {
        fold_char(c, |f| out.push((f, i)));
    }
    out
}

/// Whether `haystack` holds `needle`, both folded. An empty needle is in
/// every text.
#[must_use]
pub fn contains(haystack: &str, needle: &str) -> bool {
    fold(haystack).contains(&fold(needle))
}

#[cfg(test)]
mod tests {
    use super::*;
    use unicode_normalization::UnicodeNormalization as _;

    #[test]
    fn accents_and_case_fold_away_in_either_form() {
        assert_eq!(fold("Cài đặt"), "cai dat");
        assert_eq!(fold("NGÂN HÀNG"), "ngan hang");
        assert_eq!(fold("Đà Nẵng"), "da nang");
        let nfd: String = "Thiết kế trang chủ ngân hàng".nfd().collect();
        assert_ne!(nfd, "Thiết kế trang chủ ngân hàng");
        assert_eq!(fold(&nfd), "thiet ke trang chu ngan hang");
        assert_eq!(fold("Ćwiczenie Ølstue Łódź"), "cwiczenie olstue lodz");
    }

    #[test]
    fn other_scripts_keep_their_letters() {
        assert_eq!(fold("한국어"), "한국어");
        assert_eq!(fold("がぎ"), "がぎ");
        assert_eq!(fold("Привет"), "привет");
        assert_eq!(fold("already plain"), "already plain");
    }

    #[test]
    fn contains_folds_both_sides() {
        assert!(contains("Thiết kế trang chủ ngân hàng", "ngan hang"));
        assert!(contains("Thiết kế trang chủ ngân hàng", "NGÂN HÀNG"));
        assert!(contains("Cài đặt", "cai dat"));
        assert!(contains("cai dat", "Cài đặt"));
        assert!(!contains("Cài đặt", "cai dap"));
        assert!(contains("anything", ""));
    }

    #[test]
    fn runs_of_ascii_fold_as_each_char_does() {
        for text in [
            "",
            "ABC def",
            "Thiết kế TRANG chủ, NGÂN HÀNG 2026!",
            "ÀÁ mixed ẞ ß İ ǅ end",
            "한국어 ABC がぎ Привет XYZ",
        ] {
            let mut fast = String::new();
            fold_into(text, &mut fast);
            let mut slow = String::new();
            for c in text.chars() {
                fold_char(c, |f| slow.push(f));
            }
            assert_eq!(fast, slow, "{text}");
        }
    }

    #[test]
    fn the_table_folds_as_the_slow_way() {
        for (from, to) in TABLE_RANGES {
            for c in (from..to).filter_map(char::from_u32) {
                let mut slow = String::new();
                fold_char(c, |f| slow.push(f));
                let mut fast = String::new();
                fold_into(&c.to_string(), &mut fast);
                assert_eq!(fast, slow, "{c} U+{:04X}", u32::from(c));
            }
        }
        let mut buf = String::new();
        assert!(holds_folded("Thiết kế NGÂN HÀNG", "ngan hang", &mut buf));
        assert!(!holds_folded("Thiết kế", "ngan", &mut buf));
        assert!(holds_folded("x", "", &mut buf));
    }

    #[test]
    fn folded_chars_point_back_at_their_source() {
        let nfd: String = "aề b".nfd().collect();
        let folded = fold_indexed(&nfd);
        let text: String = folded.iter().map(|(c, _)| c).collect();
        assert_eq!(text, "ae b");
        // `e` and its two marks are chars 1..=3; the space is char 4.
        assert_eq!(
            folded.iter().map(|(_, i)| *i).collect::<Vec<_>>(),
            [0, 1, 4, 5]
        );
    }
}
