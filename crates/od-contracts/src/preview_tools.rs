//! Preview tools (spec 1.2): artifact lint, edits made in the preview and
//! written back to the source, and the deliverable check after a run.

use crate::{FileKind, FileVersion, ProjectFile};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// P0 must be fixed, P1 should be, P2 is nice to have.
#[derive(
    Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize,
)]
pub enum LintSeverity {
    P0,
    P1,
    #[default]
    P2,
}

/// One finding in an HTML artifact: an anti-slop rule on its source, or an
/// accessibility rule ([`A11Y_RULES`]) on the page as it renders.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct LintFinding {
    pub severity: LintSeverity,
    /// Stable rule id (`purple-gradient`, `emoji-icon`, `color-contrast`…).
    pub id: String,
    pub message: String,
    pub fix: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub snippet: Option<String>,
    /// The element, as the preview bridge names it (`od:mark` outlines it).
    /// Accessibility findings only.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub selector: Option<String>,
    /// The deck's slide it is on, from 1.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub slide: Option<u32>,
    /// What was measured, as text (`2.85:1, needs 4.5:1`; `16×16 px, needs 24×24`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub measure: Option<String>,
    /// The rule found more than [`A11Y_MAX_PER_RULE`] on the page and
    /// stopped: this is the last finding listed ("25+", #564).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub more: bool,
}

/// The findings the accessibility check keeps of one rule on one page or
/// slide (`MAX_PER_RULE` in `bridges/od-a11y.js`).
pub const A11Y_MAX_PER_RULE: usize = 25;

/// Rule ids of the accessibility check (#527), run on the rendered page by
/// `bridges/od-a11y.js`.
pub const A11Y_RULES: [&str; 8] = [
    "color-contrast",
    "image-alt",
    "button-name",
    "link-name",
    "label",
    "html-has-lang",
    "heading-order",
    "target-size",
];

impl LintFinding {
    /// One of the accessibility rules ([`A11Y_RULES`]).
    #[must_use]
    pub fn is_a11y(&self) -> bool {
        A11Y_RULES.contains(&self.id.as_str())
    }
}

/// What the accessibility check script returns for one page or slide.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct A11yPage {
    #[serde(default)]
    pub findings: Vec<LintFinding>,
}

/// The findings of every slide (`pages[i]` is slide `i + 1`; a page that
/// is no deck is one entry without a slide), each found once: an element
/// outside the slides is named on the first slide it shows on.
#[must_use]
pub fn a11y_findings(pages: Vec<A11yPage>) -> Vec<LintFinding> {
    let deck = pages.len() > 1;
    let mut seen = std::collections::HashSet::new();
    let mut out = Vec::new();
    for (i, page) in pages.into_iter().enumerate() {
        for mut f in page.findings {
            if !seen.insert((f.id.clone(), f.selector.clone(), f.message.clone())) {
                // A slide's rule that stopped, on an element named before:
                // the rule's last finding listed says so.
                if f.more
                    && let Some(last) = out
                        .iter_mut()
                        .rev()
                        .find(|o: &&mut LintFinding| o.id == f.id)
                {
                    last.more = true;
                }
                continue;
            }
            if deck {
                f.slide = u32::try_from(i + 1).ok();
            }
            out.push(f);
        }
    }
    out
}

/// The accessibility findings as a block for the agent's next turn (empty
/// when there are none), after the anti-slop one. `error`: the check could
/// not run, said in the block instead.
#[must_use]
pub fn render_a11y_for_agent(findings: &[LintFinding], error: Option<&str>) -> String {
    let a11y: Vec<&LintFinding> = findings.iter().filter(|f| f.is_a11y()).collect();
    if let Some(error) = error {
        return format!(
            "<a11y-check>\nThe accessibility check of the rendered page did not run: {error}\n</a11y-check>"
        );
    }
    if a11y.is_empty() {
        return String::new();
    }
    let mut sorted = a11y;
    sorted.sort_by_key(|f| (f.severity, f.slide));
    let mut lines = vec![
        "<a11y-check>".to_owned(),
        "The rendered page fails these accessibility checks (WCAG 2.2 AA).".to_owned(),
        "Fix them in the file itself; do not write a separate explanation.".to_owned(),
        String::new(),
    ];
    for f in sorted {
        let slide = f.slide.map(|s| format!(" (slide {s})")).unwrap_or_default();
        lines.push(format!(
            "**[{:?}] {}**{slide}: {}",
            f.severity, f.id, f.message
        ));
        lines.push(format!("  Fix: {}", f.fix));
        if let Some(selector) = &f.selector {
            lines.push(format!("  Element: `{selector}`"));
        }
        if let Some(snippet) = &f.snippet {
            lines.push(format!("  Snippet: `{snippet}`"));
        }
        if f.more {
            lines.push(format!(
                "  More: the check stopped at {A11Y_MAX_PER_RULE} `{}` findings{slide}; there are more. Fix the cause in the shared style or component, then check again.",
                f.id
            ));
        }
        lines.push(String::new());
    }
    lines.push("</a11y-check>".to_owned());
    lines.join("\n")
}

