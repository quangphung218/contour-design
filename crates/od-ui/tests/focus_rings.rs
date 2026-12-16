//! A control's focus ring is drawn by its `.K:focus-visible` rule with a
//! `box-shadow` (`.btn`, `.icon-btn`, `.chip`, the cards). Any other rule
//! that sets `box-shadow` on the same element wins over that ring when it is
//! more specific, or as specific and later in load order: the ring is gone
//! (#589: `.btn.primary`; after it the Queue button and the deck bar while
//! presenting). Such a rule needs its own `:focus-visible` pair.
//!
//! Source scan of every stylesheet in `index.html` order. A rule is on the
//! same element when each class of its last compound is `K` or a class that
//! stands beside `K` in a class string of the UI source (`"btn small
//! send-btn is-queue"`), or a `class:name` the source toggles. `:hover`,
//! `:active`, `:disabled` and `:focus*` rules do not count: keyboard focus
//! does not hover, and the pair rule is itself a `:focus*` rule.

use std::fs;
use std::path::Path;

use super::ui_src::rust_files;

/// Rules that win over a ring with no pair, kept on purpose: selector → why.
const KEPT: &[(&str, &str)] = &[(
    ".agent-card.compact",
    "the folded agent row in onboarding.rs is a <div>, it takes no focus",
)];

/// The rules of `css` in order as (selector, body); comments left out, the
/// rules inside `@media` and `@supports` kept, at-rules themselves left out.
pub(super) fn rules(css: &str) -> Vec<(String, String)> {
    let mut text = String::new();
    let mut rest = css;
    while let Some(start) = rest.find("/*") {
        text.push_str(&rest[..start]);
        rest = rest[start + 2..]
            .find("*/")
            .map_or("", |end| &rest[start + 2 + end + 2..]);
    }
    text.push_str(rest);
    let mut out = Vec::new();
    let mut open: Vec<(String, usize, usize)> = Vec::new();
    let mut since = 0;
    for (i, c) in text.char_indices() {
        match c {
            '{' => {
                open.push((text[since..i].trim().to_string(), i + 1, out.len()));
                since = i + 1;
            }
            '}' => {
                // Ordered by where the rule starts, as the cascade.
                if let Some((selector, from, at)) = open.pop()
                    && !selector.starts_with('@')
                {
                    out.insert(at, (selector, text[from..i].to_string()));
                }
                since = i + 1;
            }
            ';' => since = i + 1,
            _ => {}
        }
    }
    out
}

/// The parts of a selector list, split at the commas outside parentheses.
fn selectors(list: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut depth = 0;
    let mut cur = String::new();
    for c in list.chars() {
        match c {
            '(' | '[' => depth += 1,
            ')' | ']' => depth -= 1,
            _ => {}
        }
        if c == ',' && depth == 0 {
            out.push(cur.split_whitespace().collect::<Vec<_>>().join(" "));
            cur.clear();
        } else {
            cur.push(c);
        }
    }
    out.push(cur.split_whitespace().collect::<Vec<_>>().join(" "));
    out.retain(|s| !s.is_empty());
    out
}

fn name_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '-' || c == '_'
}

/// The specificity of one selector: (ids, classes, types).
fn specificity(sel: &str) -> (u32, u32, u32) {
    let chars: Vec<char> = sel.chars().collect();
    let (mut a, mut b, mut c) = (0, 0, 0);
    let mut i = 0;
    let name_end = |mut j: usize| {
        while j < chars.len() && name_char(chars[j]) {
            j += 1;
        }
        j
    };
    while i < chars.len() {
        match chars[i] {
            '#' => {
                a += 1;
                i = name_end(i + 1);
            }
            '.' => {
                b += 1;
                i = name_end(i + 1);
            }
            '[' => {
                b += 1;
                while i < chars.len() && chars[i] != ']' {
                    i += 1;
                }
                i += 1;
            }
            ':' if chars.get(i + 1) == Some(&':') => {
                c += 1;
                i = name_end(i + 2);
            }
            ':' => {
                let end = name_end(i + 1);
                let name: String = chars[i + 1..end].iter().collect();
                i = end;
                if chars.get(i) == Some(&'(') {
                    let mut depth = 0;
                    let start = i + 1;
                    while i < chars.len() {
                        match chars[i] {
                            '(' => depth += 1,
                            ')' => {
                                depth -= 1;
                                if depth == 0 {
                                    break;
                                }
                            }
                            _ => {}
                        }
                        i += 1;
                    }
                    let arg: String = chars[start..i.min(chars.len())].iter().collect();
                    i += 1;
                    match name.as_str() {
                        "where" => {}
                        "not" | "is" | "has" => {
                            let most = selectors(&arg)
                                .iter()
                                .map(|s| specificity(s))
                                .max()
                                .unwrap_or_default();
                            a += most.0;
                            b += most.1;
                            c += most.2;
                        }
                        _ => b += 1,
                    }
                } else if name == "before" || name == "after" {
                    c += 1;
                } else {
                    b += 1;
                }
            }
            x if x.is_ascii_alphabetic() => {
                c += 1;
                i = name_end(i);
            }
            _ => i += 1,
        }
    }
    (a, b, c)
}

