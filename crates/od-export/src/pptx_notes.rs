//! Speaker notes in a .pptx (#440): one notes master and a notes page per
//! slide that has a note, shared by the image PPTX ([`crate::pptx`]) and
//! the editable PPTX ([`crate::pptx_editable`]). The notes come from the
//! deck's HTML (`od_contracts::speaker_notes::extract`, read by the
//! daemon); a deck without any note gets no notes parts at all.

use crate::pptx::{EMPTY_TREE, NS, R_DOC, THEME, XML_DECL, escape, rels};

/// The deck's notes, one per slide by place: trimmed, cut to `slides`
/// (a JSON block may list more), `None` when no slide has one.
pub(crate) fn per_slide(notes: &[String], slides: usize) -> Option<Vec<String>> {
    let out: Vec<String> = (0..slides)
        .map(|i| {
            notes
                .get(i)
                .map(|n| n.trim().to_owned())
                .unwrap_or_default()
        })
        .collect();
    out.iter().any(|n| !n.is_empty()).then_some(out)
}

/// `[Content_Types].xml` overrides of the notes parts.
pub(crate) fn content_types(notes: &[String]) -> String {
    let mut out = String::from(
        r#"<Override PartName="/ppt/notesMasters/notesMaster1.xml" ContentType="application/vnd.openxmlformats-officedocument.presentationml.notesMaster+xml"/><Override PartName="/ppt/theme/theme2.xml" ContentType="application/vnd.openxmlformats-officedocument.theme+xml"/>"#,
    );
    for i in with_note(notes) {
        out.push_str(&format!(
            r#"<Override PartName="/ppt/notesSlides/notesSlide{i}.xml" ContentType="application/vnd.openxmlformats-officedocument.presentationml.notesSlide+xml"/>"#
        ));
    }
    out
}

/// The `p:notesMasterIdLst` of `presentation.xml`, which the schema puts
/// right after `p:sldMasterIdLst`; `rid` names the notes master in the
/// presentation's rels ([`master_rel`]).
pub(crate) fn master_list(rid: &str) -> String {
    format!(r#"<p:notesMasterIdLst><p:notesMasterId r:id="{rid}"/></p:notesMasterIdLst>"#)
}

/// The presentation rel to the notes master (target relative to `ppt/`).
pub(crate) fn master_rel(rid: &str) -> (String, String, String) {
    (
        rid.to_owned(),
        format!("{R_DOC}/notesMaster"),
        "notesMasters/notesMaster1.xml".to_owned(),
    )
}

/// Slide `i`'s (1-based) rel to its notes page, if it has a note.
pub(crate) fn slide_rel(notes: &[String], i: usize, rid: &str) -> Option<(String, String, String)> {
    notes.get(i - 1).filter(|n| !n.is_empty()).map(|_| {
        (
            rid.to_owned(),
            format!("{R_DOC}/notesSlide"),
            format!("../notesSlides/notesSlide{i}.xml"),
        )
    })
}

/// Every notes part: the master, its rels and theme, and a page with rels
/// for each slide with a note. `(zip path, XML)`.
pub(crate) fn parts(notes: &[String]) -> Vec<(String, String)> {
    let mut out = vec![
        ("ppt/notesMasters/notesMaster1.xml".to_owned(), master_xml()),
        (
            "ppt/notesMasters/_rels/notesMaster1.xml.rels".to_owned(),
            rels(&[(
                "rId1",
                format!("{R_DOC}/theme"),
                "../theme/theme2.xml".into(),
            )]),
        ),
        ("ppt/theme/theme2.xml".to_owned(), THEME.to_owned()),
    ];
    for i in with_note(notes) {
        out.push((
            format!("ppt/notesSlides/notesSlide{i}.xml"),
            page_xml(&notes[i - 1]),
        ));
        out.push((
            format!("ppt/notesSlides/_rels/notesSlide{i}.xml.rels"),
            rels(&[
                (
                    "rId1",
                    format!("{R_DOC}/notesMaster"),
                    "../notesMasters/notesMaster1.xml".into(),
                ),
                (
                    "rId2",
                    format!("{R_DOC}/slide"),
                    format!("../slides/slide{i}.xml"),
                ),
            ]),
        ));
    }
    out
}

/// 1-based places of the slides with a note.
fn with_note(notes: &[String]) -> impl Iterator<Item = usize> + '_ {
    notes
        .iter()
        .enumerate()
        .filter(|(_, n)| !n.is_empty())
        .map(|(i, _)| i + 1)
}

const CLR_MAP: &str = r#"<p:clrMap bg1="lt1" tx1="dk1" bg2="lt2" tx2="dk2" accent1="accent1" accent2="accent2" accent3="accent3" accent4="accent4" accent5="accent5" accent6="accent6" hlink="hlink" folHlink="folHlink"/>"#;

