//! Messages of the preview bridge (`bridges/od-bridge.js`, spec 4.1) as the
//! host sees them. Decoding is lenient: unknown types become `Other`.

use crate::element_name::{ElementKey, ElementName};
use od_contracts::CommentRect;
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::BTreeMap;

/// An element picked in comment mode (`od:select`).
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Picked {
    #[serde(default)]
    pub od_id: Option<String>,
    /// Where a comment is anchored.
    pub selector: String,
    /// See [`Self::name`].
    #[serde(default)]
    pub element: Option<ElementKey>,
    #[serde(default)]
    pub tag: String,
    #[serde(default)]
    pub text: String,
    /// The text as laid out (`innerText`): blocks apart, for the note
    /// box's label (QA-060). `text` stays the anchor's.
    #[serde(default)]
    pub label: Option<String>,
    #[serde(default)]
    pub rect: CommentRect,
}

impl Picked {
    /// The element, as edit mode names it.
    #[must_use]
    pub fn name(&self) -> ElementName {
        ElementName::keyed(&self.selector, self.element.clone())
    }
}

/// Where a located comment's element is now (`None`: no longer matches).
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Located {
    pub id: String,
    #[serde(default)]
    pub rect: Option<CommentRect>,
    /// The element's text now, printed as `od:select` prints it.
    #[serde(default)]
    pub text: Option<String>,
}

/// One element of the page's layer tree (`od:layers`).
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Layer {
    #[serde(flatten)]
    pub el: ElementName,
    #[serde(default)]
    pub od_id: Option<String>,
    #[serde(default)]
    pub tag: String,
    /// `link`, `image`, `text` or `container`.
    #[serde(default)]
    pub kind: String,
    #[serde(default)]
    pub label: String,
    #[serde(default)]
    pub depth: u32,
    #[serde(default)]
    pub hidden: bool,
}

/// An inspected element (`od:inspect-result`): computed styles of the
/// inspected properties and the overrides set on it.
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Inspected {
    /// The frame's edit key: only the bridge has it (od-preview `edit_key`).
    #[serde(default)]
    pub key: Option<String>,
    #[serde(flatten)]
    pub el: ElementName,
    /// The selector no longer matches (the page reloaded or changed).
    #[serde(default)]
    pub missing: bool,
    #[serde(default)]
    pub tag: String,
    /// Its text without script code, capped (the source check's print).
    #[serde(default)]
    pub text: String,
    #[serde(default)]
    pub styles: BTreeMap<String, String>,
    /// The computed colours among `styles` as `#rrggbb`, or `transparent`:
    /// what the page shows, however the colour is written (#709).
    #[serde(default)]
    pub colors: BTreeMap<String, String>,
    /// The same with their alpha: `#rrggbbaa` when they have one.
    #[serde(default)]
    pub exact: BTreeMap<String, String>,
    /// The gradient or picture of its background, as computed.
    #[serde(default)]
    pub image: Option<String>,
    /// How well its own text, else the hardest one inside, is told from what
    /// is behind it, when known.
    #[serde(default)]
    pub contrast: Option<Contrast>,
    #[serde(default)]
    pub overrides: BTreeMap<String, String>,
    /// What the page had for each of `overrides`; a colour as in `exact`.
    #[serde(default)]
    pub before: BTreeMap<String, String>,
    #[serde(default)]
    pub text_only: bool,
    /// The properties set by hand that the page keeps its own value of.
    #[serde(default)]
    pub kept: Vec<String>,
    /// The properties the page sets by the width of the window.
    #[serde(default)]
    pub mobile: Vec<String>,
    #[serde(default)]
    pub facts: Facts,
    /// What the page calls it.
    #[serde(default)]
    pub name: PageName,
    /// The boxes around it, the nearest first.
    #[serde(default)]
    pub around: Vec<Parent>,
    /// Which one it is, when others on the page read the same.
    #[serde(default)]
    pub alike: Option<Alike>,
    /// Read again once the pointer had left the page: no `:hover` in it, and
    /// nothing else that the user did.
    #[serde(default)]
    pub rest: bool,
    /// Read with the pointer out of the page and no colour on its way to
    /// another: no `:hover` in it.
    #[serde(default)]
    pub calm: bool,
    /// The equal cards that stand next to each other (#696), this one among
    /// them, in page order. Empty for one alone.
    #[serde(default)]
    pub cards: Vec<Card>,
}

/// What the page shows of one of several equal cards: as in [`Inspected`].
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
pub struct Card {
    #[serde(flatten)]
    pub el: ElementName,
    #[serde(default)]
    pub tag: String,
    #[serde(default)]
    pub text: String,
    #[serde(default)]
    pub styles: BTreeMap<String, String>,
    #[serde(default)]
    pub exact: BTreeMap<String, String>,
    #[serde(default)]
    pub image: Option<String>,
    #[serde(default)]
    pub overrides: BTreeMap<String, String>,
    #[serde(default)]
    pub before: BTreeMap<String, String>,
    #[serde(default)]
    pub kept: Vec<String>,
}

/// What the page shows of an element: the one picked, or a card beside it.
#[derive(Debug, Clone, Copy)]
pub struct Seen<'a> {
    pub el: &'a ElementName,
    pub tag: &'a str,
    pub text: &'a str,
    pub styles: &'a BTreeMap<String, String>,
    pub exact: &'a BTreeMap<String, String>,
    pub image: Option<&'a String>,
    pub overrides: &'a BTreeMap<String, String>,
    pub before: &'a BTreeMap<String, String>,
    pub kept: &'a [String],
}