/// The last compound of a selector (after its last combinator), with what
/// stands in parentheses (`:not(.x)`) left out.
fn last_compound(sel: &str) -> String {
    let mut depth = 0;
    let mut start = 0;
    for (i, c) in sel.char_indices() {
        match c {
            '(' | '[' => depth += 1,
            ')' | ']' => depth -= 1,
            ' ' | '>' | '+' | '~' if depth == 0 => start = i + 1,
            _ => {}
        }
    }
    let mut out = String::new();
    let mut depth = 0;
    for c in sel[start..].chars() {
        match c {
            '(' => depth += 1,
            ')' => depth -= 1,
            _ if depth == 0 => out.push(c),
            _ => {}
        }
    }
    out
}

/// The classes of a compound, without their dots.
fn classes(compound: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut rest = compound;
    while let Some(dot) = rest.find('.') {
        rest = &rest[dot + 1..];
        let end = rest.find(|c: char| !name_char(c)).unwrap_or(rest.len());
        out.push(rest[..end].to_string());
        rest = &rest[end..];
    }
    out
}

fn sets_box_shadow(body: &str) -> bool {
    body.split(';')
        .filter_map(|d| d.split_once(':'))
        .any(|(prop, _)| prop.trim() == "box-shadow")
}

/// The class `K` a ring rule draws the ring of: a selector that is one
/// compound starting with `.K` and ending in `:focus-visible`.
fn ring_class(sel: &str, body: &str) -> Option<String> {
    let compound = last_compound(sel);
    let ring = sets_box_shadow(body)
        && compound == sel
        && sel.starts_with('.')
        && sel.ends_with(":focus-visible")
        && !sel[..sel.len() - ":focus-visible".len()].contains(':');
    ring.then(|| classes(sel).into_iter().next()).flatten()
}

/// The classes that can stand on an element with class `k`: those beside it
/// in a string of the UI source, and every `class:name` the source toggles.
fn beside(source: &[String], k: &str) -> Vec<String> {
    let mut out = vec![k.to_string()];
    for text in source {
        for word in text.split(['"', '\n']) {
            let words: Vec<&str> = word.split_whitespace().collect();
            if words.contains(&k) {
                out.extend(words.iter().map(|w| (*w).to_string()));
            }
        }
        let mut rest = text.as_str();
        while let Some(at) = rest.find("class:") {
            rest = &rest[at + "class:".len()..];
            let end = rest.find(|c: char| !name_char(c)).unwrap_or(rest.len());
            out.push(rest[..end].to_string());
        }
    }
    out
}

/// Every rule that wins over a ring and has no `:focus-visible` pair, as
/// "ring ← rule".
fn rings_lost(css: &[(String, String)], source: &[String]) -> Vec<(String, String)> {
    let all: Vec<(usize, String, &str)> = css
        .iter()
        .enumerate()
        .flat_map(|(n, (list, body))| {
            selectors(list)
                .into_iter()
                .map(move |s| (n, s, body.as_str()))
        })
        .collect();
    let mut out = Vec::new();
    for (n, ring, body) in &all {
        let Some(k) = ring_class(ring, body) else {
            continue;
        };
        let near = beside(source, &k);
        let ring_spec = specificity(ring);
        for (m, sel, body) in &all {
            if !sets_box_shadow(body) {
                continue;
            }
            let compound = last_compound(sel);
            let state = [":focus", ":hover", ":active", ":disabled", "::"]
                .iter()
                .any(|p| compound.contains(p));
            let cls = classes(&compound);
            if state || !cls.contains(&k) && !cls.iter().all(|c| near.contains(c)) || cls.is_empty()
            {
                continue;
            }
            let spec = specificity(sel);
            if spec < ring_spec || spec == ring_spec && m <= n {
                continue;
            }
            let pair = format!("{sel}:focus-visible");
            let paired = all.iter().any(|(_, s, b)| *s == pair && sets_box_shadow(b));
            if !paired {
                out.push((ring.clone(), sel.clone()));
            }
        }
    }
    out.sort();
    out.dedup();
    out
}

