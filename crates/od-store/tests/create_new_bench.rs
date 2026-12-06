//! Wall time of a ZIP import's writes (#523): 4,900 new files into a staged
//! project, the way `import_zip` writes them (`create_file_exact_staged`).
//! Ignored: a timing, not a check. Run with
//! `cargo test --release -p od-store --test create_new_bench -- --ignored --nocapture`.

#![allow(clippy::unwrap_used, clippy::print_stdout)] // a timing printed for a person

use od_store::files::{ProjectRoot, StagedNames, create_file_exact_staged};
use std::time::{Duration, Instant};

/// 4,000 small pages in 40 folders and 900 images of 20 KB, as the issue's
/// archive.
fn archive() -> Vec<(String, Vec<u8>)> {
    let page = b"<!doctype html><title>p</title><p>a small page</p>".repeat(20);
    let image = vec![0x5a_u8; 20 * 1024];
    let pages = (0..4000).map(|i| (format!("pages{}/p{i}.html", i % 40), page.clone()));
    let images = (0..900).map(|i| (format!("assets/img{i}.png"), image.clone()));
    pages.chain(images).collect()
}

fn import_once(files: &[(String, Vec<u8>)]) -> Duration {
    let tmp = tempfile::tempdir().unwrap();
    let root = ProjectRoot {
        dir: tmp.path().to_path_buf(),
        imported: false,
    };
    let mut names = StagedNames::default();
    let start = Instant::now();
    for (name, bytes) in files {
        create_file_exact_staged(&root, &mut names, name, bytes).unwrap();
    }
    start.elapsed()
}

#[test]
#[ignore = "a timing: run by hand with --ignored --nocapture"]
fn a_zip_imports_4900_new_files() {
    let files = archive();
    let mut runs: Vec<Duration> = (0..5).map(|_| import_once(&files)).collect();
    runs.sort();
    let ms: Vec<u128> = runs.iter().map(Duration::as_millis).collect();
    println!(
        "4,900 new files (staged): median {} ms, runs {ms:?}",
        ms[ms.len() / 2]
    );
}
