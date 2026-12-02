//! The speaker notes of a deck: a `<script id="speaker-notes">` JSON block
//! (an array or `{"notes": [...]}`, one entry per slide by place), else an
//! `aside`/`div` with class `notes` inside each `section.slide`. The UI
//! reads and writes them (`od-ui/src/speaker_notes.rs`: Presenter, notes
//! editor); the daemon moves a JSON entry along with its slide
//! (`POST …/slides/move`) and puts each slide's note in the PPTX exports
//! (#440). Here so all of them use one reading (od-ui builds to WASM and
//! takes no other crate).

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

/// One note per slide (empty when a slide has none), padded to `count`.
#[must_use]
pub fn extract(html: &str, count: usize) -> Vec<String> {
    let mut notes = json_notes(html).unwrap_or_else(|| inline_notes(html));
    if notes.len() < count {
        notes.resize(count, String::new());
    }
    notes
}

/// The JSON block's notes, one per entry; `None` without a block of notes.
#[must_use]
pub fn json_notes(html: &str) -> Option<Vec<String>> {
    let (start, end) = json_block(html)?;
    let parsed: Value = serde_json::from_str(html[start..end].trim()).ok()?;
    let list = parsed
        .as_array()
        .or_else(|| parsed.get("notes").and_then(Value::as_array))?;
    Some(
        list.iter()
            .map(|v| match v {
                Value::String(s) => s.trim().to_owned(),
                Value::Null => String::new(),
                other => other.to_string(),
            })
            .collect(),
    )
}

/// `tag` (lowercased, without `>`) has `class` in its class list.
#[must_use]
pub fn has_class(tag: &str, class: &str) -> bool {
    let Some(i) = tag.find("class=") else {
        return false;
    };
    let rest = &tag[i + 6..];
    let value = match rest.chars().next() {
        Some(q @ ('"' | '\'')) => rest[1..].split(q).next().unwrap_or(""),
        _ => rest.split([' ', '>']).next().unwrap_or(""),
    };
    value.split_whitespace().any(|c| c == class)
}

/// Slices of `lower` (same offsets as the source) for each `<section>` whose
/// class list holds `slide`.
#[must_use]
pub fn slide_sections(lower: &str) -> Vec<(usize, usize)> {
    let mut out = Vec::new();
    let mut from = 0;
    while let Some(i) = lower[from..].find("<section") {
        let open = from + i;
        let Some(tag_len) = lower[open..].find('>') else {
            break;
        };
        let tag = &lower[open..open + tag_len];
        let body = open + tag_len + 1;
        let end = lower[body..]
            .find("</section")
            .map_or(lower.len(), |e| body + e);
        if has_class(tag, "slide") {
            out.push((body, end));
            from = end;
        } else {
            from = body;
        }
    }
    out
}

/// The `aside`/`div.notes` of each `section.slide` (the whole page when
/// there is none); empty when no slide has one.
#[must_use]
pub fn inline_notes(html: &str) -> Vec<String> {
    let lower = html.to_ascii_lowercase();
    let sections = slide_sections(&lower);
    let blocks = if sections.is_empty() {
        vec![(0, html.len())]
    } else {
        sections
    };
    let notes: Vec<String> = blocks
        .into_iter()
        .map(|(start, end)| notes_in(html, &lower, start, end))
        .collect();
    if notes.iter().all(String::is_empty) {
        Vec::new()
    } else {
        notes
    }
}

fn notes_in(html: &str, lower: &str, start: usize, end: usize) -> String {
    let mut from = start;
    while from < end {
        let next = ["<aside", "<div"]
            .iter()
            .filter_map(|t| lower[from..end].find(t).map(|i| (from + i, *t)))
            .min_by_key(|(i, _)| *i);
        let Some((open, tag_name)) = next else {
            break;
        };
        let Some(tag_len) = lower[open..end].find('>') else {
            break;
        };
        let body = open + tag_len + 1;
        if has_class(&lower[open..open + tag_len], "notes") {
            let close = format!("</{}", &tag_name[1..]);
            let stop = lower[body..end].find(&close).map_or(end, |e| body + e);
            return strip_tags(&html[body..stop]);
        }
        from = body;
    }
    String::new()
}

fn strip_tags(fragment: &str) -> String {
    let mut out = String::new();
    let mut in_tag = false;
    let mut tag = String::new();
    for c in fragment.chars() {
        match c {
            '<' => {
                in_tag = true;
                tag.clear();
            }
            '>' if in_tag => {
                in_tag = false;
                let t = tag.trim_start_matches('/').to_ascii_lowercase();
                if t.starts_with("br") || (tag.starts_with('/') && t.starts_with('p')) {
                    out.push('\n');
                }
            }
            _ if in_tag => tag.push(c),
            _ => out.push(c),
        }
    }
    let text = out
        .replace("&nbsp;", " ")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&amp;", "&");
    text.lines()
        .map(|l| l.split_whitespace().collect::<Vec<_>>().join(" "))
        .collect::<Vec<_>>()
        .join("\n")
        .trim()
        .to_owned()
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

    #[test]
    fn json_block_wins() {
        let html = r#"<section class="slide"><aside class="notes">inline</aside></section>
<script type="application/json" id="speaker-notes">["one", null, " three "]</script>"#;
        assert_eq!(extract(html, 4), ["one", "", "three", ""]);
        let obj = r#"<script id='speaker-notes'>{"notes": ["a"]}</script>"#;
        assert_eq!(extract(obj, 1), ["a"]);
    }

    #[test]
    fn inline_notes_per_slide() {
        let html = r#"<body>
<section class="slide active"><h1>A</h1><aside class="notes">Say <b>hi</b>&amp; smile</aside></section>
<section class="slide"><h1>B</h1></section>
<section class="slide"><div class="speaker notes"><p>First</p><p>Second</p></div></section>
</body>"#;
        assert_eq!(extract(html, 3), ["Say hi& smile", "", "First\nSecond"]);
    }

    #[test]
    fn no_notes() {
        assert_eq!(extract("<section class=slide>x</section>", 2), ["", ""]);
        assert!(extract("<p>plain</p>", 0).is_empty());
        let not_slides = r#"<section class="slideshow"><aside class="notes">n</aside></section>"#;
        assert_eq!(
            extract(not_slides, 1),
            ["n"],
            "whole page when no slide sections"
        );
    }
}
