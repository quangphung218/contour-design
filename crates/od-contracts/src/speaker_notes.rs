//! The speaker notes a deck keeps as JSON (`<script id="speaker-notes">`,
//! an array or `{"notes": [...]}`, one entry per slide by place). The UI
//! reads and writes it (`od-ui/src/speaker_notes.rs`); the daemon moves an
//! entry along with its slide (`POST …/slides/move`). Here so both use one
//! reading of it (od-ui builds to WASM and takes no other crate).

use serde_json::Value;

/// Byte range of the body of the `<script id="speaker-notes">` block.
#[must_use]
pub fn json_block(html: &str) -> Option<(usize, usize)> {
    let lower = html.to_ascii_lowercase();
    let mut from = 0;
    while let Some(i) = lower[from..].find("<script") {
        let open = from + i;
        let tag_end = open + lower[open..].find('>')?;
        let tag = &lower[open..tag_end];
        let body_end = tag_end + lower[tag_end..].find("</script")?;
        from = body_end;
        if has_id(tag, "speaker-notes") {
            return Some((tag_end + 1, body_end));
        }
    }
    None
}

fn has_id(tag: &str, id: &str) -> bool {
    ["\"", "'"]
        .iter()
        .any(|q| tag.contains(&format!("id={q}{id}{q}")))
        || tag.contains(&format!("id={id}"))
}

/// JSON that cannot close its `<script>` early.
#[must_use]
pub fn script_json(v: &Value) -> String {
    v.to_string().replace("</", "<\\/")
}

/// `html` with the note of slide `from` moved to place `to`, as the slide
/// itself moved: in the block's own shape (array, or `notes` beside other
/// keys). `None` when there is nothing to move: no block, a block that is
/// not notes, or no note at `from` (a list shorter than the deck). A place
/// `to` past the list's end puts the note at its end.
#[must_use]
pub fn move_json_note(html: &str, from: usize, to: usize) -> Option<String> {
    let (start, end) = json_block(html)?;
    let mut parsed: Value = serde_json::from_str(html[start..end].trim()).ok()?;
    let list = if parsed.is_array() {
        parsed.as_array_mut()?
    } else {
        parsed.get_mut("notes")?.as_array_mut()?
    };
    if from >= list.len() {
        return None;
    }
    let note = list.remove(from);
    let at = to.min(list.len());
    list.insert(at, note);
    Some(format!(
        "{}{}{}",
        &html[..start],
        script_json(&parsed),
        &html[end..]
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn notes(html: &str) -> Value {
        let (s, e) = json_block(html).unwrap();
        serde_json::from_str(&html[s..e]).unwrap()
    }

    #[test]
    fn a_note_moves_with_its_slide_in_the_blocks_shape() {
        let arr = r#"<p>x</p><script type="application/json" id="speaker-notes">["a","b","c","d"]</script>"#;
        let out = move_json_note(arr, 3, 1).unwrap();
        assert_eq!(notes(&out), serde_json::json!(["a", "d", "b", "c"]));
        assert!(out.starts_with(r#"<p>x</p><script type="application/json" id="speaker-notes">"#));
        let obj = r#"<script id='speaker-notes'>{"notes":["a",null,"c"],"v":1}</script>"#;
        let out = move_json_note(obj, 0, 2).unwrap();
        assert_eq!(
            notes(&out),
            serde_json::json!({"notes": [null, "c", "a"], "v": 1})
        );
        // A note that reads </script> (written escaped) stays escaped.
        let tricky = r#"<script id="speaker-notes">["a <\/script> b","c"]</script>"#;
        let out = move_json_note(tricky, 0, 1).unwrap();
        assert!(out.ends_with(r#"["c","a <\/script> b"]</script>"#), "{out}");
    }

    #[test]
    fn nothing_to_move_is_none() {
        let short = r#"<script id="speaker-notes">["a","b"]</script>"#;
        assert_eq!(move_json_note(short, 3, 0), None, "no note at slide 4");
        let past = move_json_note(short, 0, 4).unwrap();
        assert_eq!(
            notes(&past),
            serde_json::json!(["b", "a"]),
            "past the end: at the end"
        );
        assert_eq!(move_json_note("<p>no notes</p>", 0, 1), None);
        assert_eq!(
            move_json_note(r#"<script id="speaker-notes">{"x":1}</script>"#, 0, 1),
            None
        );
        assert_eq!(
            move_json_note(r#"<script id="speaker-notes">not json</script>"#, 0, 1),
            None
        );
    }
}