/// The agent's block of a lint answer: the anti-slop findings' (`lint`,
/// already rendered) and the accessibility check's, a blank line apart.
#[must_use]
pub fn join_agent_blocks(lint: &str, a11y: &str) -> String {
    match (lint.is_empty(), a11y.is_empty()) {
        (_, true) => lint.to_owned(),
        (true, false) => a11y.to_owned(),
        (false, false) => format!("{lint}\n\n{a11y}"),
    }
}

/// `POST /api/artifacts/lint`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LintRequest {
    pub html: String,
}

/// Lint results, plus the same findings as a block for the agent's next
/// turn (empty when there are none).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LintResponse {
    pub findings: Vec<LintFinding>,
    pub agent_message: String,
    /// Why the accessibility check of the rendered page did not run (no
    /// Chrome, a page that did not settle in time). Only a `POST` runs it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub a11y_error: Option<String>,
}

/// One change made in the preview, addressed by the bridge's selector.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SourceEdit {
    pub selector: String,
    /// Inline style properties to set (`Some`) or remove (`None`).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub style: BTreeMap<String, Option<String>>,
    /// New text of a text-only element.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    /// The element's text as the preview showed it before the edit, without
    /// the code of nested scripts and styles. The source element must still
    /// read the same, or the edit is refused. A style edit may send only the
    /// start of a long text.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expect_text: Option<String>,
    /// The element's tag as the preview showed it; the source element must
    /// have it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expect_tag: Option<String>,
    /// The element's place when the user started the change. With no
    /// `expect_text` its own source must be the same. A source
    /// where another element reads the same is written only when this says
    /// it is the same element; an element named by its `data-od-id` needs
    /// none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expect_place: Option<ElementPlace>,
    /// Attributes to set (`Some`) or remove (`None`), as manual edit's
    /// Attributes tab, link and image fields write them. `data-od-id`
    /// cannot change (edits and comments find elements by it).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub attributes: BTreeMap<String, Option<String>>,
    /// The `src` set is the only picture of the `<img>` from then on: its
    /// `srcset`, and those of the `<picture>` around it, would show another.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub whole_picture: bool,
    /// Replacement HTML for the whole element, with exactly one root
    /// element (manual edit's Html tab). Alone in its edit.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub outer_html: Option<String>,
    /// Removes the element. Alone in its edit; the page's last visible
    /// element and `html`/`head`/`body` stay.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub remove: bool,
}

/// `POST /api/projects/:id/source-edits`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SourceEditRequest {
    pub file: String,
    pub edits: Vec<SourceEdit>,
    /// Version label; defaults to "Edited in preview".
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    /// Images uploaded for a draft that this write puts in the page: they
    /// are the page's from this write on, taken in the same step, so no
    /// release of the draft deletes them after it (or the write is refused
    /// if one was deleted before).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub claim: Vec<String>,
    /// The elements other changes are kept for: this write is no reason to
    /// take them for others ([`SourceEditResponse::followed`]).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub held: Vec<HeldPlace>,
    /// The tag of the source the preview shows, as in
    /// [`SourceElementRequest::page`]. It decides nothing but why an element
    /// is missing: the source never had it, or the file changed since.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub page: Option<String>,
}

