//! Editable PPTX golden test (spec 1.3): a fixed two-slide layout becomes
//! native text boxes, shapes and pictures. The package is opened as a zip,
//! every XML part is parsed, the structure is checked part by part, and
//! the slide XML is compared byte for byte with `tests/golden/`
//! (`OD_UPDATE_GOLDEN=1` rewrites it). When LibreOffice (`soffice`) is
//! installed, it must open the file and print both slides to PDF.

#![allow(clippy::unwrap_used)] // test helpers fail loudly by design

use base64::Engine;
use od_export::image::solid_png;
use od_export::pptx_editable::{Element, Paragraph, Rect, SlideLayout, TextRun, layouts_to_pptx};
use quick_xml::Reader;
use quick_xml::events::Event;
use std::collections::BTreeMap;
use std::io::{Cursor, Read};
use std::path::{Path, PathBuf};

fn run(text: &str, size: f64, color: &str, bold: bool) -> TextRun {
    TextRun {
        text: text.into(),
        size,
        color: Some(color.into()),
        bold,
        italic: false,
        underline: false,
        font: Some("Inter".into()),
    }
}

fn fixture() -> (Vec<SlideLayout>, Vec<u8>) {
    let png = solid_png(8, 6, [200, 30, 30]).unwrap();
    let src = format!(
        "data:image/png;base64,{}",
        base64::engine::general_purpose::STANDARD.encode(&png)
    );
    let slides = vec![
        SlideLayout {
            width: 1920.0,
            height: 1080.0,
            background: Some("rgb(246, 239, 226)".into()),
            lang: None,
            elements: vec![
                Element::Shape {
                    rect: Rect {
                        x: 80.0,
                        y: 80.0,
                        w: 800.0,
                        h: 400.0,
                    },
                    fill: Some("rgb(47, 107, 58)".into()),
                    line: Some("rgba(0, 0, 0, 0.5)".into()),
                    line_width: 2.0,
                    radius: 24.0,
                    sides: vec![],
                },
                Element::Text {
                    rect: Rect {
                        x: 120.0,
                        y: 120.0,
                        w: 720.0,
                        h: 160.0,
                    },
                    paragraphs: vec![Paragraph {
                        align: Some("center".into()),
                        line_height: Some(1.2),
                        bullet: None,
                        runs: vec![
                            run("Trà & bánh ", 72.0, "rgb(255, 255, 255)", true),
                            run("<mới>", 72.0, "#f6c445", false),
                        ],
                    }],
                    valign: Some("middle".into()),
                },
                // Nothing to draw: skipped, ids stay dense.
                Element::Shape {
                    rect: Rect {
                        x: 0.0,
                        y: 0.0,
                        w: 10.0,
                        h: 10.0,
                    },
                    fill: Some("transparent".into()),
                    line: None,
                    line_width: 0.0,
                    radius: 0.0,
                    sides: vec![],
                },
            ],
        },
        SlideLayout {
            width: 1920.0,
            height: 1080.0,
            background: None,
            lang: None,
            elements: vec![
                Element::Image {
                    rect: Rect {
                        x: 960.0,
                        y: 0.0,
                        w: 960.0,
                        h: 720.0,
                    },
                    src,
                },
                Element::Image {
                    rect: Rect {
                        x: 0.0,
                        y: 0.0,
                        w: 10.0,
                        h: 10.0,
                    },
                    src: "https://cdn.example/not-embedded.png".into(),
                },
                Element::Text {
                    rect: Rect {
                        x: 80.0,
                        y: 800.0,
                        w: 1200.0,
                        h: 200.0,
                    },
                    paragraphs: vec![Paragraph {
                        align: None,
                        line_height: None,
                        bullet: None,
                        runs: vec![run("Line one\nLine two", 32.0, "rgb(29, 27, 22)", false)],
                    }],
                    valign: None,
                },
            ],
        },
    ];
    (slides, png)
}

