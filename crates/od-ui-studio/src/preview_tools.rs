//! Preview tools (spec 1.2): edit mode (its panel is `manual_edit`; here the
//! text typed in the page and the styles tried on it), tweaks the artifact
//! declares, palette presets, drawn annotations sent with the next message,
//! the anti-slop lint and the deliverable check after a run. Edits are
//! written back through `POST source-edits`, which records a manual version.

use super::api;
use super::bridge;
use super::desktop;
use super::icons::{Glyph, icon};
use super::native_shell;
use super::studio::{StudioCtx, is_html_path};
use super::tasks::{Tasks, live};
use crate::element_name::{ElementEdit, ElementName, Held, Moved};
use crate::i18n::{T, t, tf};
use crate::manual_model as mm;
use crate::preview_bridge::{
    self as pb, A11yResult, BridgeMsg, Inspected, Override, Slide, Snapshot, TweakDef, TweakKind,
};
use crate::sketch_model::{History, Pen, Stroke};
use crate::strip;
use leptos::prelude::*;
use od_contracts::{
    ContentEncoding, DeliverableResponse, DeliverableValidation, ElementPlace, ErrorCode, FileKind,
    FileResponse, LintFinding, LintResponse, LintSeverity, SourceEdit, SourceEditRequest,
    SourceEditResponse, SourceElementRequest, SourceElementResponse, WriteFileRequest,
};
use od_ui_model::turns::{Turn, Turns};
use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;
use std::rc::Rc;
use std::sync::Arc;
use wasm_bindgen::JsCast;

/// What the pointer does over the preview, or which side panel is open.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tool {
    /// Edit mode (#666): a click picks an element for the panel (style,
    /// content, attributes, HTML, layers), a double-click types in a text.
    Edit,
    Draw,
    Tweaks,
    Lint,
    /// The Comments tab: the shown file's comments as a list. It stays
    /// open beside comment mode.
    Comments,
}

impl Tool {
    /// The bridge's selection mode for `tool`, with comment mode on or
    /// off. Edit mode picks the element clicked, not the section around it
    /// that carries `data-od-id` (QA-027): only an element without children
    /// can have its text edited.
    fn select_mode(tool: Option<Self>, comments: bool) -> serde_json::Value {
        let edit = tool == Some(Self::Edit);
        pb::select_mode(edit || (tool == Some(Self::Comments) && comments), edit)
    }
}

/// How long to wait for the bridge's snapshot.
const SNAPSHOT_WAIT_MS: u32 = 4000;
pub(super) const DRAW_COLORS: [&str; 3] = ["#e5484d", "#1f6feb", "#1d7f4e"];
/// Folder (in the project) for annotation images.
const ANNOTATIONS_DIR: &str = "annotations";

/// State of the preview tools, shared through [`StudioCtx`].
#[derive(Clone, Copy)]
pub struct Tools {
    pub tool: RwSignal<Option<Tool>>,
    pub inspected: RwSignal<Option<Inspected>>,
    /// Overrides not yet written to the source; replayed after a reload.
    pub overrides: RwSignal<Vec<Override>>,
    pub extracted: RwSignal<Option<String>>,
    pub tweaks: RwSignal<Vec<TweakDef>>,
    /// Tweak values set for the shown file, replayed after a reload.
    pub tweak_values: RwSignal<BTreeMap<String, String>>,
    pub palette: RwSignal<Option<String>>,
    pub lint: RwSignal<Option<Result<LintResponse, String>>>,
    /// Number of the latest lint request; older answers are dropped.
    lint_seq: StoredValue<u32>,
    /// The accessibility check of the page the frame shows (#527), run by
    /// the bridge while the Lint panel is open.
    pub a11y: RwSignal<A11y>,
    /// Number of the latest check; it is the answer's `requestId`.
    a11y_seq: StoredValue<u32>,
    /// The slide a click on a finding asked for: its report there is no
    /// reason to check again (the check covered every slide it lists), so
    /// the list and the button focused stay (#535 review).
    a11y_keep: StoredValue<Option<u32>>,
    /// Outcome of the last tool action (saved, failed…).
    pub status: RwSignal<Option<String>>,
    /// The file `status` is about, when it is about one: shown only on
    /// that file's tab (a save can finish after the tab changed).
    pub status_for: RwSignal<Option<String>>,
    /// `status` when it says that the page was saved: the Edit strip shows
    /// "Saved" for it.
    pub saved_status: RwSignal<Option<String>>,
    /// Project files (annotation images) sent with the next message.
    pub attachments: RwSignal<Vec<String>>,
    pub snapshot: RwSignal<Option<Snapshot>>,
    /// The last run's deliverable check when it failed.
    pub deliverable: RwSignal<Option<DeliverableResponse>>,
    /// Id of the main frame's current load (`raw?…&key=<id>`).
    frame_kid: StoredValue<String>,
    /// The load id whose key was asked for, so it is asked once.
    claimed_kid: StoredValue<String>,
    /// That load's edit key, once claimed: bridge messages that write the
    /// source must carry it.
    edit_key: StoredValue<Option<String>>,
    /// The tag of the source that load shows; empty until its key came. A
    /// path taken from the page names the same element in the file only
    /// while the file has this tag.
    page: StoredValue<String>,
    /// Where the elements whose text was typed in the page were when the
    /// typing began ([`Mark`]).
    marks: StoredValue<Vec<Mark>, LocalStorage>,
    /// Edit mode was on in that load: a text of it is the user's, though the
    /// mode went off before the app read the bridge's messages.
    edited: StoredValue<bool>,
    /// The load the frame showed before, while its last texts are not read
    /// yet ([`StudioCtx::page_left`]).
    left: StoredValue<Option<LeftLoad>, LocalStorage>,
    /// That load's key as the daemon answered it, for texts read once
    /// another load took over.
    claimed: StoredValue<Claimed, LocalStorage>,
    /// Text edits the bridge sent before that key came back: written once
    /// it does, so typing right after a reload is not lost. One list per
    /// load, shared with the task that asks for its key: that task writes
    /// them even if the Studio is left meanwhile.
    early_text_edits: StoredValue<EarlyEdits, LocalStorage>,
    /// The early edits of the load `typing` is in, when it is not `sure`.
    typing_early: StoredValue<EarlyEdits, LocalStorage>,
    /// Text edits the source did not take, kept to try again (QA-087).
    pub failed_text: RwSignal<Vec<FailedText>>,
    /// The text being typed in the page, as it is now.
    typing: RwSignal<Option<Typing>>,
    /// Text edits sent to the source and not answered yet.
    text_writes: RwSignal<u32>,
    /// Texts typed, styles applied, undos: they reach the source one at a
    /// time, in the order made, so each expects what the one before left.
    writes: StoredValue<Arc<Turns>>,
    /// Undos and redos sent and not answered yet ([`Self::restored`]).
    restores: StoredValue<Arc<Turns>>,
    /// A reload of the frame waits for the typing, or for its write.
    held_reload: StoredValue<bool>,
    /// When the page was last pressed in edit mode (`Date.now()`), and
    /// whether a reload already waits for the second click.
    pressed_at: StoredValue<f64>,
    click_wait: StoredValue<bool>,
    /// An Undo (`true`) or Redo pressed while a text was typed.
    step_waits: StoredValue<Option<(String, bool)>>,
    /// Who waits for the frame's load to have its edit key ([`Self::frame_ready`]).
    key_waits: StoredValue<Vec<std::task::Waker>>,
    /// Who waits for the page to say whether it follows the styles tried
    /// ([`Self::styles_answered`]).
    style_waits: StoredValue<Vec<std::task::Waker>>,
    pub manual: super::manual_edit::Manual,
}

/// Where the accessibility check of the shown page is (#527).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum A11y {
    /// Not asked for this page (the Lint panel was not open).
    #[default]
    Idle,
    /// Check number `n` was sent to the frame.
    Checking(u32),
    Done(Vec<LintFinding>),
    /// It did not run: the frame said why, or did not answer in time.
    Failed(String),
}

/// How long the frame has to answer a check. A frame without the bridge
/// (a page over the injection limit, a still frame, a reload loop stopped)
/// never does.
const A11Y_PATIENCE_MS: u32 = 10_000;

/// The state `res` brings: only the answer to the check asked last, from
/// this load's bridge (its `key`); anything else changes nothing.
fn a11y_landed(state: &A11y, res: &A11yResult, key: Option<&str>) -> Option<A11y> {
    let A11y::Checking(asked) = state else {
        return None;
    };
    if !keyed(res.key.as_deref(), key) || res.request_id != asked.to_string() {
        return None;
    }
    Some(match &res.error {
        Some(why) => A11y::Failed(why.clone()),
        None => A11y::Done(
            res.findings
                .iter()
                .filter(|f| f.is_a11y())
                .cloned()
                .collect(),
        ),
    })
}

/// Check `asked` unanswered after [`A11Y_PATIENCE_MS`]: failed, unless
/// another check or an answer came since.
fn a11y_timed_out(state: &A11y, asked: u32) -> Option<A11y> {
    matches!(state, A11y::Checking(n) if *n == asked)
        .then(|| A11y::Failed(t(T::A11yNoAnswer).to_owned()))
}

/// The time a double-click may take: a reload between its clicks would take
/// the text from under the second one.
/// (The systems' own default is 500 ms.)
const DOUBLE_CLICK_MS: f64 = 700.0;

/// A text being typed in the page. `sure`: the message carried the frame's
/// edit key. Before that key came it may be a page script's: it then only
/// holds a reload back.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Typing {
    edit: pb::TextEdit,
    sure: bool,
}

/// What the elements with an unsaved style around an edited text read
/// before the edit, and after it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Around {
    before: Vec<pb::Print>,
    after: Vec<pb::Print>,
    /// Which one of those that read the same an edited element was.
    alike: Vec<(ElementName, pb::Alike)>,
}

impl Around {
    fn of(e: &pb::TextEdit) -> Self {
        Self {
            before: e.prints_before.clone(),
            after: e.prints.clone(),
            alike: e.alike.iter().map(|a| (e.el.clone(), a.clone())).collect(),
        }
    }

    fn which(&self, el: &ElementName) -> Option<&pb::Alike> {
        let one = self.alike.iter().find(|(of, _)| of == el);
        one.map(|(_, alike)| alike)
    }
}

/// The styles tried on the elements of `prints` now go with those texts:
/// the frame and the source take them only on an element that reads so.
fn reprint(overrides: &mut [Override], prints: &[pb::Print]) {
    for p in prints {
        for o in overrides.iter_mut().filter(|o| o.el == p.el) {
            o.text.clone_from(&p.text);
        }
    }
}

/// The style `one` is tried: in place of the one tried before for its
/// property. A script may have drawn its element again since the others were
/// tried on it: they go by its selector of now, too.
fn try_style(overrides: &mut Vec<Override>, mut one: Override) {
    // Those tried before were checked at each load.
    let before = overrides.iter().find(|o| o.el == one.el);
    one.place = before.and_then(|o| o.place).or(one.place);
    let sides = strip::sides(&one.prop);
    overrides.retain(|o| {
        // All sides set at once take the place of single ones.
        !(o.el == one.el && (o.prop == one.prop || sides.contains(&o.prop.as_str())))
    });
    for o in overrides.iter_mut().filter(|o| o.el == one.el) {
        o.el = one.el.clone();
    }
    overrides.push(one);
}

/// Takes from `now`, the styles of the page shown, what is known since of
/// `tried`. Whether one of them still waits for the page. One that is not
/// there any more has its last answer: the page says no more of it.
fn take_answers(tried: &mut [Override], now: &[Override]) -> bool {
    let mut waits = false;
    for o in tried.iter_mut().filter(|o| o.asked) {
        let same = |n: &&Override| n.el == o.el && n.prop == o.prop && n.value == o.value;
        if let Some(n) = now.iter().find(same) {
            *o = n.clone();
            waits |= o.asked;
        }
    }
    waits
}

/// What was tried on an element that `edits` removed, and on what was in it,
/// went with it.
pub(super) fn drop_removed(list: &mut Vec<Override>, edits: &[ElementEdit]) {
    let gone = |el: &ElementName| {
        let mut removed = edits.iter().filter(|e| e.edit.remove);
        removed.any(|e| e.el == *el || e.el.holds(el))
    };
    list.retain(|o| !gone(&o.el));
}

/// Takes out the overrides that `sent` wrote; one set to another value
/// since stays.
pub(super) fn drop_sent(overrides: &mut Vec<Override>, sent: &[Override]) {
    overrides.retain(|o| {
        !sent
            .iter()
            .any(|s| s.el == o.el && s.prop == o.prop && s.value == o.value)
    });
}

/// A text edit that could not be written: the frame still shows what was
/// typed, so the source is not reloaded over it; Try again writes it, and
/// a next edit of the same element still expects the source's text.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FailedText {
    pub file: String,
    pub el: ElementName,
    /// The element's text in the source.
    pub before: String,
    pub text: String,
    /// Where it was when the text began to be typed: Try again writes that
    /// element, not one that took its path since.
    pub place: Option<ElementPlace>,
    /// What failed, in the user's words.
    pub message: String,
    /// The source does not have the element (#692): Try again cannot help.
    pub not_in_source: bool,
    pub around: Around,
}

/// Why a text edit was not written.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Refused {
    /// In the user's words.
    why: String,
    /// See [`FailedText::not_in_source`].
    not_in_source: bool,
}

impl FailedText {
    /// The edit that writes `text` over the source's text.
    fn edit(&self) -> ElementEdit {
        let edit = SourceEdit {
            text: Some(self.text.clone()),
            expect_text: Some(self.before.clone()),
            expect_place: self.place,
            ..SourceEdit::default()
        };
        ElementEdit::new(self.el.clone(), edit)
    }
}

/// The text the source holds for the element of `e` in `file`: after a failed
/// write the frame's own "before" is the unsaved text (QA-087). A frame
/// that shows other text was reloaded since (an agent rewrote the file):
/// its "before" is the source's again. With it, the place of an element
/// typed in again after a failed write: it is still the one from then.
fn source_text(
    failed: &[FailedText],
    file: &str,
    e: &pb::TextEdit,
) -> (String, Option<ElementPlace>) {
    failed
        .iter()
        .find(|f| f.file == file && f.el == e.el && f.text == e.before)
        .map_or_else(|| (e.before.clone(), None), |f| (f.before.clone(), f.place))
}

/// The text the source holds for `el`, which reads `shown` in the
/// frame: what the user typed there is not in the source while it is typed,
/// and after a write that failed. `shown` is the start of the text, its
/// white space made one.
fn source_print(
    failed: &[FailedText],
    typing: Option<&pb::TextEdit>,
    file: &str,
    el: &ElementName,
    shown: &str,
) -> String {
    let typed = typing.filter(|e| e.doc.as_deref() == Some(file) && e.el == *el);
    if let Some(e) = typed {
        return source_text(failed, file, e).0;
    }
    let reads = |text: &str| {
        let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
        text == shown || (shown.chars().count() >= LONG_PRINT && text.starts_with(shown))
    };
    failed
        .iter()
        .find(|f| f.file == file && f.el == *el && reads(&f.text))
        .map_or_else(|| shown.to_owned(), |f| f.before.clone())
}

/// A text this long may be cut in what the bridge sends (160 UTF-16 units,
/// which are 80 characters or more).
const LONG_PRINT: usize = 79;

/// The text writes before these `edits` are done: those typed over a text
/// that was then not written expect what the source has.
fn expect_source(failed: &[FailedText], file: &str, edits: &mut [ElementEdit]) {
    for ElementEdit { el, edit } in edits.iter_mut().filter(|e| e.edit.text.is_some()) {
        let typed_over = failed
            .iter()
            .find(|f| f.file == file && f.el == *el && Some(&f.text) == edit.expect_text.as_ref());
        if let Some(f) = typed_over {
            edit.expect_text = Some(f.before.clone());
            edit.expect_place = edit.expect_place.or(f.place);
        }
    }
}

/// Where the source the frame shows has an element.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Found {
    /// Not read, or the file is not that source any more: nothing is known.
    #[default]
    Unknown,
    At(ElementPlace),
    /// That source does not have it (#692), or not its text (#705).
    NotInSource,
}

impl Found {
    fn place(self) -> Option<ElementPlace> {
        match self {
            Self::At(place) => Some(place),
            Self::Unknown | Self::NotInSource => None,
        }
    }
}

/// What the source says of an element, once read.
type MarkedPlace = Rc<Cell<Found>>;

/// The daemon's refusal of a write to an element known to be missing from
/// the source: not sent, as another element may have its path by then.
fn refused_unsent() -> api::HttpError {
    api::HttpError {
        status: 409,
        code: Some(ErrorCode::ElementNotInSource),
        message: String::new(),
        request_id: None,
        params: BTreeMap::new(),
    }
}

/// The element a text is typed in: where it was in the source when the
/// typing began. The page stays as it is while a text is typed, so its path
/// may name another element by the time the text is written.
struct Mark {
    file: String,
    el: ElementName,
    place: MarkedPlace,
}

/// How many marks are kept: a text typed is written soon after.
const MARKS: usize = 16;

/// Asks for the element `el` of `file` in the source `page`. A read
/// always says what the page shows, its `tag` and `text`: without them the
/// daemon cannot tell an element that a script made again (#704).
pub(super) fn place_request(
    page: &str,
    file: &str,
    el: &ElementName,
    tag: &str,
    text: &str,
) -> SourceElementRequest {
    SourceElementRequest {
        file: file.to_owned(),
        selector: el.to_send(),
        expect_tag: (!tag.is_empty()).then(|| tag.to_owned()),
        expect_text: Some(text.to_owned()),
        page: Some(page.to_owned()),
        place_only: true,
    }
}

/// Where the element that `edit` types in, whose text in the source is
/// `text`, is in that source, if it is still `page` (the one the frame
/// shows).
async fn read_place(base: &str, page: &str, file: &str, edit: &pb::TextEdit, text: &str) -> Found {
    let req = place_request(page, file, &edit.el, &edit.tag, text);
    let path = format!("{base}/source-element");
    match api::post::<_, SourceElementResponse>(&path, &req).await {
        // A script changes its text: there is none to write over.
        Ok(el) if el.text_by_script => Found::NotInSource,
        Ok(el) => el.place.map_or(Found::Unknown, Found::At),
        Err(e) if super::manual_edit::not_in_source(&e) => Found::NotInSource,
        Err(_) => Found::Unknown,
    }
}

/// What the source says of the elements with a style tried, before the
/// styles go on a page that loaded again.
#[derive(Debug, Default)]
struct Placed {
    /// Where the elements still there are now.
    at: BTreeMap<ElementName, ElementPlace>,
    /// Another element is at the path: its styles go.
    gone: Vec<ElementName>,
    /// The page is older than the file: not shown until the next load.
    wait: Vec<ElementName>,
}

/// Compares where the elements of `overrides` are now with where they were
/// when the styles were tried.
async fn place_overrides(base: &str, page: &str, file: &str, overrides: &[Override]) -> Placed {
    let by_path = overrides.iter().filter(|o| !o.el.anchored());
    read_places(base, page, file, by_path).await
}

async fn read_places<'a>(
    base: &str,
    page: &str,
    file: &str,
    overrides: impl Iterator<Item = &'a Override>,
) -> Placed {
    let mut out = Placed::default();
    let mut seen: Vec<&ElementName> = Vec::new();
    for o in overrides {
        if seen.contains(&&o.el) {
            continue;
        }
        seen.push(&o.el);
        let req = place_request(page, file, &o.el, &o.tag, &o.text);
        let path = format!("{base}/source-element");
        match api::post::<_, SourceElementResponse>(&path, &req).await {
            Ok(el) => out.land(o, el.place),
            // Also one that a script made again, once the source has another
            // like it (#704).
            Err(e) if super::manual_edit::not_in_source(&e) => out.gone.push(o.el.clone()),
            // The file is newer than the page and reads otherwise there.
            Err(_) => out.land(o, None),
        }
    }
    out
}

impl Placed {
    /// `now` is where the source has the element at the path of `o`.
    fn land(&mut self, o: &Override, now: Option<ElementPlace>) {
        // No text tells one that a script changes: its own source does.
        let own = !o.scripted || o.place.map(|was| was.own) == now.map(|now| now.own);
        let same = own && ElementPlace::same_element(o.place.as_ref(), now.as_ref());
        match now {
            Some(now) if same => {
                self.at.insert(o.el.clone(), now);
            }
            Some(_) => self.gone.push(o.el.clone()),
            None if !same => self.wait.push(o.el.clone()),
            None => {}
        }
    }

    /// Takes the styles whose element went out of `overrides`, and gives
    /// the others their place now. How many went.
    fn settle(&self, overrides: &mut Vec<Override>) -> usize {
        let before = overrides.len();
        overrides.retain(|o| !self.gone.contains(&o.el));
        for o in overrides.iter_mut() {
            if let Some(place) = self.at.get(&o.el) {
                o.place = Some(o.place.map_or(*place, |was| was.then(*place)));
            }
        }
        before - overrides.len()
    }
}

/// Keeps `edits` of `file` that `refused` says failed, in place of what
/// failed before on the same elements.
fn keep_failed(
    failed: &mut Vec<FailedText>,
    file: &str,
    edits: &[ElementEdit],
    around: &Around,
    refused: &Refused,
) {
    for ElementEdit { el, edit: e } in edits {
        let Some(text) = &e.text else { continue };
        failed.retain(|f| !(f.file == file && f.el == *el));
        failed.push(FailedText {
            file: file.to_owned(),
            el: el.clone(),
            before: e.expect_text.clone().unwrap_or_default(),
            text: text.clone(),
            place: e.expect_place,
            message: refused.why.clone(),
            not_in_source: refused.not_in_source,
            around: around.clone(),
        });
    }
}

/// The failed edits of `file` that Try again writes, in one request: not
/// those the source has no element for, which would be refused again, and
/// the others with them.
fn retried(failed: &[FailedText], file: &str) -> (Vec<ElementEdit>, Around) {
    let mut around = Around::default();
    let edits = failed
        .iter()
        .filter(|f| f.file == file && !f.not_in_source)
        .map(|f| {
            around.before.extend(f.around.before.iter().cloned());
            around.after.extend(f.around.after.iter().cloned());
            around.alike.extend(f.around.alike.iter().cloned());
            f.edit()
        })
        .collect();
    (edits, around)
}

/// Drops the failed edits of `file` that `edits` wrote.
fn drop_written(failed: &mut Vec<FailedText>, file: &str, edits: &[ElementEdit]) {
    failed.retain(|f| !(f.file == file && edits.iter().any(|e| e.el == f.el)));
}

/// Text edits written, or to write, to one file.
#[derive(Clone, Debug)]
struct TextWrite {
    file: String,
    edits: Vec<ElementEdit>,
}

