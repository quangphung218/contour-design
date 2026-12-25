//! The panel of the Edit button (#666, upstream `ManualEditPanel`): the
//! page's layers, and for the picked element a Style tab (inline style
//! properties, tried on any number of elements and written in one step),
//! Content (text, link, image with upload), Attributes (JSON) and Html (its
//! source HTML), plus delete, undo and redo. Every change is written
//! to the source through `POST source-edits` as a manual version, checked
//! against the tag and text the preview showed; undo and redo restore the
//! version before or after an edit, only while the file is still in the
//! state that edit left (`expectVersionId`).

use super::api;
use super::bridge;
use super::icons::{Glyph, icon};
use super::preview_tools::{drop_sent, panel_head, stepped_overrides, style_edits};
use super::studio::StudioCtx;
use super::tasks::live;
use crate::element_name::{ElementEdit, ElementName, Moved};
use crate::i18n::{T, t, tf};
use crate::manual_model::{self as mm, History, Kind, Step};
use crate::preview_bridge::{self as pb, Alike, Inspected, Layer, Override};
use leptos::prelude::*;
use od_contracts::{
    ElementPlace, ErrorCode, RestoreVersionRequest, RestoreVersionResponse, SourceEdit,
    SourceEditRequest, SourceEditResponse, SourceElementRequest, SourceElementResponse,
};
use std::collections::BTreeMap;

