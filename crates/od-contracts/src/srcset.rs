//! The `srcset` attribute read as a browser reads it (HTML standard,
//! "parse a srcset attribute"): a URL ends at white space, so a comma
//! inside it stays (`w_400,h_300/a.jpg`, `data:image/png;base64,…`). Only
//! a comma at the end of the URL, or one after the descriptor, ends the
//! candidate (#664). Used by the one-file HTML export and `od mcp`.

/// One image of a `srcset`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Candidate<'a> {
    pub url: &'a str,
    /// `2x`, `480w`; empty when there is none.
    pub descriptor: &'a str,
}

/// The candidates of `srcset`, in order.
#[must_use]
pub fn candidates(srcset: &str) -> Vec<Candidate<'_>> {
    let space = |c: char| c.is_ascii_whitespace();
    let mut out = Vec::new();
    let mut rest = srcset;
    loop {
        rest = rest.trim_start_matches(|c| space(c) || c == ',');
        if rest.is_empty() {
            return out;
        }
        let (word, after) = rest.split_at(rest.find(space).unwrap_or(rest.len()));
        let url = word.trim_end_matches(',');
        let mut descriptor = "";
        rest = after;
        if url.len() == word.len() {
            let end = descriptor_end(after);
            descriptor = after[..end].trim_matches(space);
            rest = &after[end..];
        }
        out.push(Candidate { url, descriptor });
    }
}

/// Where the descriptor at the start of `text` ends: the first comma
/// outside parentheses, else the end.
fn descriptor_end(text: &str) -> usize {
    let mut in_parens = false;
    for (i, c) in text.char_indices() {
        match c {
            '(' => in_parens = true,
            ')' => in_parens = false,
            ',' if !in_parens => return i,
            _ => {}
        }
    }
    text.len()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(srcset: &str) -> Vec<(&str, &str)> {
        candidates(srcset)
            .into_iter()
            .map(|c| (c.url, c.descriptor))
            .collect()
    }

    #[test]
    fn a_comma_inside_a_url_does_not_end_it() {
        assert_eq!(
            read("https://res.cloudinary.com/demo/image/upload/w_400,h_300/a.jpg 1x"),
            [(
                "https://res.cloudinary.com/demo/image/upload/w_400,h_300/a.jpg",
                "1x"
            )]
        );
        assert_eq!(
            read("data:image/png;base64,iVBORw0KGgo= 1x, data:image/gif;base64,R0lG 2x"),
            [
                ("data:image/png;base64,iVBORw0KGgo=", "1x"),
                ("data:image/gif;base64,R0lG", "2x")
            ]
        );
        assert_eq!(read("a,b.png"), [("a,b.png", "")]);
    }

    #[test]
    fn a_comma_at_the_end_of_a_url_or_after_a_descriptor_ends_the_candidate() {
        assert_eq!(read("a.png, b.png 2x"), [("a.png", ""), ("b.png", "2x")]);
        assert_eq!(
            read("a.png 1x,b.png 2x"),
            [("a.png", "1x"), ("b.png", "2x")]
        );
        assert_eq!(
            read("\n  a.png 480w ,\n\t b.png\t960w\n"),
            [("a.png", "480w"), ("b.png", "960w")]
        );
        assert_eq!(read("a.png,, b.png"), [("a.png", ""), ("b.png", "")]);
        assert_eq!(
            read("a.png calc(1x, 2x), b.png"),
            [("a.png", "calc(1x, 2x)"), ("b.png", "")]
        );
    }

    #[test]
    fn nothing_but_commas_and_space_has_no_candidate() {
        for empty in ["", "  ", ", ,", "\n"] {
            assert!(read(empty).is_empty(), "{empty:?}");
        }
    }
}