fn parts(pptx: &[u8]) -> BTreeMap<String, Vec<u8>> {
    let mut zip = zip::ZipArchive::new(Cursor::new(pptx)).unwrap();
    let mut out = BTreeMap::new();
    for i in 0..zip.len() {
        let mut f = zip.by_index(i).unwrap();
        let mut buf = Vec::new();
        f.read_to_end(&mut buf).unwrap();
        out.insert(f.name().unwrap().into_owned(), buf);
    }
    out
}

/// Parses `xml` fully; returns (element names in document order, text).
fn parse(name: &str, xml: &[u8]) -> (Vec<String>, String) {
    let mut reader = Reader::from_reader(xml);
    let mut buf = Vec::new();
    let (mut names, mut text) = (Vec::new(), String::new());
    loop {
        match reader.read_event_into(&mut buf) {
            Ok(Event::Start(e) | Event::Empty(e)) => {
                names.push(e.name().as_ref().to_owned());
                for a in e.attributes() {
                    a.unwrap_or_else(|err| panic!("{name}: bad attribute: {err}"));
                }
            }
            Ok(Event::Text(t)) => text.push_str(&t),
            Ok(Event::GeneralRef(r)) => {
                let entity = (*r).to_owned();
                text.push_str(match entity.as_str() {
                    "amp" => "&",
                    "lt" => "<",
                    "gt" => ">",
                    "quot" => "\"",
                    "apos" => "'",
                    other => panic!("{name}: unexpected entity {other}"),
                });
            }
            Ok(Event::Eof) => break,
            Err(e) => panic!("{name} is not well-formed XML: {e}"),
            Ok(_) => {}
        }
        buf.clear();
    }
    (names, text)
}

fn count(names: &[String], tag: &str) -> usize {
    names.iter().filter(|n| *n == tag).count()
}

fn golden(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/golden")
        .join(name)
}