/// Project folder for images uploaded from the Content tab.
const IMAGES_DIR: &str = "assets";
/// Inline style properties the Style tab offers, in order (all reported by
/// the bridge's inspect), and the plain name it shows for each (#696).
const STYLE_PROPS: [(&str, T); 14] = [
    ("color", T::PropColor),
    ("background-color", T::PropBackground),
    ("opacity", T::PropOpacity),
    ("font-family", T::PropFont),
    ("font-size", T::PropFontSize),
    ("font-weight", T::PropWeight),
    ("line-height", T::PropLineHeight),
    ("letter-spacing", T::PropLetterSpacing),
    ("text-align", T::PropAlign),
    ("padding", T::PropPadding),
    ("margin", T::PropMargin),
    ("border-radius", T::PropRadius),
    ("width", T::PropWidth),
    ("height", T::PropHeight),
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tab {
    Content,
    Style,
    Attributes,
    Html,
}

/// Why the panel has no fields for the picked element.
#[derive(Debug, Clone, PartialEq)]
pub enum Unread {
    /// The source does not have it, as the page shows it here (a script of
    /// the page made it, for example): nothing can be written by hand (#692).
    NotInSource(Box<Inspected>),
    /// What failed, in the user's words.
    Failed(String),
}

/// Whether the daemon refused for want of the element in the source.
pub(super) fn not_in_source(e: &api::HttpError) -> bool {
    e.code == Some(ErrorCode::ElementNotInSource)
}

/// Longest text of the page quoted in a request to the AI.
const QUOTE_CHARS: usize = 160;

/// `text` on one line, cut to [`QUOTE_CHARS`].
fn quote(text: &str) -> String {
    let line = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut out: String = line.chars().take(QUOTE_CHARS).collect();
    if out.len() < line.len() {
        out.push('…');
    }
    out
}

/// `request`, after which element it is about when others on the page read
/// the same (#707).
fn with_which(alike: Option<&Alike>, request: &str) -> String {
    let Some(Alike { n, of, near }) = alike else {
        return request.to_owned();
    };
    let (n, of) = (n.to_string(), of.to_string());
    let which = if near.trim().is_empty() {
        tf(T::AskAiWhich, &[&n, &of])
    } else {
        tf(T::AskAiWhichNear, &[&n, &of, &quote(near)])
    };
    format!("{which} {request}")
}

/// What "Ask the AI" puts in the composer for the text `was` of `file`:
/// with the text typed (`now`) a whole request, else one to complete.
pub(super) fn ask_for_text(
    file: &str,
    was: &str,
    now: Option<&str>,
    alike: Option<&Alike>,
) -> String {
    let request = match now {
        Some(now) => tf(T::AskAiTextTo, &[file, &quote(was), now.trim()]),
        None => format!("{} ", tf(T::AskAiText, &[file, &quote(was)])),
    };
    with_which(alike, &request)
}

/// The same for the element `i` of `file`: by its text, else by its path.
fn ask_for_element(file: &str, i: &Inspected) -> String {
    if i.text_only {
        return ask_for_text(file, &i.text, None, i.alike.as_ref());
    }
    let what = if i.text.trim().is_empty() {
        i.el.shown().to_owned()
    } else {
        quote(&i.text)
    };
    let element = format!("<{}> {what}", i.tag);
    let request = format!("{} ", tf(T::AskAiElement, &[file, &element]));
    with_which(i.alike.as_ref(), &request)
}

/// The edit panel's state, kept in [`super::preview_tools::Tools`].
#[derive(Clone, Copy)]
pub struct Manual {
    pub layers: RwSignal<Vec<Layer>>,
    /// The layer list shows; closed each time edit mode starts.
    layers_open: RwSignal<bool>,
    pub selected: RwSignal<Option<ElementName>>,
    /// The picked element as the source has it, once read.
    pub element: RwSignal<Option<Result<SourceElementResponse, Unread>>>,
    pub tab: RwSignal<Tab>,
    pub history: RwSignal<History>,
    pub busy: RwSignal<bool>,
    pub error: RwSignal<Option<String>>,
    // Drafts of the Content, Attributes and Html tabs.
    text: RwSignal<String>,
    href: RwSignal<String>,
    src: RwSignal<String>,
    alt: RwSignal<String>,
    attrs: RwSignal<String>,
    html: RwSignal<String>,
    /// Number of the latest element read; older answers are dropped.
    read_seq: StoredValue<u32>,
    /// Find's match the picked element must hold, until the frame says
    /// whether it does (#563): Find names the element from the source,
    /// and the page's parser may have moved it.
    found_text: StoredValue<Option<String>>,
    /// Which drafts are clean (match the source or were just written).
    book: StoredValue<mm::DraftBook>,
    /// Images uploaded from the Content tab and not written into a page
    /// yet: the server keeps them out of the project until a write takes
    /// them (`drafts`).
    uploaded: StoredValue<Vec<String>>,
    /// The element an image is being uploaded for: it is kept when another
    /// one is picked meanwhile, to take the image.
    uploading: StoredValue<Option<ElementName>>,
    /// The element read at the picked path is not the one the fields'
    /// change was typed for, or its text changed: the user says which
    /// before anything of it is written.
    doubt: RwSignal<bool>,
    /// The control of the panel that had the focus when a write began: the
    /// panel is drawn again after it ([`Self::give_focus_back`]). And whether
    /// the keyboard put it there.
    focused: StoredValue<Option<(String, bool)>>,
    /// Changes not applied that are not in the fields, by file: they come
    /// back with their element or file, and the leave guard lists them.
    kept: RwSignal<BTreeMap<String, KeptFile>>,
}

/// What a file holds that is not applied and not on screen.
#[derive(Clone, Default)]
struct KeptFile {
    /// Its elements with a change typed, the one left last at the end.
    elements: Vec<Kept>,
    /// Styles tried and not written, while another file shows (the shown
    /// file's are `Tools::overrides`).
    styles: Vec<Override>,
}

impl KeptFile {
    fn is_empty(&self) -> bool {
        self.elements.is_empty() && self.styles.is_empty()
    }
}

/// An element with a change typed and not applied, kept while another
/// element, or another file, shows.
#[derive(Clone)]
struct Kept {
    selected: ElementName,
    // Not what was read of it: the page may have changed since.
    drafts: mm::Drafts,
    book: mm::DraftBook,
    tab: Tab,
}

impl Manual {
    pub fn new() -> Self {
        Self {
            layers: RwSignal::new(Vec::new()),
            layers_open: RwSignal::new(false),
            selected: RwSignal::new(None),
            element: RwSignal::new(None),
            tab: RwSignal::new(Tab::Style),
            history: RwSignal::new(History::default()),
            busy: RwSignal::new(false),
            error: RwSignal::new(None),
            text: RwSignal::new(String::new()),
            href: RwSignal::new(String::new()),
            src: RwSignal::new(String::new()),
            alt: RwSignal::new(String::new()),
            attrs: RwSignal::new(String::new()),
            html: RwSignal::new(String::new()),
            read_seq: StoredValue::new(0),
            found_text: StoredValue::new(None),
            book: StoredValue::new(mm::DraftBook::default()),
            uploaded: StoredValue::new(Vec::new()),
            uploading: StoredValue::new(None),
            doubt: RwSignal::new(false),
            focused: StoredValue::new(None),
            kept: RwSignal::new(BTreeMap::new()),
        }
    }

    /// `now` is shown instead of `last`: the layers, selection and history
    /// go. A change typed and not applied for `last`'s element is kept, and
    /// `now`'s comes back. Undo stays with the file it was made on: none.
    pub fn forget(self, last: Option<&str>, now: Option<&str>) {
        self.put_aside(last);
        self.layers.set(Vec::new());
        self.history.update(History::clear);
        self.error.set(None);
        self.bring_back_last(now);
    }

    /// No element is picked: the one that was, in `file`, is kept with what
    /// was typed for it and not applied.
    fn put_aside(self, file: Option<&str>) {
        if let (Some(file), Some(selected)) = (file, self.selected.get_untracked())
            && (self.unapplied() || self.uploading.get_value().as_ref() == Some(&selected))
        {
            let kept = Kept {
                selected,
                drafts: self.drafts(),
                book: self.book.get_value(),
                tab: self.tab.get_untracked(),
            };
            self.kept.update(|k| {
                let elements = &mut k.entry(file.to_owned()).or_default().elements;
                elements.retain(|e| e.selected != kept.selected);
                elements.push(kept);
            });
        }
        // Its element, if its read answers now, is not the next one's.
        self.read_seq.update_value(|n| *n = n.wrapping_add(1));
        self.selected.set(None);
        self.found_text.set_value(None);
        self.element.set(None);
        self.doubt.set(false);
        self.set_drafts(mm::Drafts::default());
        self.book.set_value(mm::DraftBook::default());
    }

    /// `el` of `file` is picked, with what was typed for it before.
    fn pick(self, file: Option<&str>, el: &ElementName) {
        self.put_aside(file);
        if file.is_some_and(|f| self.bring_back(f, |e| e.selected == *el)) {
            self.name_again(el);
        } else {
            self.selected.set(Some(el.clone()));
        }
        self.error.set(None);
    }

    /// The element picked is found by `el` from now on, if a script drew it
    /// again since. It is the same one: nothing is drawn again.
    fn name_again(self, el: &ElementName) {
        self.selected.update_untracked(|s| {
            if s.as_ref() == Some(el) {
                *s = Some(el.clone());
            }
        });
    }

    /// Picks the kept element of `file` left last, if any.
    fn bring_back_last(self, file: Option<&str>) {
        if let Some(file) = file {
            self.bring_back(file, |_| true);
        }
    }

    /// Picks the last kept element of `file` that is `wanted`, its fields as
    /// they were; `false` when none is.
    fn bring_back(self, file: &str, wanted: impl Fn(&Kept) -> bool) -> bool {
        let at = self
            .kept
            .with_untracked(|k| k.get(file)?.elements.iter().rposition(&wanted));
        let Some(at) = at else { return false };
        let mut back = None;
        self.change_kept(file, |k| back = Some(k.elements.remove(at)));
        let Some(k) = back else { return false };
        self.selected.set(Some(k.selected));
        self.set_drafts(k.drafts);
        self.book.set_value(k.book);
        self.tab.set(k.tab);
        true
    }

    /// Changes what is kept for `file`, if anything is; an entry with
    /// nothing left goes.
    fn change_kept(self, file: &str, change: impl FnOnce(&mut KeptFile)) {
        if !self.kept.with_untracked(|k| k.contains_key(file)) {
            return;
        }
        self.kept.update(|k| {
            if let Some(kept) = k.get_mut(file) {
                change(kept);
                if kept.is_empty() {
                    k.remove(file);
                }
            }
        });
    }

    /// The change kept for `el` of `file` goes: the user let it go.
    fn drop_element(self, file: &str, el: &ElementName) {
        self.change_kept(file, |k| k.elements.retain(|e| e.selected != *el));
    }

    /// Keeps the `styles` tried in `file` while another one shows.
    pub fn keep_styles(self, file: &str, styles: Vec<Override>) {
        if !styles.is_empty() {
            self.kept
                .update(|k| k.entry(file.to_owned()).or_default().styles = styles);
        }
    }

    /// The styles kept for `file`, which shows now.
    pub fn take_styles(self, file: &str) -> Vec<Override> {
        let mut out = Vec::new();
        self.change_kept(file, |k| out = std::mem::take(&mut k.styles));
        out
    }

    /// Changes the styles kept for `file`, which does not show.
    pub fn change_styles(self, file: &str, change: impl FnOnce(&mut Vec<Override>)) {
        self.change_kept(file, |k| change(&mut k.styles));
    }

    /// The elements of `file` with a change kept for them, as `Tools::held`.
    pub fn held(self, file: &str, shown: bool) -> Vec<(ElementName, Option<ElementPlace>)> {
        let mut out = Vec::new();
        if shown && let Some(sel) = self.selected.get_untracked() {
            out.push((sel.clone(), self.place_of(&sel)));
            out.push((sel, self.book.with_value(mm::DraftBook::place)));
        }
        self.kept.with_untracked(|k| {
            let Some(kept) = k.get(file) else { return };
            let elements = kept.elements.iter();
            out.extend(elements.map(|e| (e.selected.clone(), e.book.place())));
            let styles = kept.styles.iter();
            out.extend(styles.map(|o| (o.el.clone(), o.place)));
        });
        out
    }

    /// The app wrote `file`: those elements are where `moves` says.
    pub fn follow(self, file: &str, shown: bool, moves: &[Moved]) {
        if shown && let Some(sel) = self.selected.get_untracked() {
            self.book.update_value(|b| b.follow(moves, &sel));
            // The place alone: nothing is drawn again.
            self.element.update_untracked(|e| {
                if let Some(Ok(e)) = e {
                    mm::follow_place(moves, &sel, &mut e.place);
                }
            });
        }
        self.change_kept(file, |k| {
            for e in &mut k.elements {
                e.book.follow(moves, &e.selected);
            }
            for o in &mut k.styles {
                mm::follow_place(moves, &o.el, &mut o.place);
            }
        });
    }

    /// The kept elements of `file`, as `(element, tag)`: a change typed for
    /// each is not applied.
    fn others_unapplied(self, file: &str) -> Vec<(ElementName, String)> {
        self.kept.with(|k| {
            let Some(kept) = k.get(file) else {
                return Vec::new();
            };
            kept.elements
                .iter()
                .filter(|e| e.book.dirty(&e.drafts))
                .map(|e| (e.selected.clone(), e.book.tag().to_owned()))
                .collect()
        })
    }

    /// The frame answered whether the picked element is there (`missing`
    /// or not); `true` when it was Find's pick and does not hold the match:
    /// then none is picked, rather than the wrong one, and no reload asks
    /// again (#563). Once answered, what it holds may change (an edit).
    fn found_answered(self, missing: bool) -> bool {
        let was_found = self.found_text.get_value().is_some();
        self.found_text.set_value(None);
        if was_found && missing {
            self.put_aside(None);
            return true;
        }
        false
    }

    /// Files with a change typed and not applied, `shown` the file on
    /// screen; tracks what the answer depends on.
    pub fn unapplied_files(self, shown: Option<&str>) -> Vec<String> {
        self.track_drafts();
        let mut files: Vec<String> = self.kept.with(|k| k.keys().cloned().collect());
        if let Some(file) = shown
            && self.selected.with(Option::is_some)
            && self.unapplied()
            && !files.iter().any(|f| f == file)
        {
            files.push(file.to_owned());
        }
        files
    }

    /// Whether `el` of `file` is the element in the fields; `shown`: the
    /// file is on screen.
    fn in_fields(self, shown: bool, el: &ElementName) -> bool {
        shown && self.selected.with_untracked(|s| s.as_ref() == Some(el))
    }

    /// A write of `file` saved the drafts `sent` for `part` of the element
    /// `el`: in the fields, or kept (another element or file shows
    /// now), where it goes once nothing is left to apply.
    fn written(self, file: &str, shown: bool, el: &ElementName, part: mm::Part, sent: &mm::Drafts) {
        if self.in_fields(shown, el) {
            self.book.update_value(|book| book.written(part, sent));
            return;
        }
        self.change_kept(file, |k| {
            for e in k.elements.iter_mut().filter(|e| e.selected == *el) {
                e.book.written(part, sent);
            }
            k.elements.retain(|e| e.book.dirty(&e.drafts));
        });
    }

    /// Drops the kept drafts of files `keep` refuses (deleted, or renamed
    /// outside the app); returns those files.
    pub fn drop_gone(self, keep: impl Fn(&str) -> bool) -> Vec<String> {
        let gone: Vec<String> = self
            .kept
            .with_untracked(|k| k.keys().filter(|f| !keep(f)).cloned().collect());
        if !gone.is_empty() {
            self.kept.update(|k| k.retain(|f, _| keep(f)));
        }
        gone
    }

    /// Files renamed or moved in the app (`to` says where a path went):
    /// their kept changes go with them. The shown file's change stays in
    /// the fields: the switch to its new name keeps them (`renamed`).
    pub fn rename(self, to: impl Fn(&str) -> Option<String>) {
        if self
            .kept
            .with_untracked(|k| k.keys().all(|f| to(f).is_none()))
        {
            return;
        }
        self.kept.update(|k| {
            let moved: Vec<(String, String)> =
                k.keys().filter_map(|f| Some((f.clone(), to(f)?))).collect();
            let taken: Vec<(String, KeptFile)> = moved
                .into_iter()
                .filter_map(|(from, next)| Some((next, k.remove(&from)?)))
                .collect();
            k.extend(taken);
        });
    }

    /// The image being uploaded for `el` of `page` came (`src`), or
    /// did not; `shown` is the file on screen now. True when that element is
    /// in the fields and took it, to apply now; else its kept draft takes it,
    /// to apply there (never here).
    fn take_upload(
        self,
        page: &str,
        shown: Option<&str>,
        el: &ElementName,
        src: Option<String>,
    ) -> bool {
        self.uploading.set_value(None);
        if self.in_fields(shown == Some(page), el) {
            let came = src.is_some();
            if let Some(src) = src {
                self.src.set(src);
            }
            return came;
        }
        self.change_kept(page, |k| {
            if let Some(src) = src
                && let Some(e) = k.elements.iter_mut().find(|e| e.selected == *el)
            {
                e.drafts.src = src;
            }
            k.elements.retain(|e| e.book.dirty(&e.drafts));
        });
        false
    }

    /// The page is back from the back-forward cache: its draft session
    /// let the images uploaded here go (`drafts`). A change that put one
    /// in an image's `src`, not written, loses it (`shown`'s fields and
    /// the kept ones); what else was typed stays.
    pub fn session_gone(self, shown: Option<&str>) {
        let gone = self.uploaded.with_value(Clone::clone);
        if gone.is_empty() {
            return;
        }
        self.uploaded.set_value(Vec::new());
        if let Some(page) = shown {
            let mut typed = self.drafts();
            if self
                .book
                .with_value(|b| b.drop_images(&mut typed, page, &gone))
            {
                self.src.set(typed.src);
            }
        }
        let pages: Vec<String> = self.kept.with_untracked(|k| k.keys().cloned().collect());
        for page in pages {
            self.change_kept(&page, |k| {
                for e in &mut k.elements {
                    e.book.drop_images(&mut e.drafts, &page, &gone);
                }
                k.elements.retain(|e| e.book.dirty(&e.drafts));
            });
        }
    }

    /// The user's answer to `doubt`: the change typed is for the element
    /// shown now (`keep`), or goes.
    fn settle(self, keep: bool) {
        let Some(Ok(el)) = self.element.get_untracked() else {
            return;
        };
        let typed = self.drafts();
        let drafts = self
            .book
            .try_update_value(|book| book.read(&typed, &el, keep));
        if let Some(drafts) = drafts {
            self.set_drafts(drafts);
        }
        self.doubt.set(false);
    }

    /// The text of `el` in `file` changed in the page from `before`,
    /// or back: what is typed for it stays that element's. What is typed
    /// for another one (`doubt`) is still the other's.
    pub(super) fn retext(
        self,
        file: &str,
        shown: bool,
        el: &ElementName,
        before: &str,
        text: &str,
    ) {
        if self.in_fields(shown, el) {
            if !self.doubt.get_untracked() {
                let mut typed = self.drafts();
                let was = typed.clone();
                self.book
                    .update_value(|b| b.retext(&mut typed, before, text));
                if typed != was {
                    self.set_drafts(typed);
                }
            }
            self.element.update(|e| {
                // The source keeps its own while a script changes the page's.
                if let Some(Ok(el)) = e
                    && !el.text_by_script
                {
                    el.text = mm::one_line(text);
                }
            });
            return;
        }
        self.change_kept(file, |k| {
            for e in k.elements.iter_mut().filter(|e| e.selected == *el) {
                e.book.retext(&mut e.drafts, before, text);
            }
        });
    }

    /// The app wrote `edits` to `file`: what is typed for those elements is
    /// still theirs.
    fn wrote(self, file: &str, shown: bool, edits: &[ElementEdit]) {
        for ElementEdit { el, edit } in edits {
            if self.in_fields(shown, el) {
                if !self.doubt.get_untracked() {
                    self.book.update_value(|b| b.wrote(edit));
                }
            } else {
                self.change_kept(file, |k| {
                    for e in k.elements.iter_mut().filter(|e| e.selected == *el) {
                        e.book.wrote(edit);
                    }
                });
            }
        }
    }

    /// A write or an upload begins: notes the control of the panel with the
    /// focus. With the focus on nothing, the one noted before stays: the
    /// upload before this write turned it off, and the focus is still due.
    fn keep_focus(self) {
        let Some(el) = document()
            .active_element()
            .filter(|el| el.tag_name() != "BODY")
        else {
            return;
        };
        let in_panel = el
            .closest("[data-testid=tool-panel]")
            .is_ok_and(|panel| panel.is_some());
        let by_key = el.matches(":focus-visible").unwrap_or(true);
        self.focused.set_value(
            el.get_attribute("data-testid")
                .filter(|_| in_panel)
                .map(|testid| (testid, by_key)),
        );
    }

    /// The panel was drawn again: the focus, if it went to the page's body,
    /// goes back to the control it was on, or to the open tab while that
    /// control is off. `last`: nothing more is drawn after this.
    ///
    /// The panel scrolls to it only for the keyboard: under a pointer it would
    /// take away the button pressed next.
    ///
    /// Not while a write is on its way: a read that lands then finds the
    /// control pressed off, and the focus would go to the tab for good. The
    /// end of the write calls this again.
    fn give_focus_back(self, last: bool) {
        if self.busy.try_get_untracked() != Some(false) {
            return;
        }
        let Some((testid, by_key)) = self.focused.get_value() else {
            return;
        };
        if last {
            self.focused.set_value(None);
        }
        request_animation_frame(move || {
            use wasm_bindgen::JsCast;
            if self.busy.try_get_untracked() != Some(false) {
                return;
            }
            let lost = document()
                .active_element()
                .is_none_or(|el| el.tag_name() == "BODY" || el.has_attribute("disabled"));
            if !lost {
                return;
            }
            let find = |css: &str| document().query_selector(css).ok().flatten();
            let to = find(&format!("[data-testid=\"{testid}\"]:not(:disabled)"))
                .or_else(|| find("[data-testid=tool-panel] [role=tab][aria-selected=true]"))
                .or_else(|| find("[data-testid=tool-panel]"));
            if let Some(el) = to.and_then(|el| el.dyn_into::<web_sys::HtmlElement>().ok()) {
                let options = web_sys::FocusOptions::new();
                options.set_prevent_scroll(!by_key);
                let _ = el.focus_with_options(&options);
            }
        });
    }

    /// A write of the shown file (from this panel, or a text typed in the
    /// page), for Undo: each one names the version the next one expects.
    pub(super) fn record(
        self,
        label: &str,
        r: &SourceEditResponse,
        edits: &[ElementEdit],
        moved: Vec<Moved>,
    ) {
        let edited = ElementEdit::to_send(edits);
        let moves = edited.iter().any(|e| e.outer_html.is_some() || e.remove);
        if let Some(before) = r.previous_version_id.clone() {
            self.history.update(|h| {
                h.record(Step {
                    label: label.to_owned(),
                    before,
                    after: r.version.id.clone(),
                    texts: super::preview_tools::text_steps(edits),
                    followed: moved,
                    edits: if moves { Vec::new() } else { edited },
                });
            });
        }
    }

    fn drafts(self) -> mm::Drafts {
        mm::Drafts {
            text: self.text.get_untracked(),
            href: self.href.get_untracked(),
            src: self.src.get_untracked(),
            alt: self.alt.get_untracked(),
            attrs: self.attrs.get_untracked(),
            html: self.html.get_untracked(),
        }
    }

    /// Subscribes the running effect to the typed fields.
    fn track_drafts(self) {
        self.text.track();
        self.href.track();
        self.src.track();
        self.alt.track();
        self.attrs.track();
        self.html.track();
    }

    /// The picked element has a change typed and not applied.
    pub fn unapplied(self) -> bool {
        let typed = self.drafts();
        self.book
            .try_with_value(|book| book.dirty(&typed))
            .unwrap_or(false)
    }

    fn set_drafts(self, d: mm::Drafts) {
        self.text.set(d.text);
        self.href.set(d.href);
        self.src.set(d.src);
        self.alt.set(d.alt);
        self.attrs.set(d.attrs);
        self.html.set(d.html);
    }

    /// Where the source has `el`, when it is the element picked and
    /// read.
    pub(super) fn place_of(self, el: &ElementName) -> Option<ElementPlace> {
        if !self.in_fields(true, el) {
            return None;
        }
        self.element
            .with_untracked(|el| el.as_ref()?.as_ref().ok()?.place)
    }

    /// The panel says that no text can be typed in the picked element: the
    /// source does not have it, or a script changes its text.
    pub(super) fn picked_by_script(self) -> bool {
        self.element.with_untracked(|el| match el {
            Some(Ok(el)) => el.text_by_script,
            Some(Err(why)) => matches!(why, Unread::NotInSource(_)),
            None => false,
        })
    }

    /// The picked element is read, and the page shows what the source has in
    /// it. Else it is not taken out or written whole: the page does not show
    /// all that would go.
    fn whole(self) -> bool {
        self.element
            .with(|el| matches!(el, Some(Ok(el)) if !el.text_by_script))
    }

    /// `el` is the element picked, read, and a script changes its text.
    pub(super) fn scripted(self, el: &ElementName) -> bool {
        self.in_fields(true, el)
            && self
                .element
                .with_untracked(|el| matches!(el, Some(Ok(el)) if el.text_by_script))
    }

    /// A change is typed, and `el` is not the element it was typed for.
    fn doubts(self, el: &SourceElementResponse) -> bool {
        let typed = self.drafts();
        self.book.with_value(|b| b.dirty(&typed) && !b.is_for(el))
    }

    /// `el` is what the panel shows, read again: at most its place in the
    /// source changed. Then nothing is drawn again, so a field being typed
    /// in stays; only the place is taken.
    fn only_moved(self, el: &SourceElementResponse) -> bool {
        let Some(Ok(was)) = self.element.get_untracked() else {
            return false;
        };
        let here = SourceElementResponse {
            place: was.place,
            ..el.clone()
        };
        if was != here {
            return false;
        }
        // The page is older than the file: it loads again soon, and the
        // place known before is the element's until then.
        if el.place.is_none() || el.place == was.place {
            return true;
        }
        let doubt = self.doubts(el);
        if self.doubt.get_untracked() != doubt {
            self.doubt.set(doubt);
        }
        if !doubt && let Some(place) = el.place {
            self.book.update_value(|b| b.moved(place));
        }
        self.element.update_untracked(|e| {
            if let Some(Ok(e)) = e {
                e.place = el.place;
            }
        });
        true
    }

    /// Fills the drafts from a read of the picked element. A read again of
    /// the same one (a new pick starts a new book) keeps what the user
    /// changed since the fields were last clean, also when a read between
    /// did not find the element (an agent halfway through the file).
    /// A change typed for what looks like another element is not taken as
    /// this one's ([`mm::DraftBook::is_for`]): [`Self::settle`] says.
    fn fill(self, el: &SourceElementResponse) {
        let typed = self.drafts();
        let doubt = self.doubts(el);
        self.doubt.set(doubt);
        if doubt {
            return;
        }
        let drafts = self
            .book
            .try_update_value(|book| book.read(&typed, el, true))
            .unwrap_or_else(|| mm::Drafts::of(el));
        self.set_drafts(drafts);
    }
}

impl StudioCtx {
    /// Edit mode starts: the Style tab first, the layer list closed, and
    /// the element left last with a change not applied, if any.
    pub(super) fn enter_edit(self) {
        let m = self.tools.manual;
        m.error.set(None);
        m.layers_open.set(false);
        if m.selected.with_untracked(Option::is_none) {
            m.tab.set(Tab::Style);
            m.bring_back_last(self.active_untracked().as_deref());
        }
        // An element picked here before (its draft kept over a file
        // switch) is outlined and read again.
        self.manual_ready();
    }

    /// No element is picked; what was typed for it is kept. The frame's
    /// outline goes.
    pub(super) fn manual_deselect(self) {
        self.tools
            .manual
            .put_aside(self.active_untracked().as_deref());
        bridge::post_main(&pb::mark(None, false));
    }

    /// Esc in edit mode, one step back: from the element picked to none,
    /// then out of the mode. (Esc in a text being typed ends the typing, in
    /// the bridge.) `in_page`: the key was pressed in the page.
    pub(super) fn edit_back(self, in_page: bool) {
        if self.tools.manual.selected.with_untracked(Option::is_none) {
            self.leave_edit();
            return;
        }
        self.manual_deselect();
        if !in_page {
            // The control that had the focus went with the element.
            super::focus::focus_testid_next_frame("tool-panel");
        }
    }

    /// Out of edit mode, the focus on its button.
    pub(super) fn leave_edit(self) {
        self.set_tool(None);
        super::focus::focus_testid_next_frame("edit-mode");
    }

    /// Types in the text of `el` in the page, as a double-click does.
    fn type_in(self, el: &ElementName) {
        bridge::focus_main();
        bridge::post_main(&pb::text_start(el));
    }

    /// A new document in the frame (after an edit, an undo, a live
    /// reload): read the layers and the picked element again.
    pub(super) fn manual_ready(self) {
        bridge::post_main(&pb::layers_request());
        let m = self.tools.manual;
        if let Some(sel) = m.selected.get_untracked() {
            if let Some(text) = m.found_text.get_value() {
                // Still to be told whether it holds Find's match: ask so.
                bridge::post_main(&pb::mark_picked(&sel, true, Some(&text)));
                bridge::post_main(&pb::inspect_holding(&sel, &text));
            } else {
                bridge::post_main(&pb::mark_picked(&sel, false, None));
                bridge::post_main(&pb::inspect(&sel));
            }
        }
    }

    /// An element picked in the preview, or in the panel (`scroll`: it may
    /// be out of view). A pick in the preview moves nothing: the second
    /// click of a double one must land on the same text. What was typed for
    /// the element left is kept; the same one picked again keeps its fields.
    pub(super) fn manual_select(self, el: &ElementName, scroll: bool) {
        let m = self.tools.manual;
        if m.in_fields(true, el) {
            m.found_text.set_value(None);
            m.name_again(el);
        } else {
            m.pick(self.active_untracked().as_deref(), el);
        }
        bridge::post_main(&pb::mark_picked(el, scroll, None));
        self.inspect(el);
    }

    /// Find's pick of `selector`, which must hold the match `text`: the
    /// frame answers missing for another element, and then none is
    /// picked (#563).
    pub(super) fn manual_select_found(self, selector: &str, text: &str) {
        let m = self.tools.manual;
        let el = ElementName::of_source(selector);
        m.pick(self.active_untracked().as_deref(), &el);
        m.found_text.set_value(Some(text.to_owned()));
        bridge::post_main(&pb::mark_picked(&el, true, Some(text)));
        self.tools.extracted.set(None);
        bridge::post_main(&pb::inspect_holding(&el, text));
    }

    /// The frame answered the inspect of the picked element: read it from
    /// the source, as the preview showed it.
    pub(super) fn manual_inspected(self, i: &Inspected) {
        let m = self.tools.manual;
        if !m.in_fields(true, &i.el) {
            return;
        }
        if m.found_answered(i.missing) {
            bridge::post_main(&pb::mark(None, false));
            return;
        }
        if i.missing {
            m.element
                .set(Some(Err(Unread::Failed(t(T::ManualMissing).to_owned()))));
            return;
        }
        let Some(file) = self.active_untracked() else {
            return;
        };
        m.read_seq.update_value(|n| *n = n.wrapping_add(1));
        let seq = m.read_seq.get_value();
        let shown = i.clone();
        let path = format!("{}/source-element", self.base());
        self.tasks.spawn(async move {
            let mut waited = false;
            let res = loop {
                let Some(text) = self.tools.source_print(&file, &shown.el, &shown.text) else {
                    return;
                };
                let req = SourceElementRequest {
                    file: file.clone(),
                    selector: shown.el.to_send(),
                    expect_tag: Some(shown.tag.clone()),
                    expect_text: Some(text),
                    page: Some(self.tools.page_tag()),
                    place_only: false,
                };
                let res = api::post::<_, SourceElementResponse>(&path, &req).await;
                if m.read_seq.try_get_value() != Some(seq) {
                    return;
                }
                // The user may have typed that text, and its write is on its
                // way: no script did, so it is read again after that.
                if waited || !res.as_ref().is_ok_and(|el| el.text_by_script) {
                    break res;
                }
                waited = true;
                self.tools.write_turn().ready().await;
                if m.read_seq.try_get_value() != Some(seq) {
                    return;
                }
            };
            let res = res.map_err(|e| {
                if not_in_source(&e) {
                    // The page types in it no more; a text already being
                    // changed there goes on, and its write says the same.
                    bridge::post_main(&pb::not_in_source(&shown.el));
                    Unread::NotInSource(Box::new(shown.clone()))
                } else {
                    Unread::Failed(self.failed_to(T::ManualReadFailed, &e))
                }
            });
            // A read again of the same source (a reload, a key claimed)
            // keeps what the user typed; a changed element refills.
            if let Ok(el) = &res {
                self.tools
                    .place_styles(&shown.el, el.place, el.text_by_script);
                // Its text is not typed in; what its start tag says is
                // still changed.
                bridge::post_main(&if el.text_by_script {
                    pb::not_in_source(&shown.el)
                } else {
                    pb::in_source(&shown.el)
                });
            }
            if !res.as_ref().is_ok_and(|el| m.only_moved(el)) {
                if let Ok(el) = &res {
                    m.fill(el);
                }
                let _ = m.element.try_set(Some(res));
            }
            m.give_focus_back(true);
        });
    }

    /// Puts `request` in the composer, after what the user typed there, and
    /// shows the chat. The user completes and sends it.
    pub(super) fn ask_ai(self, request: &str) {
        self.draft
            .update(|d| *d = crate::chat::seed_draft(d, request));
        // Folded, or behind the preview in a phone-width window.
        self.chat.collapsed.set(false);
        self.pane.set(super::studio::NarrowPane::Chat);
        super::focus::focus_testid_next_frame("composer");
    }

    /// The picked element as the panel read it: what every write expects.
    /// Not as the page shows it now, which may be loaded again since with
    /// another element at that path.
    fn manual_target(self) -> Option<ElementEdit> {
        let m = self.tools.manual;
        let sel = m.selected.get_untracked()?;
        let Some(Ok(el)) = m.element.get_untracked() else {
            return None;
        };
        let edit = SourceEdit {
            expect_tag: Some(el.tag),
            expect_text: Some(el.text),
            expect_place: el.place,
            ..SourceEdit::default()
        };
        Some(ElementEdit::new(sel, edit))
    }

    /// Writes `edits` as one manual version and records it for undo;
    /// `part` names the drafts it sends, clean once it is saved. `after`
    /// hears whether it was written, and whether its file is still shown.
    fn manual_write(
        self,
        edits: Vec<ElementEdit>,
        label: String,
        part: mm::Part,
        after: impl FnOnce(bool, bool) + 'static,
    ) {
        let Some(file) = self.active_untracked() else {
            return;
        };
        let m = self.tools.manual;
        if edits.is_empty() || m.busy.get_untracked() {
            return;
        }
        m.keep_focus();
        m.busy.set(true);
        m.error.set(None);
        let file_now = file.clone();
        let tools = self.tools;
        let picked = m.selected.get_untracked().unwrap_or_default();
        // As sent: what is typed while it saves is not written yet.
        let sent = m.drafts();
        // An image uploaded for this element and written now is the
        // page's: the server takes it in the same step as the write, so
        // no release of this page's drafts can delete it after.
        let claim: Vec<String> = if part == mm::Part::Content {
            m.uploaded.with_value(|u| {
                u.iter()
                    .filter(|p| mm::relative_url(&file_now, p) == sent.src)
                    .cloned()
                    .collect()
            })
        } else {
            Vec::new()
        };
        let to_send = ElementEdit::to_send(&edits);
        let version_label = mm::version_label(&to_send, &label, self.shown_slide_untracked());
        let mut req = SourceEditRequest {
            file,
            edits: to_send,
            label: Some(version_label),
            claim: claim.clone(),
            held: Vec::new(),
            page: None,
        };
        let file = req.file.clone();
        let (base, session) = (self.base(), self.draft_session.get_value());
        // The write lands even if the Studio is left meanwhile; the panel
        // shows it only while the Studio is there. One that puts a draft's
        // image in the page holds the page's release until it is done, as
        // a comment being sent does: else the release could delete the
        // image before the write takes it.
        let sends = self.shell.draft_sends;
        let holds = !claim.is_empty();
        if holds {
            sends.update_value(|s| s.begin(&session));
        }
        let path = format!("{base}/source-edits");
        let turn = tools.write_turn();
        let work = async move {
            turn.ready().await;
            let held = self.held_places(&req.file);
            req.held = held.to_send();
            req.page = tools.shown_page();
            let res = api::post::<_, SourceEditResponse>(&path, &req).await;
            if holds && sends.try_update_value(|s| s.end(&session)) == Some(true) {
                super::drafts::release(&base, &session);
            }
            (res, held, turn)
        };
        self.tasks.spawn_then(work, move |(res, held, turn)| {
            // Another file shown meanwhile: the panel, its history and its
            // selection are that file's; only `file`'s kept draft follows.
            let shown = self.active_untracked().as_deref() == Some(file.as_str());
            let ok = res.is_ok();
            match res {
                Ok(r) => {
                    // The image it took is the project's now: listed.
                    if holds {
                        self.refresh_files();
                    }
                    let moved = held.moved(&r.followed);
                    if shown {
                        m.record(&label, &r, &edits, moved.clone());
                    }
                    tools.page_written(&r, &edits);
                    tools.saved(&r.file.path, r.version.version);
                    m.wrote(&file, shown, &edits);
                    self.follow_places(&file, &moved);
                    m.written(&file, shown, &picked, part, &sent);
                    m.uploaded
                        .update_value(|u| u.retain(|p| !claim.contains(p)));
                }
                Err(e) => {
                    let why = self.failed_to(T::ManualApplyFailed, &e);
                    if shown {
                        m.error.set(Some(why));
                    } else {
                        self.notice.set(Some(why));
                    }
                }
            }
            after(ok, shown);
            m.busy.set(false);
            drop(turn);
            // Written: the element is read again.
            m.give_focus_back(!ok || m.selected.with_untracked(Option::is_none));
        });
    }

    fn manual_edit(self, change: impl FnOnce(&mut SourceEdit), label: T, part: mm::Part) {
        let Some(mut edit) = self.manual_target() else {
            return;
        };
        change(&mut edit.edit);
        self.manual_write(vec![edit], t(label).to_owned(), part, |_, _| {});
    }

    fn manual_save_content(self) {
        let m = self.tools.manual;
        if m.doubt.get_untracked() {
            return;
        }
        let Some(Ok(el)) = m.element.get_untracked() else {
            return;
        };
        let kind = Kind::of(&el.tag, el.text_only);
        let attr = |name: &str| {
            el.attributes
                .iter()
                .find(|a| a.name == name)
                .map(|a| a.value.clone())
                .unwrap_or_default()
        };
        let text = m.text.get_untracked();
        let mut attributes = BTreeMap::new();
        let mut set = |name: &str, value: String| {
            if value != attr(name) {
                attributes.insert(name.to_owned(), (!value.is_empty()).then_some(value));
            }
        };
        match kind {
            Kind::Link => set("href", m.href.get_untracked()),
            Kind::Image => {
                set("src", m.src.get_untracked());
                set("alt", m.alt.get_untracked());
            }
            _ => {}
        }
        let new_text = (matches!(kind, Kind::Text) || (kind == Kind::Link && el.text_only))
            && text.trim() != el.text;
        if attributes.is_empty() && !new_text {
            return;
        }
        let Some(mut edit) = self.manual_target() else {
            return;
        };
        edit.edit.attributes = attributes;
        if !new_text {
            self.manual_write(
                vec![edit],
                t(T::ManualApplyContent).to_owned(),
                mm::Part::Content,
                |_, _| {},
            );
            return;
        }
        // Shown at once, so a style tried on this element or around it is
        // told the text it goes with now; put back if the write fails.
        let (picked, was) = (edit.el.clone(), el.text.clone());
        if !m.busy.get_untracked() {
            bridge::post_main(&pb::text_set(&picked, text.trim()));
        }
        edit.edit.text = Some(text);
        self.manual_write(
            vec![edit],
            t(T::ManualApplyContent).to_owned(),
            mm::Part::Content,
            move |ok, shown| {
                if !ok && shown {
                    bridge::post_main(&pb::text_set(&picked, &was));
                }
            },
        );
    }

    /// Writes every style tried on the shown page, whatever element it is
    /// on, as one version. One tried while it saves stays to write.
    fn manual_save_style(self) {
        let sent = self.tools.overrides.get_untracked();
        let Some(file) = self.active_untracked() else {
            return;
        };
        let tools = self.tools;
        let load = tools.frame_id();
        self.manual_write(
            style_edits(&sent),
            t(T::ManualApplyStyle).to_owned(),
            mm::Part::None,
            move |ok, shown| {
                if !ok {
                    return;
                }
                tools.change_overrides(&file, shown, |list| drop_sent(list, &sent));
                if !shown {
                    return;
                }
                tools.extracted.set(None);
                // The page loaded again before the answer: the styles were
                // put back on it, over the same ones from the source.
                if tools.frame_id() != load {
                    for o in &sent {
                        bridge::post_main(&pb::inspect_reset(&o.el, &o.prop));
                    }
                }
            },
        );
    }

    fn manual_save_attributes(self) {
        let m = self.tools.manual;
        if m.doubt.get_untracked() {
            return;
        }
        let Some(Ok(el)) = m.element.get_untracked() else {
            return;
        };
        match mm::attribute_changes(&el.attributes, &m.attrs.get_untracked()) {
            Ok(changes) if changes.is_empty() => {}
            Ok(changes) => self.manual_edit(
                |e| e.attributes = changes,
                T::ManualApplyAttributes,
                mm::Part::Attributes,
            ),
            Err(e) => m.error.set(Some(tf(T::ManualInvalidAttributes, &[&e]))),
        }
    }

    fn manual_save_html(self) {
        if self.tools.manual.doubt.get_untracked() {
            return;
        }
        let html = self.tools.manual.html.get_untracked();
        self.manual_edit(
            |e| e.outer_html = Some(html),
            T::ManualApplyHtml,
            mm::Part::Html,
        );
    }

    fn manual_delete(self) {
        let m = self.tools.manual;
        let Some(mut edit) = self.manual_target() else {
            return;
        };
        edit.edit.remove = true;
        let picked = edit.el.clone();
        self.manual_write(
            vec![edit],
            t(T::ManualDelete).to_owned(),
            mm::Part::None,
            move |ok, shown| {
                // What was typed for it goes with it.
                if ok && m.in_fields(shown, &picked) {
                    m.put_aside(None);
                    bridge::post_main(&pb::mark(None, false));
                }
            },
        );
    }

    /// Restores the version before (`undo`) or after the last step.
    pub(super) fn manual_history(self, undo: bool) {
        let m = self.tools.manual;
        if self.active_untracked().is_none() || m.busy.get_untracked() {
            return;
        }
        m.keep_focus();
        m.busy.set(true);
        m.error.set(None);
        // A text typed in the page just now is the last step: it first. The
        // press may be handled before the messages that tell of it: they
        // came before this timer, so they are read by then.
        if self.after_typing(undo) {
            return;
        }
        self.tasks
            .spawn_then(gloo_timers::future::TimeoutFuture::new(0), move |()| {
                if !self.after_typing(undo) {
                    self.restore_step(undo);
                }
            });
    }

    /// [`Self::manual_history`], no text being typed.
    fn restore_step(self, undo: bool) {
        let m = self.tools.manual;
        let Some(file) = self.active_untracked() else {
            m.busy.set(false);
            return;
        };
        let tools = self.tools;
        let turn = tools.write_turn();
        let base = self.base();
        // The texts of the step, shown before the version comes back: a
        // style tried around one is told the text it goes with from now on,
        // and is put back on the version.
        let show = move |file: &str, texts: &[mm::TextStep], undo: bool| {
            for s in texts {
                let (was, text) = if undo {
                    (&s.after, &s.before)
                } else {
                    (&s.before, &s.after)
                };
                bridge::post_main(&pb::text_set(&s.el, text));
                // The page may still load, and not hear it: the styles tried
                // are told here too.
                tools
                    .overrides
                    .update(|list| stepped_overrides(list, &s.el, was, text));
                m.retext(file, true, &s.el, was, text);
            }
        };
        let work = async move {
            turn.ready().await;
            // The page says how the styles tried around a text read once it
            // is put back: not while it still loads after the step before.
            if tools.overrides.try_with_untracked(|l| !l.is_empty()) == Some(true) {
                tools.frame_ready().await;
            }
            // The step as the write before left it. None with the Studio
            // gone, or another file shown: its history went too.
            let step = m
                .history
                .try_with_untracked(|h| if undo { h.to_undo() } else { h.to_redo() }.cloned())
                .flatten()
                .filter(|_| self.active_untracked().as_deref() == Some(file.as_str()))?;
            let moves = step.moves(undo);
            let (to, expect) = if undo {
                (step.before, step.after)
            } else {
                (step.after, step.before)
            };
            show(&file, &step.texts, undo);
            let url = format!(
                "{base}/files/{}/versions/{}/restore",
                api::file_path(&file),
                api::seg(&to)
            );
            // Also those of changes begun after the step.
            let held = self.held_places(&file);
            let req = RestoreVersionRequest {
                prompt: None,
                expect_version_id: Some(expect),
                held: held.to_send(),
                edits: step.edits,
            };
            let answer = tools.restoring();
            let res = api::post::<_, RestoreVersionResponse>(&url, &req).await;
            let res = res.map(|r| (held.moved(&r.followed), r));
            Some((file, step.texts, moves, res, (turn, answer)))
        };
        self.tasks.spawn_then(work, move |done| {
            let Some((file, texts, moves, res, turn)) = done else {
                m.busy.set(false);
                m.give_focus_back(true);
                return;
            };
            // Another file shown meanwhile: the history is that file's.
            let shown = self.active_untracked().as_deref() == Some(file.as_str());
            match res {
                // The fields follow the restored source on its read,
                // except what was typed and not applied.
                Ok((moved, r)) => {
                    // The banner names the version the restore wrote.
                    self.tools.saved(&r.file.path, r.version.version);
                    self.follow_places(&file, &moves);
                    self.follow_places(&file, &moved);
                    // A restore of another slide order moved the comments.
                    self.reload_comments();
                    if shown {
                        m.history
                            .update(|h| if undo { h.undone() } else { h.redone() });
                    }
                }
                Err(e) => {
                    let why = self.failed_to(T::ManualHistoryFailed, &e);
                    if shown {
                        show(&file, &texts, !undo);
                        m.error.set(Some(why));
                    } else {
                        self.notice.set(Some(why));
                    }
                }
            }
            m.busy.set(false);
            drop(turn);
            m.give_focus_back(m.selected.with_untracked(Option::is_none));
            if shown {
                self.reload_preview();
            }
        });
    }

    fn manual_upload(self, file: web_sys::File) {
        let m = self.tools.manual;
        let (Some(page), Some(picked)) = (self.active_untracked(), m.selected.get_untracked())
        else {
            return;
        };
        m.keep_focus();
        m.busy.set(true);
        m.uploading.set_value(Some(picked.clone()));
        // As this page's draft's: until a write takes it, it is no part of
        // the project, and it goes with the page (`drafts`).
        let session = self.draft_session.get_value();
        self.tasks.spawn(async move {
            match super::files_panel::upload(
                self,
                T::ManualUploadFailed,
                vec![file],
                IMAGES_DIR,
                Some(&session),
            )
            .await
            {
                Ok(paths) => {
                    m.busy.set(false);
                    self.refresh_files();
                    let src = paths.first().map(|path| {
                        m.uploaded.update_value(|u| u.push(path.clone()));
                        mm::relative_url(&page, path)
                    });
                    let shown = self.active_untracked();
                    if m.take_upload(&page, shown.as_deref(), &picked, src) {
                        self.manual_save_content();
                    }
                    // Nothing to write: the element went, or is not picked.
                    m.give_focus_back(false);
                }
                Err(e) => {
                    m.busy.set(false);
                    m.give_focus_back(false);
                    m.take_upload(&page, self.active_untracked().as_deref(), &picked, None);
                    m.error.set(Some(e));
                }
            }
        });
    }
}

fn kind_glyph(kind: &str) -> Glyph {
    match kind {
        "link" => Glyph::Link,
        "image" => Glyph::Image,
        "text" => Glyph::EditText,
        _ => Glyph::Board,
    }
}

/// What the panel draws of the element read. Read again with another text
/// after a write, an Undo or a reload, it is drawn as it is: the fields follow
/// their signals. Drawn anew, WebKit scrolled the panel to its top and both
/// engines replaced Apply: a press at that moment missed its button.
#[derive(Clone, PartialEq, Eq)]
struct Drawn {
    el: Option<ElementName>,
    tag: String,
    text_only: bool,
    /// A script changes its text (#705).
    text_by_script: bool,
}

impl Drawn {
    fn of(picked: Option<ElementName>, el: &SourceElementResponse) -> Self {
        Self {
            el: picked,
            tag: el.tag.clone(),
            text_only: el.text_only,
            text_by_script: el.text_by_script,
        }
    }
}

#[component]
pub fn ManualEditPanel(ctx: StudioCtx) -> impl IntoView {
    let m = ctx.tools.manual;
    let layers = move || {
        let list = m.layers.get();
        if list.is_empty() {
            return view! { <p class="empty small">{t(T::ManualNoLayers)}</p> }.into_any();
        }
        list.into_iter()
            .map(|l| {
                let sel = l.el.clone();
                let (sel_type, sel_enter) = (sel.clone(), sel.clone());
                let is_selected = {
                    let sel = sel.clone();
                    move || m.selected.with(|s| s.as_ref() == Some(&sel))
                };
                let name = if l.label.trim().is_empty() {
                    format!("<{}>", l.tag)
                } else {
                    l.label.clone()
                };
                view! {
                    <li>
                        <button
                            class="layer"
                            class:selected=is_selected
                            class:hidden-layer=l.hidden
                            data-testid="manual-layer"
                            data-kind=l.kind.clone()
                            title=l.el.shown().to_owned()
                            style=format!("padding-left:calc(var(--space-2) + {}px)", l.depth.min(12) * 12)
                            on:click=move |_| ctx.manual_select(&sel, true)
                            on:dblclick=move |_| ctx.type_in(&sel_type)
                            // Enter picks; on the one picked, it types in it.
                            on:keydown=move |ev| {
                                if ev.key() == "Enter" && !ev.repeat() && m.in_fields(true, &sel_enter) {
                                    ev.prevent_default();
                                    ctx.type_in(&sel_enter);
                                }
                            }
                        >
                            {icon(kind_glyph(&l.kind))}
                            <span class="layer-name">{name}</span>
                            <span class="mono subtle small">{l.tag.clone()}</span>
                            {l.hidden.then(|| view! { <span class="badge">{t(T::ManualHidden)}</span> })}
                        </button>
                    </li>
                }
            })
            .collect_view()
            .into_any()
    };
    let tab_button = move |tab: Tab, label: T, testid: &'static str| {
        view! {
            <button
                class="seg"
                role="tab"
                data-testid=testid
                aria-selected=move || (m.tab.get() == tab).to_string() tabindex=move || super::focus::roving(m.tab.get() == tab)
                class:active=move || m.tab.get() == tab
                on:click=move |_| m.tab.set(tab)
            >
                {t(label)}
            </button>
        }
    };
    // Elements left with a change typed and not applied: a click goes back.
    let others = move || {
        let file = ctx.active()?;
        let list = m.others_unapplied(&file);
        (!list.is_empty()).then(|| {
            view! {
                <div class="row wrap manual-others" data-testid="manual-others">
                    <span class="small subtle">{t(T::ManualUnapplied)}</span>
                    {list
                        .into_iter()
                        .map(|(sel, tag)| {
                            let (title, gone) = (sel.shown().to_owned(), sel.clone());
                            let file = file.clone();
                            view! {
                                <span class="manual-other">
                                <button class="btn small mono" data-testid="manual-other" title=title
                                    on:click=move |_| ctx.manual_select(&sel, true)>
                                    {format!("<{tag}>")}
                                </button>
                                <button class="chip-x" data-testid="manual-other-discard"
                                    title=t(T::Discard) aria-label=format!("{}: <{tag}>", t(T::Discard))
                                    on:click=move |_| {
                                        m.drop_element(&file, &gone);
                                        // The button goes with its change.
                                        super::focus::focus_testid_next_frame("tool-panel");
                                    }>
                                    {icon(Glyph::Close)}
                                </button>
                                </span>
                            }
                        })
                        .collect_view()}
                </div>
            }
        })
    };
    let drawn = Memo::new(move |_| {
        let picked = m.selected.get();
        m.element.with(|e| {
            Some(match e.as_ref()? {
                Ok(el) => Ok(Drawn::of(picked, el)),
                Err(e) => Err(e.clone()),
            })
        })
    });
    let can_undo = move || m.history.with(|h| h.to_undo().is_some()) || ctx.tools.text_pending();
    let can_redo = move || m.history.with(|h| h.to_redo().is_some());
    view! {
        {panel_head(ctx, t(T::Edit).to_owned())}
        // Above what scrolls: a write that failed must be seen, as the page
        // still shows the text typed.
        {move || m.error.get().map(|e| view! { <p class="error-text small manual-error" role="alert" data-testid="manual-error">{e}</p> })}
        <super::preview_tools::ToolStatus ctx=ctx/>
        <div class="tool-body manual-edit" data-testid="manual-edit-panel">
            <section class="manual-section">
                <button
                    class="layers-toggle"
                    data-testid="manual-layers-toggle"
                    aria-expanded=move || m.layers_open.get().to_string()
                    on:click=move |_| m.layers_open.update(|o| *o = !*o)
                >
                    {move || icon(if m.layers_open.get() { Glyph::ChevronDown } else { Glyph::ChevronRight })}
                    <span class="grow">{t(T::ManualLayers)}</span>
                    <span class="subtle small">{move || m.layers.with(Vec::len)}</span>
                </button>
                <Show when=move || m.layers_open.get()>
                    <ul class="layer-list" data-testid="manual-layers">{layers}</ul>
                </Show>
            </section>
            {others}
            {move || match drawn.get() {
                None if m.selected.with(Option::is_some) => view! { <div class="skeleton manual-skeleton"></div> }.into_any(),
                None => view! {
                    <p class="empty small" data-testid="manual-empty">{t(T::ManualEmpty)}</p>
                    // Styles tried stay to write, or to put back.
                    {move || ctx.tools.overrides.with(|l| !l.is_empty()).then(|| view! { <StyleActions ctx=ctx/> })}
                }.into_any(),
                Some(Err(Unread::Failed(e))) => view! { <p class="error-text small" role="alert" data-testid="manual-read-error">{e}</p> }.into_any(),
                Some(Err(Unread::NotInSource(i))) => {
                    let words = if i.text_only { T::NotByHandText } else { T::NotByHandElement };
                    not_by_hand(ctx, words, move || Some((*i).clone())).into_any()
                }
                Some(Ok(el)) => {
                    let (tag, at) = (el.tag.clone(), el.el.clone());
                    let path = at.as_ref().map(|at| at.shown().to_owned());
                    // As the page shows it, not as the source has it.
                    let shown = move || {
                        let i = ctx.tools.inspected.get_untracked().filter(|i| Some(&i.el) == at.as_ref())?;
                        let text_only = i.text_only || el.text_only;
                        Some(Inspected { text_only, ..i })
                    };
                    let words = if el.text_only { T::NotByHandText } else { T::NotByHandElement };
                    view! {
                    <section class="manual-section" data-testid="manual-element" data-tag=tag.clone()>
                        <header class="manual-section-head">
                            <strong class="mono" title=path>{format!("<{tag}>")}</strong>
                        </header>
                        {el.text_by_script.then(|| not_by_hand(ctx, words, shown))}
                        <div class="segmented small manual-tabs" role="tablist" on:keydown=move |ev| super::focus::group_keys(&ev, true) aria-label=t(T::Edit)>
                            {tab_button(Tab::Style, T::ManualTabStyle, "manual-tab-style")}
                            {tab_button(Tab::Content, T::ManualTabContent, "manual-tab-content")}
                            {tab_button(Tab::Attributes, T::ManualTabAttributes, "manual-tab-attributes")}
                            {tab_button(Tab::Html, T::ManualTabHtml, "manual-tab-html")}
                        </div>
                        {move || m.doubt.get().then(|| view! {
                            <div class="manual-doubt" role="alert" data-testid="manual-doubt">
                                <p class="small">{t(T::ManualDoubt)}</p>
                                <div class="row wrap">
                                    <button class="btn small" data-testid="manual-doubt-keep" on:click=move |_| m.settle(true)>{t(T::ManualDoubtKeep)}</button>
                                    <button class="btn small ghost" data-testid="manual-doubt-discard" on:click=move |_| m.settle(false)>{t(T::Discard)}</button>
                                </div>
                            </div>
                        })}
                        {move || match m.tab.get() {
                            Tab::Content => view! { <ContentTab ctx=ctx el=el.clone()/> }.into_any(),
                            Tab::Style => view! { <StyleTab ctx=ctx/> }.into_any(),
                            Tab::Attributes => view! { <AttributesTab ctx=ctx/> }.into_any(),
                            Tab::Html => view! { <HtmlTab ctx=ctx/> }.into_any(),
                        }}
                    </section>
                    }
                    .into_any()
                }
            }}
        </div>
        // Beside what scrolls, not in it: what comes and goes there (the count
        // of styles tried, as a field loses the focus to a press on Undo) moves
        // no button of the footer from under a press.
        <div class="manual-footer">
            <button class="icon-btn" aria-label=t(T::ManualUndo) data-tip=t(T::ManualUndo) data-testid="manual-undo"
                disabled=move || m.busy.get() || !can_undo() on:click=move |_| ctx.manual_history(true)>
                {icon(Glyph::Restore)}
            </button>
            <button class="icon-btn" aria-label=t(T::ManualRedo) data-tip=t(T::ManualRedo) data-testid="manual-redo"
                disabled=move || m.busy.get() || !can_redo() on:click=move |_| ctx.manual_history(false)>
                {icon(Glyph::Redo)}
            </button>
            <span class="spacer"></span>
            <button class="btn small danger-ghost" data-testid="manual-delete"
                disabled=move || m.busy.get() || !m.whole()
                on:click=move |_| ctx.manual_delete()>
                {icon(Glyph::Delete)}{t(T::ManualDelete)}
            </button>
        </div>
    }
}