/// The file after the edits, and the manual version that records them.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SourceEditResponse {
    pub file: ProjectFile,
    pub version: FileVersion,
    /// The version that holds the source from before the edits (undo
    /// restores it).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub previous_version_id: Option<String>,
    /// The tags (sha256) of the source the edits were made on, and of what
    /// they left: a frame that showed the first shows the second.
    #[serde(default)]
    pub tag_before: String,
    #[serde(default)]
    pub tag: String,
    /// The held elements that were still the same right before this write,
    /// and where it left them. One not here keeps the place it had.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub followed: Vec<FollowedPlace>,
}

/// `GET /api/projects/:id/slides/<path>`: the deck's slides as its source
/// has them, and the tag of that source (also the `ETag`) a move sends
/// back as `If-Match`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SlidesResponse {
    pub count: u32,
    pub tag: String,
}

/// `POST /api/projects/:id/slides/move` (with `If-Match`): slide `from`
/// to place `to` (0-based) in `file`, written as a manual version.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct MoveSlideRequest {
    pub file: String,
    pub from: u32,
    pub to: u32,
    /// The slides the preview showed: a source with another count (slides
    /// a script makes) is refused.
    pub count: u32,
    /// Version label; defaults to "Move slide {from} → {to}" (1-based).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    /// Elements picked on slides of `file` that the daemon keeps no record
    /// of (a comment draft being typed): the answer says where each is once
    /// the slides moved ([`MoveSlideResponse::anchors`]).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub anchors: Vec<SlideAnchor>,
}

/// An element picked on a deck's slide: the slide's place (0-based) and
/// the bridge's selector.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SlideAnchor {
    pub slide: u32,
    /// Empty once it cannot follow its slide: it names no element of
    /// another slide; the element is picked again.
    pub selector: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MoveSlideResponse {
    pub file: ProjectFile,
    pub version: FileVersion,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub previous_version_id: Option<String>,
    /// A slide that moved shows its old page number (`04 / 05`); the text
    /// is left as it is.
    #[serde(default)]
    pub numbering_stale: bool,
    /// The tag of the file as written (the next move's `If-Match`).
    pub tag: String,
    /// [`MoveSlideRequest::anchors`] where they are now, in the same order.
    #[serde(default)]
    pub anchors: Vec<SlideAnchor>,
}

/// `POST /api/projects/:id/source-element`: one element as the source
/// has it, for manual edit.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SourceElementRequest {
    pub file: String,
    pub selector: String,
    /// As in [`SourceEdit`]: the read is refused when the source element
    /// is not the one the preview showed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expect_tag: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expect_text: Option<String>,
    /// The tag of the source the preview shows: the answer names the
    /// element's place only while the file is still that one. A path of an
    /// older page may name another element.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub page: Option<String>,
    /// Asked for the element's place alone (a text typed, a style tried), not
    /// for the panel. The answer is the same: this tells the reads apart.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub place_only: bool,
}

/// One attribute, in source order.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SourceAttribute {
    pub name: String,
    pub value: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SourceElementResponse {
    pub tag: String,
    pub attributes: Vec<SourceAttribute>,
    /// The element's source bytes, start tag to end tag.
    pub outer_html: String,
    /// Its text (entities decoded, code left out).
    pub text: String,
    /// No child elements: its text can be edited in place.
    pub text_only: bool,
    /// The file is the page the preview shows, and the element reads
    /// otherwise there: a script of the page changes its text (#705), so a
    /// text written here would not show. All else of it can be edited.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub text_by_script: bool,
    /// None when the file is not [`SourceElementRequest::page`] any more.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub place: Option<ElementPlace>,
}

/// What tells an element of the source from one that reads the same, once a
/// change of the file made its path name the other. Taken when the user
/// starts a change, sent with the write. The hashes are of the exact bytes.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ElementPlace {
    /// Another element has its tag and reads the same, or did when the
    /// change began: tag and text do not say which one is meant.
    pub twin: bool,
    /// Its own source, start tag to end tag.
    pub own: u64,
    /// All of the source before it, and all after it.
    pub before: u64,
    pub after: u64,
}

impl ElementPlace {
    /// [`Self::own`] of an element whose source is `source`: FNV-1a, cut to
    /// the 53 bits a JSON number keeps everywhere.
    #[must_use]
    pub fn hash(source: &str) -> u64 {
        let hash = source.bytes().fold(0xcbf2_9ce4_8422_2325_u64, |h, b| {
            (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3)
        });
        hash >> 11
    }

