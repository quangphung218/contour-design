//! `<artifact>` blocks in an answer (spec 2.3 "plain"; ports
//! `runtimes/plain-stream.ts`): what the engine writes as project files,
//! what the chat leaves out of the prose it shows, and what the next
//! turn's transcript names instead of repeating. One reader for the three,
//! so a block is hidden only when it becomes a file.
//!
//! A block counts only when its open tag is a real tag (`<artifact` then
//! whitespace) outside Markdown code (fences and inline backticks), and
//! its type is HTML, CSS, SVG or Markdown. An untyped block counts when it
//! looks like an HTML document.

use std::borrow::Cow;
use std::ops::Range;

const OPEN_TAG: &str = "<artifact";
const CLOSE_TAG: &str = "</artifact>";
/// Files one answer can make; blocks past it are not read.
const MAX_BLOCKS: usize = 50;

/// One whole block.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Block {
    /// The block in the text, tags included.
    pub span: Range<usize>,
    /// Its content in the text.
    pub content: Range<usize>,
    pub identifier: String,
    pub title: String,
    pub artifact_type: String,
    /// `<identifier or title, slugged>.<ext>`; unique within one answer.
    pub file_name: String,
}

/// A block whose closing tag has not come: it still streams, or the
/// answer was cut.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpenBlock {
    /// Where its open tag starts.
    pub start: usize,
    /// Where its content starts; `None` while the open tag itself streams.
    pub content: Option<usize>,
    /// The name its file gets; `None` until the open tag is whole.
    pub file_name: Option<String>,
}

/// The blocks of one text.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Blocks {
    pub whole: Vec<Block>,
    pub open: Option<OpenBlock>,
}

fn extension(artifact_type: &str) -> Option<&'static str> {
    Some(match artifact_type {
        "html" | "text/html" => "html",
        "css" | "text/css" => "css",
        "svg" | "image/svg+xml" => "svg",
        "markdown" | "md" | "text/markdown" | "text/x-markdown" => "md",
        _ => return None,
    })
}

fn looks_like_html(content: &str) -> bool {
    let start = content.trim_start().to_ascii_lowercase();
    start.starts_with("<!doctype html") || start.starts_with("<html")
}

/// `name="v"` / `name='v'` pairs of an open tag.
fn attrs(raw: &str) -> Vec<(String, String)> {
    let mut out = Vec::new();
    let bytes = raw.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        let start = i;
        while i < bytes.len() && (bytes[i].is_ascii_alphanumeric() || b"_:.-".contains(&bytes[i])) {
            i += 1;
        }
        let name = &raw[start..i];
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if name.is_empty() || i >= bytes.len() || bytes[i] != b'=' {
            i = i.max(start + 1);
            continue;
        }
        i += 1;
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        let Some(&quote) = bytes.get(i).filter(|q| **q == b'"' || **q == b'\'') else {
            continue;
        };
        let value_start = i + 1;
        let Some(len) = raw[value_start..].find(char::from(quote)) else {
            break;
        };
        out.push((
            name.to_owned(),
            raw[value_start..value_start + len].to_owned(),
        ));
        i = value_start + len + 1;
    }
    out
}

/// Byte ranges of the fenced code blocks and inline code spans of `text`
/// from `from` on: past a block, as the code in it is no code of the prose.
fn code_ranges(text: &str, from: usize) -> Vec<(usize, usize)> {
    let mut ranges = Vec::new();
    let mut fence_start: Option<usize> = None;
    let mut pos = from;
    for line in text[from..].split_inclusive('\n') {
        let has_newline = line.ends_with('\n');
        let trimmed = line.trim_end();
        // Any info string (`rust,ignore`, `js title="a"`), but no tag: a
        // block may start right after the backticks.
        let is_fence = trimmed
            .strip_prefix("```")
            .is_some_and(|info| !info.contains(['`', '<']));
        match fence_start {
            None if is_fence && has_newline => fence_start = Some(pos),
            Some(start) if trimmed == "```" && has_newline => {
                ranges.push((start, pos + line.len()));
                fence_start = None;
            }
            None => {
                // Inline code: matching backtick runs within the line.
                let mut i = 0;
                let b = line.as_bytes();
                while i < b.len() {
                    if b[i] != b'`' {
                        i += 1;
                        continue;
                    }
                    let run = b[i..].iter().take_while(|c| **c == b'`').count();
                    let ticks = "`".repeat(run);
                    let after = i + run;
                    match line[after..].find(&ticks) {
                        Some(off) => {
                            ranges.push((pos + i, pos + after + off + run));
                            i = after + off + run;
                        }
                        None => i = after,
                    }
                }
            }
            Some(_) => {}
        }
        pos += line.len();
    }
    if let Some(start) = fence_start {
        ranges.push((start, text.len()));
    }
    ranges
}

