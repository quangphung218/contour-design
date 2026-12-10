//! A combobox names the list it opens, and a listbox has a name (#427).
//! The command palette's input was `role="combobox"` with no
//! `aria-controls`, and both result lists were `role="listbox"` with no
//! name: axe calls the first critical (`aria-required-attr`) and the second
//! serious (`aria-input-field-name`).
//!
//! This test reads every file under `src`, comments left out, and finds
//! each `role="combobox"` and `role="listbox"` in a `view!` tag. A combobox
//! tag must carry `aria-controls`; a listbox tag `aria-label` or
//! `aria-labelledby`. The attribute counts only as one of the tag's own:
//! not in a comment, a string or a `{…}` value. A role given any other way
//! (a `"combobox"` held in a variable, `set_attribute`) fails too, as the
//! scan cannot follow it.

#![allow(clippy::unwrap_used)] // test helpers fail loudly by design

use std::path::{Path, PathBuf};

/// `(role, attributes of which the tag needs one)`.
const RULES: [(&str, &[&str]); 2] = [
    ("combobox", &["aria-controls"]),
    ("listbox", &["aria-label", "aria-labelledby"]),
];

fn rs_files(dir: &Path, out: &mut Vec<PathBuf>) {
    for entry in std::fs::read_dir(dir).unwrap().flatten() {
        let path = entry.path();
        if path.is_dir() {
            rs_files(&path, out);
        } else if path.extension().is_some_and(|e| e == "rs") {
            out.push(path);
        }
    }
}

/// What each byte of `src` is: code, inside a string literal (quotes
/// included), or a comment. Comments come back blanked to spaces.
#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Code,
    Str,
}

fn lex(src: &str) -> (Vec<u8>, Vec<Kind>) {
    let b = src.as_bytes();
    let mut text = b.to_vec();
    let mut kind = vec![Kind::Code; b.len()];
    let mut i = 0;
    while i < b.len() {
        if b[i..].starts_with(b"//") {
            while i < b.len() && b[i] != b'\n' {
                text[i] = b' ';
                i += 1;
            }
        } else if b[i..].starts_with(b"/*") {
            while i < b.len() && !b[i..].starts_with(b"*/") {
                text[i] = if b[i] == b'\n' { b'\n' } else { b' ' };
                i += 1;
            }
            for _ in 0..2.min(b.len() - i) {
                text[i] = b' ';
                i += 1;
            }
        } else if b[i] == b'r' && matches!(b.get(i + 1), Some(b'"' | b'#')) && !is_ident(b, i) {
            // r"…" / r#"…"#
            let start = i;
            i += 1;
            let mut hashes = 0;
            while b.get(i) == Some(&b'#') {
                hashes += 1;
                i += 1;
            }
            if b.get(i) != Some(&b'"') {
                continue;
            }
            i += 1;
            let close: Vec<u8> = std::iter::once(b'"')
                .chain(std::iter::repeat_n(b'#', hashes))
                .collect();
            while i < b.len() && !b[i..].starts_with(&close) {
                i += 1;
            }
            i = (i + close.len()).min(b.len());
            kind[start..i].fill(Kind::Str);
        } else if b[i] == b'"' {
            let start = i;
            i += 1;
            while i < b.len() && b[i] != b'"' {
                i += if b[i] == b'\\' { 2 } else { 1 };
            }
            i = (i + 1).min(b.len());
            kind[start..i].fill(Kind::Str);
        } else if b[i] == b'\'' && b.get(i + 2) == Some(&b'\'') {
            // a char literal such as '<' or '{'
            kind[i..i + 3].fill(Kind::Str);
            i += 3;
        } else if b[i] == b'\'' && b.get(i + 1) == Some(&b'\\') {
            let start = i;
            i += 2;
            while i < b.len() && b[i] != b'\'' {
                i += 1;
            }
            i = (i + 1).min(b.len());
            kind[start..i].fill(Kind::Str);
        } else {
            i += 1;
        }
    }
    (text, kind)
}