/// `words`: why the `element` cannot be changed by hand (#692, #705), and a
/// button that asks the AI for it, as the page shows it at the press.
fn not_by_hand(
    ctx: StudioCtx,
    words: T,
    element: impl Fn() -> Option<Inspected> + 'static,
) -> impl IntoView {
    view! {
        <div class="manual-not-in-source" role="alert" data-testid="manual-not-in-source">
            <p class="small">{t(words)}</p>
            <button class="btn small" data-testid="manual-ask-ai" on:click=move |_| {
                if let (Some(file), Some(i)) = (ctx.active_untracked(), element()) {
                    ctx.ask_ai(&ask_for_element(&file, &i));
                }
            }>
                {t(T::AskTheAi)}
            </button>
        </div>
    }
}

fn field(
    label: T,
    value: RwSignal<String>,
    testid: &'static str,
    rows: Option<u32>,
) -> impl IntoView {
    let input = match rows {
        Some(r) => view! {
            <textarea class="input" rows=r data-testid=testid prop:value=move || value.get()
                on:input=live(move |ev| value.set(event_target_value(&ev)))></textarea>
        }
        .into_any(),
        None => view! {
            <input class="input small" data-testid=testid prop:value=move || value.get()
                on:input=live(move |ev| value.set(event_target_value(&ev)))/>
        }
        .into_any(),
    };
    view! {
        <label class="manual-field">
            <span class="small subtle">{t(label)}</span>
            {input}
        </label>
    }
}