fn in_ranges(i: usize, ranges: &[(usize, usize)]) -> bool {
    ranges.iter().any(|(s, e)| i >= *s && i < *e)
}

fn slug(identifier: &str, title: &str) -> String {
    let source = if identifier.is_empty() {
        title
    } else {
        identifier
    };
    let mut out = String::new();
    for c in source.to_lowercase().chars() {
        if c.is_ascii_alphanumeric() || c == '_' || c == '-' {
            out.push(c);
        } else if !out.ends_with('-') {
            out.push('-');
        }
    }
    let out: String = out.trim_matches('-').chars().take(60).collect();
    let out = out.trim_end_matches('-');
    if out.is_empty() {
        "artifact".to_owned()
    } else {
        out.to_owned()
    }
}

/// Whether `content`, as far as it came, can still become a document
/// [`looks_like_html`] takes.
fn may_become_html(content: &str) -> bool {
    let start = content.trim_start().to_ascii_lowercase();
    looks_like_html(&start)
        || ["<!doctype html", "<html"]
            .iter()
            .any(|head| head.starts_with(&start))
}

/// Whether `content` starts as a file of `artifact_type` can: markup with
/// a tag, a comment or a doctype.
fn may_start(artifact_type: &str, content: &str) -> bool {
    let start = content.trim_start();
    !matches!(extension(artifact_type), Some("html" | "svg"))
        || start.is_empty()
        || start.starts_with('<')
}

/// Whether the text after `<artifact` can still be the attributes of an
/// open tag that streams. Prose about the tag (`an <artifact block, then`)
/// is not.
fn may_be_attrs(mut rest: &str) -> bool {
    loop {
        rest = rest.trim_start();
        let name = rest
            .find(|c: char| !(c.is_ascii_alphanumeric() || "_:.-".contains(c)))
            .unwrap_or(rest.len());
        let after = rest[name..].trim_start();
        if after.is_empty() {
            return true;
        }
        let Some(value) = after.strip_prefix('=').filter(|_| name > 0) else {
            return false;
        };
        let value = value.trim_start();
        let Some(quote) = value.chars().next() else {
            return true;
        };
        if quote != '"' && quote != '\'' {
            return false;
        }
        match value[1..].find(quote) {
            Some(end) => rest = &value[end + 2..],
            None => return true,
        }
    }
}

/// The end of the open tag whose attributes start at `from`, past its `>`;
/// a `>` in quotes does not end it.
fn open_tag_end(text: &str, from: usize) -> Option<usize> {
    let mut quote = None;
    for (i, c) in text[from..].char_indices() {
        match (quote, c) {
            (Some(q), c) if c == q => quote = None,
            (Some(_), _) => {}
            (None, '"' | '\'') => quote = Some(c),
            (None, '>') => return Some(from + i + 1),
            _ => {}
        }
    }
    None
}

/// What an open tag says of its block.
struct Tag {
    identifier: String,
    title: String,
    /// Lower case; empty when the tag gives none.
    declared: String,
}

impl Tag {
    fn read(raw: &str) -> Self {
        let attrs = attrs(raw);
        let get = |k: &str| {
            attrs
                .iter()
                .find(|(n, _)| n == k)
                .map(|(_, v)| v.clone())
                .unwrap_or_default()
        };
        Self {
            identifier: get("identifier"),
            title: get("title"),
            declared: get("type").trim().to_lowercase(),
        }
    }

    /// The block's type, given whether its content reads as HTML; `None`
    /// for one that makes no file.
    fn artifact_type(&self, html: bool) -> Option<&str> {
        if extension(&self.declared).is_some() {
            Some(&self.declared)
        } else if self.declared.is_empty() && html {
            Some("text/html")
        } else {
            None
        }
    }