    /// Whether `was`, taken earlier, and `now`, read at the same path, are
    /// the same element as far as their places say. `None`: not known.
    /// An element that no other reads like is told by its tag and text.
    #[must_use]
    pub fn same_element(was: Option<&Self>, now: Option<&Self>) -> bool {
        match (was, now) {
            (Some(was), Some(now)) => !(was.twin || now.twin) || was.stayed(now),
            (Some(one), None) | (None, Some(one)) => !one.twin,
            (None, None) => true,
        }
    }

    /// The place of the same element read later. One that had a twin when
    /// the change began is told by its place for good, also once the twin
    /// reads otherwise.
    #[must_use]
    pub fn then(&self, now: Self) -> Self {
        Self {
            twin: self.twin || now.twin,
            ..now
        }
    }

    /// Its own source is the same, and so is all before it or all after it:
    /// it lies whole in the start or in the end of the file that did not
    /// change, so it cannot be another one. Nothing less proves it: with
    /// the same source before it alone, it may be the next one (it was
    /// deleted) or a new one (added right before it).
    fn stayed(&self, now: &Self) -> bool {
        self.own == now.own && (self.before == now.before || self.after == now.after)
    }
}

/// An element a change is kept for, not written yet (a style tried, a
/// draft): [`SourceEditRequest::held`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HeldPlace {
    pub selector: String,
    pub place: ElementPlace,
}

/// A held element after a write of the app: the same one, at `now`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FollowedPlace {
    pub selector: String,
    pub was: ElementPlace,
    pub now: ElementPlace,
    /// Only when elements got new HTML or went: that may change what any
    /// element is called and how it reads.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub named: Option<FollowedName>,
}

/// What a followed element is in the source it was left in.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FollowedName {
    /// As the bridge names it once that source is loaded.
    pub selector: String,
    pub tag: String,
    /// The start of its text, as the bridge sends it.
    pub text: String,
}

/// Outcome of the deliverable check (spec 1.2, P1).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DeliverableValidation {
    Valid,
    /// The run did not succeed (yet).
    NotSucceeded,
    /// The run wrote no file.
    NoArtifact,
    ProjectMissing,
    /// No entry file could be told apart.
    EntryMissing,
    /// The entry exists but this run did not write it.
    EntryNotTouched,
    EntryUnreadable,
    /// The entry is not a kind this project delivers.
    TypeMismatch,
}

