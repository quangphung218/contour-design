//! Speaker notes of a deck (spec 1.2), read from the deck's HTML source by
//! the rule the daemon's PPTX export reads them with too
//! (`od_contracts::speaker_notes::extract`), and written back by Save.

pub use od_contracts::speaker_notes::extract;
use od_contracts::speaker_notes::{
    has_class, inline_notes, json_block, json_notes, script_json, slide_sections,
};
use serde_json::Value;

/// `html` with slide `index`'s note set to `note`, in the form the deck
/// already uses: its JSON block, else its inline `.notes` elements (one is
/// added to the slide when missing), else a new JSON block before
/// `</body>`. `count` is the deck's slide count.
#[must_use]
pub fn set_note(html: &str, index: usize, note: &str, count: usize) -> String {
    let note = note.trim();
    if let Some((start, end)) = json_block(html) {
        let parsed: Option<Value> = serde_json::from_str(html[start..end].trim()).ok();
        let wrapped = parsed.as_ref().is_some_and(|v| v.get("notes").is_some());
        let mut notes = json_notes(html).unwrap_or_default();
        notes.resize(notes.len().max(count).max(index + 1), String::new());
        notes[index] = note.to_owned();
        let list = Value::from(notes);
        let body = if wrapped {
            let mut obj = parsed.unwrap_or_default();
            obj["notes"] = list;
            obj
        } else {
            list
        };
        return format!("{}{}{}", &html[..start], script_json(&body), &html[end..]);
    }
    let lower = html.to_ascii_lowercase();
    let sections = slide_sections(&lower);
    let inline = !inline_notes(html).is_empty();
    if inline && let Some(&(start, end)) = sections.get(index) {
        let escaped = escape_note(note);
        return match notes_range(&lower, start, end) {
            Some((a, b)) => format!("{}{escaped}{}", &html[..a], &html[b..]),
            None => format!(
                "{}<aside class=\"notes\">{escaped}</aside>{}",
                &html[..end],
                &html[end..]
            ),
        };
    }
    let mut notes = vec![String::new(); count.max(index + 1)];
    notes[index] = note.to_owned();
    let block = format!(
        "<script type=\"application/json\" id=\"speaker-notes\">{}</script>\n",
        script_json(&Value::from(notes))
    );
    match lower.rfind("</body") {
        Some(i) => format!("{}{block}{}", &html[..i], &html[i..]),
        None => format!("{html}\n{block}"),
    }
}

fn escape_note(note: &str) -> String {
    note.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('\n', "<br>")
}

/// Byte range of the inner HTML of the first `.notes` element in
/// `start..end` (same offsets in `lower` and the source).
fn notes_range(lower: &str, start: usize, end: usize) -> Option<(usize, usize)> {
    let mut from = start;
    while from < end {
        let (open, tag_name) = ["<aside", "<div"]
            .iter()
            .filter_map(|t| lower[from..end].find(t).map(|i| (from + i, *t)))
            .min_by_key(|(i, _)| *i)?;
        let tag_len = lower[open..end].find('>')?;
        let body = open + tag_len + 1;
        if has_class(&lower[open..open + tag_len], "notes") {
            let close = format!("</{}", &tag_name[1..]);
            let stop = lower[body..end].find(&close).map_or(end, |e| body + e);
            return Some((body, stop));
        }
        from = body;
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_note_is_saved_where_the_deck_keeps_notes() {
        // JSON block: same shape back, other notes kept.
        let html = r#"<section class="slide">A</section><script type="application/json" id="speaker-notes">["one", null]</script>"#;
        let out = set_note(html, 1, " two\n", 3);
        assert_eq!(extract(&out, 3), ["one", "two", ""]);
        assert!(out.starts_with(r#"<section class="slide">A</section><script type="application/json" id="speaker-notes">"#));
        let obj = r#"<script id="speaker-notes">{"notes": ["a"], "v": 1}</script>"#;
        let out = set_note(obj, 0, "b </script> c", 1);
        assert_eq!(extract(&out, 1), ["b </script> c"]);
        assert!(
            out.contains(r#""v":1"#) && !out.contains("b </script>"),
            "{out}"
        );

        // Inline notes: replaced in place, or added to the slide without one.
        let inline = r#"<body><section class="slide"><h1>A</h1><aside class="notes">old</aside></section><section class="slide"><h1>B</h1></section></body>"#;
        let out = set_note(inline, 0, "new <b>&", 2);
        assert_eq!(extract(&out, 2), ["new <b>&", ""]);
        assert!(out.contains("new &lt;b&gt;&amp;"), "{out}");
        let out = set_note(inline, 1, "line 1\nline 2", 2);
        assert_eq!(extract(&out, 2), ["old", "line 1\nline 2"]);

        // No notes yet: a JSON block before </body>.
        let bare =
            "<body><section class=\"slide\">A</section><section class=\"slide\">B</section></body>";
        let out = set_note(bare, 1, "hi", 2);
        assert_eq!(extract(&out, 2), ["", "hi"]);
        assert!(out.ends_with("</script>\n</body>"), "{out}");
    }
}