    fn file_name(&self, artifact_type: &str, taken: &[Block]) -> String {
        let ext = extension(artifact_type).unwrap_or("html");
        let base = slug(&self.identifier, &self.title);
        let mut name = format!("{base}.{ext}");
        let mut n = 2;
        while taken.iter().any(|b| b.file_name == name) {
            name = format!("{base}-{n}.{ext}");
            n += 1;
        }
        name
    }
}

/// The blocks of `text` that become files, in order, and the one still
/// open at its end.
#[must_use]
pub fn blocks(text: &str) -> Blocks {
    let mut out = Blocks::default();
    if !text.contains(OPEN_TAG) {
        return out;
    }
    let mut code = code_ranges(text, 0);
    let real_open = |i: usize, code: &[(usize, usize)]| {
        text[i + OPEN_TAG.len()..]
            .chars()
            .next()
            .is_some_and(char::is_whitespace)
            && !in_ranges(i, code)
    };
    let next_open = |from: usize, code: &[(usize, usize)]| {
        let mut cur = from;
        while let Some(off) = text.get(cur..).and_then(|t| t.find(OPEN_TAG)) {
            let i = cur + off;
            if real_open(i, code) {
                return Some(i);
            }
            cur = i + OPEN_TAG.len();
        }
        None
    };
    let mut from = 0;
    while out.whole.len() < MAX_BLOCKS {
        let Some(open) = next_open(from, &code) else {
            break;
        };
        let after_tag = open + OPEN_TAG.len();
        let following = next_open(after_tag, &code);
        let Some(open_end) = open_tag_end(text, after_tag) else {
            if following.is_none() && may_be_attrs(&text[after_tag..]) {
                out.open = Some(OpenBlock {
                    start: open,
                    content: None,
                    file_name: None,
                });
            }
            from = after_tag;
            continue;
        };
        if let Some(n) = following.filter(|n| *n < open_end) {
            from = n;
            continue;
        }
        let tag = Tag::read(&text[after_tag..open_end - 1]);
        let Some(close) = text[open_end..].find(CLOSE_TAG).map(|o| open_end + o) else {
            // No later block can close either: this one, the first left
            // open, runs to the end of the text, when it starts as its type
            // does (prose may name the tag and go on).
            let content = &text[open_end..];
            if let Some(kind) = tag
                .artifact_type(may_become_html(content))
                .filter(|kind| may_start(kind, content))
            {
                out.open = Some(OpenBlock {
                    start: open,
                    content: Some(open_end),
                    file_name: Some(tag.file_name(kind, &out.whole)),
                });
                break;
            }
            from = after_tag;
            continue;
        };
        if let Some(n) = following.filter(|n| *n < close) {
            from = n;
            continue;
        }
        let span = open..close + CLOSE_TAG.len();
        from = span.end;
        code = code_ranges(text, from);
        let Some(kind) = tag
            .artifact_type(looks_like_html(&text[open_end..close]))
            .map(str::to_owned)
        else {
            continue;
        };
        let file_name = tag.file_name(&kind, &out.whole);
        out.whole.push(Block {
            span,
            content: open_end..close,
            identifier: tag.identifier,
            title: tag.title,
            artifact_type: kind,
            file_name,
        });
    }
    out
}

/// The extension of the file a block makes for a file named `name`
/// (`page.htm` → `html`); `None` when no block makes such a file.
#[must_use]
pub fn block_extension(name: &str) -> Option<&'static str> {
    extension_of(name.rsplit_once('.')?.1)
}

fn extension_of(ext: &str) -> Option<&'static str> {
    match ext.to_ascii_lowercase().as_str() {
        "htm" => Some("html"),
        ext => extension(ext),
    }
}

/// Whether `text` holds the name of a file a block can make
/// ([`block_extension`]), or only its end (`.css`).
#[must_use]
pub fn may_name_a_file(text: &str) -> bool {
    text.split('.').skip(1).any(|rest| {
        let end = rest.find(|c: char| !c.is_ascii_alphanumeric());
        extension_of(&rest[..end.unwrap_or(rest.len())]).is_some()
    })
}