/// The stylesheets in the order `index.html` loads them.
pub(super) fn stylesheets() -> Vec<(String, String)> {
    let ui = Path::new(env!("CARGO_MANIFEST_DIR"));
    let html = fs::read_to_string(ui.join("index.html")).expect("index.html");
    html.lines()
        .filter(|l| l.contains("rel=\"css\""))
        .filter_map(|l| l.split("href=\"").nth(1)?.split('"').next())
        .map(|href| {
            let css = fs::read_to_string(ui.join(href)).expect("a stylesheet of index.html");
            (href.to_string(), css)
        })
        .collect()
}

#[test]
fn no_rule_hides_a_focus_ring_without_its_pair() {
    let sheets = stylesheets();
    assert!(sheets.len() >= 4, "read only {} stylesheets", sheets.len());
    let css: Vec<(String, String)> = sheets.iter().flat_map(|(_, c)| rules(c)).collect();
    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let source: Vec<String> = rust_files(&src)
        .iter()
        .map(|p| fs::read_to_string(p).expect("a UI source"))
        .collect();
    let lost = rings_lost(&css, &source);
    let found: Vec<String> = lost
        .iter()
        .filter(|(_, sel)| !KEPT.iter().any(|(k, _)| k == sel))
        .map(|(ring, sel)| {
            format!("`{sel}` sets box-shadow over `{ring}`: add `{sel}:focus-visible`")
        })
        .collect();
    assert!(
        found.is_empty(),
        "focus rings hidden:\n{}",
        found.join("\n")
    );
    let stale: Vec<&str> = KEPT
        .iter()
        .map(|(k, _)| *k)
        .filter(|k| !lost.iter().any(|(_, sel)| sel == k))
        .collect();
    assert!(
        stale.is_empty(),
        "KEPT entries that no longer match: {stale:?}"
    );
}

#[test]
fn the_scan_finds_each_rule_that_wins_over_a_ring() {
    let source = vec![
        r#"<button class="btn small send-btn is-queue">"#.to_string(),
        "class:live=x".to_string(),
    ];
    let lost = |css: &str| rings_lost(&rules(css), &source);
    let ring = ".btn:focus-visible { outline: none; box-shadow: 0 0 0 3px red; }";
    // Later, as specific: the class beside `.btn` in the source.
    assert_eq!(
        lost(&format!("{ring} .send-btn.is-queue {{ box-shadow: none }}")),
        [(
            ".btn:focus-visible".to_string(),
            ".send-btn.is-queue".to_string()
        )]
    );
    // Earlier, more specific; inside @media; in a list; a toggled class.
    assert_eq!(
        lost(&format!(".a .b .btn {{ box-shadow: none }} {ring}")).len(),
        1
    );
    assert_eq!(
        lost(&format!(
            "{ring} @media (min-width: 1px) {{ .btn.small {{ box-shadow: none }} }}"
        ))
        .len(),
        1
    );
    assert_eq!(
        lost(&format!(
            "{ring} .x, .btn.live {{ color: red; box-shadow: none }}"
        ))
        .len(),
        1
    );
    // A pair makes it right.
    assert!(lost(&format!("{ring} .send-btn.is-queue {{ box-shadow: none }} .send-btn.is-queue:focus-visible {{ box-shadow: 0 0 0 3px red }}")).is_empty());
    // Not over the ring: earlier and as specific, a class never beside
    // `.btn`, hover, no box-shadow, a comment.
    assert!(lost(&format!(".btn.small {{ box-shadow: none }} {ring}")).is_empty());
    assert!(lost(&format!("{ring} .tab.on {{ box-shadow: none }}")).is_empty());
    assert!(lost(&format!("{ring} .btn.small:hover {{ box-shadow: none }}")).is_empty());
    assert!(lost(&format!("{ring} .btn.small {{ color: red }}")).is_empty());
    assert!(lost(&format!("{ring} /* .btn.small {{ box-shadow: none }} */")).is_empty());
}