#[component]
fn ContentTab(ctx: StudioCtx, el: Drawn) -> impl IntoView {
    let m = ctx.tools.manual;
    let kind = Kind::of(&el.tag, el.text_only);
    // Not one a script changes: the page would not show what is typed.
    let by_hand = el.text_only && !el.text_by_script;
    let upload = NodeRef::<leptos::html::Input>::new();
    let picked = move |_| {
        let Some(input) = upload.get() else { return };
        let file = input.files().and_then(|l| l.get(0));
        input.set_value("");
        if let Some(f) = file {
            ctx.manual_upload(f);
        }
    };
    let body = match kind {
        Kind::Text => by_hand
            .then(|| field(T::ManualText, m.text, "manual-text", Some(4)))
            .into_any(),
        Kind::Link => view! {
            {by_hand.then(|| field(T::ManualText, m.text, "manual-text", Some(2)))}
            {field(T::ManualHref, m.href, "manual-href", None)}
        }
        .into_any(),
        Kind::Image => view! {
            {field(T::ManualImageUrl, m.src, "manual-src", None)}
            {field(T::ManualAlt, m.alt, "manual-alt", None)}
            <input type="file" accept="image/*" hidden node_ref=upload data-testid="manual-image-input" on:change=live(picked)/>
            <button class="btn small" data-testid="manual-upload" disabled=move || m.busy.get()
                on:click=move |_| { if let Some(i) = upload.get() { i.click(); } }>
                {icon(Glyph::Upload)}{t(T::ManualUploadImage)}
            </button>
        }
        .into_any(),
        Kind::Container => view! { <p class="small subtle">{t(T::ManualContainerHint)}</p> }.into_any(),
    };
    view! {
        <div class="manual-tab" role="tabpanel">
            {body}
            {(kind != Kind::Container && (kind != Kind::Text || by_hand)).then(|| view! {
                <div class="row end">
                    <button class="btn small primary" data-testid="manual-apply-content" disabled=move || m.busy.get() || m.doubt.get()
                        on:click=move |_| ctx.manual_save_content()>
                        {t(T::ManualApply)}
                    </button>
                </div>
            })}
        </div>
    }
}