/// The `type` a block needs to replace a file named `name`.
#[must_use]
pub fn block_type(name: &str) -> Option<&'static str> {
    Some(match block_extension(name)? {
        "css" => "text/css",
        "svg" => "image/svg+xml",
        "md" => "text/markdown",
        _ => "text/html",
    })
}

/// The identifier a block needs for its file to be named after `stem`
/// (`My Page` → `my-page`).
#[must_use]
pub fn identifier_for(stem: &str) -> String {
    slug(stem, "")
}

/// `text` with each block replaced by what `name` gives for its file name
/// (`None`: the block stays), the one still open too, with everything
/// after its open tag.
#[must_use]
pub fn replace_blocks<'a>(
    text: &'a str,
    mut name: impl FnMut(&str) -> Option<String>,
) -> Cow<'a, str> {
    let found = blocks(text);
    let mut cuts: Vec<(Range<usize>, String)> = found
        .whole
        .iter()
        .filter_map(|b| Some((b.span.clone(), name(&b.file_name)?)))
        .collect();
    if let Some(open) = &found.open
        && let Some(with) = name(open.file_name.as_deref().unwrap_or_default())
    {
        cuts.push((open.start..text.len(), with));
    }
    if cuts.is_empty() {
        return text.into();
    }
    let mut out = String::new();
    let mut at = 0;
    for (span, with) in cuts {
        out.push_str(&text[at..span.start]);
        out.push_str(&with);
        at = span.end;
    }
    out.push_str(&text[at..]);
    out.into()
}

/// `text` as prose: without the blocks, and without the first characters
/// of an open tag at its end (`<arti`), which a stream shows for a moment.
/// The blank lines a block leaves go too. Unchanged when it holds none.
#[must_use]
pub fn strip(text: &str) -> Cow<'_, str> {
    let found = blocks(text);
    let mut cuts: Vec<Range<usize>> = found.whole.into_iter().map(|b| b.span).collect();
    let after = cuts.last().map_or(0, |last| last.end);
    match found.open {
        Some(open) => cuts.push(open.start..text.len()),
        None => cuts.extend(open_prefix(text, after).map(|start| start..text.len())),
    }
    if cuts.is_empty() {
        return text.into();
    }
    let mut parts: Vec<&str> = Vec::new();
    let mut at = 0;
    for cut in cuts {
        parts.push(&text[at..cut.start]);
        at = cut.end;
    }
    parts.push(&text[at..]);
    let last = parts.len() - 1;
    let parts: Vec<&str> = parts
        .into_iter()
        .enumerate()
        .map(|(i, p)| {
            let p = if i == 0 { p } else { p.trim_start() };
            if i == last { p } else { p.trim_end() }
        })
        .filter(|p| !p.is_empty())
        .collect();
    parts.join("\n\n").into()
}

/// Where the text, whose last whole block ends at `after`, ends with only
/// the first characters of `<artifact ` (`<a` could be a link: from `<ar`),
/// outside code.
fn open_prefix(text: &str, after: usize) -> Option<usize> {
    let start = after + text[after..].rfind('<')?;
    let tail = &text[start..];
    (tail.len() >= 3 && OPEN_TAG.starts_with(tail) && !in_ranges(start, &code_ranges(text, after)))
        .then_some(start)
}

#[cfg(test)]
mod tests {
    use super::*;

    const PAGE: &str = "Here it is.\n\n<artifact identifier=\"index\" type=\"text/html\" title=\"T\">\n<!doctype html>\n<h1>Hi</h1>\n</artifact>\n\nTell me what to change.";

    #[test]
    fn prose_holds_no_block_at_any_point_of_the_stream() {
        assert_eq!(strip(PAGE), "Here it is.\n\nTell me what to change.");
        for (end, _) in PAGE.char_indices() {
            let shown = strip(&PAGE[..end]);
            // `<a` alone could still be a link.
            let shown = shown.strip_suffix("<a").unwrap_or(&shown);
            let shown = shown.strip_suffix('<').unwrap_or(shown);
            assert!(!shown.contains('<'), "{end}: {shown:?}");
            assert!("Here it is.\n\nTell me what to change.".starts_with(shown.trim_end()));
        }
    }