/// The notes master: the slide picture above, the notes text below, on the
/// portrait notes page (`p:notesSz` 6858000×9144000).
fn master_xml() -> String {
    format!(
        r#"{XML_DECL}<p:notesMaster {NS}><p:cSld><p:spTree>{EMPTY_TREE}<p:sp><p:nvSpPr><p:cNvPr id="2" name="Slide Image Placeholder 1"/><p:cNvSpPr><a:spLocks noGrp="1" noRot="1" noChangeAspect="1"/></p:cNvSpPr><p:nvPr><p:ph type="sldImg" idx="2"/></p:nvPr></p:nvSpPr><p:spPr><a:xfrm><a:off x="685800" y="685800"/><a:ext cx="5486400" cy="3086100"/></a:xfrm><a:prstGeom prst="rect"><a:avLst/></a:prstGeom></p:spPr></p:sp><p:sp><p:nvSpPr><p:cNvPr id="3" name="Notes Placeholder 2"/><p:cNvSpPr><a:spLocks noGrp="1"/></p:cNvSpPr><p:nvPr><p:ph type="body" sz="quarter" idx="3"/></p:nvPr></p:nvSpPr><p:spPr><a:xfrm><a:off x="685800" y="4114800"/><a:ext cx="5486400" cy="4343400"/></a:xfrm><a:prstGeom prst="rect"><a:avLst/></a:prstGeom></p:spPr><p:txBody><a:bodyPr/><a:lstStyle/><a:p><a:endParaRPr lang="en-US"/></a:p></p:txBody></p:sp></p:spTree></p:cSld>{CLR_MAP}<p:notesStyle><a:lvl1pPr marL="0" algn="l"><a:defRPr sz="1200"><a:solidFill><a:schemeClr val="tx1"/></a:solidFill><a:latin typeface="+mn-lt"/><a:ea typeface="+mn-ea"/><a:cs typeface="+mn-cs"/></a:defRPr></a:lvl1pPr></p:notesStyle></p:notesMaster>"#
    )
}

/// A notes page: the slide picture and `note`, one paragraph per line.
fn page_xml(note: &str) -> String {
    let paragraphs: String = note
        .lines()
        .map(|line| {
            let text = xml_text(line);
            if text.is_empty() {
                r#"<a:p><a:endParaRPr lang="en-US"/></a:p>"#.to_owned()
            } else {
                format!(r#"<a:p><a:r><a:rPr lang="en-US" dirty="0"/><a:t>{text}</a:t></a:r></a:p>"#)
            }
        })
        .collect();
    format!(
        r#"{XML_DECL}<p:notes {NS}><p:cSld><p:spTree>{EMPTY_TREE}<p:sp><p:nvSpPr><p:cNvPr id="2" name="Slide Image Placeholder 1"/><p:cNvSpPr><a:spLocks noGrp="1" noRot="1" noChangeAspect="1"/></p:cNvSpPr><p:nvPr><p:ph type="sldImg"/></p:nvPr></p:nvSpPr><p:spPr/></p:sp><p:sp><p:nvSpPr><p:cNvPr id="3" name="Notes Placeholder 2"/><p:cNvSpPr><a:spLocks noGrp="1"/></p:cNvSpPr><p:nvPr><p:ph type="body" idx="1"/></p:nvPr></p:nvSpPr><p:spPr/><p:txBody><a:bodyPr/><a:lstStyle/>{paragraphs}</p:txBody></p:sp></p:spTree></p:cSld><p:clrMapOvr><a:masterClrMapping/></p:clrMapOvr></p:notes>"#
    )
}

/// Text safe for XML 1.0: control characters dropped (a tab kept), escaped.
fn xml_text(text: &str) -> String {
    let clean: String = text
        .chars()
        .filter(|c| (!c.is_control() || *c == '\t') && !matches!(c, '\u{FFFE}' | '\u{FFFF}'))
        .collect();
    escape(&clean)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn notes_are_trimmed_and_cut_to_the_deck() {
        let notes = vec![
            " one ".to_owned(),
            String::new(),
            "three".into(),
            "extra".into(),
        ];
        assert_eq!(per_slide(&notes, 3).unwrap(), ["one", "", "three"]);
        assert_eq!(
            per_slide(&notes, 5).unwrap(),
            ["one", "", "three", "extra", ""]
        );
        assert_eq!(per_slide(&[String::new(), "  ".into()], 2), None);
        assert_eq!(per_slide(&[], 4), None);
    }

    #[test]
    fn a_note_is_escaped_one_paragraph_per_line() {
        let xml = page_xml("Say <b> & \u{1}smile\n\nnext");
        assert!(
            xml.contains("<a:t>Say &lt;b&gt; &amp; smile</a:t>"),
            "{xml}"
        );
        assert!(!xml.contains('\u{1}'));
        assert_eq!(xml.matches("<a:p>").count(), 3, "{xml}");
    }
}