#[component]
fn StyleTab(ctx: StudioCtx) -> impl IntoView {
    let tools = ctx.tools;
    let m = tools.manual;
    let rows = move || {
        let sel = m.selected.get()?;
        let i = tools
            .inspected
            .get()
            .filter(|i| i.el == sel && !i.missing)?;
        Some(
            STYLE_PROPS
                .into_iter()
                .map(|(prop, name)| {
                    let computed = i.styles.get(prop).cloned().unwrap_or_default();
                    let set = i.overrides.get(prop).cloned();
                    let shown = set.clone().unwrap_or(computed);
                    let (s1, s2, s3) = (sel.clone(), sel.clone(), sel.clone());
                    let picker = prop.ends_with("color").then_some(super::preview_tools::color_swatch(
                        &shown,
                        format!("manual-style-{prop}-picker"),
                        move |v| ctx.set_override(&s1, prop, &v),
                    ));
                    view! {
                        <label class="inspect-row" class:overridden=set.is_some()>
                            <span class="small" title=prop>{t(name)}</span>
                            <span class="inspect-value">
                                {picker}
                                <input class="input small" data-testid=format!("manual-style-{prop}") prop:value=shown
                                    on:change=live(move |ev| {
                                        let v = event_target_value(&ev).trim().to_owned();
                                        if !v.is_empty() {
                                            ctx.set_override(&s2, prop, &v);
                                        }
                                    })/>
                                {set.is_some().then(|| view! {
                                    <button class="chip-x" title=t(T::ResetProp) aria-label=t(T::ResetProp)
                                        data-testid=format!("manual-style-reset-{prop}")
                                        on:click=move |ev| { ev.prevent_default(); ctx.reset_override(&s3, prop); }>
                                        {icon(Glyph::Reset)}
                                    </button>
                                })}
                            </span>
                        </label>
                    }
                })
                .collect_view(),
        )
    };
    view! {
        <div class="manual-tab inspect-props" role="tabpanel">
            {rows}
            <StyleActions ctx=ctx/>
        </div>
    }
}