#[test]
fn editable_pptx_structure_and_golden() {
    let (slides, png) = fixture();
    let pptx = layouts_to_pptx(&slides, "Tea <deck>").unwrap();
    let parts = parts(&pptx);

    // Every XML part parses.
    for (name, body) in &parts {
        if name.ends_with(".xml") || name.ends_with(".rels") {
            parse(name, body);
        }
    }
    let archive = zip::ZipArchive::new(Cursor::new(&pptx[..])).unwrap();
    let first = archive.file_names().next().unwrap().unwrap().into_owned();
    assert_eq!(first, "[Content_Types].xml");

    let (types, _) = parse("types", &parts["[Content_Types].xml"]);
    assert_eq!(count(&types, "Override"), 8, "6 package parts + 2 slides");
    let (pres, _) = parse("presentation", &parts["ppt/presentation.xml"]);
    assert_eq!(count(&pres, "p:sldId"), 2);
    let pres_xml = String::from_utf8(parts["ppt/presentation.xml"].clone()).unwrap();
    assert!(pres_xml.contains(r#"<p:sldSz cx="12192000" cy="6858000"/>"#));

    // Slide 1: background, a rounded shape with fill and outline, one text
    // box with two styled runs (escaped text, bold first run, 36 pt).
    let s1 = String::from_utf8(parts["ppt/slides/slide1.xml"].clone()).unwrap();
    let (names, text) = parse("slide1", s1.as_bytes());
    assert_eq!(count(&names, "p:sp"), 2);
    assert_eq!(count(&names, "p:pic"), 0);
    assert_eq!(count(&names, "p:bg"), 1);
    assert_eq!(count(&names, "a:r"), 2);
    assert_eq!(text, "Trà & bánh <mới>");
    assert!(s1.contains(r#"prst="roundRect""#));
    assert!(s1.contains(r#"<a:srgbClr val="2F6B3A"/>"#));
    assert!(s1.contains(r#"<a:alpha val="50000"/>"#));
    assert!(s1.contains(r#"<p:cNvSpPr txBox="1"/>"#));
    assert!(
        s1.contains(r#"sz="3600" b="1""#),
        "72 px on a 1920 px slide is 36 pt"
    );
    assert!(s1.contains(r#"anchor="ctr""#) && s1.contains(r#"algn="ctr""#));
    assert!(s1.contains(r#"<a:latin typeface="Inter"/>"#));

    // Slide 2: one embedded picture (the remote one is dropped), the text
    // split into two paragraphs.
    let s2 = String::from_utf8(parts["ppt/slides/slide2.xml"].clone()).unwrap();
    let (names, _) = parse("slide2", s2.as_bytes());
    assert_eq!(count(&names, "p:pic"), 1);
    assert_eq!(count(&names, "a:p"), 2);
    assert_eq!(count(&names, "p:bg"), 0);
    assert!(s2.contains(r#"<a:blip r:embed="rId2"/>"#));
    let rels = String::from_utf8(parts["ppt/slides/_rels/slide2.xml.rels"].clone()).unwrap();
    assert!(rels.contains(r#"Id="rId2""#) && rels.contains("../media/slide2-image1.png"));
    assert_eq!(
        parts["ppt/media/slide2-image1.png"], png,
        "the real image bytes"
    );
    assert_eq!(
        parts.keys().filter(|k| k.starts_with("ppt/media/")).count(),
        1
    );
    let core = String::from_utf8(parts["docProps/core.xml"].clone()).unwrap();
    assert!(core.contains("Tea &lt;deck&gt;"));

    for (name, xml) in [("editable-slide1.xml", &s1), ("editable-slide2.xml", &s2)] {
        let path = golden(name);
        if std::env::var("OD_UPDATE_GOLDEN").as_deref() == Ok("1") {
            std::fs::write(&path, xml).unwrap();
        }
        let want = std::fs::read_to_string(&path).unwrap_or_else(|_| {
            panic!(
                "missing golden {}; run with OD_UPDATE_GOLDEN=1",
                path.display()
            )
        });
        assert_eq!(xml, &want, "{name} differs from the golden file");
    }

    libreoffice_opens(&pptx);
}

fn soffice() -> Option<PathBuf> {
    let candidates = [
        "/opt/homebrew/bin/soffice",
        "/usr/local/bin/soffice",
        "/usr/bin/soffice",
        "/Applications/LibreOffice.app/Contents/MacOS/soffice",
    ];
    candidates.iter().map(PathBuf::from).find(|p| p.is_file())
}

/// LibreOffice must open the file and lay out both slides.
fn libreoffice_opens(pptx: &[u8]) {
    let Some(bin) = soffice() else {
        eprintln!("LibreOffice not installed: skipping the open-in-an-office-app check");
        return;
    };
    let dir = tempfile::tempdir().unwrap();
    let input = dir.path().join("deck.pptx");
    std::fs::write(&input, pptx).unwrap();
    let profile = format!("file://{}", dir.path().join("profile").display());
    let out = std::process::Command::new(bin)
        .arg(format!("-env:UserInstallation={profile}"))
        .args([
            "--headless",
            "--norestore",
            "--convert-to",
            "pdf",
            "--outdir",
        ])
        .arg(dir.path())
        .arg(&input)
        .output()
        .unwrap();
    let pdf = dir.path().join("deck.pdf");
    assert!(
        pdf.is_file(),
        "LibreOffice could not convert the deck: {}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    let doc = lopdf::Document::load(&pdf).unwrap();
    assert_eq!(doc.get_pages().len(), 2, "LibreOffice laid out both slides");
}

/// A deck written for Vietnamese with `font-family: -apple-system, "Inter"`,
/// a card with only `border-top`, and list items with bullets, as the layout
/// script measures it: the PPTX names the real font, draws the top border as
/// one line (no closed outline), marks the text `vi-VN` and keeps the
/// bullets as `<a:buChar>` (PO report 28/11, item 4).
#[test]
fn real_fonts_one_sided_borders_page_language_and_bullets() {
    let layout: SlideLayout = serde_json::from_value(serde_json::json!({
        "width": 1920.0, "height": 1080.0, "background": "rgb(255, 255, 255)", "lang": "vi",
        "elements": [
            { "kind": "shape", "x": 100.0, "y": 100.0, "w": 800.0, "h": 300.0,
              "fill": null, "line": null, "lineWidth": 0.0, "radius": 0.0,
              "sides": [
                  { "color": "rgb(200, 30, 30)", "width": 4.0 },
                  null, null, null
              ] },
            { "kind": "text", "x": 140.0, "y": 140.0, "w": 700.0, "h": 60.0,
              "paragraphs": [{ "align": "left", "lineHeight": null,
                  "bullet": { "char": "•", "color": "rgb(200, 30, 30)", "indent": 30.0 },
                  "runs": [{ "text": "Trà sen", "size": 32.0, "color": "rgb(0, 0, 0)",
                             "font": "-apple-system, \"Inter\", sans-serif" }] }] },
            { "kind": "text", "x": 140.0, "y": 220.0, "w": 700.0, "h": 60.0,
              "paragraphs": [{ "align": "left", "lineHeight": null,
                  "bullet": { "scheme": "arabicPeriod", "start": 3, "indent": 30.0 },
                  "runs": [{ "text": "Bánh", "size": 32.0,
                             "font": "BlinkMacSystemFont, system-ui, ui-sans-serif, sans-serif" }] }] }
        ]
    }))
    .unwrap();
    let pptx = layouts_to_pptx(&[layout], "deck").unwrap();
    let parts = parts(&pptx);
    let s1 = String::from_utf8(parts["ppt/slides/slide1.xml"].clone()).unwrap();
    parse("slide1", s1.as_bytes());

    assert!(s1.contains(r#"<a:latin typeface="Inter"/>"#), "{s1}");
    assert!(
        !s1.contains("apple-system") && !s1.contains("BlinkMac"),
        "{s1}"
    );
    assert!(
        !s1.contains("system-ui") && !s1.contains("sans-serif"),
        "only generic names: the theme font: {s1}"
    );

    assert!(!s1.contains(r#"lang="en-US""#), "{s1}");
    assert!(s1.contains(r#"lang="vi-VN""#), "{s1}");

    // The top border is one horizontal line along the top edge; nothing
    // draws a closed outline.
    let (names, _) = parse("slide1", s1.as_bytes());
    assert_eq!(count(&names, "p:cxnSp"), 1, "{s1}");
    assert!(s1.contains(r#"prst="line""#), "{s1}");
    assert!(!s1.contains(r#"prst="rect"><a:avLst/></a:prstGeom><a:noFill/><a:ln w="#));
    assert!(!s1.contains(r#"<a:srgbClr val="C81E1E"/></a:solidFill></a:ln></p:spPr></p:sp>"#));

    assert!(s1.contains(r#"<a:buChar char="•"/>"#), "{s1}");
    assert!(
        s1.contains(r#"<a:buAutoNum type="arabicPeriod" startAt="3"/>"#),
        "{s1}"
    );
}

/// Speaker notes (#440) go into a notes page per slide in both PPTX
/// exports: each part parses, every rel lands on a part listed in the
/// content types, the notes master sits where the schema puts it, a slide
/// without a note has no page, and notes past the deck are dropped.
#[test]
fn speaker_notes_land_in_notes_pages_of_both_pptx_exports() {
    let (slides, png) = fixture();
    let notes: Vec<String> = vec![
        "Notes for slide one\nsecond line <b> & \u{1}done".into(),
        String::new(),
        "past the deck".into(),
        "past it too".into(),
    ];
    let editable =
        od_export::pptx_editable::layouts_to_pptx_with_notes(&slides, "deck", &notes).unwrap();
    let pictures =
        od_export::pptx::pngs_to_pptx_with_notes(&[png.clone(), png.clone()], "deck", &notes)
            .unwrap();
    for (kind, pptx) in [("editable", &editable), ("image", &pictures)] {
        let parts = parts(pptx);
        for (name, body) in &parts {
            if name.ends_with(".xml") || name.ends_with(".rels") {
                parse(&format!("{kind} {name}"), body);
            }
        }
        let text = |name: &str| {
            String::from_utf8(
                parts
                    .get(name)
                    .unwrap_or_else(|| panic!("{kind}: no {name}"))
                    .clone(),
            )
            .unwrap()
        };
        let notes_parts: Vec<&String> = parts
            .keys()
            .filter(|n| n.starts_with("ppt/notesSlides/notesSlide"))
            .collect();
        assert_eq!(notes_parts, ["ppt/notesSlides/notesSlide1.xml"], "{kind}");
        let (_, said) = parse("notes", text("ppt/notesSlides/notesSlide1.xml").as_bytes());
        assert_eq!(said, "Notes for slide onesecond line <b> & done", "{kind}");
        let page = text("ppt/notesSlides/notesSlide1.xml");
        assert_eq!(
            page.matches("<a:p>").count(),
            2,
            "{kind}: one paragraph per line"
        );
        assert!(!page.contains("past the deck"), "{kind}");

        // Slide 1 points at its notes page, slide 2 at none.
        assert!(
            text("ppt/slides/_rels/slide1.xml.rels")
                .contains(r#"Target="../notesSlides/notesSlide1.xml""#),
            "{kind}"
        );
        assert!(
            !text("ppt/slides/_rels/slide2.xml.rels").contains("notesSlide"),
            "{kind}"
        );
        let page_rels = text("ppt/notesSlides/_rels/notesSlide1.xml.rels");
        assert!(
            page_rels.contains("../notesMasters/notesMaster1.xml"),
            "{kind}"
        );
        assert!(page_rels.contains("../slides/slide1.xml"), "{kind}");

        // presentation.xml: sldMasterIdLst, notesMasterIdLst, sldIdLst.
        let pres = text("ppt/presentation.xml");
        let at = |tag: &str| pres.find(tag).unwrap_or_else(|| panic!("{kind}: no {tag}"));
        assert!(
            at("<p:sldMasterIdLst>") < at("<p:notesMasterIdLst>"),
            "{kind}"
        );
        assert!(at("<p:notesMasterIdLst>") < at("<p:sldIdLst>"), "{kind}");

        // Every rel target exists and every XML part has a content type.
        let types = text("[Content_Types].xml");
        for (name, body) in &parts {
            if let Some(dir) = name.strip_suffix(".rels") {
                let base = dir.replace("/_rels/", "/");
                let folder = Path::new(&base).parent().unwrap().to_path_buf();
                let rels = String::from_utf8(body.clone()).unwrap();
                for target in rels.split("Target=\"").skip(1) {
                    let target = target.split('"').next().unwrap();
                    let mut path = folder.clone();
                    for seg in target.split('/') {
                        if seg == ".." {
                            path.pop();
                        } else {
                            path.push(seg);
                        }
                    }
                    let path = path.to_string_lossy().replace('\\', "/");
                    let path = path.trim_start_matches('/');
                    assert!(
                        parts.contains_key(path),
                        "{kind}: {name} points at missing {path}"
                    );
                }
            } else if name.ends_with(".xml") && name != "[Content_Types].xml" {
                assert!(
                    types.contains(&format!("PartName=\"/{name}\"")),
                    "{kind}: {name} has no content type"
                );
            }
        }
    }
    // No notes: no notes parts at all (the file stays as before).
    let plain = parts(&layouts_to_pptx(&slides, "deck").unwrap());
    assert!(
        plain.keys().all(|n| !n.contains("notes")),
        "{:?}",
        plain.keys()
    );
    let blank = vec![" ".to_owned(), String::new()];
    let plain = parts(&od_export::pptx::pngs_to_pptx_with_notes(&[png], "deck", &blank).unwrap());
    assert!(
        plain.keys().all(|n| !n.contains("notes")),
        "{:?}",
        plain.keys()
    );
}