impl Inspected {
    /// What the page shows of `el`, if that is the element inspected or one of
    /// its cards.
    #[must_use]
    pub fn seen(&self, el: &ElementName) -> Option<Seen<'_>> {
        if self.missing {
            return None;
        }
        if self.el == *el {
            return Some(Seen {
                el: &self.el,
                tag: &self.tag,
                text: &self.text,
                styles: &self.styles,
                exact: &self.exact,
                image: self.image.as_ref(),
                overrides: &self.overrides,
                before: &self.before,
                kept: &self.kept,
            });
        }
        let card = self.cards.iter().find(|c| c.el == *el)?;
        Some(Seen {
            el: &card.el,
            tag: &card.tag,
            text: &card.text,
            styles: &card.styles,
            exact: &card.exact,
            image: card.image.as_ref(),
            overrides: &card.overrides,
            before: &card.before,
            kept: &card.kept,
        })
    }
}

/// The handle of the space above or below a section is dragged
/// (`od:space-drag`).
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
pub struct SpaceDrag {
    /// The frame's edit key: only the bridge has it (od-preview `edit_key`).
    #[serde(default)]
    pub key: Option<String>,
    #[serde(flatten)]
    pub el: ElementName,
    /// `top` or `bottom`.
    pub side: String,
    /// `move`, `end` or `cancel`.
    pub state: String,
    /// Where the pointer is, as a size in pixels.
    #[serde(default)]
    pub value: f64,
    /// With Shift: by one pixel each.
    #[serde(default)]
    pub fine: bool,
}

/// Where an element is in the window of the frame (`od:place`), in its pixels.
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
pub struct Place {
    /// The frame's edit key: only the bridge has it (od-preview `edit_key`).
    #[serde(default)]
    pub key: Option<String>,
    #[serde(flatten)]
    pub el: ElementName,
    pub left: f64,
    pub top: f64,
    pub right: f64,
    pub bottom: f64,
}

impl Place {
    /// How far up the frame goes, in its pixels, so that this is above `menu`
    /// (left, top, right, bottom), which is over the frame. As far as its own
    /// top stays in view; 0 where the two do not meet.
    #[must_use]
    pub fn above(&self, menu: [f64; 4]) -> f64 {
        const GAP: f64 = 8.0;
        let [left, top, right, bottom] = menu;
        let apart = self.right <= left
            || self.left >= right
            || self.bottom + GAP <= top
            || self.top >= bottom;
        if apart {
            return 0.0;
        }
        (self.bottom + GAP - top).min(self.top - GAP).max(0.0)
    }
}

/// What the page itself calls an element (#696): text of the page, to be shown
/// as text only.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(default)]
pub struct PageName {
    /// The first heading in it.
    pub heading: String,
    /// Its `data-od-label`, else its `aria-label`.
    pub label: String,
    /// Which one it is among those like it, from 1.
    pub number: u32,
}

/// A box around the element picked.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(default)]
pub struct Parent {
    #[serde(flatten)]
    pub el: ElementName,
    pub tag: String,
    pub facts: Facts,
    pub name: PageName,
    /// As large as the element right in it.
    pub same: bool,
}

/// The contrast of a text (WCAG), and the least that its size needs.
#[derive(Debug, Clone, Copy, Default, PartialEq, Deserialize)]
pub struct Contrast {
    pub ratio: f64,
    pub needs: f64,
}

/// The colours of the page (`od:page-colors`), as they are at `el`.
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
pub struct PageColors {
    /// The frame's edit key: only the bridge has it (od-preview `edit_key`).
    #[serde(default)]
    pub key: Option<String>,
    #[serde(flatten)]
    pub el: ElementName,
    /// A style sheet is on its way: told once more when it came.
    #[serde(default)]
    pub early: bool,
    #[serde(default)]
    pub vars: Vec<ColorVar>,
    /// Those painted.
    #[serde(default)]
    pub colors: Vec<ColorUse>,
}

/// A custom property of the page that is a colour.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
pub struct ColorVar {
    pub name: String,
    /// `#rrggbb`, or `#rrggbbaa`.
    pub value: String,
    /// How often the style sheets name it.
    #[serde(default)]
    pub refs: u32,
}

/// A colour that the page paints with.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
pub struct ColorUse {
    /// `#rrggbb`, or `#rrggbbaa`.
    pub value: String,
    /// How often, on the open slide of a deck.
    #[serde(default)]
    pub open: u32,
    /// How often elsewhere.
    #[serde(default)]
    pub other: u32,
}

/// The sizes of the page (`od:page-sizes`), for the marks of the rulers.
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
pub struct PageSizes {
    /// The frame's edit key: only the bridge has it (od-preview `edit_key`).
    #[serde(default)]
    pub key: Option<String>,
    #[serde(flatten)]
    pub el: ElementName,
    /// As in [`PageColors`].
    #[serde(default)]
    pub early: bool,
    #[serde(default)]
    pub deck: bool,
    /// By property.
    #[serde(default)]
    pub sizes: BTreeMap<String, Vec<SizeUse>>,
}

/// A size, in pixels, that the page uses.
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
pub struct SizeUse {
    pub value: f64,
    /// How often, on the open slide of a deck.
    #[serde(default)]
    pub open: u32,
    /// How often elsewhere.
    #[serde(default)]
    pub other: u32,
}

/// What tells the kind of an element that its tag does not say (#696).
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Facts {
    pub role: Option<String>,
    /// A slide of the deck.
    pub slide: bool,
    /// Its class says so, or one like it stands beside it.
    pub card: bool,
    /// It has a background or a border, and room in it: a link drawn as a
    /// button.
    pub own_box: bool,
    /// A text is right in it, maybe beside other elements.
    pub own_text: bool,
    /// An icon with a part in the text colour.
    pub paints: bool,
}