fn is_ident(b: &[u8], i: usize) -> bool {
    i > 0 && (b[i - 1].is_ascii_alphanumeric() || b[i - 1] == b'_')
}

/// The tag around `at`: from its `<name` to its closing `>`, counting only
/// code outside `{…}` and `(…)`. `None` when `at` is not inside a tag.
fn tag_around(text: &[u8], kind: &[Kind], at: usize) -> Option<(usize, usize)> {
    let code = |i: usize| kind[i] == Kind::Code;
    let mut depth = 0i32;
    let mut start = None;
    for i in (0..at).rev() {
        if !code(i) {
            continue;
        }
        match text[i] {
            b'}' | b')' => depth += 1,
            b'{' | b'(' => {
                depth -= 1;
                if depth < 0 {
                    return None;
                }
            }
            b'<' if depth == 0 && text.get(i + 1).is_some_and(u8::is_ascii_alphabetic) => {
                start = Some(i);
                break;
            }
            _ => {}
        }
    }
    let start = start?;
    let mut depth = 0i32;
    for i in at..text.len() {
        if !code(i) {
            continue;
        }
        match text[i] {
            b'{' | b'(' => depth += 1,
            b'}' | b')' => depth -= 1,
            b'>' if depth == 0 && !matches!(text[i - 1], b'=' | b'-') => {
                return Some((start, i + 1));
            }
            _ => {}
        }
    }
    None
}

/// The names of the tag's own attributes: code at depth 0 only.
fn attributes(text: &[u8], kind: &[Kind], (start, end): (usize, usize)) -> Vec<String> {
    let mut out = Vec::new();
    let mut depth = 0i32;
    let mut word = String::new();
    for i in start..end {
        if kind[i] != Kind::Code {
            word.clear();
            continue;
        }
        let c = text[i];
        match c {
            b'{' | b'(' => depth += 1,
            b'}' | b')' => depth -= 1,
            _ => {}
        }
        if depth != 0 {
            word.clear();
            continue;
        }
        if c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_' | b':') {
            word.push(c as char);
        } else if c == b'='
            || c.is_ascii_whitespace() && next_code(text, kind, i, end) == Some(b'=')
        {
            if !word.is_empty() {
                // `attr:role` is the attribute `role`
                out.push(word.rsplit(':').next().unwrap().to_owned());
            }
            word.clear();
        } else {
            // a value, a space before the next name, `<`, `/`
            word.clear();
        }
    }
    out
}

/// `s` ends with the attribute name `word` (`role`, `attr:role`; not `data-role`).
fn ends_with_word(s: &str, word: &str) -> bool {
    s.strip_suffix(word).is_some_and(|head| {
        !head.ends_with(|c: char| c.is_ascii_alphanumeric() || c == '-' || c == '_')
    })
}

fn next_code(text: &[u8], kind: &[Kind], from: usize, end: usize) -> Option<u8> {
    (from..end)
        .find(|&i| kind[i] == Kind::Code && !text[i].is_ascii_whitespace())
        .map(|i| text[i])
}

/// The value right after `=` at `i`, when it is a string literal.
fn string_after_eq(text: &[u8], kind: &[Kind], eq: usize) -> Option<String> {
    let mut i = eq + 1;
    while i < text.len() && text[i].is_ascii_whitespace() {
        i += 1;
    }
    if kind.get(i) != Some(&Kind::Str) || text[i] != b'"' {
        return None;
    }
    let s = i + 1;
    let e = (s..text.len()).find(|&j| text[j] == b'"')?;
    Some(String::from_utf8_lossy(&text[s..e]).into_owned())
}