/// `GET /api/runs/:id/deliverable`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DeliverableResponse {
    pub valid: bool,
    pub validation: DeliverableValidation,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub entry_file: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub artifact_kind: Option<FileKind>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wire_shapes() {
        let edit: SourceEdit = serde_json::from_str(
            r#"{"selector":"h1","style":{"color":"red","margin":null},"expectText":"Hi"}"#,
        )
        .unwrap();
        assert_eq!(edit.style["color"].as_deref(), Some("red"));
        assert_eq!(edit.style["margin"], None);
        assert_eq!(edit.expect_text.as_deref(), Some("Hi"));
        let lint = LintResponse {
            findings: vec![LintFinding {
                severity: LintSeverity::P0,
                id: "x".into(),
                message: "m".into(),
                fix: "f".into(),
                ..LintFinding::default()
            }],
            agent_message: String::new(),
            a11y_error: None,
        };
        let v = serde_json::to_value(&lint).unwrap();
        assert_eq!(v["findings"][0]["severity"], "P0");
        assert!(v.get("agentMessage").is_some());
        assert_eq!(
            serde_json::to_value(DeliverableValidation::EntryNotTouched).unwrap(),
            "entry_not_touched"
        );
    }

    #[test]
    fn a_finding_without_the_accessibility_fields_reads_and_writes_as_before() {
        let old = r#"{"severity":"P1","id":"emoji-icon","message":"m","fix":"f","snippet":"s"}"#;
        let f: LintFinding = serde_json::from_str(old).unwrap();
        assert_eq!((f.selector, f.slide, f.measure), (None, None, None));
        let back = serde_json::to_string(&LintFinding {
            selector: None,
            ..serde_json::from_str(old).unwrap()
        })
        .unwrap();
        assert_eq!(back, old);
        let res: LintResponse =
            serde_json::from_str(r#"{"findings":[],"agentMessage":""}"#).unwrap();
        assert_eq!(res.a11y_error, None);
        assert!(!serde_json::to_string(&res).unwrap().contains("a11y"));
    }

    fn a11y(id: &str, selector: &str) -> LintFinding {
        LintFinding {
            severity: LintSeverity::P1,
            id: id.into(),
            message: format!("{id} message"),
            fix: "fix it".into(),
            selector: Some(selector.into()),
            ..LintFinding::default()
        }
    }

    #[test]
    fn a_decks_findings_carry_their_slide_and_an_element_outside_the_slides_counts_once() {
        let pages = vec![
            A11yPage {
                findings: vec![
                    a11y("html-has-lang", "html"),
                    a11y("image-alt", "img:nth-of-type(1)"),
                ],
            },
            A11yPage {
                findings: vec![
                    a11y("html-has-lang", "html"),
                    a11y("image-alt", "img:nth-of-type(2)"),
                ],
            },
        ];
        let got = a11y_findings(pages);
        let slides: Vec<_> = got.iter().map(|f| (f.id.as_str(), f.slide)).collect();
        assert_eq!(
            slides,
            [
                ("html-has-lang", Some(1)),
                ("image-alt", Some(1)),
                ("image-alt", Some(2))
            ]
        );
        // A page that is no deck names no slide.
        let one = a11y_findings(vec![A11yPage {
            findings: vec![a11y("label", "input")],
        }]);
        assert_eq!(one[0].slide, None);
    }

    /// #564: a rule that stopped says so on its last finding listed, also
    /// when a deck's slide stopped on an element an earlier slide named.
    #[test]
    fn a_rule_that_stopped_says_so_once_its_findings_are_merged() {
        let more = |id: &str, sel: &str| LintFinding {
            more: true,
            ..a11y(id, sel)
        };
        let f: LintFinding = serde_json::from_str(
            r#"{"severity":"P2","id":"target-size","message":"m","fix":"f","more":true}"#,
        )
        .unwrap();
        assert!(f.more);
        assert!(
            !serde_json::to_string(&a11y("label", "x"))
                .unwrap()
                .contains("more")
        );
        let got = a11y_findings(vec![
            A11yPage {
                findings: vec![
                    a11y("target-size", "a:nth-of-type(1)"),
                    a11y("label", "input"),
                ],
            },
            A11yPage {
                findings: vec![more("target-size", "a:nth-of-type(1)")],
            },
        ]);
        let flags: Vec<_> = got.iter().map(|f| (f.id.as_str(), f.more)).collect();
        assert_eq!(flags, [("target-size", true), ("label", false)]);
        let block = render_a11y_for_agent(&got, None);
        assert!(
            block.contains(
                "More: the check stopped at 25 `target-size` findings (slide 1); there are more."
            ),
            "{block}"
        );
        assert_eq!(block.matches("More:").count(), 1, "{block}");
    }

    /// The cap the script keeps is the one the contract and the UI name.
    #[test]
    fn the_scripts_cap_is_the_contracts() {
        let js = include_str!("../../../bridges/od-a11y.js");
        assert!(
            js.contains(&format!("var MAX_PER_RULE = {A11Y_MAX_PER_RULE};")),
            "bridges/od-a11y.js MAX_PER_RULE"
        );
    }

    #[test]
    fn the_agent_block_names_each_finding_its_element_and_slide() {
        let mut f = a11y("color-contrast", "p:nth-of-type(1)");
        f.slide = Some(3);
        let anti_slop = LintFinding {
            id: "emoji-icon".into(),
            ..LintFinding::default()
        };
        let block = render_a11y_for_agent(&[anti_slop.clone(), f], None);
        assert!(block.starts_with("<a11y-check>"), "{block}");
        assert!(block.contains("**[P1] color-contrast** (slide 3): color-contrast message"));
        assert!(block.contains("Element: `p:nth-of-type(1)`"));
        assert!(!block.contains("emoji-icon"), "{block}");
        assert_eq!(render_a11y_for_agent(&[anti_slop], None), "");
        let failed = render_a11y_for_agent(&[], Some("no Chrome"));
        assert!(failed.contains("did not run: no Chrome"), "{failed}");
        assert_eq!(join_agent_blocks("", ""), "");
        assert_eq!(join_agent_blocks("a", ""), "a");
        assert_eq!(join_agent_blocks("", "b"), "b");
        assert_eq!(join_agent_blocks("a", "b"), "a\n\nb");
    }
}