/// The styles tried on the page and not written, on any of its elements:
/// how many, put them all back, read them as CSS, write them in one step.
#[component]
fn StyleActions(ctx: StudioCtx) -> impl IntoView {
    let tools = ctx.tools;
    let m = tools.manual;
    let pending = move || tools.overrides.with(Vec::len);
    view! {
        <div class="row wrap style-actions">
            <button class="btn small ghost" data-testid="style-reset-all" disabled=move || m.busy.get() || pending() == 0
                on:click=move |_| ctx.reset_all_overrides()>
                {t(T::ResetAll)}
            </button>
            <button class="btn small" data-testid="style-extract" on:click=move |_| bridge::post_main(&pb::inspect_extract())>
                {t(T::ExtractCss)}
            </button>
            <button class="btn small primary" data-testid="manual-apply-style"
                disabled=move || m.busy.get() || pending() == 0
                on:click=move |_| ctx.manual_save_style()>
                {t(T::ManualApply)}
            </button>
        </div>
        // Below the buttons: it comes when a field loses the focus to a press
        // on Apply, and would move Apply from under that press.
        {move || match pending() {
            0 => None,
            n => Some(view! {
                <p class="muted small" data-testid="overrides-count">{tf(T::UnsavedOverrides, &[&n.to_string()])}</p>
            }),
        }}
        {move || tools.extracted.get().filter(|c| !c.is_empty()).map(|css| view! {
            <pre class="extracted" data-testid="style-css">{css}</pre>
        })}
    }
}