    #[test]
    fn what_makes_no_file_stays_in_the_prose() {
        for text in [
            "Use `<artifact type=\"html\">x</artifact>` like this.",
            "```html\n<artifact type=\"html\">no</artifact>\n```\n",
            "<artifact type=\"application/json\">{\"a\":1}</artifact>",
            "An <artifact type=\"application/json\">{\"a\":1}",
            "a <artifacts>b",
            "See <a",
            "Contour puts the page in an <artifact block, then writes it.",
            "An <artifact type=\"text/html\"> tag holds the page.",
        ] {
            assert_eq!(strip(text), text);
        }
    }

    /// The fences in a block are its own: whatever they say, and even one
    /// left open, the next block counts, while it streams too.
    #[test]
    fn code_in_a_block_hides_no_block_after_it() {
        for code in [
            "```rust,ignore\nx\n```\n",
            "```js title=\"a\"\nx\n```\n",
            "```\nx\n",
            "a ` b\n````md\n```\n",
        ] {
            let text = format!(
                "Hi.\n<artifact identifier=\"notes\" type=\"text/markdown\">{code}</artifact>\n{PAGE}"
            );
            let names: Vec<String> = blocks(&text)
                .whole
                .into_iter()
                .map(|b| b.file_name)
                .collect();
            assert_eq!(names, ["notes.md", "index.html"], "{code}");
            let second = text.rfind("<artifact").unwrap_or_default();
            for end in second + 3..text.len() {
                let shown = strip(&text[..end]);
                assert!(!shown.contains('<'), "{code}: {shown:?}");
            }
        }
    }

    /// In the prose, a fence with any info string is code to its end.
    #[test]
    fn a_fence_of_any_info_string_is_code() {
        let sample = "<artifact type=\"html\">no</artifact>";
        for info in ["rust,ignore", "html title=\"a\"", "{.html}"] {
            let text = format!("```{info}\n{sample}\n```\n{PAGE}");
            assert_eq!(blocks(&text).whole.len(), 1, "{info}");
            assert!(strip(&text).contains(sample), "{info}");
        }
        assert_eq!(blocks(&format!("```{sample}\n```\n")).whole.len(), 1);
    }

    #[test]
    fn an_untyped_block_streams_hidden_until_it_is_no_page() {
        assert_eq!(strip("Hi <artifact title=\"x\">\n<!doc"), "Hi");
        let prose = "Hi <artifact title=\"x\">\njust words";
        assert_eq!(strip(prose), prose);
    }

    #[test]
    fn the_open_block_names_its_file() {
        let cut = &PAGE[..PAGE.find("</artifact>").unwrap_or_default()];
        let found = blocks(cut);
        assert!(found.whole.is_empty());
        let open = found.open.unwrap_or_else(|| panic!("open"));
        assert_eq!(open.file_name.as_deref(), Some("index.html"));
        assert!(blocks(PAGE).open.is_none());
    }

    #[test]
    fn blocks_are_replaced_by_name_whole_or_cut() {
        let with = |n: &str| (n == "index.html").then(|| format!("[{n}]"));
        let out = replace_blocks(PAGE, with);
        assert_eq!(
            out,
            "Here it is.\n\n[index.html]\n\nTell me what to change."
        );
        let cut = &PAGE[..PAGE.find("</h1>").unwrap_or_default()];
        assert_eq!(replace_blocks(cut, with), "Here it is.\n\n[index.html]");
        assert_eq!(replace_blocks(PAGE, |_| None), PAGE);
    }

    #[test]
    fn a_text_names_a_file_by_its_extension() {
        for text in [
            "style.css",
            "make A.HTML, dark",
            "把team.htm改",
            "x.svg.",
            "`a.md`",
        ] {
            assert!(may_name_a_file(text), "{text}");
        }
        for text in ["darker. Now", "logo.png", "css", "a.html5", ""] {
            assert!(!may_name_a_file(text), "{text}");
        }
        for (name, kind) in [
            ("a.htm", Some("text/html")),
            ("a.CSS", Some("text/css")),
            ("a.svg", Some("image/svg+xml")),
            ("a.markdown", Some("text/markdown")),
            ("a.png", None),
        ] {
            assert_eq!(block_type(name), kind, "{name}");
            assert_eq!(kind.and_then(extension), block_extension(name), "{name}");
        }
    }
}