/// What a write of the text edits `req` that answered `res` (the file and
/// version written, or why not) does to the tools; `active` is the file on
/// screen by then. The styles tried around the text expect the text the
/// source has: the new one, or the one before when it was not written.
fn after_text_save(
    tools: Tools,
    active: Option<&str>,
    req: &TextWrite,
    around: &Around,
    res: Result<(String, u32), Refused>,
) {
    let shown = active == Some(req.file.as_str());
    match res {
        Ok((path, version)) => {
            tools.change_overrides(&req.file, shown, |list| {
                for ElementEdit { el, edit } in &req.edits {
                    if let Some(text) = &edit.text {
                        retext_overrides(list, el, text);
                    }
                }
                reprint(list, &around.after);
            });
            tools
                .failed_text
                .update(|list| drop_written(list, &req.file, &req.edits));
            tools.saved(&path, version);
        }
        Err(refused) => {
            tools.change_overrides(&req.file, shown, |list| reprint(list, &around.before));
            // One line says it, with Try again: not also the status line.
            tools
                .failed_text
                .update(|list| keep_failed(list, &req.file, &req.edits, around, &refused));
        }
    }
}

impl Tools {
    pub fn new() -> Self {
        Self {
            tool: RwSignal::new(None),
            inspected: RwSignal::new(None),
            overrides: RwSignal::new(Vec::new()),
            extracted: RwSignal::new(None),
            tweaks: RwSignal::new(Vec::new()),
            tweak_values: RwSignal::new(BTreeMap::new()),
            palette: RwSignal::new(None),
            lint: RwSignal::new(None),
            lint_seq: StoredValue::new(0),
            a11y: RwSignal::new(A11y::default()),
            a11y_seq: StoredValue::new(0),
            a11y_keep: StoredValue::new(None),
            status: RwSignal::new(None),
            status_for: RwSignal::new(None),
            saved_status: RwSignal::new(None),
            attachments: RwSignal::new(Vec::new()),
            snapshot: RwSignal::new(None),
            deliverable: RwSignal::new(None),
            frame_kid: StoredValue::new(String::new()),
            claimed_kid: StoredValue::new(String::new()),
            edit_key: StoredValue::new(None),
            page: StoredValue::new(String::new()),
            edited: StoredValue::new(false),
            left: StoredValue::new_local(None),
            claimed: StoredValue::new_local(Claimed::default()),
            marks: StoredValue::new_local(Vec::new()),
            early_text_edits: StoredValue::new_local(EarlyEdits::default()),
            typing_early: StoredValue::new_local(EarlyEdits::default()),
            failed_text: RwSignal::new(Vec::new()),
            typing: RwSignal::new(None),
            text_writes: RwSignal::new(0),
            writes: StoredValue::new(Arc::default()),
            restores: StoredValue::new(Arc::default()),
            held_reload: StoredValue::new(false),
            pressed_at: StoredValue::new(0.0),
            click_wait: StoredValue::new(false),
            step_waits: StoredValue::new(None),
            key_waits: StoredValue::new(Vec::new()),
            style_waits: StoredValue::new(Vec::new()),
            manual: super::manual_edit::Manual::new(),
        }
    }

    /// A fresh id for the next load of the main frame; the old key goes.
    pub fn new_frame_kid(self) -> String {
        let part = || (js_sys::Math::random() * f64::from(u32::MAX)) as u32;
        let kid = format!("load-{:08x}{:08x}{:08x}", part(), part(), part());
        self.frame_kid.set_value(kid.clone());
        self.manual.preview.end();
        self.left.set_value(self.take_load());
        self.claimed.set_value(Claimed::default());
        self.edit_key.set_value(None);
        self.page.set_value(String::new());
        self.early_text_edits.set_value(EarlyEdits::default());
        kid
    }

    /// The load shown, if a text could be typed in it. Once: its last texts
    /// are read one time.
    fn take_load(self) -> Option<LeftLoad> {
        self.edited
            .try_update_value(std::mem::take)?
            .then(|| LeftLoad {
                claimed: self.claimed.get_value(),
                page: self.page.get_value(),
                early: self.early_text_edits.get_value(),
            })
    }

    /// Whether the text messages of the load shown are the user's: edit mode
    /// is on, or was. The press that turns it off can be handled before the
    /// messages the bridge sent earlier (Chromium runs a press first).
    fn edits_here(self) -> bool {
        self.tool.get_untracked() == Some(Tool::Edit) || self.edited.get_value()
    }

    /// Resolves once the frame's load has its edit key: a message sent while
    /// it loads is lost. A page that does not load holds nothing for long.
    pub(super) async fn frame_ready(self) {
        let mut limit = gloo_timers::future::TimeoutFuture::new(1500);
        std::future::poll_fn(|cx| {
            // `None`: the Studio is gone.
            let loading = self.edit_key.try_with_value(Option::is_none) == Some(true);
            if !loading || std::pin::Pin::new(&mut limit).poll(cx).is_ready() {
                return std::task::Poll::Ready(());
            }
            self.key_waits
                .try_update_value(|w| w.push(cx.waker().clone()));
            std::task::Poll::Pending
        })
        .await;
    }

    /// The page answered for the styles `answers` names: whether it keeps its
    /// own value of each.
    fn answered(self, answers: impl Fn(&Override) -> Option<bool>) {
        let mut now = self.overrides.get_untracked();
        for o in &mut now {
            if let Some(unfollowed) = answers(o) {
                o.asked = false;
                o.unfollowed = unfollowed;
            }
        }
        strip::pair_backgrounds(&mut now);
        if self.overrides.with_untracked(|was| *was != now) {
            self.overrides.set(now);
        }
        self.wake_styles();
    }

    /// The styles tried, or what is known of them, are others now: for
    /// [`StudioCtx::styles_answered`].
    fn wake_styles(self) {
        for waker in self
            .style_waits
            .try_update_value(std::mem::take)
            .unwrap_or_default()
        {
            waker.wake();
        }
    }

    /// The id of the load the main frame shows.
    pub(super) fn frame_id(self) -> String {
        self.frame_kid.try_get_value().unwrap_or_default()
    }

    /// The tag of the source the frame shows ([`Self::page`]).
    pub(super) fn page_tag(self) -> String {
        self.page.get_value()
    }

    /// The app wrote the page the frame shows: the frame shows what the
    /// write left. Not when another write came between.
    /// Nor when elements went or were replaced: the frame shows them until
    /// it loads again, and its paths name others in the file.
    pub(super) fn page_written(self, r: &SourceEditResponse, edits: &[ElementEdit]) {
        let same_paths = edits
            .iter()
            .all(|e| !e.edit.remove && e.edit.outer_html.is_none());
        if same_paths && !r.tag.is_empty() && self.page.with_value(|page| *page == r.tag_before) {
            self.page.set_value(r.tag.clone());
        }
    }

    /// The tag of the source the frame shows, once its key came; none with
    /// the Studio gone.
    pub(super) fn shown_page(self) -> Option<String> {
        self.page.try_get_value().filter(|page| !page.is_empty())
    }

    /// The source says where `el` is: the styles tried on it before
    /// that was known go there.
    pub(super) fn place_styles(
        self,
        el: &ElementName,
        place: Option<ElementPlace>,
        scripted: bool,
    ) {
        let waits = |o: &Override| o.el == *el && o.place.is_none();
        if place.is_some() && self.overrides.with_untracked(|l| l.iter().any(waits)) {
            self.overrides.update(|l| {
                l.iter_mut().filter(|o| waits(o)).for_each(|o| {
                    o.place = place;
                    o.scripted = scripted;
                });
            });
        }
    }

    /// Where `el` of `file` was when a text began to be typed in it.
    fn marked(self, file: &str, el: &ElementName) -> Option<MarkedPlace> {
        self.marks.with_value(|marks| {
            marks
                .iter()
                .find(|m| m.file == file && m.el == *el)
                .map(|m| Rc::clone(&m.place))
        })
    }

    /// The file whose text is being typed was renamed or moved.
    pub(super) fn typing_moved(self, to: impl Fn(&str) -> Option<String>) {
        let next = self
            .typing
            .with_untracked(|t| t.as_ref()?.edit.doc.as_deref().and_then(&to));
        if next.is_some() {
            self.typing.update(|t| {
                if let Some(t) = t {
                    t.edit.doc = next;
                }
            });
            self.marks.update_value(|marks| {
                for m in marks {
                    if let Some(file) = to(&m.file) {
                        m.file = file;
                    }
                }
            });
        }
    }

    /// The text the source has for `el` of `file`, which the frame
    /// shows as `shown` ([`source_print`]). `None`: the Studio is gone.
    pub(super) fn source_print(self, file: &str, el: &ElementName, shown: &str) -> Option<String> {
        self.failed_text.try_with_untracked(|failed| {
            self.typing.try_with_untracked(|typing| {
                let typing = typing.as_ref().map(|t| &t.edit);
                source_print(failed, typing, file, el, shown)
            })
        })?
    }

    /// A place behind the writes of the source asked for before.
    pub(super) fn write_turn(self) -> Turn {
        self.writes.with_value(Turns::take)
    }

    /// The queue of [`Self::write_turn`], to take a turn of after an `await`.
    pub(super) fn writes(self) -> Arc<Turns> {
        self.writes.get_value()
    }

    /// An undo or a redo goes to the daemon: keep this until its answer has
    /// moved the places held.
    pub(super) fn restoring(self) -> Option<Turn> {
        self.restores.try_with_value(Turns::take)
    }

    /// Waits for the undo or redo on its way. The page may load again
    /// before the answer that says where the styles tried are now. Take no
    /// [`Self::restoring`] before waiting for the frame: this holds its key.
    /// A page of another file than the one written has nothing to wait for.
    async fn restored(self, file: &str) {
        if !self.manual.writes(file) {
            return;
        }
        if let Some(turn) = self.restoring() {
            turn.ready().await;
        }
    }

    /// A text is being typed in the page, or on its way to the source:
    /// something to undo soon. Tracks both.
    pub(super) fn text_pending(self) -> bool {
        self.typing.with(Option::is_some) || self.text_writes.get() > 0
    }

    /// A text is being typed in the page. Tracks it.
    pub(super) fn typing_now(self) -> bool {
        self.typing.with(Option::is_some)
    }

    /// The file a text is being typed in, once it changed. Tracks it.
    pub(super) fn typing_file(self) -> Option<String> {
        self.typing.with(|t| {
            let e = &t.as_ref().filter(|t| t.sure)?.edit;
            e.doc.clone().filter(|_| e.text != e.before)
        })
    }

    /// The page was pressed in edit mode: a second click may follow.
    pub(super) fn pressed(self) {
        self.pressed_at.set_value(js_sys::Date::now());
    }

    /// Changes the styles tried and not written of `file`, on screen
    /// (`shown`) or not.
    pub(super) fn change_overrides(
        self,
        file: &str,
        shown: bool,
        change: impl FnOnce(&mut Vec<Override>),
    ) {
        if shown {
            self.overrides.update(change);
        } else {
            self.manual.change_styles(file, change);
        }
    }

    /// `now` is shown instead of `last`: its tweaks and lint start over.
    /// What is tied to its own file stays for when it shows again: "Saved
    /// to" (`status_for`), a text edit not written, with its text (QA-087),
    /// a change in the edit panel not applied, and the styles tried.
    pub fn forget_document(self, last: Option<&str>, now: Option<&str>) {
        // The last file's lint, if it answers now, is not this one's.
        self.lint_seq.update_value(|n| *n = n.wrapping_add(1));
        self.inspected.set(None);
        if let Some(last) = last {
            self.manual
                .keep_styles(last, self.overrides.get_untracked());
        }
        self.overrides
            .set(now.map_or_else(Vec::new, |f| self.manual.take_styles(f)));
        self.extracted.set(None);
        self.tweaks.set(Vec::new());
        self.tweak_values.set(BTreeMap::new());
        self.lint.set(None);
        // So is its accessibility check.
        self.a11y_seq.update_value(|n| *n = n.wrapping_add(1));
        self.a11y.set(A11y::default());
        self.manual.forget(last, now);
        // The page left answers no more.
        self.wake_styles();
    }

    /// Adds `text` to the status line shown (a warning that goes with
    /// "Saved to …"). Safe after an `await`, like [`Self::note`].
    pub fn add_to_status(self, text: &str) {
        let _ = self.status.try_update(|s| {
            if let Some(s) = s {
                s.push(' ');
                s.push_str(text);
            }
        });
    }

    /// A status line for whatever file is shown.
    /// Safe after an `await`: the Studio may be gone by then.
    pub fn note(self, text: String) {
        let _ = self.status.try_set(Some(text));
        let _ = self.status_for.try_set(None);
    }

    /// "Saved to `path` as v`version`", tied to that file's tab.
    /// Safe after an `await`, like [`Self::note`].
    pub fn saved(self, path: &str, version: u32) {
        let text = tf(T::SavedVersion, &[path, &version.to_string()]);
        let _ = self.saved_status.try_set(Some(text.clone()));
        let _ = self.status.try_set(Some(text));
        let _ = self.status_for.try_set(Some(path.to_owned()));
    }
}

/// `rgb(r, g, b)` / `rgba(…)` as `#rrggbb` for a color input.
pub fn rgb_to_hex(css: &str) -> Option<String> {
    let inner = css
        .trim()
        .strip_prefix("rgba(")
        .or_else(|| css.trim().strip_prefix("rgb("))?
        .strip_suffix(')')?;
    let parts: Vec<u8> = inner
        .split([',', ' ', '/'])
        .filter(|p| !p.is_empty())
        .take(3)
        .map(|p| {
            p.parse::<f64>()
                .ok()
                .map(|v| v.clamp(0.0, 255.0).round() as u8)
        })
        .collect::<Option<_>>()?;
    (parts.len() == 3).then(|| format!("#{:02x}{:02x}{:02x}", parts[0], parts[1], parts[2]))
}

/// Whether a computed color draws nothing: `transparent`, or an `rgba(…)`
/// whose alpha is 0. Such a color has no hex, so the swatch shows a checker.
pub fn is_transparent(css: &str) -> bool {
    let css = css.trim();
    if css.eq_ignore_ascii_case("transparent") {
        return true;
    }
    let Some(inner) = css
        .strip_prefix("rgba(")
        .or_else(|| css.strip_prefix("rgb("))
        .and_then(|c| c.strip_suffix(')'))
    else {
        return false;
    };
    inner
        .split([',', ' ', '/'])
        .filter(|p| !p.is_empty())
        .nth(3)
        .and_then(|a| a.trim_end_matches('%').parse::<f64>().ok())
        .is_some_and(|a| a == 0.0)
}

/// `color` for a color input, as hex, and whether it is transparent.
pub(super) fn swatch_of(color: &str) -> (String, bool) {
    let clear = is_transparent(color);
    let hex = if color.starts_with('#') {
        color.to_owned()
    } else {
        rgb_to_hex(color)
            .filter(|_| !clear)
            .unwrap_or_else(|| "#ffffff".to_owned())
    };
    (hex, clear)
}

/// Longest element text the bridge sends as a print (`plainText`).
const PRINT_CHARS: usize = 160;

/// Groups overrides into one style edit per element, which the source
/// takes only if its element has the tag and text the preview showed (the
/// tag alone for an element anchored by its `data-od-id`, the tag and its own
/// source for one whose text a script changes).
pub fn style_edits(overrides: &[Override]) -> Vec<ElementEdit> {
    let mut by_element: BTreeMap<&ElementName, (&Override, BTreeMap<String, Option<String>>)> =
        BTreeMap::new();
    for o in overrides {
        by_element
            .entry(&o.el)
            .or_insert_with(|| (o, BTreeMap::new()))
            .1
            .insert(o.prop.clone(), Some(o.value.clone()));
    }
    by_element
        .into_iter()
        .map(|(el, (first, style))| {
            let edit = SourceEdit {
                style,
                expect_tag: (!first.tag.is_empty()).then(|| first.tag.clone()),
                expect_text: (!first.tag.is_empty() && !el.anchored() && !first.scripted)
                    .then(|| first.text.clone()),
                expect_place: first.place,
                ..SourceEdit::default()
            };
            ElementEdit::new(el.clone(), edit)
        })
        .collect()
}

/// After a text edit was saved: the overrides of that element now expect
/// its new text (as the bridge prints it), or the next style save fails.
fn retext_overrides(overrides: &mut [Override], el: &ElementName, text: &str) {
    let print: String = text
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .take(PRINT_CHARS)
        .collect();
    for o in overrides.iter_mut().filter(|o| o.el == *el) {
        o.text.clone_from(&print);
    }
}

/// The app wrote the page: the elements of `overrides` are where `moves`
/// says, and read as it says.
pub(super) fn follow_styles(moves: &[Moved], overrides: &mut [Override]) {
    for o in overrides {
        let Some(reads) =
            mm::follow_place(moves, &mut o.el, &mut o.place).and_then(|m| m.to.as_ref())
        else {
            continue;
        };
        o.tag.clone_from(&reads.tag);
        // The page's own text there is not the source's.
        if !o.scripted {
            o.text.clone_from(&reads.text);
        }
    }
}

/// The text of `el` goes from `was` to `text` by an Undo or a Redo:
/// the styles tried on it, and on what holds it, go with the text it then
/// has. A text cut short by the bridge is left to the bridge to say.
pub(super) fn stepped_overrides(
    overrides: &mut [Override],
    el: &ElementName,
    was: &str,
    text: &str,
) {
    retext_overrides(overrides, el, text);
    let (was, text) = (mm::one_line(was), mm::one_line(text));
    for o in overrides.iter_mut().filter(|o| o.el.holds(el)) {
        if !was.is_empty()
            && o.text.chars().count() < PRINT_CHARS
            && o.text.matches(&was).count() == 1
        {
            o.text = o.text.replacen(&was, &text, 1);
        }
    }
}

/// Removes the overrides the frame reported it could not replay; returns
/// how many went.
fn drop_skipped(overrides: &mut Vec<Override>, skipped: &[pb::Skipped]) -> usize {
    let before = overrides.len();
    overrides.retain(|o| !skipped.iter().any(|s| s.el == o.el && s.prop == o.prop));
    before - overrides.len()
}

/// Whether the browser takes `value` for the property `prop`.
pub(super) fn css_takes(prop: &str, value: &str) -> bool {
    use wasm_bindgen::{JsCast, JsValue};
    let supports = || {
        let css = js_sys::Reflect::get(&js_sys::global(), &JsValue::from_str("CSS")).ok()?;
        let supports: js_sys::Function = js_sys::Reflect::get(&css, &JsValue::from_str("supports"))
            .ok()?
            .dyn_into()
            .ok()?;
        supports
            .call2(&css, &prop.into(), &value.into())
            .ok()?
            .as_bool()
    };
    supports().unwrap_or(true)
}

/// Whether a bridge message carries the frame's edit key. The artifact's
/// own scripts share the bridge's window but never see the key.
fn keyed(msg_key: Option<&str>, key: Option<&str>) -> bool {
    key.is_some() && msg_key == key
}

/// The same element, by the same selector, read the same way: only the frame's key may differ
/// (each load has its own). A reload re-inspects the picked element; taking
/// an unchanged answer as new rebuilt the Style tab's inputs and lost what
/// was being typed (the preview e2e's `manual-apply-style` flake).
fn same_inspected(a: &Inspected, b: &Inspected) -> bool {
    // Drawn again by a script, it takes styles by its new selector.
    let cards = || a.cards.iter().zip(&b.cards);
    !a.el.renamed(&b.el)
        && !cards().any(|(a, b)| a.el.renamed(&b.el))
        && Inspected {
            key: None,
            rest: false,
            calm: false,
            ..a.clone()
        } == Inspected {
            key: None,
            rest: false,
            calm: false,
            ..b.clone()
        }
}

/// A text edit the host should write: from the bridge (keyed), only from a
/// load edit mode is or was on in (`edits`: turning the mode off ends a text
/// being typed), and for the file the bridge was told about.
fn accepted_text_edit(
    e: &pb::TextEdit,
    edits: bool,
    active: Option<&str>,
    key: Option<&str>,
) -> bool {
    keyed(e.key.as_deref(), key) && edits && active.is_some() && e.doc.as_deref() == active
}

/// Text edits typed into a load of the frame before its edit key came.
type EarlyEdits = Rc<RefCell<Vec<pb::TextEdit>>>;

/// How long the app listens for the last texts of a page that went. They
/// were sent before it went, so they only wait for the app to read them.
const LATE_TEXT_MS: u32 = 100;

/// The key of a load, once the daemon answered.
type Claimed = Rc<RefCell<Option<EditKeyResponse>>>;

/// A load of the frame that went, for the texts typed in it.
#[derive(Clone)]
struct LeftLoad {
    claimed: Claimed,
    /// The tag of the source it showed; empty before its key came.
    page: String,
    /// Its texts to write once its key comes.
    early: EarlyEdits,
}

/// The texts to write of a page that went: what its bridge sent (`msgs`, in
/// order) after the text `known` to be typed. Only those with `key`; while
/// it is not known, those of each key, to be checked once it is.
fn late_texts(
    known: Option<&pb::TextEdit>,
    msgs: &[BridgeMsg],
    key: Option<&str>,
) -> Vec<pb::TextEdit> {
    let said = |m: &BridgeMsg| match m {
        BridgeMsg::TextEdit(e) => e.key.clone(),
        BridgeMsg::TextTyping { edit, .. } => edit.key.clone(),
        _ => None,
    };
    let mut keys: Vec<String> = Vec::new();
    let known_key = known.and_then(|e| e.key.clone());
    for k in known_key.into_iter().chain(msgs.iter().filter_map(said)) {
        if key.is_none_or(|key| key == k) && !keys.contains(&k) {
            keys.push(k);
        }
    }
    let mut out = Vec::new();
    for key in &keys {
        let known = known.filter(|e| e.key.as_ref() == Some(key));
        // The text being typed, then those typed to the end.
        let mut open = known.cloned();
        let mut done = Vec::new();
        for msg in msgs.iter().filter(|m| said(m).as_ref() == Some(key)) {
            match msg {
                BridgeMsg::TextEdit(e) => {
                    open = None;
                    done.push(e.clone());
                }
                BridgeMsg::TextTyping { active, edit } => {
                    open = active.then(|| edit.clone());
                }
                _ => {}
            }
        }
        done.extend(open.filter(|e| e.text != e.before));
        // Renamed while it was typed: the bridge still says the old name.
        if let Some(file) = known.and_then(|e| e.doc.as_ref()) {
            for e in &mut done {
                e.doc = Some(file.clone());
            }
        }
        out.extend(done);
    }
    out
}