/// `file:line: why` of every role in `files` that breaks a rule.
fn broken(files: &[(String, String)]) -> Vec<String> {
    let mut found = Vec::new();
    for (name, src) in files {
        let (text, kind) = lex(src);
        let line = |at: usize| src[..at].matches('\n').count() + 1;
        for (role, needs) in RULES {
            let literal = format!("\"{role}\"");
            let mut from = 0;
            while let Some(off) = src[from..].find(&literal) {
                let at = from + off;
                from = at + literal.len();
                if kind[at] != Kind::Str || text[at] == b' ' {
                    continue; // inside a comment
                }
                // `role` `=` right before the literal, in a tag
                let mut eq = at;
                while eq > 0 && text[eq - 1].is_ascii_whitespace() {
                    eq -= 1;
                }
                let is_role_attr = eq > 0
                    && text[eq - 1] == b'='
                    && string_after_eq(&text, &kind, eq - 1).as_deref() == Some(role)
                    && ends_with_word(String::from_utf8_lossy(&text[..eq - 1]).trim_end(), "role");
                let tag = is_role_attr.then(|| tag_around(&text, &kind, at)).flatten();
                let Some(tag) = tag else {
                    found.push(format!(
                        "{name}:{}: {role} given outside a view tag's role attribute",
                        line(at)
                    ));
                    continue;
                };
                let attrs = attributes(&text, &kind, tag);
                if !needs.iter().any(|n| attrs.iter().any(|a| a == n)) {
                    found.push(format!(
                        "{name}:{}: role={role} without {}",
                        line(at),
                        needs.join(" or ")
                    ));
                }
            }
        }
    }
    found
}

/// The calls that open a menu the WAI-ARIA way (focus on its first item,
/// Esc closes it, focus back on its button): one per `role="menu"` in a file.
const MENU_OPENERS: [&str; 2] = ["MenuScrim", "MenuFocus"];

/// `file:line: why` of every `role="menu"` in `files` that the arrow keys
/// would not move through (#548): its tag needs an `on:keydown` that calls
/// `focus::menu_keys`, and its file a [`MENU_OPENERS`] per menu.
fn menus_broken(files: &[(String, String)]) -> Vec<String> {
    let mut found = Vec::new();
    for (name, src) in files {
        let (text, kind) = lex(src);
        let line = |at: usize| src[..at].matches('\n').count() + 1;
        let literal = "\"menu\"";
        let mut menus = 0;
        let mut from = 0;
        while let Some(off) = src[from..].find(literal) {
            let at = from + off;
            from = at + literal.len();
            if kind[at] != Kind::Str || text[at] == b' ' {
                continue; // inside a comment
            }
            let mut eq = at;
            while eq > 0 && text[eq - 1].is_ascii_whitespace() {
                eq -= 1;
            }
            let is_role_attr = eq > 0
                && text[eq - 1] == b'='
                && ends_with_word(String::from_utf8_lossy(&text[..eq - 1]).trim_end(), "role");
            if !is_role_attr {
                continue; // `aria-haspopup="menu"`, a "menu" string
            }
            let Some(tag) = tag_around(&text, &kind, at) else {
                found.push(format!("{name}:{}: role=menu outside a view tag", line(at)));
                continue;
            };
            menus += 1;
            let keydown = attributes(&text, &kind, tag).iter().any(|a| a == "keydown");
            let own: String = (tag.0..tag.1)
                .filter(|&i| kind[i] == Kind::Code)
                .map(|i| text[i] as char)
                .collect();
            if !keydown || !own.contains("menu_keys(") {
                found.push(format!(
                    "{name}:{}: role=menu without on:keydown calling focus::menu_keys",
                    line(at)
                ));
            }
        }
        let code: String = (0..text.len())
            .filter(|&i| kind[i] == Kind::Code)
            .map(|i| text[i] as char)
            .collect();
        let openers: usize = MENU_OPENERS
            .iter()
            .map(|o| {
                code.matches(&format!("{o} ")).count() + code.matches(&format!("{o}/")).count()
            })
            .sum();
        if openers < menus {
            found.push(format!(
                "{name}: {menus} role=menu, {openers} MenuScrim/MenuFocus (focus in on open, Esc, focus back)"
            ));
        }
    }
    found
}

