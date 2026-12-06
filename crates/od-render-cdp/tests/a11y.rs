//! The accessibility check (`bridges/od-a11y.js`, #527) on pages rendered
//! by real Chrome through `Renderer::evaluate_slides`, as `od lint` runs it:
//! contrast after CSS variables, `oklch()` and inherited backgrounds
//! resolve, the name rules, heading order, target size, and a deck slide by
//! slide.
//!
//! Needs Chrome (see `chrome.rs`); `OD_SKIP_CHROME_TESTS=1` skips it.

use crate::common;

use od_export::{RenderTarget, Renderer};
use serde_json::Value;

const A11Y_JS: &str = include_str!("../../../bridges/od-a11y.js");

/// The script's findings on each slide (one entry for a page).
async fn check(renderer: &od_render_cdp::CdpRenderer, html: &str) -> Vec<Vec<Value>> {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("page.html");
    std::fs::write(&path, html).unwrap();
    let js = format!("({A11Y_JS})({{}})");
    let pages = renderer
        .evaluate_slides(&RenderTarget::new(path), &js)
        .await
        .unwrap();
    pages
        .into_iter()
        .map(|p| p["findings"].as_array().unwrap().clone())
        .collect()
}

fn page(body: &str) -> String {
    format!(
        "<!doctype html><html lang=\"en\"><head><style>body{{margin:0;font:16px sans-serif;background:#fff;color:#111}}</style></head><body>{body}</body></html>"
    )
}

