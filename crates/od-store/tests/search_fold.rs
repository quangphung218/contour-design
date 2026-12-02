//! `Store::search` (`/api/search`) sets case and diacritics aside on both
//! sides (#448): Vietnamese typed without accents, upper-case accented
//! letters and text stored with combining marks (NFD) all match.

#![allow(clippy::unwrap_used)] // test helpers fail loudly by design

use od_contracts::CreateProjectRequest;
use od_store::manage::HitKind;
use od_store::{DataDir, NewTurn, Store};
use unicode_normalization::UnicodeNormalization as _;

fn open(dir: &std::path::Path) -> Store {
    Store::open(DataDir::new(dir)).unwrap()
}

fn project(store: &Store, name: &str) -> (String, String) {
    let (p, conversation) = store
        .create_project(CreateProjectRequest {
            name: name.to_owned(),
            ..CreateProjectRequest::default()
        })
        .unwrap();
    (p.id, conversation)
}

#[test]
fn search_sets_accents_and_case_aside_on_both_sides() {
    let tmp = tempfile::tempdir().unwrap();
    let store = open(tmp.path());
    let (bank, conversation) = project(&store, "Thiết kế trang chủ ngân hàng");
    // Stored decomposed, as some agents and file systems write it.
    let nfd: String = "Trang chủ cho quán Cà phê Đà Lạt".nfd().collect();
    let (cafe, _) = project(&store, &nfd);
    let (_tea, _) = project(&store, "Tea shop");
    store
        .begin_turn(&NewTurn {
            prepared_message: None,
            conversation_id: &conversation,
            user_message_id: "u1",
            assistant_message_id: "a1",
            content: "Màu chủ đạo: XANH LÁ đậm cho nút Đăng nhập",
            attachments: &[],
            agent_id: "claude",
            run_id: "r1",
            skills: &[],
        })
        .unwrap();

    let projects = |q: &str| -> Vec<String> {
        store
            .search(q)
            .unwrap()
            .into_iter()
            .filter(|h| h.kind == HitKind::Project)
            .map(|h| h.project_id)
            .collect()
    };
    for q in [
        "ngân hàng",
        "ngan hang",
        "NGÂN HÀNG",
        "Ngan Hang",
        "thiet ke",
    ] {
        assert_eq!(projects(q), std::slice::from_ref(&bank), "{q}");
    }
    for q in ["ca phe da lat", "Cà phê Đà Lạt", "CÀ PHÊ"] {
        assert_eq!(projects(q), std::slice::from_ref(&cafe), "{q}");
    }
    let nfd_query: String = "ngân hàng".nfd().collect();
    assert_eq!(
        projects(&nfd_query),
        std::slice::from_ref(&bank),
        "a decomposed query"
    );
    assert!(projects("ngan hanh").is_empty());
    // `%` and `_` stay literal after folding.
    assert!(projects("%").is_empty());

    let messages: Vec<_> = store
        .search("xanh la dam")
        .unwrap()
        .into_iter()
        .filter(|h| h.kind == HitKind::Message)
        .collect();
    assert_eq!(messages.len(), 1);
    assert!(
        messages[0]
            .snippet
            .as_deref()
            .unwrap()
            .contains("XANH LÁ đậm"),
        "{:?}",
        messages[0].snippet
    );
    let hits = store.search("dang nhap").unwrap();
    assert!(hits.iter().any(|h| h.kind == HitKind::Message), "{hits:?}");
}

/// Times one search over 5,000 messages of 20 KB (5 projects of 1,000),
/// the whole scan `od_contains` makes under the store's lock. Run by hand:
/// `cargo test -p od-store --release --test search_fold -- --ignored --nocapture`.
#[test]
#[ignore = "a measurement, not a check"]
fn search_time_over_five_thousand_long_messages() {
    let tmp = tempfile::tempdir().unwrap();
    let store = open(tmp.path());
    let body: String = "Thiết kế trang chủ cho ngân hàng, nút Đăng nhập màu xanh. "
        .repeat(20_000 / 60)
        .chars()
        .collect();
    for p in 0..5 {
        let (_, conversation) = project(&store, &format!("Dự án {p}"));
        store
            .with_conn(|c| {
                let tx = c.unchecked_transaction()?;
                for i in 0..1000 {
                    tx.execute(
                        "INSERT INTO messages (id, conversation_id, role, content, position, created_at) \
                         VALUES (?1, ?2, 'assistant', ?3, ?4, ?4)",
                        rusqlite::params![format!("m{p}-{i}"), conversation, body, i],
                    )?;
                }
                tx.commit()?;
                Ok(())
            })
            .unwrap();
    }
    let t = std::time::Instant::now();
    let mut buf = String::new();
    let mut n = 0;
    for _ in 0..5000 {
        n += usize::from(od_contracts::text_fold::holds_folded(
            &body,
            "khong co dau nao",
            &mut buf,
        ));
    }
    println!("fold alone: {n} in {:?}", t.elapsed());
    // The scan before #448, for comparison: `LIKE` alone.
    let t = std::time::Instant::now();
    let n: i64 = store
        .with_conn(|c| {
            Ok(c.query_row(
                "SELECT COUNT(*) FROM messages WHERE content LIKE '%khong co dau nao%'",
                [],
                |r| r.get(0),
            )?)
        })
        .unwrap();
    println!("plain LIKE: {n} rows in {:?}", t.elapsed());
    for q in ["khong co dau nao", "NGÂN HÀNG"] {
        let t = std::time::Instant::now();
        let hits = store.search(q).unwrap();
        println!("search {q:?}: {} hits in {:?}", hits.len(), t.elapsed());
    }
}