/// What an Undo or a Redo of an edit does to how elements read.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Stepped {
    /// This text, put in the page before the version comes back.
    Text(mm::TextStep),
    /// Anything, as elements got new HTML or went: the daemon's answer says
    /// what each one is called and how it reads ([`Moved::to`]).
    Told,
    /// Nothing: styles and attributes are no text.
    Same,
}

impl Stepped {
    /// Each field of an edit is named here: a new kind of edit does not build
    /// until it is said what its Undo does.
    fn of(ElementEdit { el, edit }: &ElementEdit) -> Self {
        let SourceEdit {
            text,
            outer_html,
            remove,
            style: _,
            attributes: _,
            selector: _,
            expect_text,
            expect_tag: _,
            expect_place: _,
            whole_picture: _,
        } = edit;
        if *remove || outer_html.is_some() {
            return Self::Told;
        }
        let Some(after) = text else {
            return Self::Same;
        };
        debug_assert!(expect_text.is_some(), "a text is sent with the one before");
        Self::Text(mm::TextStep {
            el: el.clone(),
            before: expect_text.clone().unwrap_or_default(),
            after: after.clone(),
        })
    }
}

/// The texts `edits` change, for Undo.
pub(super) fn text_steps(edits: &[ElementEdit]) -> Vec<mm::TextStep> {
    let texts = edits.iter().filter_map(|e| match Stepped::of(e) {
        Stepped::Text(step) => Some(step),
        Stepped::Told | Stepped::Same => None,
    });
    texts.collect()
}

/// A text edit sent to the source: what was around it, and the answer.
type TextWritten = (TextWrite, Around, Answer);

/// The daemon's answer to a write, and where it left the elements held.
type Answer = Result<(SourceEditResponse, Vec<Moved>), api::HttpError>;

/// A write of the text `e` typed, whose element has `before` in the source.
fn text_edit(e: &pb::TextEdit, before: String, place: Option<ElementPlace>) -> ElementEdit {
    let edit = SourceEdit {
        text: Some(e.text.clone()),
        expect_text: Some(before),
        expect_place: place,
        ..SourceEdit::default()
    };
    ElementEdit::new(e.el.clone(), edit)
}

/// Writes the text edits typed into a load before its `key` came, and
/// those typed while they are written, to the files they were typed in.
/// It reads the Studio's state only with `try_`, so it runs to its end
/// once the Studio went.
async fn write_early_text(
    base: &str,
    claimed: &EditKeyResponse,
    label: &str,
    early: &EarlyEdits,
    mark: Option<(ElementName, MarkedPlace)>,
    ctx: StudioCtx,
) -> Vec<TextWritten> {
    let failed = ctx.tools.failed_text;
    let path = format!("{base}/source-edits");
    let mut out = Vec::new();
    // The source the page typed in shows, moved on by these writes.
    let EditKeyResponse { key, page } = claimed;
    let mut page = page.clone();
    loop {
        let edits = early.take();
        if edits.is_empty() {
            return out;
        }
        for e in edits {
            let Some(file) = e.doc.clone().filter(|_| keyed(e.key.as_deref(), Some(key))) else {
                continue;
            };
            let (before, place) = failed
                .try_with_untracked(|f| source_text(f, &file, &e))
                .unwrap_or_else(|| (e.before.clone(), None));
            // Read when the typing began (`mark`). Else its place is the one
            // in the source that page shows, or not known.
            let marked = mark
                .as_ref()
                .filter(|(el, _)| *el == e.el)
                .map(|(_, place)| place.get())
                .filter(|found| *found != Found::Unknown);
            let found = match (place, marked) {
                (Some(place), _) => Found::At(place),
                (None, Some(found)) => found,
                (None, None) => read_place(base, &page, &file, &e, &before).await,
            };
            let write = TextWrite {
                file,
                edits: vec![text_edit(&e, before, found.place())],
            };
            let held = ctx.held_places(&write.file);
            let req = SourceEditRequest {
                held: held.to_send(),
                file: write.file.clone(),
                edits: ElementEdit::to_send(&write.edits),
                label: Some(label.to_owned()),
                claim: Vec::new(),
                page: Some(page.clone()),
            };
            let res = if found == Found::NotInSource {
                Err(refused_unsent())
            } else {
                let res = api::post::<_, SourceEditResponse>(&path, &req).await;
                res.map(|r| {
                    let moved = held.moved(&r.followed);
                    (r, moved)
                })
            };
            if let Ok((r, moved)) = &res {
                if r.tag_before == page {
                    page.clone_from(&r.tag);
                }
                // The next one is sent before these are told (`text_saved`).
                ctx.follow_places(&write.file, moved);
            }
            out.push((write, Around::of(&e), res));
        }
    }
}

#[derive(Clone, serde::Deserialize)]
struct EditKeyResponse {
    key: String,
    /// The tag of the source the load shows.
    page: String,
}

/// The snapshot's image, if it is one: the URL is loaded by the host page.
fn snapshot_image(s: Snapshot) -> Option<String> {
    s.data_url.filter(|u| u.starts_with("data:image/"))
}

/// The page a run wrote in place of its entry file: the first HTML file it
/// wrote when the entry was left untouched or none was found.
fn other_page(d: &DeliverableResponse, written: &[String]) -> Option<String> {
    if !matches!(
        d.validation,
        DeliverableValidation::EntryNotTouched | DeliverableValidation::EntryMissing
    ) {
        return None;
    }
    written
        .iter()
        .find(|f| is_html_path(f) && Some(f.as_str()) != d.entry_file.as_deref())
        .cloned()
}

/// The page a run delivered as its entry when no tab shows it yet: the
/// daemon moved the entry to the page the run wrote (`cafe-v2.html`) as the
/// run ended, maybe before this check, so the verdict is valid and
/// [`other_page`] has nothing to open. An entry already in a tab (another
/// page of a prototype being looked at) does not take the view.
fn new_entry(d: &DeliverableResponse, written: &[String], tabs: &[String]) -> Option<String> {
    let entry = d.entry_file.as_deref()?;
    let fresh = is_html_path(entry)
        && written.iter().any(|f| f == entry)
        && !tabs.iter().any(|t| t == entry);
    (d.valid && fresh).then(|| entry.to_owned())
}

/// The video a run delivered as its entry: a Motion film rendered by
/// `od media generate` opens when the turn ends, in place of its source.
fn delivered_video(d: &DeliverableResponse, written: &[String]) -> Option<String> {
    let entry = d.entry_file.as_deref()?;
    (d.valid && d.artifact_kind == Some(FileKind::Video) && written.iter().any(|f| f == entry))
        .then(|| entry.to_owned())
}

/// The verdict to warn about: none for a valid run, and none for "no entry
/// file" while the preview `shows` a file (there is something to look at).
fn deliverable_warning(d: DeliverableResponse, shows: bool) -> Option<DeliverableResponse> {
    let nothing_shown = d.validation != DeliverableValidation::EntryMissing || !shows;
    (!d.valid && nothing_shown).then_some(d)
}

fn deliverable_message(d: &DeliverableResponse) -> Option<String> {
    let entry = d.entry_file.clone().unwrap_or_default();
    Some(match d.validation {
        DeliverableValidation::Valid | DeliverableValidation::NotSucceeded => return None,
        DeliverableValidation::NoArtifact => t(T::DeliverableNoArtifact).to_owned(),
        DeliverableValidation::ProjectMissing => t(T::DeliverableProjectMissing).to_owned(),
        DeliverableValidation::EntryMissing => t(T::DeliverableEntryMissing).to_owned(),
        DeliverableValidation::EntryNotTouched => tf(T::DeliverableNotTouched, &[&entry]),
        DeliverableValidation::EntryUnreadable => tf(T::DeliverableUnreadable, &[&entry]),
        DeliverableValidation::TypeMismatch => tf(T::DeliverableTypeMismatch, &[&entry]),
    })
}

fn palette_label(id: &str) -> &'static str {
    match id {
        "coral" => t(T::PaletteCoral),
        "electric" => t(T::PaletteElectric),
        "acid-forest" => t(T::PaletteAcidForest),
        "risograph" => t(T::PaletteRisograph),
        _ => t(T::PaletteMonoNoir),
    }
}

impl StudioCtx {
    /// Turns a tool on (`Some`) or off. Tools and comment mode exclude
    /// each other; the bridge's selection and edit modes follow.
    pub fn set_tool(self, tool: Option<Tool>) {
        if tool.is_some_and(|t| t != Tool::Comments) && self.comment_mode.get_untracked() {
            self.set_comment_mode(false);
        }
        let was = self.tools.tool.get_untracked();
        self.tools.tool.set(tool);
        if was == Some(Tool::Edit) && tool != Some(Tool::Edit) {
            self.manual_deselect();
        }
        bridge::post_main(&Tool::select_mode(tool, self.comment_mode.get_untracked()));
        let doc = self.active_untracked();
        bridge::post_main(&pb::edit_mode(tool == Some(Tool::Edit), doc.as_deref()));
        // After the mode: the bridge reads the paths it asks for as edit
        // mode names elements.
        if tool == Some(Tool::Edit) {
            self.tools.edited.set_value(true);
            self.enter_edit();
        }
    }

    /// Leaves any tool for comment mode (which owns selection then).
    pub fn leave_tool(self) {
        let tool = self.tools.tool.get_untracked();
        if tool.is_some_and(|t| t != Tool::Comments) {
            if tool == Some(Tool::Edit) {
                self.manual_deselect();
            }
            self.tools.tool.set(None);
            bridge::post_main(&pb::edit_mode(false, None));
        }
    }

    pub fn toggle_tool(self, tool: Tool) {
        let on = self.tools.tool.get_untracked() == Some(tool);
        self.set_tool((!on).then_some(tool));
        if !on && tool == Tool::Lint {
            self.check_a11y();
        }
    }

    /// Asks the frame's bridge for the accessibility check of the page as
    /// it renders now (#527); an answer to an older check is dropped. Only
    /// while the Lint panel is open: a reload, the frame's key and a slide
    /// change ask again.
    pub fn check_a11y(self) {
        let tools = self.tools;
        if tools.tool.get_untracked() != Some(Tool::Lint) {
            return;
        }
        tools.a11y_keep.set_value(None);
        tools.a11y_seq.update_value(|n| *n = n.wrapping_add(1));
        let asked = tools.a11y_seq.get_value();
        tools.a11y.set(A11y::Checking(asked));
        bridge::post_main(&pb::a11y_check(&asked.to_string()));
        self.tasks.spawn_then(
            gloo_timers::future::TimeoutFuture::new(A11Y_PATIENCE_MS),
            move |()| {
                if let Some(next) = tools.a11y.with_untracked(|s| a11y_timed_out(s, asked)) {
                    tools.a11y.set(next);
                }
            },
        );
    }

    /// Whether the deck now on slide `active` (on `was` before) checks
    /// again: not when it came where a finding clicked asked to go.
    pub fn a11y_after_slide(self, was: Option<u32>, active: u32) -> bool {
        let keep = self.tools.a11y_keep.get_value();
        if keep == Some(active) {
            self.tools.a11y_keep.set_value(None);
        }
        a11y_rechecks(was, active, keep)
    }

    /// A new document in the frame: put modes, overrides, palette and
    /// tweaks back, and re-read the inspected element.
    pub fn tools_ready(self) {
        let tools = self.tools;
        if let Some(t @ Tool::Edit) = tools.tool.get_untracked() {
            let doc = self.active_untracked();
            tools.edited.set_value(true);
            bridge::post_main(&Tool::select_mode(Some(t), false));
            bridge::post_main(&pb::edit_mode(true, doc.as_deref()));
        }
        if let Some(p) = tools.palette.get_untracked() {
            bridge::post_main(&pb::palette(Some(&p)));
        }
        let kid = tools.frame_kid.get_value();
        // The edit panel's layers and element answer only with the key.
        let manual = move || {
            if tools.tool.get_untracked() == Some(Tool::Edit) {
                self.manual_ready();
            }
        };
        if kid.is_empty() || tools.claimed_kid.get_value() == kid {
            // Its styles go on once it is told where their elements are.
            if tools.edit_key.with_value(Option::is_some) {
                let (base, page) = (self.base(), tools.page_tag());
                let file = self.active_untracked().unwrap_or_default();
                self.tasks.spawn_then(
                    async move {
                        tools.restored(&file).await;
                        let list = tools.overrides.try_get_untracked().unwrap_or_default();
                        place_overrides(&base, &page, &file, &list).await
                    },
                    move |placed| {
                        if tools.frame_id() == kid {
                            self.replay_overrides(&placed);
                        }
                    },
                );
            }
            if let Some(i) = tools.inspected.get_untracked() {
                bridge::post_main(&pb::inspect(&i.el));
            }
            manual();
            self.check_a11y();
            return;
        }
        // Take this load's edit key, then re-read the inspected element
        // (its answer counts only with the key).
        tools.claimed_kid.set_value(kid.clone());
        let early = tools.early_text_edits.get_value();
        let answer = tools.claimed.get_value();
        let writes = tools.writes.get_value();
        let base = self.base();
        // Typed on the slide shown (a load's early edits are its own).
        let label = crate::manual_model::version_label(
            &[SourceEdit {
                text: Some(String::new()),
                ..SourceEdit::default()
            }],
            t(T::VersionText),
            self.shown_slide_untracked(),
        );
        let file = self.active_untracked().unwrap_or_default();
        // Text typed before the key came is the user's work: written even
        // if the Studio is left meanwhile.
        let work = async move {
            let url = format!("{base}/edit-keys/{}", api::seg(&kid));
            let claimed = api::post::<_, EditKeyResponse>(&url, &serde_json::json!({}))
                .await
                .ok();
            answer.borrow_mut().clone_from(&claimed);
            // A newer load took over: this one's key is void, but what was
            // typed in it is written. With the Studio gone (`None`), none did.
            let current = || tools.frame_kid.try_get_value().is_none_or(|k| k == kid);
            let mut saved = Vec::new();
            let mut turn = None;
            if let Some(claimed) = &claimed {
                // Only with a text to write: a slow write of the page left
                // does not keep this one's panel waiting for its key.
                if !early.borrow().is_empty() {
                    let mine = writes.take();
                    mine.ready().await;
                    turn = Some(mine);
                }
                saved = write_early_text(&base, claimed, &label, &early, None, self).await;
            }
            // Typed while the ones before were written, or, with no key,
            // edits that cannot be told whose they are: the reload they hold
            // comes.
            let mut rest = early.take();
            let key = claimed.as_ref().map(|c| c.key.as_str());
            rest.retain(|e| key.is_some() && keyed(e.key.as_deref(), key));
            let mut page = claimed.as_ref().map(|c| c.page.clone()).unwrap_or_default();
            for (_, _, res) in &saved {
                if let Ok((r, _)) = res
                    && r.tag_before == page
                {
                    page.clone_from(&r.tag);
                }
            }
            let tried = || {
                let list = tools.overrides.try_get_untracked()?;
                (current() && !list.is_empty()).then_some(list)
            };
            if tried().is_some() {
                tools.restored(&file).await;
            }
            let overrides = tried();
            let placed = match overrides {
                Some(list) => place_overrides(&base, &page, &file, &list).await,
                None => Placed::default(),
            };
            let mine = current();
            let claimed = claimed.map(|c| EditKeyResponse { page, ..c });
            (
                claimed.filter(|_| mine),
                mine.then_some(placed),
                saved,
                rest,
                turn,
            )
        };
        self.tasks
            .spawn_then(work, move |(claimed, placed, saved, rest, turn)| {
                for (req, around, res) in saved {
                    self.text_saved(&req, &around, res);
                }
                for e in rest {
                    if let Some(file) = e.doc.clone() {
                        self.put_text(file, &e);
                    }
                }
                // First: the page says how they read once a text changes.
                if let Some(placed) = &placed {
                    self.replay_overrides(placed);
                }
                if let Some(EditKeyResponse { key, page }) = claimed {
                    // The text being typed: the bridge's, or a page script's.
                    if tools.typing.with_untracked(Option::is_some) {
                        tools.typing.update(|t| {
                            t.take_if(|t| !keyed(t.edit.key.as_deref(), Some(&key)));
                            if let Some(t) = t {
                                t.sure = true;
                            }
                        });
                    }
                    tools.edit_key.set_value(Some(key));
                    tools.page.set_value(page);
                    let began = tools.typing.with_untracked(|t| {
                        let e = &t.as_ref()?.edit;
                        Some((e.doc.clone()?, e.clone()))
                    });
                    if let Some((file, edit)) = began {
                        self.mark_typing(file, edit);
                    }
                    let waits = tools.key_waits.try_update_value(std::mem::take);
                    waits.into_iter().flatten().for_each(std::task::Waker::wake);
                    for e in tools.early_text_edits.with_value(|l| l.take()) {
                        self.write_text_edit(&e);
                    }
                }
                drop(turn);
                self.release_reload();
                if let Some(i) = tools.inspected.get_untracked() {
                    bridge::post_main(&pb::inspect(&i.el));
                }
                manual();
                // Its answer counts only with the key.
                self.check_a11y();
            });
    }

    /// Puts the styles tried back on the page that loaded: those whose
    /// element is still the one they were tried on.
    fn replay_overrides(self, placed: &Placed) {
        let tools = self.tools;
        if tools.overrides.with_untracked(Vec::is_empty) {
            return;
        }
        let mut dropped = 0;
        tools.overrides.update(|list| dropped = placed.settle(list));
        if dropped > 0 {
            tools
                .status
                .set(Some(tf(T::OverridesDropped, &[&dropped.to_string()])));
        }
        // The page of now may follow other styles than the one before.
        tools.overrides.update(|list| {
            for o in list.iter_mut().filter(|o| !placed.wait.contains(&o.el)) {
                o.asked = true;
            }
        });
        let mut list = tools.overrides.get_untracked();
        list.retain(|o| !placed.wait.contains(&o.el));
        if !list.is_empty() {
            bridge::post_main(&pb::inspect_replay(&list));
        }
    }

    /// Waits until the page of `file` said of each of `tried`, which a press
    /// is to write, whether it follows it (`Override::asked`), and takes in
    /// what is known of them by then. A page that does not answer, or that is
    /// not shown any more, holds nothing for long.
    pub(super) async fn styles_answered(self, file: &str, tried: &mut [Override]) {
        let tools = self.tools;
        let mut limit = gloo_timers::future::TimeoutFuture::new(3000);
        std::future::poll_fn(|cx| {
            // `None`: the Studio is gone.
            let waits = self.shows(file)
                && tools
                    .overrides
                    .try_with_untracked(|now| take_answers(tried, now))
                    == Some(true);
            if !waits || std::pin::Pin::new(&mut limit).poll(cx).is_ready() {
                return std::task::Poll::Ready(());
            }
            tools
                .style_waits
                .try_update_value(|w| w.push(cx.waker().clone()));
            std::task::Poll::Pending
        })
        .await;
    }

    /// Before a write or a restore of `file` that may give elements other
    /// names: only a style whose place is known goes with its element, and
    /// that of one tried just now may not be read yet.
    pub(super) async fn place_all_styles(self, file: &str) {
        let tools = self.tools;
        let Some(page) = tools.shown_page().filter(|_| self.shows(file)) else {
            return;
        };
        let mut list = tools.overrides.get_untracked();
        list.retain(|o| o.place.is_none());
        if list.is_empty() {
            return;
        }
        let placed = read_places(&self.base(), &page, file, list.iter()).await;
        if self.shows(file) {
            tools.overrides.update(|list| {
                for o in list.iter_mut().filter(|o| o.place.is_none()) {
                    o.place = placed.at.get(&o.el).copied();
                }
            });
        }
    }

    /// The elements of `file` that changes not written are kept for, with
    /// their places: a write says where it leaves them. None once the
    /// Studio is gone.
    pub(super) fn held_places(self, file: &str) -> Held {
        let tools = self.tools;
        if tools.page.try_get_value().is_none() {
            return Held::default();
        }
        let shown = self.active_untracked().as_deref() == Some(file);
        let mut held = tools.manual.held(file, shown);
        if shown {
            tools.overrides.with_untracked(|list| {
                held.extend(list.iter().map(|o| (o.el.clone(), o.place)));
            });
        }
        tools.failed_text.with_untracked(|list| {
            let here = list.iter().filter(|f| f.file == file);
            held.extend(here.map(|f| (f.el.clone(), f.place)));
        });
        tools.marks.with_value(|marks| {
            let here = marks.iter().filter(|m| m.file == file);
            held.extend(here.map(|m| (m.el.clone(), m.place.get().place())));
        });
        Held::of(held)
    }

    /// A write of the app left the elements held in `file` where `moves`
    /// says. Two writes in a row, one before and one after an element, are
    /// then no reason to take it for another one.
    pub(super) fn follow_places(self, file: &str, moves: &[Moved]) {
        let tools = self.tools;
        if tools.page.try_get_value().is_none() {
            return;
        }
        let shown = self.active_untracked().as_deref() == Some(file);
        // Also with none: HTML just saved waits for this one ([`DraftBook`]).
        tools.manual.follow(file, shown, moves);
        if moves.is_empty() {
            return;
        }
        if shown && tools.overrides.with_untracked(|l| !l.is_empty()) {
            tools.overrides.update(|list| follow_styles(moves, list));
        }
        if tools
            .failed_text
            .with_untracked(|l| l.iter().any(|f| f.file == file))
        {
            tools.failed_text.update(|list| {
                for f in list.iter_mut().filter(|f| f.file == file) {
                    mm::follow_place(moves, &mut f.el, &mut f.place);
                }
            });
        }
        tools.marks.with_value(|marks| {
            for m in marks.iter().filter(|m| m.file == file) {
                let mut place = m.place.get().place();
                if place.is_none() {
                    continue;
                }
                // The text comes by the name of the page it is typed in. With
                // another name since, it is refused, and kept.
                let mut el = m.el.clone();
                let mut to = place;
                mm::follow_place(moves, &mut el, &mut to);
                if el == m.el {
                    place = to;
                }
                m.place.set(place.map_or(Found::Unknown, Found::At));
            }
        });
    }

