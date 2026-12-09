//! A modal dialog keeps the focus while it is open and gives it back when
//! it closes: the page behind it is `inert`, Tab goes round its own
//! controls, Esc closes it, and the focus returns to the opener (e2e
//! `library.e2e.mjs` "dialog focus", `a11y.e2e.mjs` "modal dialogs keep
//! the focus"). A dialog built by hand with `aria-modal="true"` gets none
//! of that: Tab walks out to the page behind the backdrop, where Esc no
//! longer closes it (#547: the command palette, the quick switcher, the
//! composer's image preview).
//!
//! The shared parts are `focus::modal_while_open` (inert page, focus back)
//! and `focus::modal_keys` (Esc, Tab round), used by `lib_ui::Modal` and
//! by the few dialogs that are not a `Modal`. Every file under `src/app`
//! with N dialogs over the page calls each of them at least N times. A
//! dialog over the page is found by its shape, not only by the attribute a
//! hand-built one may lack: an `aria-modal="true"`, or a `class="overlay…"`
//! with a `role="dialog"` (or `alertdialog`) on it or right inside it.

#![allow(clippy::unwrap_used)] // test helpers fail loudly by design

use std::collections::BTreeMap;
use std::path::Path;

/// The calls a file with a dialog over the page makes, once per dialog.
const PARTS: [&str; 2] = ["modal_while_open(", "modal_keys("];

/// How far after an overlay's `class="overlay` its `role="dialog"` may
/// be (whitespace removed): the overlay's own tag and the next one.
const OVERLAY_REACH: usize = 400;

/// The dialogs over the page in `text` (see the module doc).
fn dialogs(text: &str) -> usize {
    let flat: String = text.chars().filter(|c| !c.is_whitespace()).collect();
    let at = |needle: &str| -> Vec<usize> { flat.match_indices(needle).map(|(i, _)| i).collect() };
    let roles: Vec<usize> = at("role=\"dialog\"")
        .into_iter()
        .chain(at("role=\"alertdialog\""))
        .collect();
    let windows: Vec<(usize, usize)> = at("class=\"overlay")
        .into_iter()
        .map(|i| (i, i + OVERLAY_REACH))
        .filter(|(a, b)| roles.iter().any(|r| r >= a && r < b))
        .collect();
    let lone_modals = at("aria-modal=\"true\"")
        .into_iter()
        .filter(|m| !windows.iter().any(|(a, b)| m >= a && m < b))
        .count();
    windows.len() + lone_modals
}

/// `text` with its `//` comments left out.
fn code(text: &str) -> String {
    text.lines()
        .map(|l| l.split_once("//").map_or(l, |(c, _)| c))
        .collect::<Vec<_>>()
        .join("\n")
}

/// How many times the code of `text` calls `part` (its definition left out).
fn calls(text: &str, part: &str) -> usize {
    let code = code(text);
    code.matches(part).count() - code.matches(&format!("fn {part}")).count()
}

/// What is wrong with a file of `text`: a dialog over the page with no
/// shared part of its own.
fn missing(text: &str) -> Vec<String> {
    let n = dialogs(text);
    PARTS
        .iter()
        .filter(|p| calls(text, p) < n)
        .map(|p| format!("{n} dialog(s), {} call(s) of {p}…)", calls(text, p)))
        .collect()
}

fn scan(dir: &Path, found: &mut BTreeMap<String, Vec<String>>, dialogs_seen: &mut usize) {
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            scan(&path, found, dialogs_seen);
            continue;
        }
        if path.extension().is_none_or(|e| e != "rs") {
            continue;
        }
        let name = path.file_name().unwrap().to_string_lossy().into_owned();
        let text = std::fs::read_to_string(&path).unwrap();
        *dialogs_seen += dialogs(&text);
        let problems = missing(&text);
        if !problems.is_empty() {
            found.insert(name, problems);
        }
    }
}