fn of<'a>(findings: &'a [Value], id: &str) -> Vec<&'a Value> {
    findings.iter().filter(|f| f["id"] == id).collect()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn contrast_is_measured_on_the_rendered_colours() {
    let Some(renderer) = common::chrome_or_skip("Chrome is required") else {
        return;
    };
    // #999 on white: 2.85:1, named by the bridge's selector.
    let grey = check(
        &renderer,
        &page(r#"<p id="g" style="color:#999">Grey body text</p>"#),
    )
    .await;
    let found = of(&grey[0], "color-contrast");
    assert_eq!(found.len(), 1, "{grey:?}");
    assert_eq!(found[0]["measure"], "2.85:1, needs 4.5:1", "{found:?}");
    assert_eq!(
        found[0]["selector"],
        "html > body:nth-of-type(1) > p:nth-of-type(1)"
    );
    assert_eq!(found[0]["severity"], "P1");
    // #595959 passes (7:1).
    let dark = check(
        &renderer,
        &page(r#"<p style="color:#595959">Dark grey text</p>"#),
    )
    .await;
    assert_eq!(dark[0], Vec::<Value>::new(), "{dark:?}");

    // oklch() and a CSS variable, inherited from an ancestor's background
    // two levels up: light grey on a light card fails, dark on it passes.
    let tokens = page(
        r#"<style>:root{--paper:oklch(0.97 0.01 90);--faint:oklch(0.78 0.02 90);--ink:oklch(0.3 0.02 90)}
.card{background:var(--paper);padding:20px}.card div{padding:4px}</style>
<div class="card"><div><span id="faint" style="color:var(--faint)">Faint label</span></div>
<div><span style="color:var(--ink)">Ink label</span></div></div>"#,
    );
    let got = check(&renderer, &tokens).await;
    let found = of(&got[0], "color-contrast");
    assert_eq!(found.len(), 1, "{got:?}");
    assert!(
        found[0]["snippet"]
            .as_str()
            .unwrap()
            .contains("Faint label"),
        "{found:?}"
    );

    // White text on a dark ancestor passes; on no background at all (the
    // white canvas) it fails. Large bold text needs 3:1 only.
    let inherited = page(
        r#"<section style="background:#1a1a1a;padding:10px"><div><p style="color:#fff">On dark</p></div></section>
<p style="color:#fff">On the white page</p>
<h2 style="color:#949494;font-size:24px;font-weight:700;margin:0">Large heading 3:1</h2>"#,
    );
    let got = check(&renderer, &inherited).await;
    let found = of(&got[0], "color-contrast");
    assert_eq!(found.len(), 1, "{got:?}");
    assert!(
        found[0]["snippet"]
            .as_str()
            .unwrap()
            .contains("On the white page"),
        "{found:?}"
    );

    // Text over an image: the colour behind cannot be told, no finding.
    let image = page(
        r#"<div style="background:linear-gradient(#000,#fff);padding:10px"><p style="color:#777">Over a gradient</p></div>"#,
    );
    let got = check(&renderer, &image).await;
    assert_eq!(of(&got[0], "color-contrast").len(), 0, "{got:?}");
    renderer.close_browsers().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn each_name_heading_and_target_rule_finds_its_one_element() {
    let Some(renderer) = common::chrome_or_skip("Chrome is required") else {
        return;
    };
    let cases: [(&str, &str); 6] = [
        (
            "image-alt",
            r#"<img src="data:image/gif;base64,R0lGODlhAQABAAAAACw=" width="40" height="40">"#,
        ),
        (
            "button-name",
            r#"<button style="width:40px;height:40px"><svg width="16" height="16" aria-hidden="true"><path d="M0 0h16v16z"/></svg></button>"#,
        ),
        (
            "label",
            r#"<input type="text" style="width:200px;height:30px">"#,
        ),
        ("heading-order", "<h1>Title</h1><h3>Skipped a level</h3>"),
        (
            "target-size",
            r#"<button aria-label="Close" style="width:16px;height:16px;padding:0;border:0"></button>"#,
        ),
        (
            "link-name",
            r#"<a href="/x" style="display:inline-block;width:40px;height:40px"></a>"#,
        ),
    ];
    for (rule, body) in cases {
        let got = check(&renderer, &page(body)).await;
        let ids: Vec<&str> = got[0].iter().map(|f| f["id"].as_str().unwrap()).collect();
        assert_eq!(ids, [rule], "{body}: {got:?}");
        assert!(
            got[0][0]["selector"]
                .as_str()
                .unwrap()
                .starts_with("html > body"),
            "{got:?}"
        );
    }
    let target = check(
        &renderer,
        &page(r#"<button aria-label="Close" style="width:16px;height:16px;padding:0;border:0"></button>"#),
    )
    .await;
    assert_eq!(target[0][0]["measure"], "16×16 px, needs 24×24");

    // The same, named or labelled: nothing. A link in running text and a
    // labelled checkbox are no small targets; h1 → h2 → h3 is in order.
    let clean = page(
        r#"<img src="data:image/gif;base64,R0lGODlhAQABAAAAACw=" alt="Logo" width="40" height="40">
<img src="data:image/gif;base64,R0lGODlhAQABAAAAACw=" alt="" width="40" height="40">
<button aria-label="Search" style="width:40px;height:40px"><svg width="16" height="16" aria-hidden="true"></svg></button>
<label>Email <input type="email"></label>
<label><input type="checkbox"> Remember me</label>
<p>Read <a href="/terms">the terms</a> first.</p>
<h1>A</h1><h2>B</h2><h3>C</h3>"#,
    );
    let got = check(&renderer, &clean).await;
    assert_eq!(got[0], Vec::<Value>::new(), "{got:?}");

    // No lang on <html>; its snippet holds its text, not the code of its
    // scripts and styles.
    let got = check(
        &renderer,
        "<!doctype html><html><head><style>p{margin:0}</style><script>var secretCode = 1;</script></head><body><p>Hi</p></body></html>",
    )
    .await;
    let ids: Vec<&str> = got[0].iter().map(|f| f["id"].as_str().unwrap()).collect();
    assert_eq!(ids, ["html-has-lang"], "{got:?}");
    assert_eq!(got[0][0]["selector"], "html");
    let snippet = got[0][0]["snippet"].as_str().unwrap();
    assert_eq!(snippet, "<html> Hi", "{snippet}");

    // What does not render is not checked.
    let hidden = page(
        r#"<div style="display:none"><img src="x.png"><button></button></div><img src="x.png" hidden>"#,
    );
    let got = check(&renderer, &hidden).await;
    assert_eq!(got[0], Vec::<Value>::new(), "{got:?}");
    renderer.close_browsers().await;
}

/// A deck that lays its slides out by the viewport it loads in (as the
/// deck framework does): each slide is checked shown alone, at the size
/// the deck fits to.
fn deck() -> String {
    let slides = [
        r#"<h1>Intro</h1><p style="color:#fff">Readable</p>"#,
        r#"<h1>Team</h1><img src="data:image/gif;base64,R0lGODlhAQABAAAAACw=" width="200" height="200">"#,
        r#"<h1>Close</h1><p style="color:#555">Low contrast</p>"#,
    ];
    let sections: String = slides
        .iter()
        .enumerate()
        .map(|(i, s)| {
            format!(
                r#"<section class="slide{}">{s}</section>"#,
                if i == 0 { " active" } else { "" }
            )
        })
        .collect();
    format!(
        r#"<!doctype html><html lang="en"><head><style>
html,body{{margin:0;height:100%;overflow:hidden;background:#000}}
.slide{{display:none;box-sizing:border-box;padding:40px;background:#222;color:#fff;font:32px sans-serif}}
.slide.active{{display:block}}
</style></head><body>{sections}
<script>
  // Sized from the viewport on load: measured at the wrong size, the deck
  // would lay out otherwise.
  for (const s of document.querySelectorAll('.slide')) {{
    s.style.width = innerWidth + 'px';
    s.style.height = innerHeight + 'px';
  }}
</script></body></html>"#
    )
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_deck_is_checked_slide_by_slide() {
    let Some(renderer) = common::chrome_or_skip("Chrome is required") else {
        return;
    };
    let got = check(&renderer, &deck()).await;
    assert_eq!(got.len(), 3, "one result per slide: {got:?}");
    let ids =
        |i: usize| -> Vec<&str> { got[i].iter().map(|f| f["id"].as_str().unwrap()).collect() };
    assert_eq!(ids(0), Vec::<&str>::new(), "{got:?}");
    assert_eq!(ids(1), ["image-alt"], "{got:?}");
    assert_eq!(ids(2), ["color-contrast"], "{got:?}");

    // Slides of 1280×720 are checked in a viewport of that size, as they
    // export: a 1.5vw button is 19.2 px there (28.8 px in the default
    // 1920 px viewport would pass).
    let sized = r#"<!doctype html><html lang="en"><head><style>
html,body{margin:0;background:#000}
.slide{display:none;width:1280px;height:720px;background:#fff;color:#111}
.slide.active{display:block}
button{width:1.5vw;height:1.5vw;padding:0;border:0}
</style></head><body>
<section class="slide active"><h1>One</h1><button aria-label="Next"></button></section>
<section class="slide"><h1>Two</h1></section>
</body></html>"#;
    let got = check(&renderer, sized).await;
    assert_eq!(got.len(), 2, "{got:?}");
    assert_eq!(got[0].len(), 1, "{got:?}");
    assert_eq!(got[0][0]["measure"], "19.2×19.2 px, needs 24×24", "{got:?}");
    renderer.close_browsers().await;
}