#[component]
fn AttributesTab(ctx: StudioCtx) -> impl IntoView {
    let m = ctx.tools.manual;
    view! {
        <div class="manual-tab" role="tabpanel">
            <label class="manual-field">
                <span class="small subtle">{t(T::ManualAttributesJson)}</span>
                <textarea class="input mono manual-code" rows="8" spellcheck="false" data-testid="manual-attributes"
                    prop:value=move || m.attrs.get() on:input=live(move |ev| m.attrs.set(event_target_value(&ev)))></textarea>
            </label>
            <div class="row end">
                <button class="btn small primary" data-testid="manual-apply-attributes" disabled=move || m.busy.get() || m.doubt.get()
                    on:click=move |_| ctx.manual_save_attributes()>
                    {t(T::ManualApply)}
                </button>
            </div>
        </div>
    }
}

#[component]
fn HtmlTab(ctx: StudioCtx) -> impl IntoView {
    let m = ctx.tools.manual;
    view! {
        <div class="manual-tab" role="tabpanel">
            <label class="manual-field">
                <span class="small subtle">{t(T::ManualSelectedHtml)}</span>
                <textarea class="input mono manual-code" rows="10" spellcheck="false" data-testid="manual-html"
                    prop:value=move || m.html.get() on:input=live(move |ev| m.html.set(event_target_value(&ev)))></textarea>
            </label>
            <div class="row end">
                <button class="btn small primary" data-testid="manual-apply-html" disabled=move || m.busy.get() || m.doubt.get() || !m.whole()
                    on:click=move |_| ctx.manual_save_html()>
                    {t(T::ManualApply)}
                </button>
            </div>
        </div>
    }
}

#[cfg(test)]
mod forget_tests {
    use super::*;

    fn named(selector: &str) -> ElementName {
        ElementName::of_source(selector)
    }

    use od_contracts::SourceElementResponse;

    fn lead() -> SourceElementResponse {
        SourceElementResponse {
            tag: "p".to_owned(),
            attributes: Vec::new(),
            outer_html: "<p class=\"lead\">was</p>".to_owned(),
            text: "was".to_owned(),
            text_only: true,
            text_by_script: false,
            place: None,
        }
    }

    /// `m` with `p.lead` of the shown file picked and read, and `typed` in
    /// its text field.
    fn picked(m: Manual, typed: &str) {
        let el = lead();
        m.selected.set(Some(named("p.lead")));
        m.book.update_value(|book| {
            book.read(&mm::Drafts::of(&el), &el, false);
        });
        m.set_drafts(mm::Drafts::of(&el));
        m.element.set(Some(Ok(el)));
        m.text.set(typed.to_owned());
    }

    /// #692: what "Ask the AI" writes names the page and the element, on
    /// one line; with the text typed it is whole.
    #[test]
    fn a_request_to_the_ai_names_the_element() {
        use super::{QUOTE_CHARS, ask_for_element, ask_for_text};
        use crate::preview_bridge::Inspected;
        assert_eq!(
            ask_for_text("a.html", "Lotus\n  tea", None, None),
            "In a.html, change the text “Lotus tea” to: "
        );
        assert_eq!(
            ask_for_text("a.html", "Lotus", Some(" Rose "), None),
            "In a.html, change the text “Lotus” to “Rose”."
        );
        let long = ask_for_text("a.html", &"é".repeat(QUOTE_CHARS + 1), None, None);
        assert!(
            long.contains(&format!("{}…”", "é".repeat(QUOTE_CHARS))),
            "{long}"
        );
        let mut i = Inspected {
            el: named("html > img"),
            tag: "img".into(),
            ..Inspected::default()
        };
        assert_eq!(
            ask_for_element("a.html", &i),
            "In a.html, change this element (<img> html > img): "
        );
        i.tag = "div".into();
        i.text = "Lotus Jasmine".into();
        assert_eq!(
            ask_for_element("a.html", &i),
            "In a.html, change this element (<div> Lotus Jasmine): "
        );
        i.text_only = true;
        assert_eq!(
            ask_for_element("a.html", &i),
            "In a.html, change the text “Lotus Jasmine” to: "
        );
    }

    /// #707: of several that read the same, the request says which one.
    #[test]
    fn a_request_to_the_ai_tells_elements_that_read_the_same_apart() {
        use super::{ask_for_element, ask_for_text};
        use crate::preview_bridge::{Alike, Inspected};
        let buy = |n, near: &str| Inspected {
            text: "Buy".into(),
            text_only: true,
            alike: Some(Alike {
                n,
                of: 2,
                near: near.into(),
            }),
            ..Inspected::default()
        };
        assert_eq!(
            ask_for_element("a.html", &buy(2, " Jasmine\n tea")),
            "2 elements on the page read the same. I mean number 2, near “Jasmine tea”. \
             In a.html, change the text “Buy” to: "
        );
        assert_eq!(
            ask_for_text("a.html", "Buy", Some("Get"), buy(1, "").alike.as_ref()),
            "2 elements on the page read the same. I mean number 1. \
             In a.html, change the text “Buy” to “Get”."
        );
        // One that a script made: its path, without the mark.
        let shot = Inspected {
            el: named("html > img:nth-of-type(2):not([data-od-made])"),
            tag: "img".into(),
            ..Inspected::default()
        };
        assert_eq!(
            ask_for_element("a.html", &shot),
            "In a.html, change this element (<img> html > img:nth-of-type(2)): "
        );
    }

