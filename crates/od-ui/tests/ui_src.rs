//! The source files the scans in this folder read: od-ui's `src`, and the
//! crates split from its `src/app` (#581), `od-ui-core`,
//! `od-ui-library` and `od-ui-studio`. A file of a split crate keeps the name it had under
//! `src/app` (`app/api.rs`), so the lists of kept lines name it as before.

use std::path::{Path, PathBuf};

/// The `src` of each crate split from od-ui's `src/app`.
fn split_roots() -> [PathBuf; 3] {
    let crates = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
    [
        crates.join("od-ui-core/src"),
        crates.join("od-ui-library/src"),
        crates.join("od-ui-studio/src"),
    ]
}

fn walk(dir: &Path, out: &mut Vec<PathBuf>) {
    for entry in std::fs::read_dir(dir).unwrap().flatten() {
        let path = entry.path();
        if path.is_dir() {
            walk(&path, out);
        } else if path.extension().is_some_and(|e| e == "rs") {
            out.push(path);
        }
    }
}

/// Every `.rs` file under `src` (od-ui's `src` or `src/app`) and under the
/// split crates' `src`, sorted.
pub fn rust_files(src: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    walk(src, &mut out);
    for root in split_roots() {
        walk(&root, &mut out);
    }
    out.sort();
    out
}

/// The name of `path` relative to `src`, with `/` on every OS (Windows CI,
/// #402). A file of a split crate is named as if it were still in
/// `src/app`.
pub fn key(src: &Path, path: &Path) -> String {
    let rel = match path.strip_prefix(src) {
        Ok(rel) => rel.to_path_buf(),
        Err(_) => {
            let rel = split_roots()
                .iter()
                .find_map(|root| path.strip_prefix(root).ok().map(Path::to_path_buf))
                .unwrap_or_else(|| panic!("{} is not a UI source", path.display()));
            if src.ends_with("app") {
                rel
            } else {
                Path::new("app").join(rel)
            }
        }
    };
    rel.to_string_lossy().replace('\\', "/")
}

#[test]
fn the_split_crates_files_keep_their_app_names() {
    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let names: Vec<String> = rust_files(&src).iter().map(|p| key(&src, p)).collect();
    for name in [
        "app/mod.rs",
        "app/api.rs",
        "app/plugins_page.rs",
        "app/studio.rs",
        "app/home.rs",
    ] {
        assert!(names.iter().any(|n| n == name), "{name} not scanned");
    }
    let app = src.join("app");
    let core = split_roots()[0].join("tasks.rs");
    assert_eq!(key(&app, &core), "tasks.rs");
}

/// `split_roots` names every crate split from od-ui (`od-ui-*` in `crates/`
/// but od-ui-model, which has no view): one left out would leave every scan
/// here blind to it, with no failure.
#[test]
fn the_split_roots_are_every_split_crate() {
    let crates = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
    let mut on_disk: Vec<PathBuf> = std::fs::read_dir(&crates)
        .unwrap()
        .flatten()
        .filter_map(|e| e.file_name().into_string().ok())
        .filter(|n| n.starts_with("od-ui-") && n != "od-ui-model")
        .map(|n| crates.join(n).join("src"))
        .collect();
    on_disk.sort();
    let mut listed = split_roots().to_vec();
    listed.sort();
    assert_eq!(listed, on_disk);
}