/// One of several elements of the page that read the same (#707).
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
pub struct Alike {
    /// Its number among them, from 1, in page order.
    pub n: u32,
    pub of: u32,
    /// A text near it and near no other of them, such as the heading of its
    /// card; empty when there is none.
    #[serde(default)]
    pub near: String,
}

/// One inline style override, as set in the preview, with the tag and
/// text its element had then: the bridge replays it, and the source takes
/// it, only on an element that still reads the same.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize, serde::Serialize)]
pub struct Override {
    #[serde(flatten)]
    pub el: ElementName,
    pub prop: String,
    pub value: String,
    #[serde(default)]
    pub tag: String,
    #[serde(default)]
    pub text: String,
    /// Where its element was in the source when the style was tried; None
    /// while that is not known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub place: Option<od_contracts::ElementPlace>,
    /// A script of the page changes its text (#705): `text` does not say
    /// which element it is. Its `place` is known, and its own source tells.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub scripted: bool,
    /// The page keeps its own value (it has an `!important`, for example):
    /// this is no change, and is not written.
    #[serde(skip)]
    pub unfollowed: bool,
    /// The page did not say yet whether it keeps its own value.
    #[serde(skip)]
    pub asked: bool,
    /// The number of the change that set it on several cards at once; 0 for
    /// one element alone.
    #[serde(skip)]
    pub together: u32,
}

/// An unsaved override `od:inspect-replay` could not put back: its element
/// no longer reads as it did.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Skipped {
    #[serde(flatten)]
    pub el: ElementName,
    pub prop: String,
}

/// A style on the page, and whether the page `kept` its own value.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Tried {
    #[serde(flatten)]
    pub el: ElementName,
    pub prop: String,
    pub value: String,
    #[serde(default)]
    pub kept: bool,
}

/// The text an element with an unsaved override holds, as the source check
/// prints it (`plainText` in the bridge).
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Print {
    #[serde(flatten)]
    pub el: ElementName,
    #[serde(default)]
    pub text: String,
}

/// Text changed in the preview (`od:text-edit`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TextEdit {
    /// The frame's edit key: only the bridge has it (od-preview `edit_key`).
    #[serde(default)]
    pub key: Option<String>,
    #[serde(flatten)]
    pub el: ElementName,
    #[serde(default)]
    pub tag: String,
    #[serde(default)]
    pub before: String,
    pub text: String,
    /// The file the host named when it turned edit mode on.
    #[serde(default)]
    pub doc: Option<String>,
    /// Which one it was, when others read the same before the edit.
    #[serde(default)]
    pub alike: Option<Alike>,
    /// What the elements with an override around this one read before the
    /// edit, and now.
    #[serde(default)]
    pub prints_before: Vec<Print>,
    #[serde(default)]
    pub prints: Vec<Print>,
}

/// Reply to `od:snapshot`: an SVG or PNG data URL, or an error.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Snapshot {
    pub request_id: String,
    #[serde(default)]
    pub data_url: Option<String>,
    #[serde(default)]
    pub format: Option<String>,
    #[serde(default)]
    pub error: Option<String>,
}

/// How a tweak is edited.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TweakKind {
    Color,
    Range,
    Select,
    Toggle,
    Text,
}

/// A choice of a `select` tweak: `"0.75"` or `{label, value}`.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(untagged)]
pub enum TweakOption {
    Plain(String),
    Labelled { label: String, value: String },
}

impl TweakOption {
    #[must_use]
    pub fn value(&self) -> &str {
        match self {
            Self::Plain(v) | Self::Labelled { value: v, .. } => v,
        }
    }

    #[must_use]
    pub fn label(&self) -> &str {
        match self {
            Self::Plain(v) | Self::Labelled { label: v, .. } => v,
        }
    }
}

/// A knob the artifact declares (`data-od-tweaks`, see `bridges/README.md`).
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct TweakDef {
    pub id: String,
    #[serde(rename = "type")]
    pub kind: TweakKind,
    #[serde(default)]
    pub label: Option<String>,
    #[serde(default)]
    pub min: Option<f64>,
    #[serde(default)]
    pub max: Option<f64>,
    #[serde(default)]
    pub step: Option<f64>,
    #[serde(default)]
    pub options: Vec<TweakOption>,
    #[serde(default)]
    pub default: Option<Value>,
}

impl TweakDef {
    /// The defs that decode; a malformed one is skipped, not fatal.
    #[must_use]
    pub fn parse_list(raw: &[Value]) -> Vec<Self> {
        raw.iter()
            .filter_map(|v| serde_json::from_value(v.clone()).ok())
            .collect()
    }

    #[must_use]
    pub fn title(&self) -> &str {
        self.label.as_deref().unwrap_or(&self.id)
    }

    /// The starting value as the control shows it.
    #[must_use]
    pub fn initial(&self) -> String {
        match &self.default {
            Some(Value::String(s)) => s.clone(),
            Some(Value::Bool(b)) => b.to_string(),
            Some(Value::Number(n)) => n.to_string(),
            _ => match self.kind {
                TweakKind::Select => self
                    .options
                    .first()
                    .map(|o| o.value().to_owned())
                    .unwrap_or_default(),
                TweakKind::Toggle => "false".to_owned(),
                TweakKind::Range => self.min.unwrap_or(0.0).to_string(),
                TweakKind::Color => "#000000".to_owned(),
                TweakKind::Text => String::new(),
            },
        }
    }
}

/// The accessibility check of the page as the frame renders it
/// (`od:a11y-result`), for the `od:a11y-check` with `request_id`.
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct A11yResult {
    /// The frame's edit key: only the bridge has it (od-preview `edit_key`).
    #[serde(default)]
    pub key: Option<String>,
    #[serde(default)]
    pub request_id: String,
    #[serde(default)]
    pub findings: Vec<od_contracts::LintFinding>,
    /// Why the check did not run in the frame.
    #[serde(default)]
    pub error: Option<String>,
}