    /// A text begins to be typed (`edit`): where its element is in the source
    /// now, read in the order of the writes, so the ones before are done
    /// and the write of this text finds it.
    fn mark_typing(self, file: String, edit: pb::TextEdit) {
        let tools = self.tools;
        // The panel read it at the first click of the double one, if it had
        // the time; a write of the file since then changes nothing to that.
        let known = tools.manual.place_of(&edit.el);
        let place: MarkedPlace = Rc::new(Cell::new(known.map_or(Found::Unknown, Found::At)));
        tools.marks.update_value(|marks| {
            marks.retain(|m| !(m.file == file && m.el == edit.el));
            if marks.len() == MARKS {
                marks.remove(0);
            }
            marks.push(Mark {
                file: file.clone(),
                el: edit.el.clone(),
                place: Rc::clone(&place),
            });
        });
        let base = self.base();
        let turn = tools.write_turn();
        let work = async move {
            turn.ready().await;
            // `None`: the Studio is gone.
            // After a write that failed, the page's text is the one typed then.
            if let Some(page) = tools.page.try_get_value()
                && let Some((text, _)) = tools
                    .failed_text
                    .try_with_untracked(|f| source_text(f, &file, &edit))
                && let read = read_place(&base, &page, &file, &edit, &text).await
                && read != Found::Unknown
            {
                place.set(read);
            }
            drop(turn);
        };
        // The write of the text needs it, also once the Studio is left.
        self.tasks.spawn_then(work, |()| {});
    }

    /// Handles the tool messages of the main frame; `false` for others.
    pub fn on_tool_msg(self, msg: &BridgeMsg) -> bool {
        let tools = self.tools;
        match msg {
            BridgeMsg::InspectResult(i) => {
                if keyed(i.key.as_deref(), tools.edit_key.get_value().as_deref()) {
                    if i.calm {
                        tools.manual.colors_at_rest(i);
                    }
                    let unchanged = tools
                        .inspected
                        .with_untracked(|was| was.as_ref().is_some_and(|w| same_inspected(w, i)));
                    if !unchanged {
                        tools.inspected.set(Some((**i).clone()));
                    }
                    tools.answered(|o| {
                        let seen = i.seen(&o.el)?;
                        let same = seen.overrides.get(&o.prop) == Some(&o.value);
                        same.then(|| seen.kept.contains(&o.prop))
                    });
                    if tools.tool.get_untracked() == Some(Tool::Edit) && !i.rest {
                        self.manual_inspected(i);
                    }
                }
            }
            BridgeMsg::PageColors(c) => {
                if keyed(c.key.as_deref(), tools.edit_key.get_value().as_deref()) {
                    let shown = tools.inspected.get_untracked();
                    tools.manual.colors_read(c, shown.as_ref());
                }
            }
            BridgeMsg::PageSizes(s) => {
                if keyed(s.key.as_deref(), tools.edit_key.get_value().as_deref()) {
                    let shown = tools.inspected.get_untracked();
                    tools.manual.sizes_read(s, shown.as_ref());
                }
            }
            BridgeMsg::Place(p) => {
                if keyed(p.key.as_deref(), tools.edit_key.get_value().as_deref()) {
                    tools.manual.clear.told(p);
                }
            }
            BridgeMsg::SpaceDrag(d) => {
                if keyed(d.key.as_deref(), tools.edit_key.get_value().as_deref()) {
                    self.space_dragged(d);
                }
            }
            BridgeMsg::A11yResult(res) => {
                let key = tools.edit_key.get_value();
                if let Some(next) = tools
                    .a11y
                    .with_untracked(|s| a11y_landed(s, res, key.as_deref()))
                {
                    tools.a11y.set(next);
                }
            }
            BridgeMsg::InspectOverrides { css, .. } => tools.extracted.set(Some(css.clone())),
            BridgeMsg::InspectReplaySkipped { items } => {
                let mut dropped = 0;
                tools
                    .overrides
                    .update(|list| dropped = drop_skipped(list, items));
                if dropped > 0 {
                    tools
                        .status
                        .set(Some(tf(T::OverridesDropped, &[&dropped.to_string()])));
                }
            }
            BridgeMsg::InspectTried { key, items } => {
                if keyed(key.as_deref(), tools.edit_key.get_value().as_deref()) {
                    tools.answered(|o| {
                        let one = items
                            .iter()
                            .find(|i| i.el == o.el && i.prop == o.prop && i.value == o.value)?;
                        Some(one.kept)
                    });
                }
            }
            BridgeMsg::TextEdit(e) => {
                if tools.edit_key.with_value(Option::is_none) {
                    // Checked now, with the key it brings: the Studio may
                    // be gone by the time the frame's key comes.
                    let active = self.active_untracked();
                    let edits = tools.edits_here();
                    if accepted_text_edit(e, edits, active.as_deref(), e.key.as_deref()) {
                        tools.overrides.update(|list| reprint(list, &e.prints));
                        tools
                            .early_text_edits
                            .with_value(|l| l.borrow_mut().push(e.clone()));
                    }
                } else {
                    self.write_text_edit(e);
                }
            }
            BridgeMsg::TextTyping { active, edit } => self.on_typing(*active, edit),
            BridgeMsg::TextPrints { key, prints } => {
                if keyed(key.as_deref(), tools.edit_key.get_value().as_deref()) {
                    tools.overrides.update(|list| reprint(list, prints));
                }
            }
            // An image, or a box of other elements: the strip has its
            // controls already.
            BridgeMsg::TextRefused => {}
            BridgeMsg::EditEsc => {
                if self.presenting.get_untracked() {
                    self.presenting.set(false);
                } else if tools.tool.get_untracked() == Some(Tool::Edit) {
                    self.edit_back(true);
                }
            }
            BridgeMsg::EditStep { up } => {
                if tools.tool.get_untracked() == Some(Tool::Edit) {
                    self.manual_step(*up, true);
                }
            }
            BridgeMsg::Tweaks { tweaks } => {
                let defs = TweakDef::parse_list(tweaks);
                // Values set before the reload apply again.
                let values = tools.tweak_values.get_untracked();
                for (id, v) in &values {
                    if defs.iter().any(|d| &d.id == id) {
                        bridge::post_main(&pb::tweak_set(id, v));
                    }
                }
                if defs.is_empty() && tools.tool.get_untracked() == Some(Tool::Tweaks) {
                    tools.tool.set(None);
                }
                tools.tweaks.set(defs);
            }
            BridgeMsg::PaletteState { .. } => {}
            BridgeMsg::Layers { key, items, fonts } => {
                if keyed(key.as_deref(), tools.edit_key.get_value().as_deref()) {
                    tools.manual.layers.set(items.clone());
                    if tools.manual.fonts.with_untracked(|was| was != fonts) {
                        tools.manual.fonts.set(fonts.clone());
                    }
                }
            }
            BridgeMsg::SnapshotResult(s) => tools.snapshot.set(Some(s.clone())),
            BridgeMsg::OpenLink { key, href } => {
                if keyed(key.as_deref(), tools.edit_key.get_value().as_deref())
                    && native_shell::opens_in_new_window(href, "_blank")
                {
                    desktop::open_link(href);
                }
            }
            _ => return false,
        }
        true
    }

    /// The text being typed in the page changed, or the typing ended. The
    /// edit itself, if any, came just before the end.
    fn on_typing(self, active: bool, edit: &pb::TextEdit) {
        let tools = self.tools;
        let key = tools.edit_key.get_value();
        let sure = keyed(edit.key.as_deref(), key.as_deref());
        if !sure && key.is_some() {
            return;
        }
        if !active {
            if tools.typing.with_untracked(Option::is_some) {
                tools.typing.set(None);
            }
            // A press on another text ended it: maybe the first of two.
            tools.pressed();
            self.release_reload();
            self.take_waiting_step();
        } else if tools.edits_here() && edit.doc.is_some() && edit.doc == self.active_untracked() {
            if !sure {
                tools
                    .typing_early
                    .set_value(tools.early_text_edits.get_value());
            }
            let began = tools.typing.with_untracked(|t| {
                t.as_ref()
                    .is_none_or(|t| t.edit.el != edit.el || t.edit.doc != edit.doc)
            });
            tools.typing.set(Some(Typing {
                edit: edit.clone(),
                sure,
            }));
            // Before the key came, the page's source is not known: once it is.
            if sure
                && began
                && let Some(file) = edit.doc.clone()
            {
                self.mark_typing(file, edit.clone());
            }
        }
    }

    /// "Done" pressed while a text is typed in the page: the typing ends, as
    /// with Enter.
    pub(super) fn end_typing(self) {
        let doc = self.active_untracked();
        bridge::post_main(&pb::edit_mode(false, doc.as_deref()));
        bridge::post_main(&pb::edit_mode(true, doc.as_deref()));
    }

    /// Undo (`undo`) or Redo pressed while a text is typed in the page: the
    /// typing ends now, as with Enter, and the step waits for its write.
    /// `false` when none is typed.
    pub(super) fn after_typing(self, file: &str, undo: bool) -> bool {
        let tools = self.tools;
        let Some(doc) = tools
            .typing
            .with_untracked(|t| t.as_ref().map(|t| t.edit.doc.clone()))
        else {
            return false;
        };
        tools.step_waits.set_value(Some((file.to_owned(), undo)));
        bridge::post_main(&pb::edit_mode(false, doc.as_deref()));
        bridge::post_main(&pb::edit_mode(true, doc.as_deref()));
        // A page that does not answer: written from what it said last.
        self.tasks
            .spawn_then(gloo_timers::future::TimeoutFuture::new(1000), move |()| {
                if tools.step_waits.with_value(Option::is_some) {
                    self.rescue_typing();
                    self.take_waiting_step();
                }
            });
        true
    }

    /// The Undo or Redo that waited for the typing to end.
    fn take_waiting_step(self) {
        if let Some((file, undo)) = self
            .tools
            .step_waits
            .try_update_value(Option::take)
            .flatten()
        {
            self.tools.manual.busy.set(false);
            self.history_of(file, undo);
        }
    }

    /// Whether the frame must stay as it is for now; the reload asked for
    /// then comes later. While a text is typed in it or on its way to the
    /// source: a reload would take the text away, and a refused one is
    /// tried again from there. And between the clicks of a double one.
    pub(super) fn holds_reload(self) -> bool {
        let tools = self.tools;
        if self.text_unsaved() {
            tools.held_reload.set_value(true);
            return true;
        }
        let left = tools.pressed_at.get_value() + DOUBLE_CLICK_MS - js_sys::Date::now();
        if tools.tool.get_untracked() != Some(Tool::Edit) || left <= 0.0 {
            return false;
        }
        if !tools.click_wait.get_value() {
            tools.click_wait.set_value(true);
            #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)] // ≤ 700
            let wait = left.min(DOUBLE_CLICK_MS) as u32 + 1;
            self.tasks
                .spawn_then(gloo_timers::future::TimeoutFuture::new(wait), move |()| {
                    tools.click_wait.set_value(false);
                    self.reload_preview();
                });
        }
        true
    }

    /// A text is typed in the page and the source does not have it yet.
    fn text_unsaved(self) -> bool {
        let tools = self.tools;
        tools.typing.with_untracked(Option::is_some)
            || tools.text_writes.get_untracked() > 0
            || !tools.early_text_edits.with_value(|l| l.borrow().is_empty())
    }

    /// The reload that waited, once nothing holds it.
    fn release_reload(self) {
        let tools = self.tools;
        if !self.text_unsaved() && tools.held_reload.get_value() {
            tools.held_reload.set_value(false);
            self.reload_preview();
        }
    }

    /// The page went while a text was typed in it, and everything it sent is
    /// read (it loaded itself again), or it does not answer: the text is
    /// written from what the bridge said last.
    pub(super) fn rescue_typing(self) {
        let tools = self.tools;
        if tools.typing.with_untracked(Option::is_none) {
            return;
        }
        let typing = tools.typing.try_update(Option::take).flatten();
        tools.held_reload.set_value(false);
        if let Some(Typing { edit, sure }) = typing
            && edit.text != edit.before
            && let Some(file) = edit.doc.clone()
        {
            if sure {
                self.put_text(file, &edit);
            } else {
                // Its load's key is on its way, and tells whose text it is.
                tools.typing_early.with_value(|l| l.borrow_mut().push(edit));
            }
        }
        self.take_waiting_step();
    }

    /// The frame's page went for good (another file, a reload, the Studio
    /// left): the text typed in it is written, once. The app may have yet to
    /// read what the bridge sent before, so it reads that first: messages
    /// already sent still come, from a window that is no frame of the app
    /// any more. The load's key says whose they are.
    pub(super) fn page_left(self) {
        let tools = self.tools;
        let left = tools.left.try_update_value(Option::take).flatten();
        let Some(load) = left.or_else(|| tools.take_load()) else {
            self.rescue_typing();
            return;
        };
        let known = tools
            .typing
            .try_update(Option::take)
            .flatten()
            .map(|t| t.edit);
        if known.is_some() {
            tools.held_reload.set_value(false);
        }
        // Where it was when the typing began.
        let mark = known.as_ref().and_then(|e| {
            let place = tools.marked(e.doc.as_deref()?, &e.el)?;
            Some((e.el.clone(), place))
        });
        let msgs = Rc::new(RefCell::new(Vec::new()));
        let heard = Rc::clone(&msgs);
        let listener = window_event_listener(leptos::ev::message, move |ev| {
            if let Some(msg @ (BridgeMsg::TextEdit(_) | BridgeMsg::TextTyping { .. })) =
                bridge::decode_any(&ev)
            {
                heard.borrow_mut().push(msg);
            }
        });
        let label = crate::manual_model::version_label(
            &[SourceEdit {
                text: Some(String::new()),
                ..SourceEdit::default()
            }],
            t(T::VersionText),
            self.shown_slide_untracked(),
        );
        // Taken now: an Undo pressed since comes after it.
        let turn = tools.write_turn();
        let base = self.base();
        // The user's work: written even if the Studio is left meanwhile.
        let work = async move {
            gloo_timers::future::TimeoutFuture::new(LATE_TEXT_MS).await;
            listener.remove();
            let claimed = load.claimed.borrow().clone();
            let key = claimed.as_ref().map(|c| c.key.as_str());
            let texts = late_texts(known.as_ref(), &msgs.take(), key);
            let Some(mut claimed) = claimed else {
                // Its key is on its way: the task that asked for it writes
                // them (`tools_ready`).
                load.early.borrow_mut().extend(texts);
                return (Vec::new(), turn);
            };
            if !load.page.is_empty() {
                claimed.page = load.page;
            }
            let texts = Rc::new(RefCell::new(texts));
            turn.ready().await;
            let saved = write_early_text(&base, &claimed, &label, &texts, mark, self).await;
            (saved, turn)
        };
        self.tasks.spawn_then(work, move |(saved, turn)| {
            for (req, around, res) in saved {
                self.text_saved(&req, &around, res);
            }
            drop(turn);
        });
        self.take_waiting_step();
    }

    /// Reads the style of `el` from the page.
    pub fn inspect(self, el: &ElementName) {
        self.tools.extracted.set(None);
        bridge::post_main(&pb::inspect(el));
    }

