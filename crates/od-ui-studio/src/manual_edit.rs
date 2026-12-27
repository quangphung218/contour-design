//! What the Edit strip works on (#666, #696): the page's layers, the picked
//! element as the source has it, what is typed for each element, and Save,
//! Discard, Delete, Undo and Redo. Save writes every change of the file, on
//! any number of elements, through one `POST source-edits` as one manual
//! version, checked against the tag, the text and the place the preview
//! showed; undo and redo restore the version before or after an edit, only
//! while the file is still in the state that edit left (`expectVersionId`).
//! What it looks like is in [`super::edit_strip`].

use super::api;
use super::bridge;
use super::edit_cards::Cards;
use super::edit_handles::Handles;
use super::edit_menu::Clear;
use super::edit_preview::Preview;
use super::preview_tools::{
    drop_removed, drop_sent, follow_styles, stepped_overrides, style_edits,
};
use super::studio::StudioCtx;
use crate::element_name::{ElementEdit, ElementName, Held, Moved};
use crate::i18n::{T, t, tf};
use crate::manual_model::{self as mm, DraftBook, History, Step};
use crate::names::Around;
use crate::page_colors::{self, DesignColors, Swatch};
use crate::preview_bridge::{self as pb, Alike, Inspected, Layer, Override, PageColors, PageSizes};
use crate::strip;
use leptos::prelude::*;
use od_contracts::{
    ElementPlace, ErrorCode, RestoreVersionRequest, RestoreVersionResponse, SourceEdit,
    SourceEditRequest, SourceEditResponse, SourceElementRequest, SourceElementResponse,
};
use std::collections::BTreeMap;

/// Project folder for pictures uploaded in the strip.
const IMAGES_DIR: &str = "assets";
/// What "All properties" shows.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum View {
    /// The 14 properties.
    #[default]
    Props,
    Layers,
    Attributes,
    Html,
    Css,
}

/// A write that failed, on top of the strip until the next one.
#[derive(Debug, Clone, PartialEq)]
pub struct Problem {
    pub text: String,
    /// The element refused, with its tag, when Save wrote several or it is
    /// not the one picked: its changes can go alone.
    pub of: Option<(ElementName, String)>,
    /// Save may take it another time.
    pub retry: bool,
}

/// A change typed for an element, on its way to the source.
struct Sent {
    el: ElementName,
    part: mm::Part,
    drafts: mm::Drafts,
}

/// Everything one write of the strip sends, as it was at the press. Nothing
/// of it is read again after a wait: another file or element may show by
/// then. Only what the page and the source said since of these same styles is
/// taken in ([`Tools::styles_answered`](super::preview_tools::Tools)).
struct Batch {
    file: String,
    edits: Vec<ElementEdit>,
    sent: Vec<Sent>,
    styles: Vec<Override>,
    /// New HTML of elements.
    whole: Vec<ElementEdit>,
    /// What the version is called; none: after what it holds.
    label: Option<T>,
}

impl Batch {
    /// One change of one element.
    fn one(file: String, edit: ElementEdit, sent: Option<Sent>, label: T) -> Self {
        Self {
            file,
            edits: vec![edit],
            sent: sent.into_iter().collect(),
            styles: Vec::new(),
            whole: Vec::new(),
            label: Some(label),
        }
    }

    /// All of it, in the order it is written. An attribute may be `style`:
    /// the styles tried come over it. HTML last: until then the places are
    /// those of the page shown.
    fn all(&self) -> Vec<ElementEdit> {
        let mut all = self.edits.clone();
        all.extend(style_edits(&self.styles));
        all.extend(self.whole.iter().cloned());
        all
    }

    fn label(&self) -> T {
        let empty = (
            self.edits.is_empty(),
            self.styles.is_empty(),
            self.whole.is_empty(),
        );
        self.label.unwrap_or(match empty {
            (false, true, true) if self.edits.iter().all(|e| content_only(&e.edit)) => {
                T::ManualApplyContent
            }
            (false, true, true) => T::ManualApplyAttributes,
            (true, false, true) => T::ManualApplyStyle,
            (true, true, false) => T::ManualApplyHtml,
            _ => T::Edit,
        })
    }

    /// Takes out the styles that the page does not follow: they are no
    /// change. Returns them.
    fn leave_out_unfollowed(&mut self) -> Vec<Override> {
        strip::pair_backgrounds(&mut self.styles);
        let (out, styles) = std::mem::take(&mut self.styles)
            .into_iter()
            .partition(|o| o.unfollowed);
        self.styles = styles;
        out
    }
}

/// Whether `edits` may give elements another name: one got new HTML or went.
fn moves_elements<'a>(edits: impl IntoIterator<Item = &'a SourceEdit>) -> bool {
    edits
        .into_iter()
        .any(|e| e.outer_html.is_some() || e.remove)
}

/// Whether the HTML `old` has an element that `selector` finds. In a
/// `<template>` nothing of it runs or loads.
fn has_in(old: &str, selector: &str) -> bool {
    use wasm_bindgen::JsCast;
    let find = || {
        let template = document().create_element("template").ok()?;
        template.set_inner_html(old);
        let content = js_sys::Reflect::get(&template, &"content".into()).ok()?;
        let query = js_sys::Reflect::get(&content, &"querySelector".into()).ok()?;
        let query: js_sys::Function = query.dyn_into().ok()?;
        query.call1(&content, &selector.into()).ok()
    };
    find().is_some_and(|found| !found.is_null())
}

