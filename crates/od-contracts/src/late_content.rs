//! That a page was still adding content when an export stopped waiting for
//! it (#691). The daemon sends the [`HEADER`] with `POST …/export/image`,
//! `…/export/pdf`, `…/export/pdf-image` and `…/export/pptx`; the UI's export
//! toast and `od export` say it in words.

/// Response header, [`VALUE`]; absent when the page stood still.
pub const HEADER: &str = "x-od-late-content";
pub const VALUE: &str = "1";

/// The note in English, for `od export`.
pub const NOTE: &str = "the page was still adding content, so the export may miss some";

/// Whether the [`HEADER`]'s value, if any, says so.
#[must_use]
pub fn is_late(value: Option<&str>) -> bool {
    value.is_some_and(|v| v.trim() == VALUE)
}

#[cfg(test)]
mod tests {
    use super::{VALUE, is_late};

    #[test]
    fn only_the_headers_own_value_counts() {
        assert!(is_late(Some(VALUE)));
        for other in [None, Some(""), Some("0"), Some("true")] {
            assert!(!is_late(other), "{other:?}");
        }
    }
}
