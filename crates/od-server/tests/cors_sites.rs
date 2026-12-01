//! No answer of the app lets another page read it cross-origin, but the
//! one in [`KEPT`] (#430): a project file read by the app's own sandboxed
//! preview frame (`Origin: null`), behind `routes/raw.rs:frame_may_read`.
//!
//! The scan reads every `src/` of the workspace as text, lowercased and with
//! `-` read as `_`, so any spelling counts: `header::ACCESS_CONTROL_ALLOW_ORIGIN`
//! (or a `use … as` of it), `"Access-Control-Allow-Origin"`,
//! `HeaderName::from_static("access-control-allow-origin")`, a comment too,
//! and tower-http's `CorsLayer`. A site that stays is listed in [`KEPT`]
//! with the guard it sits under and why.

#![allow(clippy::unwrap_used)] // test helpers fail loudly by design

use std::path::{Path, PathBuf};

/// Words that grant CORS, as the scan reads them.
const GRANTS: &[&str] = &["allow_origin", "corslayer", "tower_http::cors"];

/// (file from the workspace root, line before the grant, why).
const KEPT: &[(&str, &str, &str)] = &[(
    "crates/od-server/src/routes/raw.rs",
    "if cors {",
    "the preview frame's fonts and module scripts load in CORS mode from a \
     null origin; `cors` is `frame_may_read`: its project's scope, or its \
     page as Referer on the app's origin",
)];

fn workspace() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn rust_files(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries {
        let path = entry.unwrap().path();
        if path.is_dir() {
            rust_files(&path, out);
        } else if path.extension().is_some_and(|e| e == "rs") {
            out.push(path);
        }
    }
}

/// Every `src/` folder of a crate or an app.
fn sources() -> Vec<PathBuf> {
    let root = workspace();
    let mut files = Vec::new();
    for group in ["crates", "apps"] {
        for member in std::fs::read_dir(root.join(group)).unwrap() {
            rust_files(&member.unwrap().path().join("src"), &mut files);
        }
    }
    files
}

/// `(file, line before, line)` of every grant in `text`.
fn grants(file: &str, text: &str) -> Vec<(String, String, String)> {
    let lines: Vec<&str> = text.lines().collect();
    lines
        .iter()
        .enumerate()
        .filter(|(_, line)| {
            let read = line.to_lowercase().replace('-', "_");
            GRANTS.iter().any(|g| read.contains(g))
        })
        .map(|(i, line)| {
            let before = i.checked_sub(1).map_or("", |b| lines[b]).trim().to_owned();
            (file.to_owned(), before, line.trim().to_owned())
        })
        .collect()
}

#[test]
fn only_the_preview_frames_read_grants_cors() {
    let root = workspace();
    let files = sources();
    assert!(
        files.len() > 100,
        "the scan found {} files: wrong root?",
        files.len()
    );
    let mut found = Vec::new();
    for path in &files {
        let rel = path
            .strip_prefix(&root)
            .unwrap()
            .to_string_lossy()
            .replace('\\', "/");
        found.extend(grants(&rel, &std::fs::read_to_string(path).unwrap()));
    }
    let unlisted: Vec<_> = found
        .iter()
        .filter(|(file, before, _)| !KEPT.iter().any(|(f, b, _)| f == file && b == before))
        .collect();
    assert!(
        unlisted.is_empty(),
        "CORS granted outside KEPT (a page elsewhere could read it): {unlisted:#?}"
    );
    for (file, before, _) in KEPT {
        assert_eq!(
            found
                .iter()
                .filter(|(f, b, _)| f == file && b == before)
                .count(),
            1,
            "{file}: the one grant under `{before}`"
        );
    }
}

#[test]
fn the_scan_reads_every_spelling() {
    for text in [
        "builder.header(header::ACCESS_CONTROL_ALLOW_ORIGIN, \"*\")",
        "use axum::http::header::ACCESS_CONTROL_ALLOW_ORIGIN as A;",
        "(\"Access-Control-Allow-Origin\", \"*\")",
        "HeaderName::from_static(\"access-control-allow-origin\")",
        "axum::http::header::\n    ACCESS_CONTROL_ALLOW_ORIGIN,",
        "// sets Access-Control-Allow-Origin",
        ".layer(CorsLayer::permissive())",
        "use tower_http::cors::Any;",
    ] {
        assert_eq!(grants("x.rs", text).len(), 1, "{text}");
    }
    assert!(grants("x.rs", "allowed_origins: Vec::new()").is_empty());
}