    #[test]
    fn a_change_not_applied_comes_back_with_its_file() {
        let owner = Owner::new();
        owner.with(|| {
            let m = Manual::new();
            picked(m, "Typed not applied");
            m.tab.set(Tab::Html);
            assert_eq!(m.unapplied_files(Some("a.html")), ["a.html"]);
            m.forget(Some("a.html"), Some("b.html"));
            assert_eq!(m.text.get_untracked(), "", "b.html shows none of it");
            assert!(m.selected.get_untracked().is_none());
            assert!(!m.unapplied(), "b.html has nothing typed");
            assert_eq!(
                m.unapplied_files(Some("b.html")),
                ["a.html"],
                "the leave guard still lists a.html"
            );
            m.forget(Some("b.html"), Some("a.html"));
            assert_eq!(m.text.get_untracked(), "Typed not applied");
            assert_eq!(m.selected.get_untracked(), Some(named("p.lead")));
            assert_eq!(m.tab.get_untracked(), Tab::Html);
            assert!(m.unapplied(), "still to apply, on a.html");
            assert_eq!(m.unapplied_files(Some("a.html")), ["a.html"]);
        });
    }

    /// #563: Find's pick of an element that does not hold the match is
    /// dropped, so a reload (`manual_ready`) does not pick it again without
    /// the match; once it held the match, a later "missing" is the usual one.
    #[test]
    fn finds_pick_of_another_element_is_dropped() {
        let owner = Owner::new();
        owner.with(|| {
            let m = Manual::new();
            m.selected.set(Some(named("div:nth-of-type(1)")));
            m.found_text.set_value(Some("49 USD".to_owned()));
            assert!(m.found_answered(true));
            assert!(m.selected.get_untracked().is_none());
            assert!(m.found_text.get_value().is_none());

            m.selected.set(Some(named("div:nth-of-type(2)")));
            m.found_text.set_value(Some("49 USD".to_owned()));
            assert!(!m.found_answered(false), "it holds the match");
            assert!(m.found_text.get_value().is_none(), "asked once");
            assert!(
                !m.found_answered(true),
                "an edit took it away: missing as usual"
            );
            assert_eq!(
                m.selected.get_untracked(),
                Some(named("div:nth-of-type(2)"))
            );

            m.found_text.set_value(Some("x".to_owned()));
            m.forget(None, None);
            assert!(
                m.found_text.get_value().is_none(),
                "another file: no match to hold"
            );
        });
    }

    #[test]
    fn a_file_gone_takes_its_kept_change() {
        let owner = Owner::new();
        owner.with(|| {
            let m = Manual::new();
            picked(m, "Typed");
            m.forget(Some("a.html"), Some("b.html"));
            m.drop_gone(|f| f != "a.html");
            assert!(
                m.unapplied_files(Some("b.html")).is_empty(),
                "a.html was deleted"
            );
        });
    }

    #[test]
    fn nothing_typed_keeps_nothing() {
        let owner = Owner::new();
        owner.with(|| {
            let m = Manual::new();
            picked(m, "was");
            m.forget(Some("a.html"), Some("b.html"));
            m.forget(Some("b.html"), Some("a.html"));
            assert!(
                m.selected.get_untracked().is_none(),
                "a clean pick starts over"
            );
            assert!(m.unapplied_files(Some("a.html")).is_empty());
        });
    }

    #[test]
    fn a_late_read_of_the_last_file_is_dropped() {
        let owner = Owner::new();
        owner.with(|| {
            let m = Manual::new();
            let seq = m.read_seq.get_value();
            m.forget(Some("a.html"), Some("b.html"));
            assert_ne!(
                m.read_seq.get_value(),
                seq,
                "a read sent for a.html is stale"
            );
        });
    }

    #[test]
    fn a_write_that_lands_after_a_switch_cleans_its_own_file_only() {
        let owner = Owner::new();
        owner.with(|| {
            let m = Manual::new();
            picked(m, "Sent");
            let sent = m.drafts();
            m.forget(Some("a.html"), Some("b.html"));
            // b.html's own element, typed too.
            picked(m, "On b");
            m.written("a.html", false, &named("p.lead"), mm::Part::Content, &sent);
            assert!(m.unapplied(), "b.html's text is still not applied");
            assert_eq!(
                m.unapplied_files(Some("b.html")),
                ["b.html"],
                "a.html's draft was written: nothing left to ask about"
            );
        });
    }

    #[test]
    fn an_image_uploaded_after_a_switch_goes_to_its_own_file() {
        let owner = Owner::new();
        owner.with(|| {
            let m = Manual::new();
            picked(m, "Typed");
            m.forget(Some("a.html"), Some("b.html"));
            let src = Some("assets/new.png".to_owned());
            let now = m.take_upload("a.html", Some("b.html"), &named("p.lead"), src);
            assert!(!now, "nothing applied to b.html");
            assert_eq!(m.src.get_untracked(), "", "b.html's field untouched");
            m.forget(Some("b.html"), Some("a.html"));
            assert_eq!(m.src.get_untracked(), "assets/new.png");
        });
    }

    /// `m` with `selector` picked, as a click on it does, and read.
    fn pick_read(m: Manual, selector: &str) {
        m.pick(Some("a.html"), &named(selector));
        let el = lead();
        m.fill(&el);
        m.element.set(Some(Ok(el)));
    }

    /// #666: a click on another element keeps what was typed for this one,
    /// each on its own, until it is applied.
    #[test]
    fn another_element_keeps_the_change_typed_for_this_one() {
        let owner = Owner::new();
        owner.with(|| {
            let m = Manual::new();
            pick_read(m, "h1");
            m.tab.set(Tab::Content);
            m.text.set("Title typed".to_owned());
            pick_read(m, "p");
            assert_eq!(m.text.get_untracked(), "was", "p shows its own text");
            assert_eq!(
                m.others_unapplied("a.html"),
                [(named("h1"), "p".to_owned())]
            );
            m.attrs.set("{\"id\": \"x\"}".to_owned());
            assert_eq!(m.unapplied_files(Some("a.html")), ["a.html"], "listed once");
            m.tab.set(Tab::Style);
            pick_read(m, "h1");
            assert_eq!(m.text.get_untracked(), "Title typed");
            assert_eq!(m.tab.get_untracked(), Tab::Content, "on the tab it is in");
            // p's write answers now: only p's change is written.
            let sent = mm::Drafts {
                attrs: "{\"id\": \"x\"}".to_owned(),
                ..mm::Drafts::of(&lead())
            };
            m.written("a.html", true, &named("p"), mm::Part::Attributes, &sent);
            assert!(m.others_unapplied("a.html").is_empty());
            assert!(m.unapplied(), "h1's is not");
            // Esc: none picked, h1's change kept.
            m.put_aside(Some("a.html"));
            assert!(m.selected.get_untracked().is_none() && !m.unapplied());
            assert_eq!(m.unapplied_files(Some("a.html")), ["a.html"]);
            m.bring_back_last(Some("a.html"));
            assert_eq!(m.text.get_untracked(), "Title typed");
            m.put_aside(Some("a.html"));
            m.drop_element("a.html", &named("h1"));
            assert!(m.unapplied_files(Some("a.html")).is_empty(), "let go");
        });
    }

    /// While the panel asks whose change it holds, a text retyped in the
    /// page is the other element's: the change and the question stay.
    #[test]
    fn a_text_retyped_during_the_question_does_not_answer_it() {
        let owner = Owner::new();
        owner.with(|| {
            let m = Manual::new();
            picked(m, "was");
            m.attrs.set("{\"class\": \"typed\"}".to_owned());
            let mut other = lead();
            other.attributes = vec![od_contracts::SourceAttribute {
                name: "class".to_owned(),
                value: "other".to_owned(),
            }];
            other.outer_html = "<p>was</p>".to_owned();
            m.fill(&other);
            assert!(m.doubt.get_untracked());
            m.retext("a.html", true, &named("p.lead"), "was", "retyped");
            assert!(m.doubt.get_untracked());
            assert_eq!(m.text.get_untracked(), "was", "not the other's text");
            m.retext("b.html", false, &named("p.lead"), "was", "retyped");
            assert_eq!(m.text.get_untracked(), "was");
        });
    }

    /// The agent writes the file halfway: the element is missing for a
    /// moment, and what was typed for it stays.
    #[test]
    fn an_element_missing_for_a_moment_keeps_what_is_typed() {
        let owner = Owner::new();
        owner.with(|| {
            let m = Manual::new();
            pick_read(m, "p");
            m.text.set("Typed".to_owned());
            m.element
                .set(Some(Err(super::Unread::Failed("missing".to_owned()))));
            m.fill(&lead());
            assert_eq!(m.text.get_untracked(), "Typed");
        });
    }

    /// An image on its way for an element left meanwhile lands there; one
    /// that failed leaves nothing kept.
    #[test]
    fn an_image_lands_on_the_element_it_was_picked_for() {
        let owner = Owner::new();
        owner.with(|| {
            let m = Manual::new();
            for (src, kept) in [(Some("new.png".to_owned()), 1), (None, 0)] {
                m.forget(None, None);
                pick_read(m, "img");
                m.uploading.set_value(Some(named("img")));
                pick_read(m, "p");
                assert!(!m.take_upload("a.html", Some("a.html"), &named("img"), src));
                assert_eq!(m.src.get_untracked(), "", "p has none of it");
                assert_eq!(m.others_unapplied("a.html").len(), kept);
                m.drop_gone(|_| false);
            }
        });
    }

    /// #704: a script drew the element again: a press on it finds what was
    /// typed for it, in the fields or kept, and it goes by its new selector.
    #[test]
    fn an_element_drawn_again_keeps_the_change_typed_for_it() {
        let owner = Owner::new();
        owner.with(|| {
            let m = Manual::new();
            pick_read(m, "p");
            m.text.set("Typed".to_owned());
            let again: ElementName = serde_json::from_value(
                serde_json::json!({ "selector": "p:not([data-od-remade])", "element": "p" }),
            )
            .unwrap();
            assert!(m.in_fields(true, &again), "still in the fields");
            m.pick(Some("a.html"), &named("h1"));
            assert_eq!(m.others_unapplied("a.html").len(), 1);
            m.pick(Some("a.html"), &again);
            assert_eq!(m.text.get_untracked(), "Typed", "back with it");
            let picked = m.selected.get_untracked().unwrap();
            assert_eq!(picked.to_send(), again.to_send());
            m.name_again(&named("h1"));
            assert_eq!(m.selected.get_untracked(), Some(again), "another's name");
        });
    }
}