fn sources() -> Vec<(String, String)> {
    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut files = Vec::new();
    rs_files(&src, &mut files);
    files.sort();
    files
        .into_iter()
        .map(|p| {
            // `/` on every OS (Windows CI, #402).
            let name = p
                .strip_prefix(&src)
                .unwrap()
                .display()
                .to_string()
                .replace('\\', "/");
            (name, std::fs::read_to_string(&p).unwrap())
        })
        .collect()
}

#[test]
fn every_combobox_controls_its_list_and_every_listbox_has_a_name() {
    let files = sources();
    let found = broken(&files);
    assert!(
        found.is_empty(),
        "invalid ARIA widget (#427):\n{}",
        found.join("\n")
    );
    // The scan sees the widgets it is for: the palette and the quick
    // switcher share `QuickList` (switcher.rs).
    for (file, role) in [
        ("app/switcher.rs", "combobox"),
        ("app/switcher.rs", "listbox"),
    ] {
        let there = files
            .iter()
            .any(|(n, t)| n == file && t.contains(&format!("role=\"{role}\"")));
        assert!(
            there,
            "{file} has no role=\"{role}\": the scan lost its widget"
        );
    }
}

#[test]
fn the_scan_sees_every_way_a_role_is_written() {
    let n = |src: &str| broken(&[("x.rs".to_owned(), src.to_owned())]).len();
    // Fine.
    assert_eq!(n(r#"<input role="combobox" aria-controls=LIST/>"#), 0);
    assert_eq!(
        n(
            "<input\n    class=\"x\"\n    role=\"combobox\"\n    aria-expanded=\"true\"\n    aria-controls=\"list\"\n/>"
        ),
        0
    );
    assert_eq!(n(r#"<input aria-controls = LIST role = "combobox" />"#), 0);
    assert_eq!(n(r#"<ul role="listbox" aria-label=t(T::X)>"#), 0);
    assert_eq!(n(r#"<ul role="listbox" aria-labelledby="h">"#), 0);
    assert_eq!(
        n(r#"<div role="listbox" aria-label=if a { t(T::A) } else { t(T::B) } class="x">"#),
        0
    );
    assert_eq!(
        n(r#"<input on:keydown=move |e| { if a > b {} } role="combobox" aria-controls="l"/>"#),
        0
    );
    assert_eq!(n(r#"// <input role="combobox"/>"#), 0);
    assert_eq!(n(r#"<div data-role="combobox"/>"#), 1); // not a role: a "combobox" the scan cannot follow
    assert_eq!(n("/* <input role=\"combobox\"/> */"), 0);
    // Broken.
    assert_eq!(n(r#"<input role="combobox" aria-expanded="true"/>"#), 1);
    assert_eq!(
        n("<input\n    role=\"combobox\"\n    // aria-controls=LIST\n/>"),
        1
    );
    assert_eq!(n("<input role=\"combobox\" /* aria-controls=LIST */ />"), 1);
    assert_eq!(n(r#"<input role="combobox" title="aria-controls=x"/>"#), 1);
    assert_eq!(
        n(r#"<input role="combobox" aria-activedescendant=move || { aria-controls=x }/>"#),
        1
    );
    assert_eq!(n(r#"<input attr:role="combobox"/>"#), 1);
    assert_eq!(n(r#"<input role  =  "combobox"/>"#), 1);
    assert_eq!(n(r#"<ul class="switcher-list" role="listbox">"#), 1);
    assert_eq!(n(r#"<ul role="listbox" id="l">"#), 1);
    assert_eq!(n(r#"let r = "combobox"; view! { <input role=r/> }"#), 1);
    assert_eq!(n(r#"el.set_attribute("role", "listbox")"#), 1);
    assert_eq!(n("<input aria-controls=x/>\n<input role=\"combobox\"/>"), 1);
}

#[test]
fn every_menu_takes_the_arrow_keys_and_the_focus() {
    let files = sources();
    let found = menus_broken(&files);
    assert!(
        found.is_empty(),
        "a role=menu promises the WAI-ARIA menu keys (#548):\n{}",
        found.join("\n")
    );
    let menus: usize = files
        .iter()
        .map(|(_, t)| t.matches("role=\"menu\"").count())
        .sum();
    assert!(menus >= 10, "the scan lost the menus it is for: {menus}");
}

#[test]
fn the_menu_scan_sees_every_way_a_menu_is_written() {
    let n = |src: &str| menus_broken(&[("x.rs".to_owned(), src.to_owned())]).len();
    let keys = "on:keydown=move |ev| super::focus::menu_keys(&ev, \".menu-item\")";
    let scrim = "<MenuScrim on_close=close/>";
    // Fine.
    assert_eq!(
        n(&format!("{scrim}<div class=\"menu\" role=\"menu\" {keys}>")),
        0
    );
    assert_eq!(
        n(&format!(
            "<super::menu_scrim::MenuFocus menu=m on_close=c/>\n<div\n    role=\"menu\"\n    {keys}\n>"
        )),
        0
    );
    assert_eq!(
        n(&format!(
            "{scrim}<div role = \"menu\" on:keydown=move |ev| {{ focus::menu_keys(&ev, ITEMS) }}>"
        )),
        0
    );
    assert_eq!(n("<button aria-haspopup=\"menu\">"), 0, "not a menu");
    assert_eq!(n("// <div role=\"menu\">"), 0, "a comment");
    // Broken.
    assert_eq!(
        n(&format!("{scrim}<div class=\"menu\" role=\"menu\">")),
        1,
        "no keys"
    );
    assert_eq!(
        n(&format!("<div class=\"menu\" role=\"menu\" {keys}>")),
        1,
        "no opener"
    );
    assert_eq!(
        n(&format!("// {scrim}\n<div role=\"menu\" {keys}>")),
        1,
        "an opener in a comment"
    );
    assert_eq!(
        n(&format!(
            "{scrim}<div role=\"menu\" on:keydown=move |ev| close(&ev)>"
        )),
        1,
        "a keydown that is not menu_keys"
    );
    assert_eq!(
        n(&format!(
            "{scrim}<div role=\"menu\" title=\"menu_keys(\" on:keydown=f>"
        )),
        1,
        "menu_keys in a string"
    );
    assert_eq!(
        n(&format!(
            "{scrim}<div role=\"menu\" {keys}>\n<div role=\"menu\" {keys}>"
        )),
        1,
        "two menus, one opener"
    );
    assert_eq!(
        n(&format!("{scrim}<div role=\"menu\"\n    // {keys}\n>")),
        1,
        "keys in a comment"
    );
}

/// Menu items that close their menu and open something that is not a
/// modal dialog, so the focus has nowhere to come back to through
/// `focus::to_menu_button`: `(file, what the handler sets, why)`.
const NOT_A_DIALOG: [(&str, &str, &str); 9] = [
    (
        "app/projects.rs",
        "selecting.set(true)",
        "select mode, not a dialog: SelectFocus puts the focus on the card's box",
    ),
    (
        "app/chat_view.rs",
        "export_open.set(true)",
        "opens the Export menu, which takes the focus",
    ),
    (
        "app/files_panel.rs",
        "notice.set(Some(",
        "a failed download's notice, not a dialog",
    ),
    (
        "app/chat_ops.rs",
        "renaming.set(Some(",
        "a rename popover; its own Esc",
    ),
    (
        "app/ds_page.rs",
        "confirm_delete.set(true)",
        "an inline ConfirmBar, not modal",
    ),
    (
        "app/projects.rs",
        "confirming.set(true)",
        "an inline ConfirmBar, back_to_menu gives the focus back",
    ),
    (
        "app/projects.rs",
        "editing.set(true)",
        "the inline rename field, back_to_menu gives the focus back",
    ),
    (
        "app/chat_ops.rs",
        "memory_open.set(true)",
        "the memory panel, not modal; its close gives the focus to ⋯",
    ),
    (
        "app/chat_ops.rs",
        "collapsed.set(true)",
        "hides the chat and its ⋯; the focus goes to Show chat",
    ),
];

/// The code (strings and comments left out) of each menu item's handler
/// in `src`, with its line: a `role="menuitem"` tag whole, or the
/// arguments of a `menu_item(…)` or `danger_item(…)` call.
fn menu_item_handlers(src: &str) -> Vec<(usize, String)> {
    let (text, kind) = lex(src);
    let line = |at: usize| src[..at].matches('\n').count() + 1;
    let code = |s: usize, e: usize| -> String {
        (s..e)
            .filter(|&i| kind[i] == Kind::Code)
            .map(|i| text[i] as char)
            .collect()
    };
    let mut out = Vec::new();
    let literal = "\"menuitem\"";
    let mut from = 0;
    while let Some(off) = src[from..].find(literal) {
        let at = from + off;
        from = at + literal.len();
        if kind[at] != Kind::Str || text[at] == b' ' {
            continue; // inside a comment
        }
        let mut eq = at;
        while eq > 0 && text[eq - 1].is_ascii_whitespace() {
            eq -= 1;
        }
        let is_role_attr = eq > 0
            && text[eq - 1] == b'='
            && ends_with_word(String::from_utf8_lossy(&text[..eq - 1]).trim_end(), "role");
        if let Some((s, e)) = is_role_attr.then(|| tag_around(&text, &kind, at)).flatten() {
            out.push((line(at), code(s, e)));
        }
    }
    for call in ["menu_item(", "danger_item("] {
        let mut from = 0;
        while let Some(off) = src[from..].find(call) {
            let at = from + off;
            from = at + call.len();
            let open = at + call.len() - 1;
            if kind[at] != Kind::Code
                || text[at] == b' '
                || is_ident(&text, at)
                || code(at.saturating_sub(3), at).ends_with("fn ")
            {
                continue; // a comment, `x_menu_item(`, the fn itself
            }
            let mut depth = 0i32;
            let close = (open..text.len()).find(|&i| {
                if kind[i] == Kind::Code {
                    match text[i] {
                        b'(' => depth += 1,
                        b')' => depth -= 1,
                        _ => {}
                    }
                }
                depth == 0
            });
            if let Some(close) = close {
                out.push((line(at), code(open, close + 1)));
            }
        }
    }
    out
}

/// `file:line` of every menu item in `files` whose handler closes its
/// menu (`close()`, `.set(false)`, `.set(None)`) and opens something
/// (`.set(true)`, `.set(Some(`) without first calling
/// `focus::to_menu_button`, [`NOT_A_DIALOG`] aside.
fn menu_dialogs_broken(files: &[(String, String)]) -> Vec<String> {
    let mut found = Vec::new();
    for (name, src) in files {
        for (line, h) in menu_item_handlers(src) {
            let closes =
                h.contains("close()") || h.contains(".set(false)") || h.contains(".set(None)");
            let opens = h.contains(".set(true)") || h.contains(".set(Some(");
            let kept = NOT_A_DIALOG
                .iter()
                .any(|(f, set, _)| f == name && h.contains(set));
            if closes && opens && !kept && !h.contains("to_menu_button(") {
                found.push(format!("{name}:{line}"));
            }
        }
    }
    found.sort();
    found.dedup();
    found
}

/// A menu item that closes its menu and opens a modal dialog gives
/// the focus to the menu's button first (`focus::to_menu_button`). The
/// menu, and the item that had the focus, go before the dialog mounts:
/// the dialog took the body as its opener and Esc left the focus there.
#[test]
fn every_menu_item_that_opens_a_dialog_hands_the_focus_to_its_button() {
    let files = sources();
    let found = menu_dialogs_broken(&files);
    assert!(
        found.is_empty(),
        "call focus::to_menu_button(&ev) before closing the menu (or list it in NOT_A_DIALOG):\n{}",
        found.join("\n")
    );
    let helped: usize = files
        .iter()
        .map(|(_, t)| t.matches("to_menu_button(&ev)").count())
        .sum();
    assert!(helped >= 19, "the scan lost the items it is for: {helped}");
    for (file, set, _) in NOT_A_DIALOG {
        let (_, src) = files.iter().find(|(n, _)| n == file).unwrap();
        assert!(src.contains(set), "stale NOT_A_DIALOG: {file} {set}");
    }
}

#[test]
fn the_menu_dialog_scan_sees_every_way_an_item_is_written() {
    let n = |name: &str, src: &str| menu_dialogs_broken(&[(name.to_owned(), src.to_owned())]).len();
    let x = "x.rs";
    // Broken.
    assert_eq!(
        n(
            x,
            "<button role=\"menuitem\" on:click=move |_| { close(); ui.dialog.set(Some(D::A)); }>"
        ),
        1,
        "a tag"
    );
    assert_eq!(
        n(
            x,
            "<button\n  role = \"menuitem\"\n  on:click=move |_| {\n    open.set(false);\n    shown.set(true);\n  }\n>"
        ),
        1,
        "a tag over lines"
    );
    assert_eq!(
        n(
            x,
            "{menu_item(Glyph::A, t(T::A), \"a\", move |_| { new_open.set(false); ui.dialog.set(Some(D::A)); })}"
        ),
        1,
        "menu_item"
    );
    assert_eq!(
        n(
            x,
            "{danger_item(Glyph::A, t(T::A), \"a\", move |_| {\n    open.set(false);\n    confirming.set(true);\n})}"
        ),
        1,
        "danger_item over lines"
    );
    assert_eq!(
        n(
            x,
            "{menu_item(G, l, None, move |_| { menu.set(None); picker.set(true); })}"
        ),
        1,
        "closed with None"
    );
    assert_eq!(
        n(
            x,
            "{menu_item(G, l, None, move |_| { close(); x.set(true); /* to_menu_button(&ev) */ })}"
        ),
        1,
        "the call in a comment"
    );
    assert_eq!(
        n(
            x,
            "{menu_item(G, l, \"to_menu_button(\", move |_| { close(); x.set(true); })}"
        ),
        1,
        "the call in a string"
    );
    assert_eq!(
        n(
            "app/projects.rs",
            "{menu_item(G, l, None, move |_| { close(); other.set(true); })}"
        ),
        1,
        "a kept file, another signal"
    );
    // Fine.
    assert_eq!(
        n(
            x,
            "<button role=\"menuitem\" on:click=move |ev| { focus::to_menu_button(&ev); close(); ui.dialog.set(Some(D::A)); }>"
        ),
        0
    );
    assert_eq!(
        n(
            x,
            "{menu_item(G, l, None, move |ev| { super::focus::to_menu_button(&ev); open.set(false); shown.set(true); })}"
        ),
        0
    );
    assert_eq!(
        n(
            x,
            "{menu_item(G, l, None, move |_| { close(); ctx.open_file(&p); })}"
        ),
        0,
        "opens no dialog"
    );
    assert_eq!(
        n(
            x,
            "{menu_item(G, l, None, move |_| dialog.set(Some(D::A)))}"
        ),
        0,
        "the menu stays open"
    );
    assert_eq!(
        n(
            x,
            "// {menu_item(G, l, None, move |_| { close(); x.set(true); })}"
        ),
        0,
        "a comment"
    );
    assert_eq!(
        n(x, "pub fn menu_item(a: A) { close(); x.set(true); }"),
        0,
        "the fn itself"
    );
    assert_eq!(
        n(
            "app/projects.rs",
            "{menu_item(G, l, None, move |_| { menu_open.set(false); confirming.set(true); })}"
        ),
        0,
        "kept"
    );
}