#[test]
fn every_modal_dialog_uses_the_shared_focus_parts() {
    let app = Path::new(env!("CARGO_MANIFEST_DIR")).join("src/app");
    let mut found = BTreeMap::new();
    let mut seen = 0;
    scan(&app, &mut found, &mut seen);
    // `Modal`, the palette and switcher (`QuickList`), the image preview.
    assert!(seen >= 3, "the scan lost the dialogs it is for: {seen}");
    let problems: Vec<String> = found
        .iter()
        .flat_map(|(file, p)| p.iter().map(move |p| format!("{file}: {p}")))
        .collect();
    assert!(
        problems.is_empty(),
        "a dialog over the page must keep the focus: use lib_ui::Modal, or call \
         focus::modal_while_open and focus::modal_keys (#547)\n{}",
        problems.join("\n")
    );
}

#[test]
fn a_dialog_without_the_shared_parts_is_found() {
    let bare = r#"view! { <div class="overlay center" role="dialog" aria-modal="true"></div> }"#;
    assert_eq!(missing(bare).len(), 2, "neither part");
    let one = format!("super::focus::modal_while_open(dialog);\n{bare}");
    assert_eq!(missing(&one).len(), 1, "no modal_keys");
    let both = format!(
        "super::focus::modal_while_open(dialog);\n{bare}\non:keydown=move |ev| super::focus::modal_keys(&ev, close)"
    );
    assert!(missing(&both).is_empty());
    let commented = format!("// modal_while_open(dialog); modal_keys(&ev, c)\n{bare}");
    assert_eq!(
        missing(&commented).len(),
        2,
        "a call in a comment is no call"
    );
    let defined =
        format!("pub fn modal_while_open(d: X) {{}}\npub fn modal_keys(e: X) {{}}\n{bare}");
    assert_eq!(missing(&defined).len(), 2, "a definition is no call");
    let two = format!("{both}\n{bare}");
    assert_eq!(missing(&two).len(), 2, "two dialogs, one of each call");
}

/// The shapes the scan finds, and the popover it leaves alone.
#[test]
fn a_dialog_over_the_page_is_found_by_its_shape() {
    let switcher = r#"<div class="overlay" on:click=move |_| close()>
            <div
                class="switcher"
                role="dialog"
                aria-label=t(T::QuickOpen)>"#;
    assert_eq!(dialogs(switcher), 1, "overlay + role=dialog, no aria-modal");
    let both =
        r#"<div class="overlay center"><div class="dialog" role="alertdialog" aria-modal="true">"#;
    assert_eq!(dialogs(both), 1, "one dialog, counted once");
    let own = r#"<div class="overlay center" role="dialog" aria-modal="true">"#;
    assert_eq!(dialogs(own), 1);
    assert_eq!(dialogs(r#"<div class="dialog" aria-modal="true">"#), 1);
    let popover = r#"<div class="menu popover" role="dialog" aria-label="Memory">"#;
    assert_eq!(dialogs(popover), 0, "a popover is no dialog over the page");
    assert_eq!(dialogs(r#"<div class="overlay"></div>"#), 0);
}

#[test]
fn the_shared_parts_keep_the_focus() {
    // The parts the e2e checks, so a refactor keeps them.
    let src = |f: &str| {
        std::fs::read_to_string(
            Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("src/app")
                .join(f),
        )
        .unwrap()
        // Windows checkouts use CRLF; the body search below looks for "\n}\n".
        .replace("\r\n", "\n")
    };
    let focus = src("focus.rs");
    let body = |name: &str| {
        let at = focus.find(&format!("pub fn {name}(")).unwrap();
        let end = focus[at..].find("\n}\n").unwrap();
        focus[at..at + end].to_owned()
    };
    let open = body("modal_while_open");
    for part in [
        "return_focus_to(",
        "ModalStack::open(",
        "ModalStack::close(",
    ] {
        assert!(open.contains(part), "modal_while_open lost {part}");
    }
    let keys = body("modal_keys");
    for part in [
        "\"Escape\"",
        "stop_propagation()",
        "\"Tab\"",
        "tab_round(&el",
    ] {
        assert!(keys.contains(part), "modal_keys lost {part}");
    }
    let lib = src("lib_ui.rs");
    let modal = &lib[lib.find("pub fn Modal(").unwrap()..lib.find("pub fn from_dialog").unwrap()];
    for part in PARTS {
        assert!(modal.contains(part), "lib_ui::Modal lost {part}");
    }
}