    /// Tries `styles`, each a property and its value, in one step: on the
    /// element picked and on the cards that change with it. All of them, or
    /// none (`false`): one is no value of its property.
    pub(super) fn set_overrides(self, styles: &[(ElementName, &'static str, String)]) -> bool {
        let Some(shown) = self.tools.inspected.get_untracked() else {
            return false;
        };
        let m = self.tools.manual;
        let several = styles.iter().any(|(el, ..)| *el != shown.el);
        let together = if several { m.cards.press() } else { 0 };
        let mut tried = Vec::new();
        for (el, prop, value) in styles {
            // The controls keep the name they were drawn with; a script may
            // have drawn the element again since.
            let Some(seen) = shown.seen(el) else {
                return false;
            };
            if !css_takes(prop, strip::plain_value(value)) {
                return false;
            }
            let el = seen.el;
            let (place, scripted) = if *el == shown.el {
                let place = m.place_of(el);
                (place, place.is_some() && m.scripted(el))
            } else {
                let known = m.cards.known(el);
                (
                    known.as_ref().map(|k| k.place),
                    known.is_some_and(|k| k.scripted),
                )
            };
            tried.push(Override {
                el: el.clone(),
                prop: (*prop).to_owned(),
                value: value.clone(),
                tag: seen.tag.to_owned(),
                scripted,
                text: seen.text.to_owned(),
                place,
                unfollowed: false,
                asked: true,
                together,
            });
        }
        match &tried[..] {
            [] => return true,
            [one] if one.el == shown.el => {
                bridge::post_main(&pb::inspect_set(&one.el, &one.prop, &one.value));
            }
            all => {
                let items: Vec<_> = all
                    .iter()
                    .map(|o| (o.el.clone(), o.prop.as_str(), o.value.clone()))
                    .collect();
                bridge::post_main(&pb::inspect_set_many(&shown.el, &items));
            }
        }
        self.tools.overrides.update(|list| {
            for one in tried {
                try_style(list, one);
            }
        });
        true
    }

    /// The styles that the page does not follow go with their element, once
    /// `next` is picked: they are no change, and nothing says so any more.
    pub(super) fn drop_unfollowed(self, next: Option<&ElementName>) {
        let gone = |o: &Override| o.unfollowed && Some(&o.el) != next;
        let left: Vec<_> = self.tools.overrides.with_untracked(|l| {
            let gone = l.iter().filter(|o| gone(o));
            gone.map(|o| (o.el.clone(), o.prop.clone())).collect()
        });
        self.reset_overrides(&left);
    }

    pub(super) fn reset_override(self, el: &ElementName, prop: &str) {
        self.reset_overrides(&[(el.clone(), prop.to_owned())]);
    }

    /// Takes the styles tried `gone` back, in one step. The page answers for
    /// the element inspected, also when they are of others: an answer for
    /// another one would take the controls away.
    pub(super) fn reset_overrides(self, gone: &[(ElementName, String)]) {
        if gone.is_empty() {
            return;
        }
        self.post_resets(gone);
        self.tools.overrides.update(|list| {
            list.retain(|o| !gone.iter().any(|(el, prop)| o.el == *el && o.prop == *prop));
        });
    }

    /// The page alone puts `gone` back.
    pub(super) fn post_resets(self, gone: &[(ElementName, String)]) {
        let shown = self.tools.inspected.get_untracked();
        let now = |el: &ElementName| {
            let seen = shown.as_ref().and_then(|i| i.seen(el));
            seen.map_or_else(|| el.clone(), |s| s.el.clone())
        };
        let items: Vec<_> = gone
            .iter()
            .map(|(el, prop)| (now(el), prop.as_str()))
            .collect();
        let Some(lead) = shown
            .as_ref()
            .map(|i| &i.el)
            .or(items.first().map(|i| &i.0))
        else {
            return;
        };
        bridge::post_main(&match &items[..] {
            [(el, prop)] if el == lead => pb::inspect_reset(el, prop),
            items => pb::inspect_reset_many(lead, items),
        });
    }

    pub(super) fn reset_all_overrides(self) {
        bridge::post_main(&pb::inspect_reset_all());
        self.tools.overrides.set(Vec::new());
        self.tools.extracted.set(None);
        if let Some(i) = self.tools.inspected.get_untracked() {
            self.inspect(&i.el);
        }
    }

    /// Writes a text edit from the bridge to the source, if it is one the
    /// host should write ([`accepted_text_edit`]).
    fn write_text_edit(self, e: &pb::TextEdit) {
        let Some(active) = self.active_untracked() else {
            return;
        };
        let tools = self.tools;
        if accepted_text_edit(
            e,
            tools.edits_here(),
            Some(&active),
            tools.edit_key.get_value().as_deref(),
        ) {
            self.put_text(active, e);
        }
    }

    /// Writes the text `e` typed to `file`.
    fn put_text(self, file: String, e: &pb::TextEdit) {
        let shown = self.active_untracked().as_deref() == Some(file.as_str());
        let (before, place) = self
            .tools
            .failed_text
            .with_untracked(|f| source_text(f, &file, e));
        let mark = place
            .is_none()
            .then(|| self.tools.marked(&file, &e.el))
            .flatten();
        self.tools
            .change_overrides(&file, shown, |list| reprint(list, &e.prints));
        // The panel shows this element, or keeps a change typed for it.
        self.tools
            .manual
            .retext(&file, shown, &e.el, &before, &e.text);
        self.save_text(file, vec![text_edit(e, before, place)], mark, Around::of(e));
    }

    /// Writes the shown file's text edits that failed again (Try again,
    /// QA-087): those of [`retried`].
    pub fn retry_text_edits(self) {
        let Some(file) = self.active_untracked() else {
            return;
        };
        let (edits, around) = self
            .tools
            .failed_text
            .with_untracked(|list| retried(list, &file));
        if !edits.is_empty() {
            self.save_text(file, edits, None, around);
        }
    }

    /// Drops the shown file's text edits that Try again would write: the
    /// frame shows the source again.
    pub fn discard_text_edits(self) {
        let file = self.active_untracked();
        self.tools
            .failed_text
            .update(|list| list.retain(|f| f.not_in_source || Some(&f.file) != file.as_ref()));
        self.reload_preview();
    }

    /// Drops the failed text of `el` alone, one the source has no
    /// element for: the frame shows its page again.
    fn discard_text_of(self, file: &str, el: &ElementName) {
        self.tools
            .failed_text
            .update(|list| list.retain(|f| !(f.file == file && f.el == *el)));
        self.reload_preview();
    }

    /// Writes the text `edits` into `file` as a manual version. A refused
    /// one stays in the frame, kept to try again: a reload would throw away
    /// what was typed (QA-087). `mark`: where the element was when the text
    /// began, known by the time of the write.
    fn save_text(
        self,
        file: String,
        edits: Vec<ElementEdit>,
        mark: Option<MarkedPlace>,
        around: Around,
    ) {
        let label = crate::manual_model::version_label(
            &ElementEdit::to_send(&edits),
            t(T::VersionText),
            self.shown_slide_untracked(),
        );
        let mut write = TextWrite { file, edits };
        let path = format!("{}/source-edits", self.base());
        let writes = self.tools.text_writes;
        writes.update(|n| *n += 1);
        let turn = self.tools.write_turn();
        let failed = self.tools.failed_text;
        // The write lands even if the Studio is left meanwhile; the tools
        // show it only while the Studio is there.
        let work = async move {
            turn.ready().await;
            // `None`: the Studio is gone, and what failed with it.
            failed.try_with_untracked(|f| expect_source(f, &write.file, &mut write.edits));
            let found = mark.map(|mark| mark.get()).unwrap_or_default();
            if let Some(place) = found.place() {
                for e in &mut write.edits {
                    e.edit.expect_place = Some(place);
                }
            }
            if found == Found::NotInSource {
                return (write, Err(refused_unsent()), turn);
            }
            let held = self.held_places(&write.file);
            let req = SourceEditRequest {
                file: write.file.clone(),
                edits: ElementEdit::to_send(&write.edits),
                label: Some(label),
                claim: Vec::new(),
                held: held.to_send(),
                page: self.tools.shown_page(),
            };
            let res = api::post::<_, SourceEditResponse>(&path, &req).await;
            let res = res.map(|r| {
                let moved = held.moved(&r.followed);
                (r, moved)
            });
            (write, res, turn)
        };
        self.tasks.spawn_then(work, move |(write, res, turn)| {
            writes.update(|n| *n = n.saturating_sub(1));
            self.text_saved(&write, &around, res);
            // The next one sees what this one left.
            drop(turn);
        });
    }

    /// Shows how a write of text edits went; the edit panel can undo it.
    fn text_saved(self, req: &TextWrite, around: &Around, res: Answer) {
        let active = self.active_untracked();
        let shown = active.as_deref() == Some(req.file.as_str());
        let m = self.tools.manual;
        match &res {
            Ok((r, moved)) => {
                self.tools.page_written(r, &req.edits);
                self.follow_places(&req.file, moved);
                // Read while this write was on its way: its place then was
                // not known.
                if shown
                    && let Some(sel) = m.selected.get_untracked()
                    && m.place_of(&sel).is_none()
                {
                    bridge::post_main(&pb::inspect(&sel));
                }
                // Not told yet when typed early, or when tried again.
                for e in text_steps(&req.edits) {
                    m.retext(&req.file, shown, &e.el, &e.before, &e.after);
                }
                if shown {
                    m.record(t(T::VersionText), r, &req.edits, moved.clone());
                }
            }
            // The source keeps the text before.
            Err(_) => {
                for e in text_steps(&req.edits) {
                    m.retext(&req.file, shown, &e.el, &e.after, &e.before);
                }
            }
        }
        let ok = res.is_ok();
        let res = res
            .map(|(r, _)| (r.file.path, r.version.version))
            .map_err(|e| {
                let not_in_source = super::manual_edit::not_in_source(&e);
                let why = if not_in_source {
                    t(T::NotByHandText).to_owned()
                } else {
                    self.failed_to(T::SaveFailed, &e)
                };
                Refused { why, not_in_source }
            });
        after_text_save(self.tools, active.as_deref(), req, around, res);
        if ok {
            self.release_reload();
        } else if shown {
            // The frame keeps what was typed; Try again and Discard load it
            // again.
            self.tools.held_reload.set_value(false);
        }
    }

    fn set_tweak(self, id: &str, value: String) {
        bridge::post_main(&pb::tweak_set(id, &value));
        self.tools
            .tweak_values
            .update(|v| _ = v.insert(id.to_owned(), value));
    }

    fn reset_tweaks(self) {
        let defs = self.tools.tweaks.get_untracked();
        for d in &defs {
            bridge::post_main(&pb::tweak_set(&d.id, &d.initial()));
        }
        self.tools.tweak_values.set(BTreeMap::new());
    }

    pub fn set_palette(self, id: Option<String>) {
        bridge::post_main(&pb::palette(id.as_deref()));
        self.tools.palette.set(id);
    }

    /// Re-lints the shown HTML file.
    pub fn refresh_lint(self, path: String) {
        let tools = self.tools;
        tools.lint_seq.update_value(|n| *n = n.wrapping_add(1));
        let seq = tools.lint_seq.get_value();
        self.tasks.spawn(async move {
            let url = format!("{}/lint/{}", self.base(), api::file_path(&path));
            // A project deleted elsewhere says so (QA-079).
            let res = api::get::<LintResponse>(&url).await.map_err(|e| {
                let gone = self.failed(&e);
                if e.project_missing() {
                    tf(T::LintFailed, &[&gone])
                } else {
                    lint_failure(&e)
                }
            });
            // A reload may start a new lint before this one answers, and
            // leaving the Studio disposes the tools (`try_`: no panic).
            if tools.lint_seq.try_get_value() == Some(seq) {
                let _ = tools.lint.try_set(Some(res));
            }
        });
    }

    /// After a successful run: warn when it did not deliver its entry
    /// (not after a turn that only wrote a skill). A
    /// run that wrote another page instead (a deck next to `index.html`)
    /// delivered that page: it opens, with no warning. `written`: the
    /// files the run wrote, project-relative.
    pub fn check_deliverable(self, run_id: String, written: Vec<String>) {
        let tools = self.tools;
        // A "Save as skill" turn writes its skill, not the design.
        if crate::toolbox::wrote_only_a_skill(&written) {
            tools.deliverable.set(None);
            return;
        }
        self.tasks.spawn(async move {
            let url = format!("/api/runs/{}/deliverable", api::seg(&run_id));
            if let Ok(d) = api::get::<DeliverableResponse>(&url).await {
                let tabs = self.tabs.with_untracked(|t| t.open.clone());
                let page = other_page(&d, &written).or_else(|| new_entry(&d, &written, &tabs));
                if let Some(page) = page {
                    let _ = tools.deliverable.try_set(None);
                    // A tab, not the pane: a phone stays on the chat.
                    self.show_tab(&page);
                    return;
                }
                if let Some(video) = delivered_video(&d, &written) {
                    self.show_tab(&video);
                }
                // What the preview shows once the film above opened.
                let shows = self.active_untracked().is_some();
                let _ = tools.deliverable.try_set(deliverable_warning(d, shows));
            }
        });
    }
}

/// Why a lint could not run, for its badge and panel: the daemon's reason
/// with no status and no "daemon" (QA-083). A body that is not the
/// daemon's JSON (a proxy's HTML page) or an internal failure's words give
/// the user nothing to read: it says to try again.
fn lint_failure(e: &api::HttpError) -> String {
    if e.internal() || (e.status != 0 && e.code.is_none()) {
        api::try_again_text(t(T::LintFailed))
    } else {
        tf(T::LintFailed, &[&e.message])
    }
}

/// The tools that act on the page, grouped by job (designer audit 30/11:
/// 20 controls in one row): Comment, Edit and Draw, in the preview head (HTML files only). The rest
/// waits behind [`ToolMore`]. [`ToolHints`] shows the open tool's hint
/// and status under the head. Shortcuts call the tools, not the buttons.
#[component]
pub fn ToolBar(ctx: StudioCtx) -> impl IntoView {
    let tools = ctx.tools;
    view! {
        <div class="tool-bar" data-testid="tool-bar" role="toolbar" aria-label=t(T::Annotate)>
            <button
                class="icon-btn"
                class:active=move || ctx.comment_mode.get()
                data-testid="comment-mode"
                aria-label=t(T::CommentMode)
                data-tip=t(T::CommentMode)
                aria-pressed=move || ctx.comment_mode.get().to_string()
                on:click=move |_| ctx.set_comment_mode(!ctx.comment_mode.get_untracked())
            >
                {icon(Glyph::Comment)}
            </button>
            // One button, no menu (#666): on, a click picks an element and a
            // double-click types in a text.
            <button
                class="btn ghost small tool-edit"
                class:active=move || tools.tool.get() == Some(Tool::Edit)
                data-testid="edit-mode"
                // The name is the shown word, also when narrow hides it.
                aria-label=t(T::Edit)
                data-tip=t(T::Edit)
                aria-pressed=move || (tools.tool.get() == Some(Tool::Edit)).to_string()
                on:click=move |_| ctx.toggle_tool(Tool::Edit)
            >
                {icon(Glyph::ManualEdit)}
                <span class="btn-label">{t(T::Edit)}</span>
            </button>
            <button
                class="icon-btn"
                class:active=move || tools.tool.get() == Some(Tool::Draw)
                data-testid="draw-mode"
                aria-label=t(T::ToolDraw)
                data-tip=t(T::ToolDraw)
                aria-pressed=move || (tools.tool.get() == Some(Tool::Draw)).to_string()
                on:click=move |_| ctx.toggle_tool(Tool::Draw)
            >
                {icon(Glyph::Sketch)}
            </button>
        </div>
    }
}

/// `⋯` at the end of the preview bar: All comments, Lint, Reload, Tweaks,
/// the palette pick and the screenshot. A dot on it tells of lint findings or
/// unread comments, which their own buttons showed before. It owns the
/// screenshot's tasks and busy state, so a capture outlives the panel.
#[component]
pub fn ToolMore(ctx: StudioCtx) -> impl IntoView {
    let tools = ctx.tools;
    let open = RwSignal::new(false);
    let busy = RwSignal::new(false);
    let tasks = Tasks::here();
    let close = Callback::new(move |()| open.set(false));
    let findings = move || {
        tools.lint.with(|l| {
            l.as_ref()
                .and_then(|r| r.as_ref().ok())
                .map_or(0, |r| r.findings.len())
        })
    };
    let unread = move || {
        let file = ctx.active().unwrap_or_default();
        ctx.comments
            .with(|l| ctx.comment_feed.with(|f| f.has_unread(l, &file)))
    };
    // What the dot stands for, in the button's name.
    let label = move || {
        let mut parts = vec![t(T::MoreActions).to_owned()];
        match findings() {
            0 => {}
            n => parts.push(tf(T::LintBadge, &[&n.to_string()])),
        }
        if unread() {
            parts.push(t(T::CommentsNew).to_owned());
        }
        parts.join(" · ")
    };
    let lint_item = move || {
        // A lint that could not run keeps its item, which opens the
        // panel's error and retry (QA-083); it has no count.
        let (label, count, p0) = tools.lint.with(|l| match l {
            Some(Ok(r)) => {
                let n = r.findings.len();
                let label = if n == 0 {
                    t(T::LintClean).to_owned()
                } else {
                    tf(T::LintBadge, &[&n.to_string()])
                };
                let p0 = r.findings.iter().any(|f| f.severity == LintSeverity::P0);
                Some((label, Some(n), p0))
            }
            Some(Err(why)) => Some((why.clone(), None, true)),
            None => None,
        })?;
        Some(view! {
            <button
                class="menu-item lint-badge"
                class:p0=p0
                class:active=move || tools.tool.get() == Some(Tool::Lint)
                data-testid="lint-badge"
                data-count=count.map(|n| n.to_string())
                data-failed=count.is_none().then_some("true")
                aria-pressed=move || (tools.tool.get() == Some(Tool::Lint)).to_string()
                on:click=move |_| {
                    open.set(false);
                    ctx.toggle_tool(Tool::Lint);
                }
            >
                {icon(if count == Some(0) { Glyph::LintOk } else { Glyph::Warning })}
                <span class="grow">{label}</span>
            </button>
        })
    };
    view! {
        <div class="menu-wrap tool-more">
            <button
                class="icon-btn"
                class:active=move || open.get()
                data-testid="tool-more"
                aria-haspopup="true"
                aria-expanded=move || open.get().to_string()
                aria-label=label
                data-tip=t(T::MoreActions)
                data-tip-pos="left"
                disabled=move || busy.get()
                on:click=move |_| open.update(|o| *o = !*o)
            >
                {move || if busy.get() { view! { <span class="spinner"></span> }.into_any() } else { icon(Glyph::More).into_any() }}
                {move || (findings() > 0 || unread()).then(|| view! { <span class="unread-dot" data-testid="tool-more-dot"></span> })}
            </button>
            <Show when=move || open.get()>
                <super::menu_scrim::MenuScrim on_close=move || open.set(false)/>
                // Not a `menu`: the palette is a native select.
                <div class="popover tool-more-pop" role="group" data-testid="tool-more-panel" aria-label=t(T::MoreActions)
                    on:keydown=move |ev| super::focus::menu_keys(&ev, "button.menu-item, select")>
                    <super::comments_panel::CommentsToggle ctx=ctx on_pick=close/>
                    {lint_item}
                    // Was a button of its own in the preview head (#566).
                    <button class="menu-item reload-preview" data-testid="reload-preview"
                        on:click=move |_| {
                            open.set(false);
                            ctx.reload_preview();
                        }>
                        {icon(Glyph::Refresh)}{t(T::ReloadPreview)}
                    </button>
                    // A narrow pane's History (#566 review): the bar's
                    // button goes there so Export stays on the first row;
                    // app.css shows one or the other.
                    <button class="menu-item tool-history" data-testid="tool-history"
                        aria-pressed=move || ctx.history_open.get().to_string()
                        on:click=move |_| {
                            open.set(false);
                            ctx.history_open.update(|o| *o = !*o);
                        }>
                        {icon(Glyph::History)}{t(T::History)}
                    </button>
                    <Show when=move || tools.tweaks.with(|t| !t.is_empty())>
                        <button
                            class="menu-item"
                            class:active=move || tools.tool.get() == Some(Tool::Tweaks)
                            data-testid="tweaks-toggle"
                            aria-pressed=move || (tools.tool.get() == Some(Tool::Tweaks)).to_string()
                            on:click=move |_| {
                                open.set(false);
                                ctx.toggle_tool(Tool::Tweaks);
                            }
                        >
                            {icon(Glyph::Tweaks)}{t(T::ToolTweaks)}
                        </button>
                    </Show>
                    <label class="menu-item palette-pick" class:active=move || tools.palette.with(Option::is_some)>
                        {icon(Glyph::Palette)}
                        <span class="grow">{t(T::PaletteLabel)}</span>
                        // Up and Down go on to the next item (the label is
                        // not one): the list opens with Alt+Down or Space.
                        <select
                            data-testid="palette"
                            data-menu-arrows="true"
                            prop:value=move || tools.palette.get().unwrap_or_default()
                            on:change=live(move |ev| {
                                let v = event_target_value(&ev);
                                ctx.set_palette((!v.is_empty()).then_some(v));
                            })
                        >
                            <option value="">{t(T::PaletteOriginal)}</option>
                            {pb::PALETTES
                                .into_iter()
                                .map(|id| view! { <option value=id>{palette_label(id)}</option> })
                                .collect_view()}
                        </select>
                    </label>
                    <super::capture::ScreenshotItems ctx=ctx tasks=tasks busy=busy on_pick=close/>
                </div>
            </Show>
        </div>
    }
}

/// The open tool's hint and status lines, under the preview head. None in
/// edit mode: a line coming here would move the page from under the second
/// click of a double one, so the strip under the page has them.
#[component]
pub fn ToolHints(ctx: StudioCtx) -> impl IntoView {
    let tools = ctx.tools;
    view! {
        {move || (tools.tool.get() == Some(Tool::Draw)).then(|| view! {
            <p class="mode-hint">{icon(Glyph::Info)}{t(T::DrawHint)}</p>
        })}
        <Show when=move || tools.tool.get() != Some(Tool::Edit)>
            <ToolStatus ctx=ctx/>
            // The page still shows the styles tried: they are not written.
            {move || match tools.overrides.with(|l| strip::style_changes(l)) {
                0 => None,
                n => Some(view! {
                    <p class="tool-status" role="status" data-testid="styles-unsaved">
                        {icon(Glyph::Info)}
                        <span class="grow">{tf(T::UnsavedOverrides, &[&n.to_string()])}</span>
                        <button class="btn small" data-testid="styles-unsaved-edit" on:click=move |_| ctx.toggle_tool(Tool::Edit)>{t(T::Edit)}</button>
                        <button class="btn small ghost" data-testid="styles-unsaved-reset" on:click=move |_| ctx.reset_all_overrides()>{t(T::ResetAll)}</button>
                    </p>
                }),
            }}
        </Show>
    }
}

/// How the last write of the page went, and a text edit not written.
#[component]
pub(super) fn ToolStatus(ctx: StudioCtx) -> impl IntoView {
    let tools = ctx.tools;
    view! {
        // In edit mode the strip says "Saved" beside Save.
        {move || tools.status.get().filter(|s| {
            tools.tool.get() != Some(Tool::Edit) || tools.saved_status.with(|saved| saved.as_ref() != Some(s))
        }).filter(|_| tools.status_for.with(|p| p.is_none() || *p == ctx.active())).map(|s| view! {
            <p class="tool-status" data-testid="tool-status">
                {icon(Glyph::Info)}
                <span class="grow">{s}</span>
                <button class="chip-x" title=t(T::Close) aria-label=t(T::Close) on:click=move |_| tools.status.set(None)>{icon(Glyph::Close)}</button>
            </p>
        })}
        // A text edit not written: the frame keeps the text (QA-087). The
        // last one Try again can write, and the last one it cannot (#692):
        // neither hides the other's buttons.
        {move || {
            let file = ctx.active()?;
            let last = |not_in_source: bool| {
                tools.failed_text.with(|list| {
                    list.iter().rev().find(|f| f.file == file && f.not_in_source == not_in_source).cloned()
                })
            };
            let lines = [last(false), last(true)];
            Some(lines.into_iter().flatten().map(|f| failed_line(ctx, f)).collect_view())
        }}
    }
}

/// The line of the text edit `f` that was not written.
fn failed_line(ctx: StudioCtx, f: FailedText) -> impl IntoView {
    let (message, text) = (f.message.clone(), f.text.clone());
    let buttons = if f.not_in_source {
        let dropped = f.clone();
        view! {
            <button class="btn small" data-testid="text-edit-ask-ai" on:click=move |_| {
                ctx.ask_ai(&super::manual_edit::ask_for_text(&f.file, &f.before, Some(&f.text), f.around.which(&f.el)));
                ctx.discard_text_of(&f.file, &f.el);
            }>{t(T::AskTheAi)}</button>
            <button class="btn small ghost" data-testid="text-edit-discard"
                on:click=move |_| ctx.discard_text_of(&dropped.file, &dropped.el)>{t(T::Discard)}</button>
        }
        .into_any()
    } else {
        view! {
            <button class="btn small" data-testid="text-edit-retry" on:click=move |_| ctx.retry_text_edits()>{t(T::TryAgain)}</button>
            <button class="btn small ghost" data-testid="text-edit-discard" on:click=move |_| ctx.discard_text_edits()>{t(T::Discard)}</button>
        }
        .into_any()
    };
    view! {
        <p class="tool-status" role="alert" data-testid="text-edit-failed">
            {icon(Glyph::Info)}
            // With the text: an agent's rewrite may have taken it off the
            // page since.
            <span class="grow">{message}" "<q class="typed-text">{text}</q></span>
            {buttons}
        </p>
    }
}

/// Side panel of the open tool: tweaks, lint or comments. Edit has its strip
/// under the page (`edit_strip`).
#[component]
pub fn ToolPanel(ctx: StudioCtx) -> impl IntoView {
    let tools = ctx.tools;
    move || {
        let body = match tools.tool.get() {
            Some(Tool::Tweaks) => view! { <TweaksPanel ctx=ctx/> }.into_any(),
            Some(Tool::Lint) => view! { <LintPanel ctx=ctx/> }.into_any(),
            Some(Tool::Comments) => {
                view! { <super::comments_panel::CommentsPanel ctx=ctx/> }.into_any()
            }
            _ => return None,
        };
        let panel = NodeRef::<leptos::html::Aside>::new();
        super::focus::focus_while_open(panel, |_| None);
        Some(view! {
            <aside class="versions tool-panel" data-testid="tool-panel" tabindex="-1" node_ref=panel>
                {body}
            </aside>
        })
    }
}

pub(super) fn panel_head(ctx: StudioCtx, title: String) -> impl IntoView {
    view! {
        <div class="pane-head">
            <span class="pane-title">{title}</span>
            <button class="icon-btn" aria-label=t(T::Close) data-testid="tool-close" on:click=move |_| ctx.set_tool(None)>
                {icon(Glyph::Close)}
            </button>
        </div>
    }
}

#[component]
fn TweaksPanel(ctx: StudioCtx) -> impl IntoView {
    let tools = ctx.tools;
    let controls = move || {
        let defs = tools.tweaks.get();
        if defs.is_empty() {
            return view! { <p class="empty small">{t(T::TweaksEmpty)}</p> }.into_any();
        }
        defs.into_iter()
            .map(|d| {
                let id = d.id.clone();
                let value = tools
                    .tweak_values
                    .with_untracked(|v| v.get(&d.id).cloned())
                    .unwrap_or_else(|| d.initial());
                let testid = format!("tweak-{}", d.id);
                let set = move |v: String| ctx.set_tweak(&id, v);
                let control = match d.kind {
                    TweakKind::Toggle => view! {
                        <input
                            type="checkbox"
                            data-testid=testid
                            prop:checked=value == "true"
                            on:change=live(move |ev| set(event_target_checked(&ev).to_string()))
                        />
                    }
                    .into_any(),
                    TweakKind::Select => view! {
                        <select class="input small" data-testid=testid prop:value=value on:change=live(move |ev| set(event_target_value(&ev)))>
                            {d.options
                                .iter()
                                .map(|o| view! { <option value=o.value().to_owned()>{o.label().to_owned()}</option> })
                                .collect_view()}
                        </select>
                    }
                    .into_any(),
                    TweakKind::Range => view! {
                        <input
                            type="range"
                            data-testid=testid
                            min=d.min.unwrap_or(0.0).to_string()
                            max=d.max.unwrap_or(1.0).to_string()
                            step=d.step.map_or_else(|| "any".to_owned(), |s| s.to_string())
                            prop:value=value
                            on:input=live(move |ev| set(event_target_value(&ev)))
                        />
                    }
                    .into_any(),
                    TweakKind::Color => view! {
                        <input type="color" class="swatch" data-testid=testid prop:value=value on:input=live(move |ev| set(event_target_value(&ev)))/>
                    }
                    .into_any(),
                    TweakKind::Text => view! {
                        <input class="input small" data-testid=testid prop:value=value on:change=live(move |ev| set(event_target_value(&ev)))/>
                    }
                    .into_any(),
                };
                view! {
                    <label class="inspect-row">
                        <span class="small">{d.title().to_owned()}</span>
                        <span class="inspect-value">{control}</span>
                    </label>
                }
            })
            .collect_view()
            .into_any()
    };
    view! {
        {panel_head(ctx, t(T::ToolTweaks).to_owned())}
        <div class="tool-body" data-testid="tweaks-panel">
            {controls}
            <div class="row">
                <button class="btn small" data-testid="tweaks-reset" on:click=move |_| ctx.reset_tweaks()>
                    {t(T::TweaksReset)}
                </button>
            </div>
        </div>
    }
}

#[component]
fn LintPanel(ctx: StudioCtx) -> impl IntoView {
    let tools = ctx.tools;
    // An element outlined from a finding goes with the panel.
    on_cleanup(|| bridge::post_main(&pb::mark(None, false)));
    let body = move || {
        match tools.lint.get() {
        None => view! { <p class="empty small">{t(T::Loading)}</p> }.into_any(),
        Some(Err(e)) => view! {
            <div role="alert">
                <p class="error-text small">{e}</p>
                <button class="btn small" data-testid="lint-retry" on:click=move |_| {
                    if let Some(path) = ctx.active().filter(|p| is_html_path(p)) {
                        tools.lint.set(None);
                        ctx.refresh_lint(path);
                    }
                }>
                    {icon(Glyph::Restore)}{t(T::NextRetry)}
                </button>
            </div>
        }
        .into_any(),
        Some(Ok(r)) if r.findings.is_empty() => view! {
            <div class="empty-state compact">
                <span class="empty-icon ok">{icon(Glyph::LintOk)}</span>
                <p>{t(T::LintNone)}</p>
            </div>
        }
        .into_any(),
        Some(Ok(r)) => view! {
            <ul class="lint-list">
                {r.findings
                    .into_iter()
                    .map(|f| view! {
                        <li class="lint-finding" data-testid="lint-finding" data-rule=f.id.clone()>
                            <div class="version-head">
                                <span class=format!("sev sev-{:?}", f.severity).to_lowercase()>{format!("{:?}", f.severity)}</span>
                                <strong class="mono small">{f.id.clone()}</strong>
                            </div>
                            <p class="small">{f.message.clone()}</p>
                            <p class="small muted">{tf(T::LintFix, &[&f.fix])}</p>
                            {f.snippet.clone().map(|s| view! { <code class="snippet">{s}</code> })}
                        </li>
                    })
                    .collect_view()}
            </ul>
        }
        .into_any(),
    }
    };
    // What "Ask the agent to fix" sends: the lint's block, then the
    // accessibility check's. `None` while neither has a finding.
    let message = move || {
        let lint = tools.lint.with(|l| match l {
            Some(Ok(r)) if !r.findings.is_empty() => r.agent_message.clone(),
            _ => String::new(),
        });
        let a11y = tools.a11y.with(|a| match a {
            A11y::Done(found) => od_contracts::render_a11y_for_agent(found, None),
            _ => String::new(),
        });
        let joined = od_contracts::join_agent_blocks(&lint, &a11y);
        (!joined.is_empty()).then_some(joined)
    };
    view! {
        {panel_head(ctx, tf(T::LintTitle, &[&ctx.active().unwrap_or_default()]))}
        <div class="tool-body" data-testid="lint-panel">
            {body}
            <A11ySection ctx=ctx/>
            {move || message().map(|text| view! {
                <div class="row">
                    <button
                        class="btn small primary"
                        data-testid="lint-send"
                        on:click=move |_| ctx.send_prepared(text.clone(), None, ctx.shell)
                    >
                        {t(T::LintSend)}
                    </button>
                </div>
            })}
        </div>
    }
}

/// Whether a slide change from `was` to `active` checks the page again;
/// `keep` is the slide a clicked finding asked for.
fn a11y_rechecks(was: Option<u32>, active: u32, keep: Option<u32>) -> bool {
    was != Some(active) && keep != Some(active)
}

/// The name of an accessibility rule as the panel shows it.
fn a11y_rule_name(id: &str) -> &'static str {
    t(match id {
        "color-contrast" => T::A11yRuleContrast,
        "image-alt" => T::A11yRuleImageAlt,
        "button-name" => T::A11yRuleButtonName,
        "link-name" => T::A11yRuleLinkName,
        "label" => T::A11yRuleLabel,
        "html-has-lang" => T::A11yRuleLang,
        "heading-order" => T::A11yRuleHeading,
        _ => T::A11yRuleTarget,
    })
}

/// The Lint panel's accessibility part (#527): the check of the page the
/// preview shows, run by its bridge. A finding outlines its element (on
/// its slide) when clicked.
#[component]
fn A11ySection(ctx: StudioCtx) -> impl IntoView {
    let tools = ctx.tools;
    let body = move || {
        match tools.a11y.get() {
        A11y::Idle | A11y::Checking(_) => {
            view! { <p class="empty small" data-testid="a11y-checking">{t(T::A11yChecking)}</p> }.into_any()
        }
        A11y::Failed(why) => view! {
            <div role="alert" data-testid="a11y-failed">
                <p class="error-text small">{tf(T::A11yFailed, &[&why])}</p>
                <button class="btn small" data-testid="a11y-retry" on:click=move |_| ctx.check_a11y()>
                    {icon(Glyph::Restore)}{t(T::NextRetry)}
                </button>
            </div>
        }
        .into_any(),
        A11y::Done(found) if found.is_empty() => view! {
            <div class="empty-state compact" data-testid="a11y-clean">
                <span class="empty-icon ok">{icon(Glyph::LintOk)}</span>
                <p>{t(T::A11yNone)}</p>
            </div>
        }
        .into_any(),
        A11y::Done(found) => view! {
            <ul class="lint-list">
                {found
                    .into_iter()
                    .map(|f| {
                        let selector = f.selector.clone();
                        let slide = f.slide;
                        let show = move |_| {
                            if let Some(n) = slide.and_then(|n| n.checked_sub(1)) {
                                if ctx.deck.get_untracked().map(|d| d.active) != Some(n) {
                                    tools.a11y_keep.set_value(Some(n));
                                }
                                ctx.slide(Slide::Go(n));
                            }
                            bridge::post_main(&pb::mark(selector.as_deref(), true));
                        };
                        view! {
                            <li class="lint-finding" data-testid="a11y-finding" data-rule=f.id.clone()>
                                <button type="button" class="a11y-show" data-testid="a11y-show" on:click=show>
                                    <span class="version-head">
                                        <span class=format!("sev sev-{:?}", f.severity).to_lowercase()>{format!("{:?}", f.severity)}</span>
                                        <strong class="small">{a11y_rule_name(&f.id)}</strong>
                                        {f.slide.map(|n| view! { <span class="small muted">{tf(T::A11ySlide, &[&n.to_string()])}</span> })}
                                    </span>
                                    {f.measure.clone().map(|m| view! { <span class="small mono">{m}</span> })}
                                    {f.snippet.clone().map(|s| view! { <code class="snippet">{s}</code> })}
                                </button>
                            </li>
                            // The rule stopped here: there are more (#564).
                            {f.more.then(|| view! {
                                <li class="small muted" data-testid="a11y-more" data-rule=f.id.clone()>
                                    {tf(T::A11yMore, &[&od_contracts::A11Y_MAX_PER_RULE.to_string()])}
                                </li>
                            })}
                        }
                    })
                    .collect_view()}
            </ul>
        }
        .into_any(),
    }
    };
    view! {
        <section class="a11y-section" data-testid="a11y-section" aria-labelledby="a11y-title">
            // Not a heading: the Studio has none above the panel to follow.
            <p class="small"><strong id="a11y-title">{t(T::A11yTitle)}</strong></p>
            <p class="small muted">{t(T::A11yScope)}</p>
            {body}
        </section>
    }
}

pub(super) fn context_2d(
    canvas: &web_sys::HtmlCanvasElement,
) -> Option<web_sys::CanvasRenderingContext2d> {
    canvas.get_context("2d").ok()??.dyn_into().ok()
}

/// Font of text marks, in canvas pixels.
const TEXT_FONT: &str = "600 18px system-ui, sans-serif";

pub(super) fn paint(g: &web_sys::CanvasRenderingContext2d, strokes: &[Stroke]) {
    g.set_line_width(3.0);
    g.set_line_cap("round");
    g.set_line_join("round");
    for s in strokes {
        g.set_stroke_style_str(&s.color);
        match (s.pen, s.points.first(), s.points.last()) {
            (Pen::Box, Some(a), Some(b)) => g.stroke_rect(a.0, a.1, b.0 - a.0, b.1 - a.1),
            (Pen::Free, Some(a), _) => {
                g.begin_path();
                g.move_to(a.0, a.1);
                for p in &s.points[1..] {
                    g.line_to(p.0, p.1);
                }
                g.stroke();
            }
            (Pen::Text, Some(a), _) => {
                g.set_fill_style_str(&s.color);
                g.set_font(TEXT_FONT);
                let _ = g.fill_text(s.text.as_deref().unwrap_or_default(), a.0, a.1);
            }
            _ => {}
        }
    }
}

/// White page, the snapshot (if any), then the strokes, as a PNG data URL.
pub(super) fn compose(
    width: u32,
    height: u32,
    snapshot: Option<&web_sys::HtmlImageElement>,
    strokes: &[Stroke],
) -> Result<String, String> {
    let doc = web_sys::window()
        .and_then(|w| w.document())
        .ok_or("no document")?;
    let canvas: web_sys::HtmlCanvasElement = doc
        .create_element("canvas")
        .map_err(|_| "no canvas")?
        .dyn_into()
        .map_err(|_| "no canvas")?;
    canvas.set_width(width);
    canvas.set_height(height);
    let g = context_2d(&canvas).ok_or("no 2d context")?;
    g.set_fill_style_str("#ffffff");
    g.fill_rect(0.0, 0.0, f64::from(width), f64::from(height));
    if let Some(img) = snapshot {
        g.draw_image_with_html_image_element_and_dw_and_dh(
            img,
            0.0,
            0.0,
            f64::from(width),
            f64::from(height),
        )
        .map_err(|_| "draw failed")?;
    }
    paint(&g, strokes);
    // Fails on a tainted canvas; the caller retries without the snapshot.
    canvas
        .to_data_url_with_type("image/png")
        .map_err(|_| "canvas export blocked".to_owned())
}

pub(super) async fn load_image(url: &str) -> Option<web_sys::HtmlImageElement> {
    let img = web_sys::HtmlImageElement::new().ok()?;
    img.set_src(url);
    wasm_bindgen_futures::JsFuture::from(img.decode())
        .await
        .ok()?;
    Some(img)
}

/// Asks the frame for a snapshot and waits for it.
pub(super) async fn take_snapshot(tools: Tools) -> Option<Snapshot> {
    let id = api::random_id();
    tools.snapshot.set(None);
    bridge::post_main(&pb::snapshot(&id));
    for _ in 0..SNAPSHOT_WAIT_MS / 50 {
        if let Some(s) = tools
            .snapshot
            .get_untracked()
            .filter(|s| s.request_id == id)
        {
            return Some(s);
        }
        gloo_timers::future::TimeoutFuture::new(50).await;
    }
    None
}

/// The page as a PNG data URL (bridge snapshot), for screenshots.
pub(super) async fn page_png(tools: Tools) -> Option<String> {
    let url = take_snapshot(tools).await.and_then(snapshot_image)?;
    let img = load_image(&url).await?;
    compose(
        img.natural_width().max(1),
        img.natural_height().max(1),
        Some(&img),
        &[],
    )
    .ok()
}

/// Stores a PNG data URL as `name` in the project; returns its path. A
/// failure reads as `key`, the action it served ("Could not attach the
/// screenshot: {0}").
pub(super) async fn save_png(
    ctx: StudioCtx,
    key: T,
    name: String,
    png: &str,
) -> Result<String, String> {
    let content = png
        .split_once(',')
        .map(|(_, b64)| b64.to_owned())
        .ok_or_else(|| tf(key, &["bad image data"]))?;
    let req = WriteFileRequest {
        name,
        content,
        encoding: ContentEncoding::Base64,
        overwrite: Some(false),
        artifact_manifest: None,
    };
    let res = api::post::<_, FileResponse>(&format!("{}/files", ctx.base()), &req)
        .await
        .map_err(|e| ctx.failed_to(key, &e))?;
    Ok(res.file.path)
}

/// Composes the annotation, stores it in the project and attaches it to
/// the next message. Returns whether the page snapshot made it in; a
/// failure reads as [`T::DrawFailed`].
async fn attach_annotation(
    ctx: StudioCtx,
    strokes: Vec<Stroke>,
    width: u32,
    height: u32,
) -> Result<bool, String> {
    let snapshot = take_snapshot(ctx.tools).await;
    let image = match snapshot.and_then(snapshot_image) {
        Some(url) => load_image(&url).await,
        None => None,
    };
    let (png, with_snapshot) = match image
        .as_ref()
        .map(|img| compose(width, height, Some(img), &strokes))
    {
        Some(Ok(png)) => (png, true),
        _ => (
            compose(width, height, None, &strokes).map_err(|e| tf(T::DrawFailed, &[&e]))?,
            false,
        ),
    };
    let name = format!(
        "{ANNOTATIONS_DIR}/annotation-{}.png",
        js_sys::Date::now() as u64
    );
    let path = save_png(ctx, T::DrawFailed, name, &png).await?;
    ctx.tools.attachments.update(|a| a.push(path));
    Ok(with_snapshot)
}

/// A canvas to draw on: pen, box and text marks into `history`, Cmd/Ctrl+Z
/// to undo and Cmd/Ctrl+Shift+Z (or +Y) to redo. Pointer positions are in
/// canvas pixels, so a canvas scaled by CSS (sketches) draws where the
/// pointer is. Without `size` the canvas takes its on-screen size.
/// `left_with_label` runs when a text label being typed is added as the
/// surface goes: no effect is left by then to see `history` change.
#[component]
pub(super) fn DrawSurface(
    history: RwSignal<History>,
    pen: RwSignal<Pen>,
    color: RwSignal<&'static str>,
    canvas_ref: NodeRef<leptos::html::Canvas>,
    #[prop(optional)] size: Option<(u32, u32)>,
    #[prop(optional)] class: &'static str,
    #[prop(optional)] left_with_label: Option<Callback<()>>,
) -> impl IntoView {
    let drawing = StoredValue::new(false);
    // Where a text mark goes: canvas point and on-screen offset.
    let text_at = RwSignal::new(None::<((f64, f64), (f64, f64))>);
    let text = RwSignal::new(String::new());
    let text_input = NodeRef::<leptos::html::Input>::new();
    super::focus::focus_on_mount(text_input);
    let redraw = move || {
        let Some(canvas) = canvas_ref.get() else {
            return;
        };
        let (w, h) = match size {
            Some(s) => s,
            None => (
                u32::try_from(canvas.client_width()).unwrap_or(0),
                u32::try_from(canvas.client_height()).unwrap_or(0),
            ),
        };
        if canvas.width() != w || canvas.height() != h {
            canvas.set_width(w);
            canvas.set_height(h);
        }
        if let Some(g) = context_2d(&canvas) {
            g.clear_rect(0.0, 0.0, f64::from(w), f64::from(h));
            if size.is_some() {
                g.set_fill_style_str("#ffffff");
                g.fill_rect(0.0, 0.0, f64::from(w), f64::from(h));
            }
            history.with(|h| paint(&g, h.strokes()));
        }
    };
    Effect::new(move |_| {
        history.track();
        redraw();
    });
    let point = move |ev: &web_sys::PointerEvent| {
        let (x, y) = (f64::from(ev.offset_x()), f64::from(ev.offset_y()));
        let scale = canvas_ref.get_untracked().map_or(1.0, |c| {
            let shown = f64::from(c.client_width().max(1));
            f64::from(c.width()) / shown
        });
        ((x * scale, y * scale), (x, y))
    };
    let commit_text = move || {
        let Some((at, _)) = text_at.get_untracked() else {
            return;
        };
        text_at.set(None);
        let value = text.get_untracked().trim().to_owned();
        text.set(String::new());
        if !value.is_empty() {
            history.update(|h| {
                h.push(Stroke {
                    pen: Pen::Text,
                    color: color.get_untracked().to_owned(),
                    points: vec![at],
                    text: Some(value),
                });
            });
        }
    };
    // A label being typed when the surface goes (Ctrl+Tab, Ctrl+W, the
    // Studio left) is kept: the field's blur comes after the surface's
    // signals went (QA-091). The parent's signals are still there.
    on_cleanup(move || {
        let typed =
            text_at.get_untracked().is_some() && text.with_untracked(|t| !t.trim().is_empty());
        commit_text();
        if typed && let Some(cb) = left_with_label {
            cb.run(());
        }
    });
    let keys = window_event_listener(leptos::ev::keydown, move |ev| {
        let modifier = ev.ctrl_key() || ev.meta_key();
        if !modifier || ev.alt_key() || super::studio::is_editing(&ev) {
            return;
        }
        match ev.key().to_ascii_lowercase().as_str() {
            "z" if ev.shift_key() => history.update(History::redo),
            "z" => history.update(History::undo),
            "y" => history.update(History::redo),
            _ => return,
        }
        ev.prevent_default();
    });
    on_cleanup(move || keys.remove());
    view! {
        <canvas
            node_ref=canvas_ref
            class=format!("draw-canvas {class}")
            data-testid="draw-canvas"
            on:pointerdown=move |ev: web_sys::PointerEvent| {
                let (p, css) = point(&ev);
                if pen.get_untracked() == Pen::Text {
                    ev.prevent_default();
                    commit_text();
                    text_at.set(Some((p, css)));
                    return;
                }
                if let Some(el) = ev.target().and_then(|t| t.dyn_into::<web_sys::Element>().ok()) {
                    let _ = el.set_pointer_capture(ev.pointer_id());
                }
                drawing.set_value(true);
                history.update(|h| h.push(Stroke { pen: pen.get_untracked(), color: color.get_untracked().to_owned(), points: vec![p, p], text: None }));
            }
            on:pointermove=move |ev: web_sys::PointerEvent| {
                if !drawing.get_value() {
                    return;
                }
                let (p, _) = point(&ev);
                history.update(|h| {
                    if let Some(last) = h.last_mut() {
                        match last.pen {
                            Pen::Free => last.points.push(p),
                            Pen::Box => last.points[1] = p,
                            Pen::Text => {}
                        }
                    }
                });
            }
            on:pointerup=move |_| drawing.set_value(false)
        ></canvas>
        {move || text_at.get().map(|(_, (x, y))| view! {
            <input
                class="input small draw-text"
                data-testid="draw-text-input"
                style=format!("left:{x}px;top:{}px;color:{}", y - 16.0, color.get_untracked())
                placeholder=t(T::DrawTextPlaceholder)
                node_ref=text_input
                prop:value=move || text.get()
                on:input=live(move |ev| text.set(event_target_value(&ev)))
                on:keydown=move |ev: web_sys::KeyboardEvent| match ev.key().as_str() {
                    "Enter" => { ev.prevent_default(); commit_text(); }
                    "Escape" => { ev.stop_propagation(); text_at.set(None); text.set(String::new()); }
                    _ => {}
                }
                on:blur=live(move |_| commit_text())
            />
        })}
    }
}

/// Pen, box and text; colors; undo, redo, clear.
pub(super) fn draw_controls(
    history: RwSignal<History>,
    pen: RwSignal<Pen>,
    color: RwSignal<&'static str>,
) -> impl IntoView {
    view! {
        <div class="segmented small">
            <button class="seg" class:active=move || pen.get() == Pen::Free data-testid="draw-pen" aria-label=t(T::DrawPen) on:click=move |_| pen.set(Pen::Free)>{icon(Glyph::Draw)}<span class="btn-label">{t(T::DrawPen)}</span></button>
            <button class="seg" class:active=move || pen.get() == Pen::Box data-testid="draw-box" aria-label=t(T::DrawBox) on:click=move |_| pen.set(Pen::Box)>{icon(Glyph::Rectangle)}<span class="btn-label">{t(T::DrawBox)}</span></button>
            <button class="seg" class:active=move || pen.get() == Pen::Text data-testid="draw-text" aria-label=t(T::DrawText) on:click=move |_| pen.set(Pen::Text)>{icon(Glyph::EditText)}<span class="btn-label">{t(T::DrawText)}</span></button>
        </div>
        {DRAW_COLORS
            .into_iter()
            .map(|c| view! {
                <button
                    class="draw-color"
                    class:active=move || color.get() == c
                    style=format!("background:{c}")
                    aria-label=c
                    on:click=move |_| color.set(c)
                ></button>
            })
            .collect_view()}
        <span class="head-divider" aria-hidden="true"></span>
        <button class="icon-btn small" aria-label=t(T::Undo) data-tip=t(T::Undo) data-testid="draw-undo"
            disabled=move || history.with(|h| !h.can_undo())
            on:click=move |_| history.update(History::undo)>{icon(Glyph::Restore)}</button>
        <button class="icon-btn small" aria-label=t(T::Redo) data-tip=t(T::Redo) data-testid="draw-redo"
            disabled=move || history.with(|h| !h.can_redo())
            on:click=move |_| history.update(History::redo)>{icon(Glyph::Redo)}</button>
        <button class="btn small ghost" data-testid="draw-clear" aria-label=t(T::DrawClear) on:click=move |_| history.update(History::clear)>{icon(Glyph::Delete)}<span class="btn-label">{t(T::DrawClear)}</span></button>
    }
}

/// Drawing surface over the preview frame (draw tool).
#[component]
pub fn DrawLayer(ctx: StudioCtx) -> impl IntoView {
    let tools = ctx.tools;
    let canvas_ref = NodeRef::<leptos::html::Canvas>::new();
    let history = RwSignal::new(History::default());
    let pen = RwSignal::new(Pen::Free);
    let color = RwSignal::new(DRAW_COLORS[0]);
    let busy = RwSignal::new(false);
    let tasks = Tasks::here();

    let attach = move || {
        let Some(canvas) = canvas_ref.get_untracked() else {
            return;
        };
        let list = history.with_untracked(|h| h.strokes().to_vec());
        if list.is_empty() || busy.get_untracked() {
            return;
        }
        busy.set(true);
        let (w, h) = (canvas.width().max(1), canvas.height().max(1));
        // The Studio's task: the drawing is attached even if the draw tool
        // closes meanwhile; only the layer's own state waits for the layer.
        // Closing the tool does too: a layer opened again meanwhile is not
        // this one, and stays open (leave.qa.mjs LV-19).
        ctx.tasks.spawn(async move {
            let res = attach_annotation(ctx, list, w, h).await;
            let layer = tasks.alive();
            match res {
                Ok(with_snapshot) => {
                    tools.note(
                        t(if with_snapshot {
                            T::DrawAttached
                        } else {
                            T::DrawAttachedNoSnapshot
                        })
                        .to_owned(),
                    );
                    if layer {
                        history.set(History::default());
                        ctx.set_tool(None);
                    }
                }
                Err(e) => tools.note(e),
            }
            if layer {
                busy.set(false);
            }
        });
    };
    view! {
        <div class="draw-layer" data-testid="draw-layer">
            <DrawSurface history=history pen=pen color=color canvas_ref=canvas_ref/>
            <div class="draw-tools">
                {draw_controls(history, pen, color)}
                <button
                    class="btn small primary"
                    data-testid="draw-attach"
                    disabled=move || busy.get() || history.with(History::is_empty)
                    on:click=move |_| attach()
                >
                    {icon(Glyph::Attachment)}
                    {t(T::DrawAttach)}
                </button>
            </div>
        </div>
    }
}

/// Warning when the last run did not deliver its entry file.
#[component]
pub fn DeliverableWarning(ctx: StudioCtx) -> impl IntoView {
    let tools = ctx.tools;
    move || {
        tools
            .deliverable
            .get()
            .and_then(|d| deliverable_message(&d))
            .map(|msg| {
                view! {
                    <p class="warn-text" data-testid="deliverable-warning">
                        {icon(Glyph::Warning)}
                        <span class="grow">{msg}</span>
                        <button class="chip-x" title=t(T::Close) aria-label=t(T::Close) on:click=move |_| tools.deliverable.set(None)>{icon(Glyph::Close)}</button>
                    </p>
                }
            })
    }
}

/// Lints the shown HTML file whenever it (re)loads, and starts its tool
/// state over when another file shows. One Effect, so the order is fixed:
/// forgetting bumps `lint_seq`, and a lint started before it would be
/// dropped as stale (QA-101).
pub fn watch_lint(ctx: StudioCtx) {
    let shown = Memo::new(move |_| ctx.active());
    Effect::new(move |last: Option<Option<String>>| {
        ctx.preview_rev.track();
        let now = shown.get();
        // A reload of the same file keeps `renamed` for the switch it is for.
        if last.as_ref() != Some(&now) {
            let renamed = ctx.renamed.try_update_value(Option::take).flatten();
            if let Some(last) = &last {
                forget_unless_renamed(ctx, last.as_deref(), now.as_deref(), renamed);
            }
        }
        if let Some(path) = now.clone().filter(|p| is_html_path(p)) {
            ctx.refresh_lint(path);
        }
        now
    });
}

/// Another file: its tool state starts over. Not the shown file renamed or
/// moved (`renamed`): it is the same document, and a change typed in the
/// edit panel stays in its fields (QA-097).
fn forget_unless_renamed(
    ctx: StudioCtx,
    last: Option<&str>,
    now: Option<&str>,
    renamed: Option<(String, String)>,
) {
    let rename = matches!(&renamed, Some((from, to))
        if last == Some(from.as_str()) && now == Some(to.as_str()));
    if rename {
        return;
    }
    ctx.page_left();
    ctx.tools.forget_document(last, now);
    if ctx.tools.tool.get_untracked() == Some(Tool::Tweaks) {
        ctx.set_tool(None);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use od_contracts::ErrorCode;

    fn named(selector: &str) -> ElementName {
        ElementName::of_source(selector)
    }

    #[test]
    fn a_check_lands_only_as_the_answer_to_the_last_one_from_this_loads_bridge() {
        use super::{A11y, a11y_landed, a11y_timed_out};
        let found = |id: &str| od_contracts::LintFinding {
            id: id.to_owned(),
            ..od_contracts::LintFinding::default()
        };
        let answer = |key: Option<&str>, request: &str| crate::preview_bridge::A11yResult {
            key: key.map(str::to_owned),
            request_id: request.to_owned(),
            // A finding of no accessibility rule (a page script's) is left out.
            findings: vec![found("image-alt"), found("forged")],
            error: None,
        };
        let asked = A11y::Checking(3);
        // The answer to check 3, keyed: done, with its rules' findings.
        assert_eq!(
            a11y_landed(&asked, &answer(Some("k"), "3"), Some("k")),
            Some(A11y::Done(vec![found("image-alt")]))
        );
        // Another load's key, none, or the frame has no key yet: dropped.
        assert_eq!(
            a11y_landed(&asked, &answer(Some("old"), "3"), Some("k")),
            None
        );
        assert_eq!(a11y_landed(&asked, &answer(None, "3"), Some("k")), None);
        assert_eq!(a11y_landed(&asked, &answer(None, "3"), None), None);
        // An older check's answer, or one with nothing asked: dropped.
        assert_eq!(
            a11y_landed(&asked, &answer(Some("k"), "2"), Some("k")),
            None
        );
        for state in [A11y::Idle, A11y::Done(Vec::new()), A11y::Failed("x".into())] {
            assert_eq!(
                a11y_landed(&state, &answer(Some("k"), "3"), Some("k")),
                None
            );
        }
        // The frame says why it could not run.
        let failed = crate::preview_bridge::A11yResult {
            error: Some("the check is not part of this bridge".into()),
            ..answer(Some("k"), "3")
        };
        assert_eq!(
            a11y_landed(&asked, &failed, Some("k")),
            Some(A11y::Failed("the check is not part of this bridge".into()))
        );
        // No answer in time fails check 3 only while it is the one asked.
        assert_eq!(
            a11y_timed_out(&asked, 3),
            Some(A11y::Failed("the preview did not answer".into()))
        );
        assert_eq!(a11y_timed_out(&A11y::Checking(4), 3), None);
        assert_eq!(a11y_timed_out(&A11y::Done(Vec::new()), 3), None);
    }

    /// A finding clicked on another slide takes the deck there and the
    /// list stays (a check would replace it, and the button focused with
    /// it); any other slide change checks again (#535 review).
    #[test]
    fn only_the_slide_a_finding_went_to_keeps_the_check() {
        // (was, active, keep) → checks again
        for (was, active, keep, again) in [
            (Some(0), 1, Some(1), false), // the finding's slide reached
            (Some(0), 1, None, true),     // arrow key, no finding clicked
            (Some(0), 2, Some(1), true),  // another slide on the way
            (Some(1), 1, Some(1), false), // no change
            (Some(1), 1, None, false),
            (None, 0, None, true), // first report of a deck
        ] {
            assert_eq!(
                a11y_rechecks(was, active, keep),
                again,
                "{was:?} → {active}, keep {keep:?}"
            );
        }
    }

    #[test]
    fn a_lint_that_could_not_run_says_why_in_plain_words() {
        let err = |status, code, message: &str| api::HttpError {
            status,
            code,
            message: message.to_owned(),
            request_id: None,
            params: Default::default(),
        };
        // The daemon's own reason is shown.
        let bad = err(400, Some(ErrorCode::BadRequest), "not an HTML file");
        assert_eq!(lint_failure(&bad), "Lint failed: not an HTML file");
        // A proxy's page in place of the daemon's JSON is not shown raw.
        let page = err(404, None, "<html><body>Not Found</body></html>");
        assert_eq!(lint_failure(&page), "Lint failed. Try again.");
        // An internal failure's words are not shown either.
        let locked = err(500, Some(ErrorCode::InternalError), "database is locked");
        assert_eq!(lint_failure(&locked), "Lint failed. Try again.");
        // No answer at all: the browser's reason is already plain words.
        let offline = err(0, None, "Contour is not reachable");
        assert_eq!(
            lint_failure(&offline),
            "Lint failed: Contour is not reachable"
        );
    }

    #[test]
    fn edit_mode_picks_the_element_clicked() {
        let exact = |tool, comments| Tool::select_mode(tool, comments)["exact"].clone();
        assert_eq!(Tool::select_mode(Some(Tool::Edit), false)["enabled"], true);
        assert_eq!(exact(Some(Tool::Edit), false), true);
        // Comments keep naming the nearest data-od-id.
        assert_eq!(exact(Some(Tool::Comments), true), false);
        assert_eq!(Tool::select_mode(None, false)["enabled"], false);
    }

    #[test]
    fn a_reinspect_after_a_reload_is_the_same_element() {
        let read = |key: &str, size: &str| Inspected {
            key: Some(key.to_owned()),
            el: named("p.lead"),
            tag: "p".to_owned(),
            text: "Fresh leaves daily.".to_owned(),
            styles: [("font-size".to_owned(), size.to_owned())].into(),
            ..Inspected::default()
        };
        // Same element after a reload: only the frame's key changed.
        assert!(same_inspected(
            &read("load-a", "16px"),
            &read("load-b", "16px")
        ));
        // A real change still counts.
        assert!(!same_inspected(
            &read("load-a", "16px"),
            &read("load-a", "30px")
        ));
        let mut moved = read("load-a", "16px");
        moved.missing = true;
        assert!(!same_inspected(&read("load-a", "16px"), &moved));
    }

    #[test]
    fn rgb_strings_become_hex() {
        assert_eq!(rgb_to_hex("rgb(10, 125, 59)").as_deref(), Some("#0a7d3b"));
        assert_eq!(
            rgb_to_hex("rgba(255, 0, 0, 0.5)").as_deref(),
            Some("#ff0000")
        );
        assert_eq!(rgb_to_hex("rgb(1 2 3 / 50%)").as_deref(), Some("#010203"));
        assert_eq!(rgb_to_hex("transparent"), None);
        assert_eq!(rgb_to_hex("rgb(1, 2)"), None);
    }

    #[test]
    fn zero_alpha_is_transparent() {
        assert!(is_transparent("rgba(0, 0, 0, 0)"));
        assert!(is_transparent("rgb(0 0 0 / 0%)"));
        assert!(is_transparent(" Transparent "));
        assert!(!is_transparent("rgba(0, 0, 0, 0.5)"));
        assert!(!is_transparent("rgb(0, 0, 0)"));
        assert!(!is_transparent("rgb(10 20 30 / 1)"));
    }

    #[test]
    fn overrides_group_per_element() {
        let o = |s: &str, p: &str, v: &str| Override {
            el: named(s),
            prop: p.into(),
            value: v.into(),
            tag: s.into(),
            text: format!("{s} text"),
            place: None,
            scripted: false,
            ..Override::default()
        };
        let edits = style_edits(&[
            o("h1", "color", "red"),
            o("p", "margin", "0"),
            o("h1", "font-size", "40px"),
        ]);
        assert_eq!(edits.len(), 2);
        assert_eq!(edits[0].edit.selector, "h1");
        assert_eq!(edits[0].edit.style.len(), 2);
        assert_eq!(edits[0].edit.style["color"].as_deref(), Some("red"));
        assert!(edits[0].edit.text.is_none());
        assert_eq!(edits[0].edit.expect_tag.as_deref(), Some("h1"));
        assert_eq!(edits[0].edit.expect_text.as_deref(), Some("h1 text"));
    }

    #[test]
    fn a_lint_asked_before_a_file_switch_does_not_land_on_the_next_file() {
        let owner = Owner::new();
        owner.with(|| {
            let tools = Tools::new();
            // `refresh_lint` keeps the number it was asked with.
            let asked = tools.lint_seq.get_value();
            tools.forget_document(Some("a.html"), Some("b.html"));
            assert_ne!(
                tools.lint_seq.get_value(),
                asked,
                "a.html's lint is dropped on b.html"
            );
        });
    }

    #[test]
    fn another_file_keeps_what_is_tied_to_its_own_file() {
        let owner = Owner::new();
        owner.with(|| {
            let tools = Tools::new();
            tools.saved("a.html", 3);
            tools.failed_text.set(vec![FailedText {
                file: "a.html".to_owned(),
                el: named("h1"),
                before: "was".to_owned(),
                text: "typed".to_owned(),
                message: "no".to_owned(),
                not_in_source: false,
                around: Around::default(),
                place: None,
            }]);
            tools.forget_document(Some("a.html"), Some("b.html"));
            assert_eq!(tools.status_for.get_untracked().as_deref(), Some("a.html"));
            assert!(
                tools.status.get_untracked().is_some(),
                "Saved to a.html, back on it"
            );
            assert_eq!(
                tools.failed_text.with_untracked(Vec::len),
                1,
                "the text typed kept"
            );
        });
    }

    /// The styles tried on a page are its own: they come back with it, and
    /// a save of them that answers meanwhile takes out only what it sent.
    #[test]
    fn styles_tried_stay_with_their_file_and_leave_once_written() {
        let owner = Owner::new();
        owner.with(|| {
            let tools = Tools::new();
            let sent = vec![ov("h1", "color", "A"), ov("p", "margin", "A")];
            tools.overrides.set(sent.clone());
            tools.forget_document(Some("a.html"), Some("b.html"));
            assert!(tools.overrides.get_untracked().is_empty(), "none on b.html");
            assert_eq!(
                tools.manual.unapplied_files(Some("b.html")),
                ["a.html"],
                "the leave guard lists a.html"
            );
            tools.overrides.set(vec![ov("h1", "color", "B")]);
            // a.html's save, sent before the switch with its first style.
            tools.change_overrides("a.html", false, |l| drop_sent(l, &sent[..1]));
            assert_eq!(tools.overrides.get_untracked().len(), 1, "b.html's kept");
            tools.forget_document(Some("b.html"), Some("a.html"));
            assert_eq!(tools.overrides.get_untracked(), sent[1..]);
            tools.change_overrides("a.html", true, |l| drop_sent(l, &sent));
            assert!(tools.overrides.get_untracked().is_empty());
            tools.forget_document(Some("a.html"), Some("b.html"));
            assert_eq!(tools.overrides.get_untracked()[0].text, "B");
        });
    }

    #[test]
    fn a_style_set_again_while_it_is_saved_stays_to_write() {
        let sent = vec![ov("h1", "color", "A")];
        let mut list = vec![Override {
            value: "blue".into(),
            ..ov("h1", "color", "A")
        }];
        drop_sent(&mut list, &sent);
        assert_eq!(list.len(), 1);
    }

    /// A style tried on a box, then a text typed inside the box: the style
    /// goes with the text the source has, written or refused.
    #[test]
    fn a_text_edit_keeps_the_styles_tried_around_it() {
        let owner = Owner::new();
        owner.with(|| {
            let tools = Tools::new();
            let print = |text: &str| {
                vec![pb::Print {
                    el: named(".card"),
                    text: text.into(),
                }]
            };
            let around = Around {
                before: print("Hello world"),
                after: print("Hi world"),
                ..Around::default()
            };
            let req = |file: &str| TextWrite {
                file: file.into(),
                edits: vec![ElementEdit::new(
                    named("h1"),
                    SourceEdit {
                        text: Some("Hi".into()),
                        expect_text: Some("Hello".into()),
                        ..SourceEdit::default()
                    },
                )],
            };
            let texts = || {
                tools
                    .overrides
                    .with_untracked(|l| l.iter().map(|o| o.text.clone()).collect::<Vec<_>>())
            };
            tools.overrides.set(vec![
                ov(".card", "color", "Hi world"),
                ov("h1", "color", "Hello"),
            ]);
            let a = Some("a.html");
            after_text_save(tools, a, &req("a.html"), &around, Err(no()));
            assert_eq!(texts(), ["Hello world", "Hello"], "refused: as before");
            assert_eq!(
                tools.failed_text.with_untracked(|f| f[0].around.clone()),
                around
            );
            after_text_save(tools, a, &req("a.html"), &around, Ok(("a.html".into(), 3)));
            assert_eq!(texts(), ["Hi world", "Hi"]);
            assert!(tools.failed_text.with_untracked(Vec::is_empty));
            // Another file's answer changes only that file's own.
            after_text_save(tools, a, &req("b.html"), &around, Err(no()));
            assert_eq!(texts(), ["Hi world", "Hi"]);
        });
    }

    fn ov(selector: &str, prop: &str, text: &str) -> Override {
        Override {
            el: named(selector),
            prop: prop.into(),
            value: "red".into(),
            tag: "h1".into(),
            text: text.into(),
            place: None,
            scripted: false,
            ..Override::default()
        }
    }

    /// #696: all sides set at once take the place of one set alone; one set
    /// after them stays beside them.
    #[test]
    fn all_sides_take_the_place_of_one() {
        let mut list = Vec::new();
        let props = |l: &[Override]| l.iter().map(|o| o.prop.clone()).collect::<Vec<_>>();
        for prop in ["padding-bottom", "color", "padding", "padding-top"] {
            try_style(&mut list, ov("h1", prop, "A"));
        }
        try_style(&mut list, ov("h2", "padding", "B"));
        assert_eq!(props(&list), ["color", "padding", "padding-top", "padding"]);
    }

    /// The page says of each style whether it follows it; Save waits for that.
    #[test]
    fn the_page_answers_for_the_styles_tried() {
        let owner = Owner::new();
        owner.with(|| {
            let tools = Tools::new();
            let asked = |prop: &str| Override {
                asked: true,
                ..ov("h1", prop, "A")
            };
            tools.overrides.set(vec![asked("color"), asked("opacity")]);
            tools.answered(|o| (o.prop == "color").then_some(true));
            let now = tools.overrides.get_untracked();
            assert_eq!((now[0].asked, now[0].unfollowed), (false, true));
            assert_eq!((now[1].asked, now[1].unfollowed), (true, false));
            // Another page, where it does.
            tools.answered(|_| Some(false));
            let now = tools.overrides.get_untracked();
            assert!(now.iter().all(|o| !o.asked && !o.unfollowed));
        });
    }

    fn at(own: u64, before: u64, after: u64) -> ElementPlace {
        ElementPlace {
            twin: true,
            own,
            before,
            after,
        }
    }

    /// #666: a style goes back on a page that loaded again, and into the
    /// source, only on the element it was tried on.
    #[test]
    fn a_style_tried_never_goes_to_a_twin() {
        let path = "body > p:nth-of-type(2)";
        let tried = |place| Override {
            place,
            ..ov(path, "color", "10 USD")
        };
        let land = |was, now| {
            let mut placed = Placed::default();
            placed.land(&tried(was), now);
            let mut list = vec![tried(was)];
            let gone = placed.settle(&mut list);
            (gone, placed.wait.len(), list.first().and_then(|o| o.place))
        };
        let was = at(1, 2, 3);
        for (now, what) in [
            (at(1, 8, 9), "both sides changed"),
            (at(7, 2, 9), "it went, or one was added right before it"),
            (at(7, 8, 3), "the same from the other side"),
        ] {
            assert_eq!(land(Some(was), Some(now)), (1, 0, None), "{what}");
            // Its twin changed too: still not told by its text.
            let now = ElementPlace { twin: false, ..now };
            assert_eq!(land(Some(was), Some(now)), (1, 0, None), "{what}");
        }
        assert_eq!(land(None, Some(was)), (1, 0, None), "never known");
        for now in [at(1, 2, 9), at(1, 8, 3)] {
            assert_eq!(land(Some(was), Some(now)), (0, 0, Some(now)));
            let alone = ElementPlace { twin: false, ..now };
            assert_eq!(
                land(Some(was), Some(alone)),
                (0, 0, Some(now)),
                "told by its place for good"
            );
        }
        assert_eq!(
            land(Some(was), None),
            (0, 1, Some(was)),
            "the page is older than the file: later"
        );
        let edits = style_edits(&[tried(Some(was))]);
        assert_eq!(edits[0].edit.expect_place, Some(was));
    }

    /// #705: a text that a script changes does not say which element a style
    /// was tried on. The element's own source does.
    #[test]
    fn a_style_on_a_text_a_script_changes_goes_by_the_source() {
        let was = ElementPlace {
            twin: false,
            ..at(1, 2, 3)
        };
        let tried = Override {
            scripted: true,
            place: Some(was),
            ..ov("body > p:nth-of-type(2)", "color", "1.250")
        };
        let edits = style_edits(std::slice::from_ref(&tried));
        assert_eq!(
            edits[0].edit.expect_text, None,
            "the page's, not the source's"
        );
        assert_eq!(edits[0].edit.expect_tag.as_deref(), Some("h1"));
        assert_eq!(edits[0].edit.expect_place, Some(was));
        let land = |now| {
            let mut placed = Placed::default();
            placed.land(&tried, now);
            (placed.at.len(), placed.gone.len(), placed.wait.len())
        };
        let moved = ElementPlace { before: 8, ..was };
        assert_eq!(land(Some(moved)), (1, 0, 0));
        assert_eq!(land(Some(ElementPlace { own: 7, ..was })), (0, 1, 0));
        assert_eq!(land(None), (0, 0, 1), "older than the file: later");
    }

    /// Each kind of edit, and what its Undo does to how elements read.
    #[test]
    fn a_step_is_told_by_each_kind_of_edit() {
        let of = |edit: SourceEdit| Stepped::of(&ElementEdit::new(named("p"), edit));
        let one = |value: &str| BTreeMap::from([("x".to_owned(), Some(value.to_owned()))]);
        let expects = SourceEdit {
            expect_text: Some("Old".into()),
            expect_tag: Some("p".into()),
            expect_place: Some(ElementPlace::default()),
            ..SourceEdit::default()
        };
        let text = SourceEdit {
            text: Some("New".into()),
            ..expects.clone()
        };
        let step = mm::TextStep {
            el: named("p"),
            before: "Old".into(),
            after: "New".into(),
        };
        assert_eq!(of(text.clone()), Stepped::Text(step.clone()));
        let html = SourceEdit {
            outer_html: Some("<p>New</p>".into()),
            ..expects.clone()
        };
        assert_eq!(of(html.clone()), Stepped::Told);
        let gone = SourceEdit {
            remove: true,
            ..expects.clone()
        };
        assert_eq!(of(gone.clone()), Stepped::Told);
        let style = SourceEdit {
            style: one("red"),
            ..expects.clone()
        };
        assert_eq!(of(style.clone()), Stepped::Same);
        let attributes = SourceEdit {
            attributes: one("a.html"),
            ..expects.clone()
        };
        assert_eq!(of(attributes.clone()), Stepped::Same);
        assert_eq!(of(expects), Stepped::Same);
        let all = [text, html, gone, style, attributes];
        let all = all.map(|edit| ElementEdit::new(named("p"), edit));
        assert_eq!(text_steps(&all), [step], "the page is told of texts only");
    }

    /// Three cards changed together, and the second one deleted (#696): the
    /// third takes its name, and only its own style.
    #[test]
    fn a_style_goes_with_the_element_that_is_deleted() {
        let on = |el: &str| Override {
            el: ElementName::of_source(el),
            prop: "padding".into(),
            ..Override::default()
        };
        let mut list = ["a:1", "a:2", "a:2 > p:1", "a:3"].map(on).to_vec();
        let remove = |remove| SourceEdit {
            remove,
            ..SourceEdit::default()
        };
        let second = ElementName::of_source("a:2");
        drop_removed(
            &mut list,
            &[ElementEdit::new(second.clone(), remove(false))],
        );
        assert_eq!(list.len(), 4);
        drop_removed(&mut list, &[ElementEdit::new(second, remove(true))]);
        assert_eq!(list, ["a:1", "a:3"].map(on));
    }

    /// New HTML in the page: a style goes to the name, the tag and the text
    /// its element has then, and nothing else is moved.
    #[test]
    fn a_style_goes_by_the_new_name_of_its_element() {
        let place = |own| ElementPlace {
            own,
            ..ElementPlace::default()
        };
        let at = |own, selector: &str| Override {
            place: Some(place(own)),
            ..ov(selector, "color", "Tea")
        };
        let moved = |el: &str, was, now, to: &str| Moved {
            el: named(el),
            was: place(was),
            now: place(now),
            to: Some(crate::element_name::Reads {
                el: named(to),
                tag: "h2".into(),
                text: "Black".into(),
            }),
        };
        // Both at once: the first takes the name the second had.
        let moves = [moved("p2", 1, 11, "p1"), moved("p3", 2, 12, "p2")];
        let scripted = Override {
            scripted: true,
            ..at(2, "p3")
        };
        let mut list = vec![at(1, "p2"), at(2, "p3"), scripted, at(9, "p2")];
        follow_styles(&moves, &mut list);
        let now: Vec<(String, &str, &str, u64)> = list
            .iter()
            .map(|o| (o.el.to_send(), &*o.tag, &*o.text, o.place.unwrap().own))
            .collect();
        assert_eq!(
            now,
            [
                ("p1".to_owned(), "h2", "Black", 11),
                ("p2".to_owned(), "h2", "Black", 12),
                ("p2".to_owned(), "h2", "Tea", 12),
                ("p2".to_owned(), "h1", "Tea", 9),
            ],
            "the last one was held at another place"
        );
    }

    /// An Undo while the page still loads: the page does not say how the
    /// elements with a style read then (#675 review).
    #[test]
    fn an_undone_text_takes_the_styles_around_it_along() {
        let long = format!("Newer {}", "x".repeat(PRINT_CHARS));
        let mut list = vec![
            ov("body > div", "padding", "Green tea New leaf"),
            ov("body > div > p", "color", "New leaf"),
            ov("body > p", "color", "New leaf"),
            ov(
                "body",
                "color",
                &long.chars().take(PRINT_CHARS).collect::<String>(),
            ),
        ];
        let cut = list[3].text.clone();
        stepped_overrides(
            &mut list,
            &named("body > div > p"),
            "New leaf",
            " Fresh  leaf ",
        );
        let texts: Vec<&str> = list.iter().map(|o| o.text.as_str()).collect();
        assert_eq!(
            texts,
            ["Green tea Fresh leaf", "Fresh leaf", "New leaf", &cut]
        );
    }

    #[test]
    fn an_element_anchored_by_its_od_id_is_checked_by_tag_only() {
        // Scripts may change its text; the id still names it.
        let edits = style_edits(&[
            ov("[data-od-id=\"x\"]", "color", "Welcome"),
            ov("[data-od-id=\"x\"] > h1:nth-of-type(1)", "color", "Hi"),
        ]);
        assert_eq!(edits[0].edit.selector, "[data-od-id=\"x\"]");
        assert_eq!(edits[0].edit.expect_tag.as_deref(), Some("h1"));
        assert_eq!(edits[0].edit.expect_text, None);
        assert_eq!(edits[1].edit.expect_text.as_deref(), Some("Hi"));
    }

    #[test]
    fn a_saved_text_edit_updates_the_overrides_of_its_element() {
        let mut list = vec![ov("h1", "color", "Hello"), ov("p", "color", "Body")];
        retext_overrides(&mut list, &named("h1"), "  Hi\n there ");
        assert_eq!(list[0].text, "Hi there");
        assert_eq!(list[1].text, "Body");
        let edits = style_edits(&list);
        assert_eq!(edits[0].edit.expect_text.as_deref(), Some("Hi there"));
        // The print is capped like the bridge's.
        retext_overrides(&mut list, &named("p"), &"w".repeat(400));
        assert_eq!(list[1].text.chars().count(), 160);
    }

    #[test]
    fn overrides_the_frame_could_not_replay_are_dropped() {
        let mut list = vec![
            ov("h1", "color", "A"),
            ov("h1", "margin", "A"),
            ov("p", "color", "B"),
        ];
        let skipped = [pb::Skipped {
            el: named("h1"),
            prop: "color".into(),
        }];
        assert_eq!(drop_skipped(&mut list, &skipped), 1);
        assert_eq!(
            list.iter()
                .map(|o| (o.el.shown(), o.prop.as_str()))
                .collect::<Vec<_>>(),
            [("h1", "margin"), ("p", "color")]
        );
        assert_eq!(drop_skipped(&mut list, &skipped), 0);
    }

    #[test]
    fn text_edits_only_from_edit_mode_on_the_shown_file() {
        const K: Option<&str> = Some("k1");
        let e = |doc: Option<&str>| pb::TextEdit {
            key: K.map(str::to_owned),
            el: named("h1"),
            before: "A".into(),
            text: "B".into(),
            doc: doc.map(str::to_owned),
            ..pb::TextEdit::default()
        };
        assert!(accepted_text_edit(
            &e(Some("a.html")),
            true,
            Some("a.html"),
            K
        ));
        // A script posting in a load edit mode was never on in.
        assert!(!accepted_text_edit(
            &e(Some("a.html")),
            false,
            Some("a.html"),
            K
        ));
        // The edit of the file left behind, landing after a switch.
        assert!(!accepted_text_edit(
            &e(Some("a.html")),
            true,
            Some("b.html"),
            K
        ));
        assert!(!accepted_text_edit(&e(None), true, Some("a.html"), K));
        assert!(!accepted_text_edit(&e(None), true, None, K));
    }

    /// The press that turns edit mode off is handled before the messages the
    /// bridge sent earlier: the load stays one whose texts are the user's.
    #[test]
    fn a_load_stays_edited_once_the_mode_is_off() {
        let owner = Owner::new();
        owner.with(|| {
            let tools = Tools::new();
            assert!(!tools.edits_here());
            tools.tool.set(Some(Tool::Edit));
            tools.edited.set_value(true);
            tools.tool.set(None);
            assert!(tools.edits_here());
            // Its last texts are read once.
            assert!(tools.take_load().is_some());
            assert!(tools.take_load().is_none());
            assert!(!tools.edits_here());
        });
    }

    #[test]
    fn the_last_texts_of_a_page_that_went_are_written_once() {
        let e = |key: &str, selector: &str, text: &str| pb::TextEdit {
            key: Some(key.into()),
            el: named(selector),
            before: "A".into(),
            text: text.into(),
            doc: Some("a.html".into()),
            ..pb::TextEdit::default()
        };
        let typing = |edit: pb::TextEdit, active| BridgeMsg::TextTyping { active, edit };
        let texts = |known: Option<pb::TextEdit>, msgs: &[BridgeMsg]| {
            late_texts(known.as_ref(), msgs, Some("k1"))
                .into_iter()
                .map(|e| (e.el.shown().to_owned(), e.text))
                .collect::<Vec<_>>()
        };
        let one = |s: &str, t: &str| vec![(s.to_owned(), t.to_owned())];
        // Nothing more came: what was known. A longer text came: that one.
        assert_eq!(texts(Some(e("k1", "h1", "Ty")), &[]), one("h1", "Ty"));
        assert_eq!(
            texts(
                Some(e("k1", "h1", "Ty")),
                &[typing(e("k1", "h1", "Typed"), true)]
            ),
            one("h1", "Typed")
        );
        // The end came too: once, not also as the text being typed.
        let end = [
            typing(e("k1", "h1", "Typed"), true),
            BridgeMsg::TextEdit(e("k1", "h1", "Typed")),
            typing(e("k1", "", ""), false),
        ];
        assert_eq!(texts(None, &end), one("h1", "Typed"));
        // Two texts, the second not ended.
        let mut two = end.to_vec();
        two.push(typing(e("k1", "p", "More"), true));
        assert_eq!(
            texts(None, &two),
            [one("h1", "Typed"), one("p", "More")].concat()
        );
        // Opened and not changed, or not from that load: nothing.
        assert!(texts(None, &[typing(e("k1", "h1", "A"), true)]).is_empty());
        assert!(texts(None, &[BridgeMsg::TextEdit(e("k2", "h1", "X"))]).is_empty());
        // The file renamed while the text was typed: written to its new name.
        let known = pb::TextEdit {
            doc: Some("b.html".into()),
            ..e("k1", "h1", "Ty")
        };
        let more = [BridgeMsg::TextEdit(e("k1", "h1", "Typed"))];
        let out = late_texts(Some(&known), &more, Some("k1"));
        assert_eq!(out[0].doc.as_deref(), Some("b.html"));
        // The key not known yet: a script's message takes nothing away, and
        // each text says its key, checked before it is written.
        let forged = typing(e("k2", "", ""), false);
        let out = late_texts(None, &[typing(e("k1", "h1", "Typed"), true), forged], None);
        assert_eq!(out, [e("k1", "h1", "Typed")]);
    }

    #[test]
    fn only_the_bridge_holds_the_edit_key() {
        let forged = pb::TextEdit {
            key: None,
            el: named("h1"),
            before: "A".into(),
            text: "B".into(),
            doc: Some("a.html".into()),
            ..pb::TextEdit::default()
        };
        assert!(!accepted_text_edit(
            &forged,
            true,
            Some("a.html"),
            Some("k1")
        ));
        let guessed = pb::TextEdit {
            key: Some("k2".into()),
            ..forged.clone()
        };
        assert!(!accepted_text_edit(
            &guessed,
            true,
            Some("a.html"),
            Some("k1")
        ));
        // No key claimed yet: nothing is taken, not even a keyless edit.
        assert!(!accepted_text_edit(&forged, true, Some("a.html"), None));
        assert!(keyed(Some("k1"), Some("k1")));
        assert!(!keyed(None, None));
        assert!(!keyed(Some("k1"), None));
    }

    /// #692: the text typed in an element the source does not have is kept,
    /// and known as one that Try again cannot write.
    #[test]
    fn a_text_the_source_has_no_element_for_is_kept_as_such() {
        let owner = Owner::new();
        owner.with(|| {
            let tools = Tools::new();
            let req = |selector: &str| TextWrite {
                file: "a.html".into(),
                edits: vec![ElementEdit::new(
                    named(selector),
                    SourceEdit {
                        text: Some("Rose".into()),
                        expect_text: Some("Lotus".into()),
                        ..SourceEdit::default()
                    },
                )],
            };
            let made = Refused {
                why: "by a script".to_owned(),
                not_in_source: true,
            };
            let (a, around) = (Some("a.html"), Around::default());
            after_text_save(tools, a, &req("h3"), &around, Err(made));
            after_text_save(tools, a, &req("h1"), &around, Err(no()));
            let kept = tools.failed_text.with_untracked(|l| {
                l.iter()
                    .map(|f| (f.text.clone(), f.message.clone(), f.not_in_source))
                    .collect::<Vec<_>>()
            });
            assert_eq!(
                kept,
                [
                    ("Rose".to_owned(), "by a script".to_owned(), true),
                    ("Rose".to_owned(), "no".to_owned(), false),
                ]
            );
            // Try again writes the other alone, though it would be refused
            // with this one; written, this one stays.
            let (edits, _) = tools.failed_text.with_untracked(|l| retried(l, "a.html"));
            assert_eq!(edits.len(), 1);
            assert_eq!(edits[0].edit.selector, "h1");
            after_text_save(tools, a, &req("h1"), &around, Ok(("a.html".into(), 2)));
            assert_eq!(
                tools.failed_text.with_untracked(|l| l[0].el.clone()),
                named("h3")
            );
        });
    }

    /// A refusal that Try again may get past.
    fn no() -> Refused {
        Refused {
            why: "no".to_owned(),
            not_in_source: false,
        }
    }

    #[test]
    fn a_failed_text_edit_is_kept_and_still_expects_the_source_text() {
        let place = Some(at(1, 2, 3));
        let edit = |selector: &str, before: &str, text: &str| {
            ElementEdit::new(
                named(selector),
                SourceEdit {
                    text: Some(text.into()),
                    expect_text: Some(before.into()),
                    expect_place: place,
                    ..SourceEdit::default()
                },
            )
        };
        let mut failed = Vec::new();
        keep_failed(
            &mut failed,
            "a.html",
            &[edit("h1", "Hello", "New")],
            &Around::default(),
            &no(),
        );
        // Style edits carry no text: nothing to keep.
        keep_failed(
            &mut failed,
            "a.html",
            &[ElementEdit::new(named("h1"), SourceEdit::default())],
            &Around::default(),
            &no(),
        );
        assert_eq!(failed.len(), 1);
        assert_eq!(failed[0].edit(), edit("h1", "Hello", "New"));
        // Typed again: the frame's "before" is the unsaved text; the
        // source still has "Hello".
        let again = pb::TextEdit {
            key: Some("k".into()),
            el: named("h1"),
            before: "New".into(),
            text: "Newer".into(),
            doc: Some("a.html".into()),
            ..pb::TextEdit::default()
        };
        assert_eq!(
            source_text(&failed, "a.html", &again),
            ("Hello".to_owned(), place),
            "and it is still the element from then"
        );
        assert_eq!(source_text(&failed, "b.html", &again).0, "New");
        // The panel reads it: by the text the source has (#705).
        let print = |typing, shown| source_print(&failed, typing, "a.html", &named("h1"), shown);
        assert_eq!(print(None, "New"), "Hello");
        assert_eq!(print(Some(&again), "Newe"), "Hello", "while it is typed");
        assert_eq!(print(None, "7"), "7", "a script changed it");
        assert_eq!(
            source_print(&failed, None, "a.html", &named("h2"), "New"),
            "New"
        );
        // Typed while the write that then failed was on its way.
        let mut late = [edit("h1", "New", "Newer"), edit("h2", "New", "Newer")];
        late[0].edit.expect_place = None;
        expect_source(&failed, "a.html", &mut late);
        assert_eq!(
            late,
            [edit("h1", "Hello", "Newer"), edit("h2", "New", "Newer")]
        );
        // The frame reloaded on a rewritten source: its "before" is right.
        let reloaded = pb::TextEdit {
            before: "Agent title".into(),
            ..again.clone()
        };
        assert_eq!(
            source_text(&failed, "a.html", &reloaded),
            ("Agent title".to_owned(), None)
        );
        // It fails again: one entry, still on the source's text.
        keep_failed(
            &mut failed,
            "a.html",
            &[edit("h1", "Hello", "Newer")],
            &Around::default(),
            &no(),
        );
        keep_failed(
            &mut failed,
            "a.html",
            &[edit("p", "Lead", "L2")],
            &Around::default(),
            &no(),
        );
        assert_eq!(failed.len(), 2);
        assert_eq!(failed[0].edit(), edit("h1", "Hello", "Newer"));
        // Written: gone; the other element is still kept.
        drop_written(&mut failed, "a.html", &[edit("h1", "Hello", "Newer")]);
        assert_eq!(failed.len(), 1);
        assert_eq!(failed[0].el, named("p"));
        drop_written(&mut failed, "b.html", &[edit("p", "Lead", "L2")]);
        assert_eq!(failed.len(), 1);
    }

    #[test]
    fn snapshots_must_be_images() {
        let s = |url: &str| Snapshot {
            request_id: "r".into(),
            data_url: Some(url.into()),
            ..Snapshot::default()
        };
        assert!(snapshot_image(s("data:image/png;base64,AAAA")).is_some());
        assert_eq!(snapshot_image(s("https://evil.example/x.png")), None);
        assert_eq!(snapshot_image(s("data:text/html,<b>x</b>")), None);
    }

    #[test]
    fn deliverable_messages() {
        let d = |v| DeliverableResponse {
            valid: v == DeliverableValidation::Valid,
            validation: v,
            entry_file: Some("index.html".into()),
            artifact_kind: None,
        };
        assert_eq!(deliverable_message(&d(DeliverableValidation::Valid)), None);
        assert_eq!(
            deliverable_message(&d(DeliverableValidation::NotSucceeded)),
            None
        );
        assert!(
            deliverable_message(&d(DeliverableValidation::EntryNotTouched))
                .unwrap()
                .contains("index.html")
        );
    }

    #[test]
    fn a_rendered_film_opens_in_place_of_its_source() {
        let d = |valid, kind| DeliverableResponse {
            valid,
            validation: if valid {
                DeliverableValidation::Valid
            } else {
                DeliverableValidation::EntryNotTouched
            },
            entry_file: Some("film.mp4".into()),
            artifact_kind: Some(kind),
        };
        let wrote = vec![
            "motion-source/film/index.html".to_owned(),
            "film.mp4".to_owned(),
        ];
        assert_eq!(
            delivered_video(&d(true, FileKind::Video), &wrote).as_deref(),
            Some("film.mp4")
        );
        assert_eq!(delivered_video(&d(false, FileKind::Video), &wrote), None);
        assert_eq!(delivered_video(&d(true, FileKind::Html), &wrote), None);
        assert_eq!(
            delivered_video(&d(true, FileKind::Video), &wrote[..1]),
            None
        );
    }

    #[test]
    fn a_run_that_wrote_another_page_delivered_it() {
        let d = |v| DeliverableResponse {
            valid: v == DeliverableValidation::Valid,
            validation: v,
            entry_file: Some("index.html".into()),
            artifact_kind: None,
        };
        let wrote = |files: &[&str]| files.iter().map(|f| (*f).to_owned()).collect::<Vec<_>>();
        let untouched = d(DeliverableValidation::EntryNotTouched);
        assert_eq!(
            other_page(&untouched, &wrote(&["notes.md", "deck.html"])).as_deref(),
            Some("deck.html")
        );
        // Only CSS or notes: the entry warning stands.
        assert_eq!(other_page(&untouched, &wrote(&["a.css", "notes.md"])), None);
        assert_eq!(other_page(&untouched, &[]), None);
        // Any other verdict keeps its own message.
        assert_eq!(
            other_page(&d(DeliverableValidation::Valid), &wrote(&["deck.html"])),
            None
        );
        assert_eq!(
            other_page(
                &d(DeliverableValidation::TypeMismatch),
                &wrote(&["deck.html"])
            ),
            None
        );
        // No entry found: the page it wrote opens in place of a warning.
        let missing = DeliverableResponse {
            entry_file: None,
            ..d(DeliverableValidation::EntryMissing)
        };
        assert_eq!(
            other_page(&missing, &wrote(&["a.css", "pages/home.html"])).as_deref(),
            Some("pages/home.html")
        );
        assert_eq!(other_page(&missing, &wrote(&["a.css"])), None);
    }

    #[test]
    fn a_new_entry_opens_unless_a_tab_shows_it() {
        let d = |v, entry: &str| DeliverableResponse {
            valid: v == DeliverableValidation::Valid,
            validation: v,
            entry_file: Some(entry.into()),
            artifact_kind: Some(FileKind::Html),
        };
        let v = |xs: &[&str]| xs.iter().map(|x| (*x).to_owned()).collect::<Vec<_>>();
        let valid = d(DeliverableValidation::Valid, "cafe-v2.html");
        assert_eq!(
            new_entry(&valid, &v(&["cafe-v2.html"]), &v(&["cafe.html"])).as_deref(),
            Some("cafe-v2.html")
        );
        // In a tab already, or not written by this run: nothing opens.
        assert_eq!(
            new_entry(&valid, &v(&["cafe-v2.html"]), &v(&["cafe-v2.html"])),
            None
        );
        assert_eq!(new_entry(&valid, &v(&["a.css"]), &[]), None);
        // Not delivered, or a film (opened by `delivered_video`): nothing.
        let untouched = d(DeliverableValidation::EntryNotTouched, "cafe-v2.html");
        assert_eq!(new_entry(&untouched, &v(&["cafe-v2.html"]), &[]), None);
        let film = d(DeliverableValidation::Valid, "film.mp4");
        assert_eq!(new_entry(&film, &v(&["film.mp4"]), &[]), None);
    }

    /// "No entry file" warns only with nothing in the preview, and says
    /// what to do, not what went wrong.
    #[test]
    fn no_entry_warns_only_with_nothing_shown() {
        let d = |v| DeliverableResponse {
            valid: v == DeliverableValidation::Valid,
            validation: v,
            entry_file: None,
            artifact_kind: None,
        };
        let missing = d(DeliverableValidation::EntryMissing);
        assert_eq!(deliverable_warning(missing.clone(), true), None);
        let warned = deliverable_warning(missing, false).unwrap();
        assert_eq!(
            deliverable_message(&warned).as_deref(),
            Some(t(T::DeliverableEntryMissing))
        );
        assert!(t(T::DeliverableEntryMissing).starts_with("Open "));
        assert!(!t(T::DeliverableEntryMissing).contains("No entry"));
        // Other verdicts warn whatever is shown; a valid run never does.
        let untouched = d(DeliverableValidation::EntryNotTouched);
        assert_eq!(
            deliverable_warning(untouched.clone(), true),
            Some(untouched)
        );
        assert_eq!(
            deliverable_warning(d(DeliverableValidation::Valid), false),
            None
        );
    }

    /// A Save waits for the page's word on the styles it is to write, and
    /// for no other; one taken out since has its last word.
    #[test]
    fn a_save_takes_the_last_answer_for_its_own_styles() {
        let one = |sel: &str, value: &str, asked: bool| Override {
            el: named(sel),
            prop: "color".into(),
            value: value.into(),
            asked,
            ..Override::default()
        };
        let mut tried = vec![one("h1", "red", true), one("p", "blue", true)];
        let mut now = vec![one("h1", "red", true), one("p", "green", true)];
        assert!(take_answers(&mut tried, &now), "the page did not say");
        now[0].asked = false;
        now[0].unfollowed = true;
        now.push(one("a", "red", true));
        assert!(!take_answers(&mut tried, &now), "waits for another's");
        assert!(tried[0].unfollowed);
        // Set to another value since: what the press had is written.
        assert_eq!(tried[1].value, "blue");
        // It keeps that word once the style is gone from the page.
        assert!(!take_answers(&mut tried, &[]));
        assert!(tried[0].unfollowed);
    }

    /// #704: a script drew the element again between two styles. The one
    /// tried last is written, as one edit, by the selector of now.
    #[test]
    fn a_style_tried_after_a_script_drew_the_element_again_wins() {
        let name = |selector: &str| -> ElementName {
            let sent = serde_json::json!({ "selector": selector, "element": "[data-od-id=\"b\"]" });
            serde_json::from_value(sent).unwrap()
        };
        let (was, now) = (
            name("html > p:nth-of-type(1):not([data-od-remade])"),
            name("[data-od-id=\"b\"]"),
        );
        let tried = |el: &ElementName, prop: &str, value: &str, place| Override {
            el: el.clone(),
            value: value.into(),
            place,
            ..ov("", prop, "Buy")
        };
        let at = |own| {
            Some(ElementPlace {
                own,
                ..ElementPlace::default()
            })
        };
        for (was, now) in [(&was, &now), (&now, &was)] {
            let mut list = Vec::new();
            try_style(&mut list, tried(was, "margin", "0", at(1)));
            try_style(&mut list, tried(was, "color", "red", at(2)));
            try_style(&mut list, tried(now, "color", "blue", None));
            let edits = style_edits(&list);
            assert_eq!(edits.len(), 1, "{edits:?}");
            let edit = &edits[0].edit;
            assert_eq!(edit.style["color"].as_deref(), Some("blue"));
            assert_eq!(edit.style["margin"].as_deref(), Some("0"));
            assert_eq!(edit.selector, now.to_send());
            assert_eq!(edit.expect_place, at(1), "checked at each load");
            let mut alone = vec![tried(was, "color", "red", at(1))];
            try_style(&mut alone, tried(now, "color", "blue", None));
            assert_eq!(alone.len(), 1);
            assert_eq!(alone[0].place, at(1), "also of the one it takes over");
        }
        let one = |el: &ElementName| Inspected {
            el: el.clone(),
            ..Inspected::default()
        };
        assert!(
            !same_inspected(&one(&was), &one(&now)),
            "drawn by its new name"
        );
        assert!(same_inspected(&one(&was), &one(&was)));
    }
}