/// Bridge → host.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(tag = "type")]
pub enum BridgeMsg {
    #[serde(rename = "od:ready")]
    Ready,
    #[serde(rename = "od:deck-ready")]
    DeckReady { count: u32 },
    #[serde(rename = "od:export-fit")]
    ExportFit(ExportFit),
    #[serde(rename = "od:slide-state")]
    SlideState {
        active: u32,
        count: u32,
        /// Of the [`Slide::asked`] this answers; none for any other move.
        #[serde(default, rename = "requestId")]
        request_id: Option<u32>,
    },
    #[serde(rename = "od:esc")]
    Esc,
    #[serde(rename = "od:select")]
    Select(Picked),
    #[serde(rename = "od:located")]
    Located { items: Vec<Located> },
    #[serde(rename = "od:inspect-result")]
    InspectResult(Box<Inspected>),
    #[serde(rename = "od:page-colors")]
    PageColors(PageColors),
    #[serde(rename = "od:page-sizes")]
    PageSizes(PageSizes),
    #[serde(rename = "od:place")]
    Place(Place),
    #[serde(rename = "od:space-drag")]
    SpaceDrag(SpaceDrag),
    #[serde(rename = "od:inspect-overrides")]
    InspectOverrides {
        #[serde(default)]
        items: Vec<Override>,
        #[serde(default)]
        css: String,
    },
    #[serde(rename = "od:inspect-replay-skipped")]
    InspectReplaySkipped {
        #[serde(default)]
        items: Vec<Skipped>,
    },
    /// After a replay: whether the page keeps its own value for each style
    /// put back.
    #[serde(rename = "od:inspect-tried")]
    InspectTried {
        #[serde(default)]
        key: Option<String>,
        #[serde(default)]
        items: Vec<Tried>,
    },
    #[serde(rename = "od:text-edit")]
    TextEdit(TextEdit),
    /// The text being typed in the page, on each change of it; `active` is
    /// false once the typing ended.
    #[serde(rename = "od:text-typing")]
    TextTyping {
        #[serde(default)]
        active: bool,
        #[serde(flatten)]
        edit: TextEdit,
    },
    /// The overridden elements around a text the host set
    /// ([`text_set`]), with what they read now.
    #[serde(rename = "od:text-prints")]
    TextPrints {
        #[serde(default)]
        key: Option<String>,
        #[serde(default)]
        prints: Vec<Print>,
    },
    /// A double-click (or Enter) on an element that holds no text of its
    /// own alone: an image, a box of other elements.
    #[serde(rename = "od:text-refused")]
    TextRefused,
    /// Esc in the page in edit mode, with no text being typed.
    #[serde(rename = "od:edit-esc")]
    EditEsc,
    /// Alt+Up or Alt+Down in the page in edit mode: to the box around the
    /// element picked, or back.
    #[serde(rename = "od:edit-step")]
    EditStep { up: bool },
    #[serde(rename = "od:tweaks")]
    Tweaks {
        #[serde(default)]
        tweaks: Vec<Value>,
    },
    #[serde(rename = "od:palette-state")]
    PaletteState {
        #[serde(default)]
        id: Option<String>,
    },
    #[serde(rename = "od:snapshot-result")]
    SnapshotResult(Snapshot),
    #[serde(rename = "od:layers")]
    Layers {
        #[serde(default)]
        key: Option<String>,
        #[serde(default)]
        items: Vec<Layer>,
        /// The fonts of the page's texts, the most used one first.
        #[serde(default)]
        fonts: Vec<String>,
    },
    /// A real click on a `target="_blank"` web link (QA-054).
    #[serde(rename = "od:open-link")]
    OpenLink {
        #[serde(default)]
        key: Option<String>,
        href: String,
    },
    /// The accessibility check's answer (`od:a11y-check`, #527): only the
    /// bridge has the frame's `key`.
    #[serde(rename = "od:a11y-result")]
    A11yResult(A11yResult),
    /// Web fonts the preview CSP blocked, so far (QA-110).
    #[serde(rename = "od:fonts-blocked")]
    FontsBlocked {
        #[serde(default)]
        urls: Vec<String>,
    },
    /// The compare view's frame scrolled (`bridges/od-compare.js`): how
    /// far, as fractions of what can scroll (#526).
    #[serde(rename = "od:scroll")]
    Scroll { x: f64, y: f64 },
    /// `[` or `]` pressed in a compare view's frame (#526).
    #[serde(rename = "od:compare-key")]
    CompareKey { key: String },
    #[serde(other)]
    Other,
}

impl BridgeMsg {
    /// `None` for anything that is not a bridge message.
    #[must_use]
    pub fn decode(json: &str) -> Option<Self> {
        let v: Value = serde_json::from_str(json).ok()?;
        let ty = v.get("type")?.as_str()?;
        if !ty.starts_with("od:") {
            return None;
        }
        Some(serde_json::from_value(v).unwrap_or(Self::Other))
    }
}

/// Deck navigation (`od:slide`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Slide {
    Next,
    Prev,
    First,
    Last,
    Go(u32),
}

impl Slide {
    /// Host → bridge message.
    #[must_use]
    pub fn message(self) -> Value {
        let (action, index) = match self {
            Self::Next => ("next", None),
            Self::Prev => ("prev", None),
            Self::First => ("first", None),
            Self::Last => ("last", None),
            Self::Go(i) => ("go", Some(i)),
        };
        let mut m = json!({ "type": "od:slide", "action": action, "protocolVersion": 1 });
        if let Some(i) = index {
            m["index"] = json!(i);
        }
        m
    }