/// What came of a [`Batch`].
struct Written {
    batch: Batch,
    edits: Vec<ElementEdit>,
    /// Styles that the page does not follow: not sent.
    kept: Vec<Override>,
    /// The load that the frame showed as they went.
    load: String,
    /// None: nothing was left to send.
    res: Option<Result<SourceEditResponse, api::HttpError>>,
    held: Held,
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
pub(super) fn ask_for_element(file: &str, i: &Inspected) -> String {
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

/// The colours that the element `i` had with nothing tried.
fn first_colors(i: &Inspected) -> BTreeMap<String, String> {
    let had = |(prop, value): (&String, &String)| {
        let before = i.before.get(prop).unwrap_or(value);
        (prop.clone(), before.clone())
    };
    i.exact.iter().map(had).collect()
}

/// The colours to choose from for the element picked, as they were read when
/// it was: their order stays while it is picked.
#[derive(Clone, PartialEq)]
pub struct Palette {
    page: PageColors,
    pub all: Vec<Swatch>,
    /// The colours that the element had, by property.
    pub first: BTreeMap<String, String>,
}

/// The sizes of the page as they were read when the element was picked: the
/// marks of a ruler stay where they are while it is.
#[derive(Clone, PartialEq)]
pub struct Sizes {
    pub page: PageSizes,
    /// What the element had, by property.
    pub first: BTreeMap<String, String>,
}

/// The edit panel's state, kept in [`super::preview_tools::Tools`].
#[derive(Clone, Copy)]
pub struct Manual {
    pub layers: RwSignal<Vec<Layer>>,
    /// The fonts of the page's texts, the most used one first.
    pub fonts: RwSignal<Vec<String>>,
    /// None until the page answered for the element picked.
    pub colors: RwSignal<Option<Palette>>,
    /// The element picked was read with the pointer out of the page: what it
    /// has is not of its `:hover`.
    pub at_rest: StoredValue<bool>,
    /// The sizes of the page, for the rulers. None until it answered for the
    /// element picked.
    pub sizes: RwSignal<Option<Sizes>>,
    /// What the page shows and has not.
    pub preview: Preview,
    /// Keeps the element picked in sight beside an open menu.
    pub clear: Clear,
    /// The cards that change with the element picked.
    pub cards: Cards,
    /// The handles of the space above and below it.
    pub handles: Handles,
    /// The colours of the project's design system.
    pub design: RwSignal<Option<DesignColors>>,
    pub selected: RwSignal<Option<ElementName>>,
    /// The pictures that the page shows and its source has not, as it was told
    /// of them last; and those saved since, until it loads again.
    pictures: StoredValue<Vec<(ElementName, String)>>,
    saved_pictures: StoredValue<Vec<(ElementName, String)>>,
    /// The elements with a picture chosen that the page loaded since may have
    /// at another place: until the source says, theirs is not shown.
    unsure_pictures: StoredValue<Vec<ElementName>>,
    /// Counts the loads, for the answer to `unsure_pictures`.
    picture_load: StoredValue<u32>,
    /// The elements left for the box around each: the way back down.
    below: StoredValue<Vec<ElementName>>,
    /// The picked element as the source has it, once read.
    pub element: RwSignal<Option<Result<SourceElementResponse, Unread>>>,
    /// "All properties" is open; closed each time edit mode starts.
    pub all_open: RwSignal<bool>,
    pub view: RwSignal<View>,
    /// The property a value is being typed for: a change already, so Save is
    /// there before the field loses the focus to a press on it.
    pub typed: RwSignal<Option<String>>,
    /// Counts the times the fields go back to what the page has: they are
    /// drawn anew, or one that was refused would keep what was typed in it.
    pub anew: RwSignal<u32>,
    pub history: RwSignal<History>,
    pub busy: RwSignal<bool>,
    /// The file of the last write, undo or redo: the one written while `busy`.
    written: StoredValue<String>,
    pub error: RwSignal<Option<Problem>>,
    // What is typed for the element picked.
    pub href: RwSignal<String>,
    pub src: RwSignal<String>,
    pub alt: RwSignal<String>,
    pub attrs: RwSignal<String>,
    pub html: RwSignal<String>,
    /// Number of the latest element read; older answers are dropped.
    read_seq: StoredValue<u32>,
    /// Find's match the picked element must hold, until the frame says
    /// whether it does (#563): Find names the element from the source,
    /// and the page's parser may have moved it.
    found_text: StoredValue<Option<String>>,
    /// Which drafts are clean (match the source or were just written).
    book: StoredValue<mm::DraftBook>,
    /// Images uploaded in the strip and not written into a page
    /// yet: the server keeps them out of the project until a write takes
    /// them (`drafts`).
    uploaded: StoredValue<Vec<String>>,
    /// The element an image is being uploaded for: it is kept when another
    /// one is picked meanwhile, to take the image.
    uploading: StoredValue<Option<ElementName>>,
    /// The element read at the picked path is not the one the fields'
    /// change was typed for, or its text changed: the user says which
    /// before anything of it is written.
    pub doubt: RwSignal<bool>,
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
    /// "All properties" as it was, to come back to what was typed there.
    view: Option<View>,
}

impl Manual {
    pub fn new() -> Self {
        Self {
            layers: RwSignal::new(Vec::new()),
            fonts: RwSignal::new(Vec::new()),
            colors: RwSignal::new(None),
            at_rest: StoredValue::new(false),
            sizes: RwSignal::new(None),
            preview: Preview::new(),
            clear: Clear::new(),
            cards: Cards::new(),
            handles: Handles::new(),
            design: RwSignal::new(None),
            selected: RwSignal::new(None),
            pictures: StoredValue::new(Vec::new()),
            saved_pictures: StoredValue::new(Vec::new()),
            unsure_pictures: StoredValue::new(Vec::new()),
            picture_load: StoredValue::new(0),
            below: StoredValue::new(Vec::new()),
            element: RwSignal::new(None),
            all_open: RwSignal::new(false),
            view: RwSignal::new(View::Props),
            typed: RwSignal::new(None),
            anew: RwSignal::new(0),
            history: RwSignal::new(History::default()),
            busy: RwSignal::new(false),
            written: StoredValue::default(),
            error: RwSignal::new(None),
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
                view: self
                    .all_open
                    .get_untracked()
                    .then(|| self.view.get_untracked()),
            };
            self.kept.update(|k| {
                let elements = &mut k.entry(file.to_owned()).or_default().elements;
                elements.retain(|e| e.selected != kept.selected);
                elements.push(kept);
            });
        }
        self.preview.end();
        self.cards.forget();
        // Its element, if its read answers now, is not the next one's.
        self.read_seq.update_value(|n| *n = n.wrapping_add(1));
        self.colors.set(None);
        self.sizes.set(None);
        self.at_rest.set_value(false);
        self.selected.set(None);
        self.below.set_value(Vec::new());
        self.typed.set(None);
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
        if let Some(view @ (View::Attributes | View::Html)) = k.view {
            self.view.set(view);
            self.all_open.set(true);
        }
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
            out.extend(self.cards.held());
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

    /// The app wrote `file`: those elements are where `moves` says, by the
    /// names it says.
    pub fn follow(self, file: &str, shown: bool, moves: &[Moved]) {
        if shown && let Some(sel) = self.selected.get_untracked() {
            let mut now = sel.clone();
            // The place alone: nothing is drawn again.
            self.element.update_untracked(|e| {
                if let Some(Ok(e)) = e {
                    mm::follow_place(moves, &mut now, &mut e.place);
                }
            });
            let mut typed_for = sel.clone();
            self.book.update_value(|b| b.follow(moves, &mut typed_for));
            if now == sel {
                now = typed_for;
            }
            if now != sel {
                self.selected.set(Some(now));
            }
            self.cards.follow(moves);
        }
        self.change_kept(file, |k| {
            for e in &mut k.elements {
                e.book.follow(moves, &mut e.selected);
            }
            follow_styles(moves, &mut k.styles);
        });
    }

    /// What the source of `file` has by now of `el`, as far as the app knows:
    /// what a change typed for it expects. None with nothing typed, or while
    /// the user must say more of it (`doubt`).
    fn expects(
        self,
        file: &str,
        shown: bool,
        el: &ElementName,
    ) -> Option<(String, Option<ElementPlace>)> {
        if self.in_fields(shown, el) {
            return (!self.doubt.get_untracked()).then(|| self.book.with_value(DraftBook::expects));
        }
        self.kept.with_untracked(|k| {
            let kept = k.get(file)?.elements.iter().find(|e| e.selected == *el)?;
            Some(kept.book.expects())
        })
    }

    /// The styles tried in `file` and kept while another one shows.
    fn kept_styles(self, file: &str) -> Vec<Override> {
        self.kept
            .with_untracked(|k| k.get(file).map(|k| k.styles.clone()))
            .unwrap_or_default()
    }

    /// How many changes typed for elements of `file`, the one shown, are not
    /// written: those in the fields and those kept. Tracks both.
    pub fn changes(self, file: &str) -> usize {
        self.track_drafts();
        // Another element picked starts another book.
        self.element.track();
        let typed = self.drafts();
        let here = self.book.with_value(|b| b.changes(&typed));
        let kept = self.kept.with(|k| {
            k.get(file).map_or(0, |kept| {
                kept.elements
                    .iter()
                    .map(|e| e.book.changes(&e.drafts))
                    .sum()
            })
        });
        here + kept
    }

    /// The field of an attribute as it was before the user changed it, once
    /// it differs from `now`. Tracks what it reads.
    pub fn attribute_before(self, now: &str, field: fn(&mm::Drafts) -> &String) -> Option<String> {
        self.element.track();
        if self.doubt.get() {
            return None;
        }
        let was = self
            .book
            .with_value(|b| b.clean().map(|d| field(d).clone()));
        was.filter(|was| was != now)
    }

    /// The `src` that the source has for the element picked.
    pub(super) fn picture_before(self) -> String {
        self.book
            .with_value(|b| b.clean().map(|d| d.src.clone()).unwrap_or_default())
    }

    /// The colours of the project's design system are known, or it has none.
    pub fn set_design(self, design: Option<DesignColors>) {
        self.design.set(design);
        if self.colors.with_untracked(Option::is_some) {
            self.colors.update(|c| {
                if let Some(c) = c {
                    let now = self
                        .design
                        .with_untracked(|d| page_colors::ordered(&c.page, d.as_ref()));
                    c.all = page_colors::kept_order(&c.all, now);
                }
            });
        }
    }

    /// The page told its sizes for the element picked, which is `shown`. Once:
    /// a mark must not move away from under a press. But those told before a
    /// style sheet came are not the page's.
    pub(super) fn sizes_read(self, page: &PageSizes, shown: Option<&Inspected>) {
        let known = |s: &Option<Sizes>| s.as_ref().is_some_and(|s| !s.page.early || page.early);
        if !self.in_fields(true, &page.el) || self.sizes.with_untracked(known) {
            return;
        }
        let first = shown.filter(|i| i.el == page.el).map(|i| {
            let had = |(prop, value): (&String, &String)| {
                let before = i.before.get(prop).unwrap_or(value);
                (prop.clone(), strip::rounded(before))
            };
            i.styles.iter().map(had).collect()
        });
        self.sizes.set(Some(Sizes {
            page: page.clone(),
            first: first.unwrap_or_default(),
        }));
    }

    /// `shown` was read with the pointer out of the page: the colours it had
    /// are not those of its `:hover`.
    pub(super) fn colors_at_rest(self, shown: &Inspected) {
        if !self.in_fields(true, &shown.el) {
            return;
        }
        self.at_rest.set_value(true);
        let first = first_colors(shown);
        let known = |c: &Option<Palette>| c.as_ref().is_some_and(|c| c.first != first);
        if self.colors.with_untracked(known) {
            self.colors.update(|c| {
                if let Some(c) = c {
                    c.first = first;
                }
            });
        }
    }

    /// The page told its colours for the element picked, which is `shown`.
    pub(super) fn colors_read(self, page: &PageColors, shown: Option<&Inspected>) {
        if !self.in_fields(true, &page.el) {
            return;
        }
        let mut all = self
            .design
            .with_untracked(|d| page_colors::ordered(page, d.as_ref()));
        // Told before a style sheet came, they are not those of the page.
        let was = self.colors.get_untracked();
        let was = was.filter(|w| !w.page.early || page.early);
        if let Some(was) = &was {
            all = page_colors::kept_order(&was.all, all);
        }
        let first = was.map(|w| w.first).unwrap_or_else(|| {
            let shown = shown.filter(|i| i.el == page.el);
            shown.map_or_else(BTreeMap::new, first_colors)
        });
        self.colors.set(Some(Palette {
            page: page.clone(),
            all,
            first,
        }));
    }

    /// How many changes the user must say more of (`doubt`) before they are
    /// written. Tracks it.
    pub fn doubted(self) -> usize {
        if !self.doubt.get() {
            return 0;
        }
        self.track_drafts();
        let typed = self.drafts();
        self.book.with_value(|b| b.changes(&typed))
    }

    /// The changes typed for elements of `file`, the one shown, with what
    /// each element read as. Not one that the user must say more of (`doubt`).
    fn typed_for(self, file: &str) -> Vec<(ElementName, mm::DraftBook, mm::Drafts)> {
        let mut out = Vec::new();
        if let Some(el) = self.selected.get_untracked()
            && !self.doubt.get_untracked()
        {
            out.push((el, self.book.get_value(), self.drafts()));
        }
        self.kept.with_untracked(|k| {
            let kept = k.get(file).into_iter().flat_map(|k| &k.elements);
            out.extend(kept.map(|e| (e.selected.clone(), e.book.clone(), e.drafts.clone())));
        });
        out.retain(|(_, book, drafts)| book.dirty(drafts));
        out
    }

    /// The pictures chosen for elements of `file` and not saved.
    fn chosen_pictures(self, file: &str) -> Vec<(ElementName, mm::DraftBook, String)> {
        let typed = self.typed_for(file).into_iter();
        let chosen = typed.filter(|(_, book, typed)| {
            !typed.src.is_empty() && book.clean().is_some_and(|c| c.src != typed.src)
        });
        chosen
            .map(|(el, book, typed)| (el, book, typed.src))
            .collect()
    }

    /// What was typed for the element picked goes: the fields show the source.
    fn clean(self) {
        self.typed.set(None);
        self.doubt.set(false);
        let mut book = mm::DraftBook::default();
        let drafts = match self.element.get_untracked() {
            Some(Ok(el)) => book.read(&mm::Drafts::default(), &el, false),
            _ => mm::Drafts::default(),
        };
        self.book.set_value(book);
        self.set_drafts(drafts);
        self.anew.update(|n| *n = n.wrapping_add(1));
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
    pub(super) fn in_fields(self, shown: bool, el: &ElementName) -> bool {
        shown && self.selected.with_untracked(|s| s.as_ref() == Some(el))
    }

    /// A write of `file` saved the drafts `sent` for `part` of the element
    /// `el`: in the fields, or kept (another element or file shows
    /// now), where it goes once nothing is left to apply.
    fn written(self, file: &str, shown: bool, el: &ElementName, part: mm::Part, sent: &mm::Drafts) {
        // The page shows the picture of the source from its next load on.
        let picture = self.pictures.with_value(|p| {
            p.iter()
                .find(|(e, src)| e == el && *src == sent.src)
                .cloned()
        });
        if let Some(picture) = picture.filter(|_| shown && !matches!(part, mm::Part::Html)) {
            self.saved_pictures.update_value(|s| {
                s.retain(|(e, _)| e != el);
                s.push(picture);
            });
        }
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
    pub(super) fn settle(self, keep: bool) {
        let Some(Ok(el)) = self.element.get_untracked() else {
            return;
        };
        let typed = self.drafts();
        let drafts = self.book.try_update_value(|book| {
            let drafts = book.read(&typed, &el, keep);
            book.agreed(&el);
            drafts
        });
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
                self.book.update_value(|b| b.retext(before, text));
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
                e.book.retext(before, text);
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

    /// Whether a write, undo or redo of `file` is not answered yet.
    pub(super) fn writes(self, file: &str) -> bool {
        self.busy.try_get_untracked() == Some(true)
            && self.written.try_with_value(|f| f == file) == Some(true)
    }

    /// The panel was drawn again: the focus, if it went to the page's body,
    /// goes back to the control it was on, or to "All properties" while that
    /// control is off. `last`: nothing more is drawn after this.
    ///
    /// The panel scrolls to it only for the keyboard: under a pointer it would
    /// take away the button pressed next.
    ///
    /// Not while a write is on its way: a read that lands then finds the
    /// control pressed off, and the focus would go elsewhere for good. The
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
            // One not shown now (Save with nothing to save) takes no focus.
            let find = |css: &str| {
                let el = document().query_selector(css).ok().flatten()?;
                (!el.matches(".unseen, .unseen *").unwrap_or(false)).then_some(el)
            };
            let to = find(&format!("[data-testid=\"{testid}\"]:not(:disabled)"))
                .or_else(|| find("[data-testid=manual-all]:not(:disabled)"))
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
        if let Some(before) = r.previous_version_id.clone() {
            self.history.update(|h| {
                h.record(Step {
                    label: label.to_owned(),
                    before,
                    after: r.version.id.clone(),
                    texts: super::preview_tools::text_steps(edits),
                    followed: moved,
                    edits: ElementEdit::to_send(edits),
                });
            });
        }
    }

    fn drafts(self) -> mm::Drafts {
        mm::Drafts {
            href: self.href.get_untracked(),
            src: self.src.get_untracked(),
            alt: self.alt.get_untracked(),
            attrs: self.attrs.get_untracked(),
            html: self.html.get_untracked(),
        }
    }

    /// Subscribes the running effect to the typed fields.
    pub(super) fn track_drafts(self) {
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

    /// The picked element is read, and the page shows what the source has in
    /// it. Else it is not taken out or written whole: the page does not show
    /// all that would go.
    pub(super) fn whole(self) -> bool {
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

impl Manual {
    /// What failed, in the user's words, with nothing to try again.
    fn fails(self, text: String) {
        self.error.set(Some(Problem {
            text,
            of: None,
            retry: false,
        }));
    }
}

impl StudioCtx {
    /// Edit mode starts: "All properties" closed, unless a change is typed
    /// there, and the element left last with a change not applied, if any.
    pub(super) fn enter_edit(self) {
        let m = self.tools.manual;
        m.error.set(None);
        if !m.unapplied() {
            m.all_open.set(false);
            m.view.set(View::Props);
        }
        if m.selected.with_untracked(Option::is_none) {
            m.bring_back_last(self.active_untracked().as_deref());
        }
        // An element picked here before (its draft kept over a file
        // switch) is outlined and read again.
        self.manual_ready();
    }

    /// No element is picked; what was typed for it is kept. The frame's
    /// outline goes.
    pub(super) fn manual_deselect(self) {
        self.drop_unfollowed(None);
        self.tools
            .manual
            .put_aside(self.active_untracked().as_deref());
        bridge::post_main(&pb::mark(None, false));
    }

    /// Esc in edit mode, one step back: a preview ends, "All properties" closes, then no
    /// element is picked, then out of the mode. (Esc in a text being typed ends
    /// the typing, in the bridge.) `in_page`: the key was pressed in the page.
    pub(super) fn edit_back(self, in_page: bool) {
        let m = self.tools.manual;
        // Pressed in the page, the strip did not see it.
        if m.preview.end() {
            return;
        }
        if m.all_open.get_untracked() {
            m.all_open.set(false);
            if !in_page {
                super::focus::focus_testid_next_frame("manual-all");
            }
            return;
        }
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
    pub(super) fn type_in(self, el: &ElementName) {
        bridge::focus_main();
        bridge::post_main(&pb::text_start(el));
    }

    /// A new document in the frame (after an edit, an undo, a live
    /// reload): read the layers and the picked element again.
    pub(super) fn manual_ready(self) {
        bridge::post_main(&pb::layers_request());
        let m = self.tools.manual;
        m.pictures.set_value(Vec::new());
        m.saved_pictures.set_value(Vec::new());
        self.find_pictures();
        if let Some(sel) = m.selected.get_untracked() {
            if let Some(text) = m.found_text.get_value() {
                // Still to be told whether it holds Find's match: ask so.
                bridge::post_main(&pb::mark_picked(&sel, true, Some(&text)));
                bridge::post_main(&pb::inspect_holding(&sel, &text));
            } else {
                bridge::post_main(&pb::mark_picked(&sel, false, None));
                bridge::post_main(&pb::inspect(&sel));
            }
            self.mark_cards();
            self.show_spaces();
            bridge::post_main(&pb::page_colors_request(&sel));
        }
    }

    /// An element picked in the preview, or in the panel (`scroll`: it may
    /// be out of view). A pick in the preview moves nothing: the second
    /// click of a double one must land on the same text. What was typed for
    /// the element left is kept; the same one picked again keeps its fields.
    pub(super) fn manual_select(self, el: &ElementName, scroll: bool) {
        let m = self.tools.manual;
        m.preview.end();
        if m.in_fields(true, el) {
            m.found_text.set_value(None);
            m.name_again(el);
        } else {
            self.drop_unfollowed(Some(el));
            m.pick(self.active_untracked().as_deref(), el);
        }
        bridge::post_main(&pb::mark_picked(el, scroll, None));
        self.inspect(el);
        // Once for a pick: the same element keeps the ones it has.
        if m.colors.with_untracked(Option::is_none) {
            bridge::post_main(&pb::page_colors_request(el));
        }
    }

    /// Picks `el`, a box around the element picked. The page stays where it is,
    /// as the element is in it.
    pub(super) fn manual_outer(self, el: &ElementName, in_page: bool) {
        let m = self.tools.manual;
        let mut below = m.below.get_value();
        below.extend(m.selected.get_untracked());
        self.manual_select(el, false);
        m.below.set_value(below);
        if !in_page {
            // The button or the control that had the focus went.
            super::focus::focus_testid_next_frame("tool-panel");
        }
    }

    /// Alt+Up: picks the box around the element picked. Alt+Down: back to the
    /// one it was picked from.
    pub(super) fn manual_step(self, up: bool, in_page: bool) {
        let m = self.tools.manual;
        let Some(now) = m.selected.get_untracked() else {
            return;
        };
        if up {
            let next = self.tools.inspected.with_untracked(|i| {
                let i = i.as_ref()?;
                let kind = strip::ElementKind::of(&i.tag, i.text_only, &i.facts);
                let all = Around::of(kind, i).all;
                // Pressed twice: the page has not told of the first one yet.
                let from = match i.el == now {
                    true => 0,
                    false => all.iter().position(|p| *p == now)? + 1,
                };
                all.get(from).cloned()
            });
            if let Some(next) = next {
                self.manual_outer(&next, in_page);
            }
            return;
        }
        let mut below = m.below.get_value();
        if let Some(back) = below.pop() {
            self.manual_select(&back, false);
            m.below.set_value(below);
            if !in_page {
                super::focus::focus_testid_next_frame("tool-panel");
            }
        }
    }

    /// The picture `src` for the element picked, a change to save.
    pub(super) fn choose_picture(self, src: String) {
        let m = self.tools.manual;
        if let Some(el) = m.selected.get_untracked() {
            m.unsure_pictures.update_value(|u| u.retain(|e| *e != el));
        }
        m.src.set(src);
        // Before the preview ends: the page goes from the one to the other.
        self.show_pictures();
        m.preview.end();
    }

    /// The page loaded: shows the pictures chosen on the elements that are
    /// still where they were. An agent may have written another one there.
    fn find_pictures(self) {
        let m = self.tools.manual;
        let Some(file) = self.active_untracked() else {
            return;
        };
        let chosen = m.chosen_pictures(&file);
        m.unsure_pictures
            .set_value(chosen.iter().map(|(el, ..)| el.clone()).collect());
        m.picture_load.update_value(|n| *n = n.wrapping_add(1));
        let load = m.picture_load.get_value();
        let path = format!("{}/source-element", self.base());
        let page = Some(self.tools.page_tag());
        let work = async move {
            let mut there = Vec::new();
            for (el, book, _) in chosen {
                let req = SourceElementRequest {
                    file: file.clone(),
                    selector: el.to_send().to_owned(),
                    page: page.clone(),
                    place_only: true,
                    ..SourceElementRequest::default()
                };
                let now = api::post::<_, SourceElementResponse>(&path, &req).await;
                if now.is_ok_and(|now| book.is_for(&now)) {
                    there.push(el);
                }
            }
            there
        };
        self.tasks.spawn_then(work, move |there| {
            if m.picture_load.get_value() == load {
                m.unsure_pictures
                    .update_value(|u| u.retain(|el| !there.contains(el)));
                self.show_pictures();
            }
        });
    }

    /// The page shows the pictures chosen for its elements and not saved.
    pub(super) fn show_pictures(self) {
        let m = self.tools.manual;
        let Some(file) = self.active_untracked() else {
            return;
        };
        let chosen = m.chosen_pictures(&file).into_iter();
        let mut all: Vec<_> = m.unsure_pictures.with_value(|unsure| {
            let sure = chosen.filter(|(el, ..)| !unsure.contains(el));
            sure.map(|(el, _, src)| (el, src)).collect()
        });
        for one in m.saved_pictures.get_value() {
            if !all.iter().any(|(el, _)| *el == one.0) {
                all.push(one);
            }
        }
        if m.pictures.with_value(|was| *was != all) {
            bridge::post_main(&pb::pictures(&all));
            m.pictures.set_value(all);
        }
    }

    /// Out of edit mode the page shows what it has.
    pub(super) fn hide_pictures(self) {
        let m = self.tools.manual;
        let was = m.pictures.try_update_value(std::mem::take);
        if was.is_some_and(|was| !was.is_empty()) {
            bridge::post_main(&pb::pictures(&[]));
        }
    }

    /// Find's pick of `selector`, which must hold the match `text`: the
    /// frame answers missing for another element, and then none is
    /// picked (#563).
    pub(super) fn manual_select_found(self, selector: &str, text: &str) {
        let m = self.tools.manual;
        let el = ElementName::of_source(selector);
        self.drop_unfollowed(Some(&el));
        m.pick(self.active_untracked().as_deref(), &el);
        m.found_text.set_value(Some(text.to_owned()));
        bridge::post_main(&pb::mark_picked(&el, true, Some(text)));
        self.tools.extracted.set(None);
        bridge::post_main(&pb::inspect_holding(&el, text));
        bridge::post_main(&pb::page_colors_request(&el));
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
                // way: no script did, so it is read again after that. The
                // same while the strip writes this file and a change of the
                // element is not answered yet: the source has it, the drafts
                // do not know, and the answer would then set them back to
                // what they were at the press.
                let again = res
                    .as_ref()
                    .is_ok_and(|el| el.text_by_script || (m.writes(&file) && m.unapplied()));
                if waited || !again {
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
                self.read_cards(file.clone(), &shown);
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

    /// How many changes of the shown file are not written: the number in
    /// Save. Tracks what it counts.
    pub(super) fn edit_changes(self) -> usize {
        let Some(file) = self.active() else { return 0 };
        let m = self.tools.manual;
        let typed = m.typed.with(|typed| {
            let prop = typed.as_ref()?;
            let el = m.selected.get()?;
            let counted = self.tools.overrides.with(|l| {
                l.iter()
                    .any(|o| o.el == el && o.prop == *prop && !o.unfollowed)
            });
            (!counted).then_some(1)
        });
        self.tools.overrides.with(|l| strip::style_changes(l))
            + m.changes(&file)
            + typed.unwrap_or(0)
    }

    /// Writes `batch` as one manual version and records it for undo; what it
    /// holds is clean once it is saved. A write that does not come about says
    /// so. `after` hears whether it was written, and whether its file is still
    /// shown.
    fn manual_write(self, batch: Batch, after: impl FnOnce(bool, bool) + 'static) {
        let m = self.tools.manual;
        if m.busy.get_untracked() {
            return;
        }
        m.keep_focus();
        m.busy.set(true);
        m.written.set_value(batch.file.clone());
        m.error.set(None);
        let tools = self.tools;
        let mut batch = batch;
        // A picture uploaded for an element and written now is the page's:
        // the server takes it in the same step as the write, so no release of
        // this page's drafts can delete it after.
        let claim: Vec<String> = m.uploaded.with_value(|u| {
            let put = |path: &str| {
                let src = mm::relative_url(&batch.file, path);
                batch.sent.iter().any(|s| s.drafts.src == src)
            };
            u.iter().filter(|p| put(p)).cloned().collect()
        });
        let slide = self.shown_slide_untracked();
        let (base, session) = (self.base(), self.draft_session.get_value());
        // The write lands even if the Studio is left meanwhile; the strip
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
        // The page did not say yet whether it follows a style: one it does
        // not follow is no change. No turn meanwhile: a text typed as the
        // page loaded is written before the page has its key.
        let waits = batch.styles.iter().any(|o| o.asked);
        let writes = tools.writes();
        let turn = (!waits).then(|| writes.take());
        let taken = claim.clone();
        let work = async move {
            let turn = if let Some(turn) = turn {
                turn
            } else {
                self.styles_answered(&batch.file, &mut batch.styles).await;
                writes.take()
            };
            turn.ready().await;
            self.catch_up(&mut batch);
            let kept = batch.leave_out_unfollowed();
            let edits = batch.all();
            let load = tools.frame_id();
            let mut held = Held::default();
            // A page that loads before the answer waits for it: it says what
            // each element is called then, and how it reads.
            let moves = moves_elements(edits.iter().map(|e| &e.edit));
            let answer = moves.then(|| tools.restoring()).flatten();
            if moves {
                self.place_all_styles(&batch.file).await;
            }
            let res = if edits.is_empty() {
                None
            } else {
                held = self.held_places(&batch.file);
                let to_send = ElementEdit::to_send(&edits);
                let label = mm::version_label(&to_send, t(batch.label()), slide);
                let shown = self.shows(&batch.file);
                let req = SourceEditRequest {
                    file: batch.file.clone(),
                    edits: to_send,
                    label: Some(label),
                    claim: taken,
                    held: held.to_send(),
                    page: shown.then(|| tools.shown_page()).flatten(),
                };
                Some(api::post::<_, SourceEditResponse>(&path, &req).await)
            };
            if holds && sends.try_update_value(|s| s.end(&session)) == Some(true) {
                super::drafts::release(&base, &session);
            }
            let written = Written {
                batch,
                edits,
                kept,
                load,
                res,
                held,
            };
            (written, (turn, answer))
        };
        self.tasks.spawn_then(work, move |(written, turns)| {
            let Written {
                batch,
                edits,
                kept,
                load,
                res,
                held,
            } = written;
            // Another file shown meanwhile: the strip, its history and its
            // selection are that file's; only `file`'s kept drafts follow.
            let file = &batch.file;
            let shown = self.shows(file);
            let ok = matches!(res, Some(Ok(_)));
            let mut problem = None;
            match res {
                Some(Ok(r)) => {
                    // The image it took is the project's now: listed.
                    if holds {
                        self.refresh_files();
                    }
                    let moved = held.moved(&r.followed);
                    if shown {
                        m.record(t(batch.label()), &r, &edits, moved.clone());
                        tools.page_written(&r, &edits);
                    }
                    tools.saved(&r.file.path, r.version.version);
                    m.wrote(file, shown, &edits);
                    for s in &batch.sent {
                        m.written(file, shown, &s.el, s.part, &s.drafts);
                    }
                    m.uploaded
                        .update_value(|u| u.retain(|p| !claim.contains(p)));
                    self.styles_written(file, shown, &batch.styles, &load);
                    // The next element may take the name of one that went.
                    tools.change_overrides(file, shown, |list| drop_removed(list, &edits));
                    // Last: what was written is found by the names it had.
                    let picked = m.selected.get_untracked();
                    self.follow_places(file, &moved);
                    let now = m.selected.get_untracked();
                    // The page that loaded meanwhile was asked by the old one.
                    if shown
                        && now != picked
                        && tools.frame_id() != load
                        && let Some(now) = now
                    {
                        bridge::post_main(&pb::mark_picked(&now, false, None));
                        bridge::post_main(&pb::inspect(&now));
                    }
                }
                Some(Err(e)) => problem = Some(self.refused(&e, &edits, shown)),
                None => {}
            }
            // The control of the element picked says so of its own style.
            let unsaid = |o: &&Override| !ok || !m.in_fields(shown, &o.el);
            if let Some(o) = kept.iter().find(unsaid).filter(|_| problem.is_none()) {
                problem = Some(Problem {
                    text: t(T::EditKeepsOld).to_owned(),
                    of: (!m.in_fields(shown, &o.el)).then(|| (o.el.clone(), o.tag.clone())),
                    retry: false,
                });
            }
            if let Some(problem) = problem {
                if shown {
                    m.error.set(Some(problem));
                } else {
                    self.notice.set(Some(format!("{file}: {}", problem.text)));
                }
            }
            after(ok, shown);
            m.busy.set(false);
            drop(turns);
            // Written: the element is read again.
            m.give_focus_back(!ok || m.selected.with_untracked(Option::is_none));
        });
    }

    /// Whether `file` is the one on screen now. Safe after an `await`.
    pub(super) fn shows(self, file: &str) -> bool {
        let active = self.tabs.try_with_untracked(|t| t.active.clone());
        active.flatten().as_deref() == Some(file)
    }

    /// `batch` comes to its turn. A text typed in the page and written before
    /// it changed what its changes expect: they expect that from now on. Not
    /// what is typed as HTML: it holds the text of before, and would take the
    /// new one away. It is refused then, as its element reads otherwise.
    fn catch_up(self, batch: &mut Batch) {
        let tools = self.tools;
        if tools.overrides.try_with_untracked(|_| ()).is_none() {
            return; // The Studio is gone.
        }
        let (m, file) = (tools.manual, batch.file.as_str());
        let shown = self.shows(file);
        for e in batch.edits.iter_mut().filter(|e| !e.edit.remove) {
            if let Some((text, place)) = m.expects(file, shown, &e.el) {
                e.edit.expect_text = Some(text);
                e.edit.expect_place = place;
            }
        }
        // What its own source was stays: HTML is made from it.
        for e in &mut batch.whole {
            let own = |place: Option<ElementPlace>| place.map(|p| p.own);
            if let Some((_, place)) = m.expects(file, shown, &e.el)
                && own(place) == own(e.edit.expect_place)
            {
                e.edit.expect_place = place;
            }
        }
        let now = if shown {
            tools.overrides.get_untracked()
        } else {
            m.kept_styles(file)
        };
        for o in &mut batch.styles {
            let same = |n: &&Override| n.el == o.el && n.prop == o.prop && n.value == o.value;
            if let Some(n) = now.iter().find(same) {
                *o = n.clone();
            }
        }
    }

    /// The styles `sent` are in the source of `file` now. The page showed load
    /// `load` when they went.
    fn styles_written(self, file: &str, shown: bool, sent: &[Override], load: &str) {
        if sent.is_empty() {
            return;
        }
        let tools = self.tools;
        tools.change_overrides(file, shown, |list| drop_sent(list, sent));
        if !shown {
            return;
        }
        tools.extracted.set(None);
        // The page loaded again before the answer: the styles were put back on
        // it, over the same ones from the source.
        if tools.frame_id() != load {
            let sent: Vec<_> = sent
                .iter()
                .map(|o| (o.el.clone(), o.prop.clone()))
                .collect();
            self.post_resets(&sent);
        }
    }

    /// What the refusal `e` of a write of `edits` says, and of which element;
    /// `shown`: their file is on screen.
    fn refused(self, e: &api::HttpError, edits: &[ElementEdit], shown: bool) -> Problem {
        let m = self.tools.manual;
        let at = e.params.get("edit").and_then(|n| n.parse::<usize>().ok());
        let of = at
            .and_then(|at| edits.get(at))
            .filter(|edit| edits.len() > 1 || !m.in_fields(shown, &edit.el))
            .map(|edit| {
                let tag = edit.edit.expect_tag.clone().unwrap_or_default();
                (edit.el.clone(), tag)
            });
        let changed = e.code == Some(ErrorCode::Conflict);
        // HTML is made from the element as it was: it is refused each time.
        let html = at
            .and_then(|at| edits.get(at))
            .is_some_and(|edit| edit.edit.outer_html.is_some());
        Problem {
            text: if changed {
                t(T::EditNotSaved).to_owned()
            } else {
                self.failed_to(T::ManualApplyFailed, e)
            },
            of,
            retry: !not_in_source(e) && !html,
        }
    }

    /// Save: every change of the shown file in one write, so that one Undo
    /// takes them all back. What it writes is what there is at the press.
    pub(super) fn manual_save(self) {
        let m = self.tools.manual;
        m.preview.end();
        let Some(file) = self.active_untracked() else {
            return;
        };
        if m.busy.get_untracked() {
            return;
        }
        let mut edits = Vec::new();
        let mut whole = Vec::new();
        // The elements with new HTML, and the HTML they had.
        let mut html: Vec<(ElementName, String)> = Vec::new();
        let mut sent = Vec::new();
        for (el, book, drafts) in m.typed_for(&file) {
            match book.edit(&drafts) {
                // Typed otherwise, and the same: the source has it.
                Ok(None) => m.written(&file, true, &el, mm::Part::Attributes, &drafts),
                Ok(Some((edit, part))) => {
                    let edit = ElementEdit::new(el.clone(), edit);
                    if part == mm::Part::Html {
                        html.push((el.clone(), book.html().to_owned()));
                        whole.push(edit);
                    } else {
                        edits.push(edit);
                    }
                    sent.push(Sent { el, part, drafts });
                }
                Err(e) => {
                    let of = (!m.in_fields(true, &el)).then(|| (el, book.tag().to_owned()));
                    m.error.set(Some(Problem {
                        text: tf(T::ManualInvalidAttributes, &[&e]),
                        of,
                        retry: false,
                    }));
                    return;
                }
            }
        }
        let mut styles = self.tools.overrides.get_untracked();
        styles.retain(|o| !o.unfollowed);
        // New HTML takes the place of all that is in its element: a change in
        // there would be lost with a Save that said it was written. It stays.
        let lost = |el: &ElementName| {
            html.iter().any(|(h, old)| {
                h.holds(el) || h != el && el.anchor().is_some_and(|id| has_in(old, id))
            })
        };
        let typed = |el: &ElementName| html.iter().any(|(h, _)| h == el);
        edits.retain(|e| !lost(&e.el));
        whole.retain(|e| !lost(&e.el));
        sent.retain(|s| !lost(&s.el));
        styles.retain(|o| !lost(&o.el) && !typed(&o.el));
        if edits.is_empty() && styles.is_empty() && whole.is_empty() {
            return;
        }
        let batch = Batch {
            file,
            edits,
            sent,
            styles,
            whole,
            label: None,
        };
        self.manual_write(batch, |_, _| {});
    }

    /// Discard: every change of the shown file that is not written goes.
    pub(super) fn manual_discard(self) {
        let m = self.tools.manual;
        m.preview.end();
        self.reset_all_overrides();
        if let Some(file) = self.active_untracked() {
            m.change_kept(&file, |k| k.elements.clear());
        }
        m.clean();
        m.error.set(None);
        super::focus::focus_testid_next_frame("tool-panel");
    }

    /// The changes of `el` alone go: a Save was refused for them.
    pub(super) fn discard_element(self, el: &ElementName) {
        let m = self.tools.manual;
        let tried: Vec<Override> = self
            .tools
            .overrides
            .with_untracked(|l| l.iter().filter(|o| o.el == *el).cloned().collect());
        for o in tried {
            self.reset_override(&o.el, &o.prop);
        }
        if m.in_fields(true, el) {
            m.clean();
        } else if let Some(file) = self.active_untracked() {
            m.drop_element(&file, el);
        }
        m.error.set(None);
        super::focus::focus_testid_next_frame("tool-panel");
    }

    /// A picture just uploaded for `el` of `file`, which is in the fields, is
    /// written at once, alone: the other changes wait for Save.
    fn save_picture(self, file: String, el: ElementName) {
        let m = self.tools.manual;
        let drafts = m.drafts();
        let edit = m.book.with_value(|b| b.picture(&drafts));
        let Some(edit) = edit.filter(|_| !m.doubt.get_untracked()) else {
            return;
        };
        let edit = ElementEdit::new(el.clone(), edit);
        let sent = Sent {
            el,
            part: mm::Part::Picture,
            drafts,
        };
        let batch = Batch::one(file, edit, Some(sent), T::ManualApplyContent);
        self.manual_write(batch, |_, _| {});
    }

    pub(super) fn manual_delete(self) {
        let m = self.tools.manual;
        m.preview.end();
        let (Some(file), Some(mut edit)) = (self.active_untracked(), self.manual_target()) else {
            return;
        };
        edit.edit.remove = true;
        let picked = edit.el.clone();
        let batch = Batch::one(file, edit, None, T::ManualDelete);
        self.manual_write(batch, move |ok, shown| {
            // What was typed for it goes with it.
            if ok && m.in_fields(shown, &picked) {
                m.put_aside(None);
                bridge::post_main(&pb::mark(None, false));
            }
        });
    }

    /// Restores the version before (`undo`) or after the last step.
    pub(super) fn manual_history(self, undo: bool) {
        if let Some(file) = self.active_untracked() {
            self.history_of(file, undo);
        }
    }

    /// [`Self::manual_history`] of `file`, the one shown at the press.
    pub(super) fn history_of(self, file: String, undo: bool) {
        let m = self.tools.manual;
        m.preview.end();
        if m.busy.get_untracked() {
            return;
        }
        m.keep_focus();
        m.busy.set(true);
        m.written.set_value(file.clone());
        m.error.set(None);
        // A text typed in the page just now is the last step: it first. The
        // press may be handled before the messages that tell of it: they
        // came before this timer, so they are read by then.
        if self.after_typing(&file, undo) {
            return;
        }
        self.tasks
            .spawn_then(gloo_timers::future::TimeoutFuture::new(0), move |()| {
                if !self.after_typing(&file, undo) {
                    self.restore_step(file, undo);
                }
            });
    }

    /// [`Self::history_of`], no text being typed.
    fn restore_step(self, file: String, undo: bool) {
        let m = self.tools.manual;
        // Another file shown since the press: its history came in place of
        // this one's. Said, as the press did nothing.
        let left = move |file: &str| {
            m.busy.set(false);
            let why = tf(T::ManualHistoryFailed, &[file]);
            self.notice.set(Some(why));
        };
        if !self.shows(&file) {
            left(&file);
            return;
        }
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
                .filter(|_| self.shows(&file));
            let Some(step) = step else { return Err(file) };
            if moves_elements(&step.edits) {
                self.place_all_styles(&file).await;
            }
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
            Ok((file, step.texts, moves, res, (turn, answer)))
        };
        self.tasks.spawn_then(work, move |done| {
            let (file, texts, moves, res, turn) = match done {
                Ok(done) => done,
                Err(file) => {
                    // Shown still: there was no step.
                    if self.shows(&file) {
                        m.busy.set(false);
                    } else {
                        left(&file);
                    }
                    m.give_focus_back(true);
                    return;
                }
            };
            // Another file shown meanwhile: the history is that file's.
            let shown = self.shows(&file);
            match res {
                // The fields follow the restored source on its read,
                // except what was typed and not applied.
                Ok((moved, r)) => {
                    // The banner names the version the restore wrote.
                    self.tools.saved(&r.file.path, r.version.version);
                    // The answer first: it alone knows the names of now.
                    self.follow_places(&file, &moved);
                    self.follow_places(&file, &moves);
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
                        m.fails(why);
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

    pub(super) fn manual_upload(self, file: web_sys::File) {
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
                        self.save_picture(page, picked);
                    }
                    // Nothing to write: the element went, or is not picked.
                    m.give_focus_back(false);
                }
                Err(e) => {
                    m.busy.set(false);
                    m.give_focus_back(false);
                    m.take_upload(&page, self.active_untracked().as_deref(), &picked, None);
                    m.fails(e);
                }
            }
        });
    }
}

/// Whether `edit` sets only what the strip has a field for: the address of a
/// link, a picture and its description.
fn content_only(edit: &SourceEdit) -> bool {
    edit.attributes.keys().all(|name| match name.as_str() {
        "href" | "src" | "alt" => true,
        "srcset" | "sizes" => edit.whole_picture,
        _ => false,
    })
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
            attributes: vec![od_contracts::SourceAttribute {
                name: "alt".to_owned(),
                value: "was".to_owned(),
            }],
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
        m.alt.set(typed.to_owned());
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
            m.view.set(View::Html);
            m.all_open.set(true);
            assert_eq!(m.unapplied_files(Some("a.html")), ["a.html"]);
            m.forget(Some("a.html"), Some("b.html"));
            assert_eq!(m.alt.get_untracked(), "", "b.html shows none of it");
            assert!(m.selected.get_untracked().is_none());
            assert!(!m.unapplied(), "b.html has nothing typed");
            assert_eq!(
                m.unapplied_files(Some("b.html")),
                ["a.html"],
                "the leave guard still lists a.html"
            );
            m.forget(Some("b.html"), Some("a.html"));
            assert_eq!(m.alt.get_untracked(), "Typed not applied");
            assert_eq!(m.selected.get_untracked(), Some(named("p.lead")));
            assert_eq!(m.view.get_untracked(), View::Html);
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
            m.written(
                "a.html",
                false,
                &named("p.lead"),
                mm::Part::Attributes,
                &sent,
            );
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
            m.view.set(View::Html);
            m.all_open.set(true);
            m.alt.set("Title typed".to_owned());
            pick_read(m, "p");
            assert_eq!(m.alt.get_untracked(), "was", "p shows its own");
            assert_eq!(m.changes("a.html"), 1, "h1's, kept");
            m.attrs.set("{\"id\": \"x\"}".to_owned());
            assert_eq!(m.unapplied_files(Some("a.html")), ["a.html"], "listed once");
            assert_eq!(m.changes("a.html"), 2, "and p's");
            m.all_open.set(false);
            pick_read(m, "h1");
            assert_eq!(m.alt.get_untracked(), "Title typed");
            assert!(m.all_open.get_untracked(), "with the view it was typed in");
            assert_eq!(m.view.get_untracked(), View::Html);
            // p's write answers now: only p's change is written.
            let sent = mm::Drafts {
                attrs: "{\"id\": \"x\"}".to_owned(),
                ..mm::Drafts::of(&lead())
            };
            m.written("a.html", true, &named("p"), mm::Part::Attributes, &sent);
            assert_eq!(m.changes("a.html"), 1);
            assert!(m.unapplied(), "h1's is not");
            // Esc: none picked, h1's change kept.
            m.put_aside(Some("a.html"));
            assert!(m.selected.get_untracked().is_none() && !m.unapplied());
            assert_eq!(m.unapplied_files(Some("a.html")), ["a.html"]);
            m.bring_back_last(Some("a.html"));
            assert_eq!(m.alt.get_untracked(), "Title typed");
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
            assert_eq!(m.alt.get_untracked(), "was", "not the other's text");
            m.retext("b.html", false, &named("p.lead"), "was", "retyped");
            assert_eq!(m.alt.get_untracked(), "was");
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
            m.alt.set("Typed".to_owned());
            m.element
                .set(Some(Err(super::Unread::Failed("missing".to_owned()))));
            m.fill(&lead());
            assert_eq!(m.alt.get_untracked(), "Typed");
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
                assert_eq!(m.changes("a.html"), kept);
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
            m.alt.set("Typed".to_owned());
            let again: ElementName = serde_json::from_value(
                serde_json::json!({ "selector": "p:not([data-od-remade])", "element": "p" }),
            )
            .unwrap();
            assert!(m.in_fields(true, &again), "still in the fields");
            m.pick(Some("a.html"), &named("h1"));
            assert_eq!(m.changes("a.html"), 1);
            m.pick(Some("a.html"), &again);
            assert_eq!(m.alt.get_untracked(), "Typed", "back with it");
            let picked = m.selected.get_untracked().unwrap();
            assert_eq!(picked.to_send(), again.to_send());
            m.name_again(&named("h1"));
            assert_eq!(m.selected.get_untracked(), Some(again), "another's name");
        });
    }

    /// #696: a variable has another value at another element, so its answer
    /// must not reach the one picked since. A page read again keeps the order.
    #[test]
    fn colours_are_those_of_the_element_picked() {
        let owner = Owner::new();
        owner.with(|| {
            let m = Manual::new();
            let read = |el: &str, sea: &str| {
                let page: PageColors = serde_json::from_value(serde_json::json!({
                    "selector": el, "element": el,
                    "vars": [{ "name": "--sea", "value": sea, "refs": 1 }],
                    "colors": [{ "value": "#ffffff", "open": 0, "other": 3 }],
                }))
                .unwrap();
                m.colors_read(&page, None);
            };
            let css = |m: Manual| {
                let all = m.colors.get_untracked().map(|c| c.all);
                all.map(|l| l.iter().map(|s| s.value.clone()).collect::<Vec<_>>())
            };
            m.pick(Some("a.html"), &named("h1"));
            m.pick(Some("a.html"), &named("p"));
            read("h1", "#aa0000");
            assert_eq!(css(m), None, "the answer for the one before");
            read("p", "#0000aa");
            assert_eq!(css(m).unwrap(), ["#0000aa", "#ffffff"]);
            m.pick(Some("a.html"), &named("h1"));
            assert_eq!(css(m), None, "those of the one before");
        });
    }

    /// A Save takes the change of each element, but not the one the user must
    /// say more of; Discard puts the fields back to the source.
    #[test]
    fn a_save_takes_every_change_but_one_in_doubt() {
        let owner = Owner::new();
        owner.with(|| {
            let m = Manual::new();
            pick_read(m, "h1");
            m.alt.set("Title typed".to_owned());
            pick_read(m, "p");
            m.alt.set("Lead typed".to_owned());
            m.html.set("<p>new</p>".to_owned());
            assert_eq!(m.changes("a.html"), 3);
            let of = |m: Manual| -> Vec<ElementName> {
                m.typed_for("a.html").into_iter().map(|t| t.0).collect()
            };
            assert_eq!(of(m), [named("p"), named("h1")]);
            m.doubt.set(true);
            assert_eq!(of(m), [named("h1")], "p's waits for the answer");
            assert_eq!(m.doubted(), 2);
            m.clean();
            assert_eq!(m.alt.get_untracked(), "was");
            assert_eq!((m.doubted(), m.changes("a.html")), (0, 1));
        });
    }
}
