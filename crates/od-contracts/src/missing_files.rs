//! The project files a one-file HTML export does not hold, though the page
//! uses them: its scripts name them (#661), and the browser finds nothing
//! beside the exported file; or the page loads one where a file of its type
//! is of no use (text as a CSS background). The daemon sends
//! them as the [`HEADER`] of `POST …/export/html`; the UI's export toast
//! and `od export` name them.
//!
//! What the page uses and the project does not have either goes in a header
//! of its own ([`ABSENT_HEADER`], #693), of the renders too (image, PDF,
//! PPTX): a ZIP does not bring it.

/// Response header naming the files; not sent when there are none.
pub const HEADER: &str = "x-od-missing-files";

/// Response header naming what the page uses and Contour did not find in
/// the project, in the form of [`HEADER`]; not sent when there is nothing.
pub const ABSENT_HEADER: &str = "x-od-absent-files";

/// How many files the header names; the rest is a count.
pub const NAMED: usize = 20;

/// The most characters of one name [`MissingFiles::of_absent`] keeps.
const MOST_CHARS: usize = 120;

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MissingFiles {
    /// Project paths, at most [`NAMED`].
    pub files: Vec<String>,
    /// How many there are in all.
    pub total: usize,
}

impl MissingFiles {
    /// `None` when nothing is missing.
    #[must_use]
    pub fn of(mut files: Vec<String>) -> Option<Self> {
        let total = files.len();
        files.truncate(NAMED);
        (total > 0).then_some(Self { files, total })
    }

    /// [`Self::of`] for [`ABSENT_HEADER`]. No file has these names, the page
    /// says them: one may be a picture's whole data, or hold what a terminal
    /// obeys. A long one is cut, and no control character is kept.
    #[must_use]
    pub fn of_absent(names: impl IntoIterator<Item = String>) -> Option<Self> {
        let short = |name: String| {
            let mut chars = name.chars().filter(|c| !c.is_control());
            let mut out: String = chars.by_ref().take(MOST_CHARS).collect();
            if chars.next().is_some() {
                out.push('…');
            }
            out
        };
        let names = names.into_iter().map(short).filter(|n| !n.is_empty());
        Self::of(names.collect())
    }

    /// The [`HEADER`] value: `total=2; files=img/tea.png,img/b%C3%A1n.png`
    /// (each path percent-encoded, so the value is ASCII).
    #[must_use]
    pub fn to_header(&self) -> String {
        to_header(&self.files, self.total)
    }

    /// Reads a [`HEADER`] value; `None` for anything else.
    #[must_use]
    pub fn parse(value: &str) -> Option<Self> {
        parse(value).map(|(files, total)| Self { files, total })
    }

    /// At most `most` names and how many more: `img/a.png, img/b.png +3`.
    #[must_use]
    pub fn list(&self, most: usize) -> String {
        list(&self.files, self.total, most)
    }

    /// The note in English, for `od export`.
    #[must_use]
    pub fn describe(&self) -> String {
        format!(
            "the page uses files that are not in this HTML file: {}; export ZIP to keep them",
            self.list(NAMED)
        )
    }

    /// The note of [`ABSENT_HEADER`] in English, for `od export`.
    #[must_use]
    pub fn describe_absent(&self) -> String {
        format!(
            "the page uses files that are not in the project: {}",
            self.list(NAMED)
        )
    }
}

/// `total=2; files=a,b`, each path percent-encoded ([`crate::left_out`]
/// sends its paths the same way).
pub(crate) fn to_header(files: &[String], total: usize) -> String {
    let files: Vec<String> = files.iter().map(|f| encode(f)).collect();
    format!("total={total}; files={}", files.join(","))
}

/// Reads a [`to_header`] value; `None` for anything else, or no path.
pub(crate) fn parse(value: &str) -> Option<(Vec<String>, usize)> {
    let (total, files) = value.split_once(';')?;
    let total = total.trim().strip_prefix("total=")?.parse().ok()?;
    let files: Vec<String> = files
        .trim()
        .strip_prefix("files=")?
        .split(',')
        .filter(|f| !f.is_empty())
        .map(decode)
        .collect::<Option<_>>()?;
    (!files.is_empty()).then_some((files, total))
}

/// At most `most` of `files`, and how many more there are of `total`.
pub(crate) fn list(files: &[String], total: usize, most: usize) -> String {
    let shown = files.len().min(most);
    let mut out = files[..shown].join(", ");
    if total > shown {
        out.push_str(&format!(" +{}", total - shown));
    }
    out
}

fn encode(path: &str) -> String {
    let mut out = String::with_capacity(path.len());
    for b in path.bytes() {
        if b.is_ascii_alphanumeric() || b"/-._~".contains(&b) {
            out.push(char::from(b));
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

fn decode(raw: &str) -> Option<String> {
    let mut bytes = Vec::with_capacity(raw.len());
    let mut rest = raw.bytes();
    while let Some(b) = rest.next() {
        if b == b'%' {
            let hi = char::from(rest.next()?).to_digit(16)?;
            let lo = char::from(rest.next()?).to_digit(16)?;
            bytes.push(u8::try_from(hi * 16 + lo).ok()?);
        } else {
            bytes.push(b);
        }
    }
    String::from_utf8(bytes).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_header_round_trips_in_ascii() {
        let files = vec!["img/tea.png".to_owned(), "ảnh/a, b;c%.png".to_owned()];
        let missing = MissingFiles::of(files.clone()).unwrap();
        let header = missing.to_header();
        assert!(header.is_ascii(), "{header}");
        assert_eq!(MissingFiles::parse(&header), Some(missing));
        assert_eq!(MissingFiles::of(Vec::new()), None);
        for bad in [
            "",
            "total=1",
            "total=x; files=a",
            "total=1; files=",
            "total=1; files=%f",
        ] {
            assert_eq!(MissingFiles::parse(bad), None, "{bad:?}");
        }
    }

    #[test]
    fn many_files_are_named_up_to_a_limit_and_counted() {
        let files: Vec<String> = (0..25).map(|i| format!("{i}.png")).collect();
        let missing = MissingFiles::of(files).unwrap();
        assert_eq!((missing.files.len(), missing.total), (NAMED, 25));
        assert_eq!(missing.list(2), "0.png, 1.png +23");
        assert!(
            missing
                .describe()
                .ends_with("19.png +5; export ZIP to keep them")
        );
        let one = MissingFiles::of(vec!["a.png".to_owned()]).unwrap();
        assert_eq!(one.list(3), "a.png");
    }

    /// #693: a name nothing on the disk bounds stays short in the header and
    /// harmless in a terminal.
    #[test]
    fn a_name_only_the_page_says_is_cut_and_has_no_control_character() {
        let names = [
            "img/tea.png",
            "\u{1b}[2Jcup.png",
            "\n",
            &"ả".repeat(100_000),
        ];
        let absent = MissingFiles::of_absent(names.map(str::to_owned)).unwrap();
        let cut = format!("{}…", "ả".repeat(MOST_CHARS));
        assert_eq!(absent.files, ["img/tea.png", "[2Jcup.png", &cut]);
        assert_eq!(absent.total, 3);
        assert_eq!(MissingFiles::of_absent(Vec::new()), None);
        let note = absent.describe_absent();
        assert!(note.contains("not in the project: img/tea.png, "), "{note}");
        assert!(!note.contains("ZIP"), "{note}");
    }
}