    /// [`Self::message`], answered by the `od:slide-state` with this
    /// `request_id`.
    #[must_use]
    pub fn asked(self, request_id: u32) -> Value {
        let mut m = self.message();
        m["requestId"] = json!(request_id);
        m
    }
}

/// Host → bridge: outline the element `selector` (`None`: none), scrolled
/// into view when `scroll`.
#[must_use]
pub fn mark(selector: Option<&str>, scroll: bool) -> Value {
    json!({ "type": "od:mark", "selector": selector, "scroll": scroll })
}

/// Host → bridge: outline `selector` only if it holds Find's match `text`
/// (its source bytes), scrolled into view (#563).
#[must_use]
pub fn mark_holding(selector: &str, text: &str) -> Value {
    json!({ "type": "od:mark", "selector": selector, "scroll": true, "text": text })
}

/// A message about `el`: its selector and its key, and what `msg` says.
fn about(el: &ElementName, mut msg: Value) -> Value {
    if let (Value::Object(msg), Ok(Value::Object(name))) = (&mut msg, serde_json::to_value(el)) {
        msg.extend(name);
    }
    msg
}

/// Host → bridge: outline `el`, picked in edit mode, scrolled into view when
/// `scroll`; `text`: only if it holds this ([`mark_holding`]).
#[must_use]
pub fn mark_picked(el: &ElementName, scroll: bool, text: Option<&str>) -> Value {
    about(
        el,
        json!({ "type": "od:mark", "scroll": scroll, "text": text }),
    )
}

/// Host → bridge: run the accessibility check on the page as it renders
/// now; the answer (`od:a11y-result`) carries `request_id`.
#[must_use]
pub fn a11y_check(request_id: &str) -> Value {
    json!({ "type": "od:a11y-check", "requestId": request_id })
}

/// Host → bridge: send the layer tree (`od:layers`).
#[must_use]
pub fn layers_request() -> Value {
    json!({ "type": "od:layers-request" })
}

/// Host → bridge: selection mode on or off. A click picks the nearest
/// element with `data-od-id` (comments: a comment sticks to the part the
/// agent named), or with `exact` the element under the pointer (edit mode:
/// the text clicked must be the one edited).
#[must_use]
pub fn select_mode(enabled: bool, exact: bool) -> Value {
    json!({ "type": "od:select-mode", "enabled": enabled, "exact": enabled && exact })
}

/// Host → bridge: report (and keep reporting) where these comments'
/// elements are, by `(id, selector)`.
#[must_use]
pub fn locate<'a>(items: impl IntoIterator<Item = (&'a str, &'a str)>) -> Value {
    let items: Vec<Value> = items
        .into_iter()
        .map(|(id, selector)| json!({ "id": id, "selector": selector }))
        .collect();
    json!({ "type": "od:locate", "items": items })
}

/// Host → bridge: report the computed style and overrides of `el`.
#[must_use]
pub fn inspect(el: &ElementName) -> Value {
    about(el, json!({ "type": "od:inspect" }))
}

/// Host → bridge: read the colours of the page (`od:page-colors`) for `el`.
#[must_use]
pub fn page_colors_request(el: &ElementName) -> Value {
    about(el, json!({ "type": "od:page-colors-request" }))
}

/// Host → bridge: the pictures chosen and not saved, all of them, by the `src`
/// that each `<img>` will have. The page shows these; one no longer in the list
/// goes back to what it was.
#[must_use]
pub fn pictures(items: &[(ElementName, String)]) -> Value {
    let items: Vec<Value> = items
        .iter()
        .map(|(el, src)| about(el, json!({ "src": src })))
        .collect();
    json!({ "type": "od:pictures", "items": items })
}

/// Host → bridge: outline `el` as the pointer on it does; None: no more.
#[must_use]
pub fn outline(el: Option<&ElementName>) -> Value {
    let msg = json!({ "type": "od:outline" });
    match el {
        Some(el) => about(el, msg),
        None => msg,
    }
}

/// Host → bridge: tell where `el` is in the window (`od:place`).
#[must_use]
pub fn place_request(el: &ElementName) -> Value {
    about(el, json!({ "type": "od:place-request" }))
}

/// Host → bridge: [`inspect`], with the element missing unless it holds
/// Find's match `text` (#563).
#[must_use]
pub fn inspect_holding(el: &ElementName, text: &str) -> Value {
    about(el, json!({ "type": "od:inspect", "text": text }))
}

/// Host → bridge: override one inline style property.
#[must_use]
pub fn inspect_set(el: &ElementName, prop: &str, value: &str) -> Value {
    about(
        el,
        json!({ "type": "od:inspect-set", "prop": prop, "value": value }),
    )
}

/// Host → bridge: [`inspect_set`] of several styles in one step, also on other
/// elements than `el`, the one inspected and answered for.
#[must_use]
pub fn inspect_set_many(el: &ElementName, items: &[(ElementName, &str, String)]) -> Value {
    let items = items
        .iter()
        .map(|(el, prop, value)| about(el, json!({ "prop": prop, "value": value })));
    let items: Vec<Value> = items.collect();
    about(el, json!({ "type": "od:inspect-set", "items": items }))
}

/// Host → bridge: [`inspect_reset`] of several, as in [`inspect_set_many`].
#[must_use]
pub fn inspect_reset_many(el: &ElementName, items: &[(ElementName, &str)]) -> Value {
    let items = items
        .iter()
        .map(|(el, prop)| about(el, json!({ "prop": prop })));
    let items: Vec<Value> = items.collect();
    about(el, json!({ "type": "od:inspect-reset", "items": items }))
}

/// Host → bridge: show `styles` on `el` until [`preview_clear`], or until the
/// host asks for anything else of the page. No change, and not answered.
/// `also`: other elements in the same moment, each with styles of its own.
#[must_use]
pub fn preview_set(
    el: &ElementName,
    styles: &[(&str, String)],
    also: &[(ElementName, Vec<(&'static str, String)>)],
) -> Value {
    let list = |styles: &[(&str, String)]| -> Vec<Value> {
        styles
            .iter()
            .map(|(prop, value)| json!({ "prop": prop, "value": value }))
            .collect()
    };
    let also: Vec<Value> = also
        .iter()
        .map(|(el, styles)| about(el, json!({ "styles": list(styles) })))
        .collect();
    about(
        el,
        json!({ "type": "od:preview-set", "styles": list(styles), "also": also }),
    )
}

/// Host → bridge: `others` change together with the element picked; none for
/// that one alone.
#[must_use]
pub fn mark_cards(others: &[ElementName]) -> Value {
    json!({ "type": "od:mark-cards", "items": others })
}

/// Host → bridge: draw the space above and below `el`, each with its word and
/// a handle to drag (`od:space-drag`). `scale`: the size the frame is shown at.
#[must_use]
pub fn spaces(el: &ElementName, above: &str, below: &str, scale: f64) -> Value {
    about(
        el,
        json!({ "type": "od:spaces", "above": above, "below": below, "scale": scale }),
    )
}

/// Host → bridge: [`spaces`] of no element.
#[must_use]
pub fn no_spaces() -> Value {
    json!({ "type": "od:spaces" })
}

/// Host → bridge: the page as it was before [`preview_set`].
#[must_use]
pub fn preview_clear() -> Value {
    json!({ "type": "od:preview-clear" })
}

/// Host → bridge: undo the override of `prop` on `el`.
#[must_use]
pub fn inspect_reset(el: &ElementName, prop: &str) -> Value {
    about(el, json!({ "type": "od:inspect-reset", "prop": prop }))
}

/// Host → bridge: undo every override of every element.
#[must_use]
pub fn inspect_reset_all() -> Value {
    json!({ "type": "od:inspect-reset", "selector": null })
}

/// Host → bridge: set these overrides again (after a reload).
#[must_use]
pub fn inspect_replay(items: &[Override]) -> Value {
    json!({ "type": "od:inspect-replay", "items": items })
}

/// Host → bridge: report every override as items and CSS text.
#[must_use]
pub fn inspect_extract() -> Value {
    json!({ "type": "od:inspect-extract" })
}

/// Host → bridge: edit mode on or off for the file `doc`, which the bridge
/// echoes in its `od:text-edit`. While it is on the page's own handlers see
/// no real press, and a double-click on a text types in it.
#[must_use]
pub fn edit_mode(enabled: bool, doc: Option<&str>) -> Value {
    json!({ "type": "od:edit-mode", "enabled": enabled, "doc": doc })
}

/// Host → bridge: type in the text of `el`, as a double-click on it does.
#[must_use]
pub fn text_start(el: &ElementName) -> Value {
    about(el, json!({ "type": "od:text-start" }))
}

/// Host → bridge: the source does not have `el`, the element last inspected
/// (#692), so its text is not typed in.
#[must_use]
pub fn not_in_source(el: &ElementName) -> Value {
    about(el, json!({ "type": "od:not-in-source" }))
}

/// Host → bridge: takes back [`not_in_source`]: the text a script changed is
/// the source's by now (a counter got to it, #705).
#[must_use]
pub fn in_source(el: &ElementName) -> Value {
    about(el, json!({ "type": "od:not-in-source", "not": false }))
}

/// Host → bridge: show `text` in `el`, which the host writes to the source
/// from its panel; answered by `od:text-prints`.
#[must_use]
pub fn text_set(el: &ElementName, text: &str) -> Value {
    about(el, json!({ "type": "od:text-set", "text": text }))
}

/// Palette presets the bridge knows, in menu order.
pub const PALETTES: [&str; 5] = ["coral", "electric", "acid-forest", "risograph", "mono-noir"];

/// Host → bridge: recolor with a preset, or restore with `None`.
#[must_use]
pub fn palette(id: Option<&str>) -> Value {
    json!({ "type": "od:palette", "id": id })
}

/// Host → bridge: set a declared tweak.
#[must_use]
pub fn tweak_set(id: &str, value: &str) -> Value {
    json!({ "type": "od:tweak-set", "id": id, "value": value })
}

/// Host → bridge: a PNG snapshot of the visible viewport.
#[must_use]
pub fn snapshot(request_id: &str) -> Value {
    json!({ "type": "od:snapshot", "requestId": request_id, "format": "png" })
}

/// Host → bridge: ask for the current slide.
#[must_use]
pub fn slide_state_request() -> Value {
    json!({ "type": "od:slide-state-request" })
}

/// What the daemon's exporters will accept for the previewed page, by
/// their own rules (`od:export-fit`): PowerPoint needs a slide the renderer
/// finds (`od_export::renderer::SLIDE_SELECTOR`), MP4 a
/// `[data-composition-id]` root.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExportFit {
    #[serde(default)]
    pub slides: u32,
    #[serde(default)]
    pub composition: bool,
}

/// Where a deck stands, as last reported by the bridge (0-based active).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DeckState {
    pub active: u32,
    pub count: u32,
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Three equal cards, the second one picked (#696).
    #[test]
    fn a_card_beside_the_picked_one_is_seen() {
        let msg = r##"{"type":"od:inspect-result","key":"k","selector":"b","element":"b","tag":"div",
            "styles":{"padding":"8px"},"cards":[
            {"selector":"a","element":"a","tag":"div","text":"Tea","styles":{"padding":"4px"},"exact":{"color":"#111111"},
             "image":null,"overrides":{"padding":"4px"},"before":{"padding":"2px"},"kept":["padding"]},
            {"selector":"b","element":"b","tag":"div"}]}"##;
        let Some(BridgeMsg::InspectResult(mut i)) = BridgeMsg::decode(msg) else {
            panic!("not decoded");
        };
        let [a, b, c] = ["a", "b", "c"].map(ElementName::of_source);
        let seen = i.seen(&a).unwrap();
        assert_eq!((seen.text, seen.before["padding"].as_str()), ("Tea", "2px"));
        assert_eq!(seen.kept, ["padding"]);
        // The picked one by its own answer.
        assert_eq!(i.seen(&b).unwrap().styles["padding"], "8px");
        assert!(i.seen(&c).is_none());
        i.missing = true;
        assert!(i.seen(&a).is_none());
    }

    #[test]
    fn several_styles_go_in_one_message_about_the_picked_element() {
        let [a, b] = ["a", "b"].map(ElementName::of_source);
        let set = inspect_set_many(
            &a,
            &[
                (a.clone(), "padding", "4px".into()),
                (b.clone(), "padding", "4px".into()),
            ],
        );
        assert_eq!(
            (&set["type"], &set["selector"]),
            (&json!("od:inspect-set"), &json!("a"))
        );
        assert_eq!(set["items"][1]["selector"], "b");
        assert_eq!(set["items"][1]["value"], "4px");
        let back = inspect_reset_many(&a, &[(b.clone(), "padding")]);
        assert_eq!(
            (&back["selector"], &back["items"][0]["selector"]),
            (&json!("a"), &json!("b"))
        );
        let show = preview_set(&a, &[], &[(b, vec![("color", "red".into())])]);
        assert_eq!(show["also"][0]["styles"][0]["value"], "red");
    }

    #[test]
    fn decodes_bridge_messages() {
        assert_eq!(
            BridgeMsg::decode(
                r#"{"type":"od:slide-state","protocolVersion":1,"active":2,"count":5}"#
            ),
            Some(BridgeMsg::SlideState {
                active: 2,
                count: 5,
                request_id: None
            })
        );
        assert_eq!(
            BridgeMsg::decode(r#"{"type":"od:slide-state","active":2,"count":5,"requestId":7}"#),
            Some(BridgeMsg::SlideState {
                active: 2,
                count: 5,
                request_id: Some(7)
            })
        );
        assert_eq!(
            BridgeMsg::decode(r#"{"type":"od:deck-ready","count":3,"capabilities":[]}"#),
            Some(BridgeMsg::DeckReady { count: 3 })
        );
        assert_eq!(
            BridgeMsg::decode(r#"{"type":"od:export-fit","slides":2,"composition":false}"#),
            Some(BridgeMsg::ExportFit(ExportFit {
                slides: 2,
                composition: false
            }))
        );
        let Some(BridgeMsg::Select(p)) = BridgeMsg::decode(
            r#"{"type":"od:select","odId":null,"selector":"html > body:nth-of-type(1)","tag":"body","text":"x","rect":{"x":1,"y":2,"width":3,"height":4}}"#,
        ) else {
            panic!("select");
        };
        assert_eq!(p.tag, "body");
        assert_eq!(p.rect.height, 4.0);
        assert_eq!(
            BridgeMsg::decode(
                r#"{"type":"od:fonts-blocked","urls":["https://fonts.googleapis.com/css2?family=X"]}"#
            ),
            Some(BridgeMsg::FontsBlocked {
                urls: vec!["https://fonts.googleapis.com/css2?family=X".into()]
            })
        );
        assert_eq!(
            BridgeMsg::decode(r#"{"type":"od:size","width":1}"#),
            Some(BridgeMsg::Other)
        );
        assert_eq!(
            BridgeMsg::decode(
                r#"{"type":"od:located","items":[{"id":"c1","rect":{"x":1,"y":2,"width":3,"height":4}},{"id":"c2","rect":null}]}"#
            ),
            Some(BridgeMsg::Located {
                items: vec![
                    Located {
                        id: "c1".into(),
                        rect: Some(CommentRect {
                            x: 1.0,
                            y: 2.0,
                            width: 3.0,
                            height: 4.0
                        }),
                        text: None,
                    },
                    Located {
                        id: "c2".into(),
                        rect: None,
                        text: None,
                    },
                ]
            })
        );
        assert_eq!(
            locate([("c1", "h1")]),
            json!({"type": "od:locate", "items": [{"id": "c1", "selector": "h1"}]})
        );
        assert_eq!(BridgeMsg::decode(r#"{"type":"webpack"}"#), None);
        assert_eq!(
            BridgeMsg::decode(r#"{"type":"od:open-link","key":"k1","href":"https://a.example/"}"#),
            Some(BridgeMsg::OpenLink {
                key: Some("k1".into()),
                href: "https://a.example/".into()
            })
        );
        let Some(BridgeMsg::InspectResult(i)) = BridgeMsg::decode(
            r#"{"type":"od:inspect-result","selector":"h1","tag":"h1","styles":{"color":"rgb(0, 0, 0)"},"overrides":{"color":"red"},"textOnly":true,"rect":{}}"#,
        ) else {
            panic!("inspect");
        };
        assert_eq!(i.styles["color"], "rgb(0, 0, 0)");
        assert_eq!(i.overrides["color"], "red");
        assert!(i.text_only && !i.missing);
        assert_eq!(
            BridgeMsg::decode(
                r#"{"type":"od:text-edit","selector":"h1","odId":null,"tag":"h1","before":"A","text":"B","doc":"a.html"}"#
            ),
            Some(BridgeMsg::TextEdit(TextEdit {
                key: None,
                el: ElementName::of_source("h1"),
                tag: "h1".into(),
                before: "A".into(),
                text: "B".into(),
                doc: Some("a.html".into()),
                ..TextEdit::default()
            }))
        );
        assert_eq!(
            BridgeMsg::decode(
                r#"{"type":"od:text-typing","key":"k1","active":true,"selector":"h1","before":"A","text":"AB","doc":"a.html"}"#
            ),
            Some(BridgeMsg::TextTyping {
                active: true,
                edit: TextEdit {
                    key: Some("k1".into()),
                    el: ElementName::of_source("h1"),
                    before: "A".into(),
                    text: "AB".into(),
                    doc: Some("a.html".into()),
                    ..TextEdit::default()
                }
            })
        );
        // The end of the typing names nothing.
        assert!(matches!(
            BridgeMsg::decode(
                r#"{"type":"od:text-typing","key":"k1","active":false,"selector":"","before":"","text":"","doc":null}"#
            ),
            Some(BridgeMsg::TextTyping { active: false, .. })
        ));
        assert_eq!(
            BridgeMsg::decode(
                r#"{"type":"od:text-prints","key":"k1","prints":[{"selector":".card","text":"Hi"}]}"#
            ),
            Some(BridgeMsg::TextPrints {
                key: Some("k1".into()),
                prints: vec![Print {
                    el: ElementName::of_source(".card"),
                    text: "Hi".into()
                }]
            })
        );
        assert_eq!(
            BridgeMsg::decode(r#"{"type":"od:text-refused"}"#),
            Some(BridgeMsg::TextRefused)
        );
        assert_eq!(
            BridgeMsg::decode(r#"{"type":"od:edit-esc"}"#),
            Some(BridgeMsg::EditEsc)
        );
        assert_eq!(
            BridgeMsg::decode(
                r#"{"type":"od:inspect-replay-skipped","items":[{"selector":"h1","prop":"color"}]}"#
            ),
            Some(BridgeMsg::InspectReplaySkipped {
                items: vec![Skipped {
                    el: ElementName::of_source("h1"),
                    prop: "color".into(),
                }]
            })
        );
        let Some(BridgeMsg::Tweaks { tweaks }) = BridgeMsg::decode(
            r##"{"type":"od:tweaks","tweaks":[{"id":"accent","type":"color","var":"--accent","default":"#c96442"},{"id":"bad","type":"dial"},{"id":"d","type":"select","options":["1",{"label":"Roomy","value":"1.4"}]}]}"##,
        ) else {
            panic!("tweaks");
        };
        let defs = TweakDef::parse_list(&tweaks);
        assert_eq!(defs.len(), 2);
        assert_eq!(defs[0].initial(), "#c96442");
        assert_eq!(defs[1].initial(), "1");
        assert_eq!(defs[1].options[1].label(), "Roomy");
        assert_eq!(defs[1].options[1].value(), "1.4");
        assert_eq!(BridgeMsg::decode("3"), None);
    }

    #[test]
    fn host_commands() {
        assert_eq!(
            Slide::Go(4).message(),
            json!({"type": "od:slide", "action": "go", "index": 4, "protocolVersion": 1})
        );
        assert_eq!(
            Slide::Go(4).asked(9),
            json!({"type": "od:slide", "action": "go", "index": 4, "protocolVersion": 1, "requestId": 9})
        );
        assert_eq!(Slide::Next.message()["action"], "next");
        assert!(Slide::Next.message().get("index").is_none());
        assert_eq!(select_mode(true, false)["enabled"], true);
        assert_eq!(select_mode(true, false)["exact"], false);
        assert_eq!(select_mode(true, true)["exact"], true);
        assert_eq!(select_mode(false, true)["exact"], false);
    }

    #[test]
    fn decodes_layers_and_builds_mark() {
        let Some(BridgeMsg::Layers { key, items, fonts }) = BridgeMsg::decode(
            r#"{"type":"od:layers","key":"k","items":[{"selector":"html > body:nth-of-type(1) > img:nth-of-type(1)","odId":null,"tag":"img","kind":"image","label":"Logo","depth":0,"hidden":false},{"selector":"p","depth":2,"hidden":true}],"fonts":["Charter, serif"]}"#,
        ) else {
            panic!("layers");
        };
        assert_eq!(fonts, ["Charter, serif"]);
        assert_eq!(key.as_deref(), Some("k"));
        assert_eq!(items[0].kind, "image");
        assert_eq!(items[0].label, "Logo");
        assert!(items[1].hidden && items[1].depth == 2 && items[1].tag.is_empty());
        let Some(BridgeMsg::Located { items }) = BridgeMsg::decode(
            r#"{"type":"od:located","items":[{"id":"c1","rect":null,"text":"Hi"}]}"#,
        ) else {
            panic!("located");
        };
        assert_eq!(items[0].text.as_deref(), Some("Hi"));
        assert_eq!(mark(Some("h1"), true)["scroll"], true);
        assert_eq!(mark(None, false)["selector"], Value::Null);
        assert_eq!(mark(Some("h1"), true).get("text"), None);
        assert_eq!(mark_holding("h1", "49 USD")["text"], "49 USD");
        let h1 = ElementName::of_source("h1");
        assert_eq!(inspect_holding(&h1, "49 USD")["text"], "49 USD");
        assert_eq!(
            inspect(&h1),
            json!({ "type": "od:inspect", "selector": "h1", "element": "h1" })
        );
        assert_eq!(layers_request()["type"], "od:layers-request");
    }
}
