//! Manual edit's pure parts (upstream `ManualEditPanel`): the attributes'
//! JSON against the source, an image's `src` relative to the page, what is
//! typed for an element and the edits that write it, and the undo/redo
//! history of the versions each edit wrote. The controls of each kind of
//! element are in [`crate::strip`].

use crate::element_name::{ElementName, Moved};
use crate::i18n::{T, t, tf};
use od_contracts::{ElementPlace, SourceAttribute, SourceEdit, SourceElementResponse};
use std::collections::BTreeMap;

/// The source attributes as a JSON object.
#[must_use]
pub fn attributes_json(attrs: &[SourceAttribute]) -> String {
    let map: serde_json::Map<String, serde_json::Value> = attrs
        .iter()
        .map(|a| (a.name.clone(), serde_json::Value::String(a.value.clone())))
        .collect();
    serde_json::to_string_pretty(&serde_json::Value::Object(map)).unwrap_or_else(|_| "{}".into())
}

/// The changes the edited JSON makes to `current`: set (`Some`) what is
/// new or different, remove (`None`) what is gone. An empty string value
/// removes the attribute, as upstream does.
///
/// # Errors
/// The JSON is not an object of strings.
pub fn attribute_changes(
    current: &[SourceAttribute],
    edited: &str,
) -> Result<BTreeMap<String, Option<String>>, String> {
    let value: serde_json::Value = serde_json::from_str(edited).map_err(|e| e.to_string())?;
    let obj = value.as_object().ok_or("not a JSON object")?;
    let mut changes = BTreeMap::new();
    for (name, v) in obj {
        let v = v
            .as_str()
            .ok_or_else(|| format!("{name}: the value must be a string"))?;
        let was = current
            .iter()
            .find(|a| &a.name == name)
            .map(|a| a.value.as_str());
        if v.trim().is_empty() {
            if was.is_some() {
                changes.insert(name.clone(), None);
            }
        } else if was != Some(v) {
            changes.insert(name.clone(), Some(v.to_owned()));
        }
    }
    for a in current {
        if !obj.contains_key(&a.name) {
            changes.insert(a.name.clone(), None);
        }
    }
    Ok(changes)
}

/// `target` (a project path) as a URL relative to the page `page` (a
/// project path), e.g. `pages/a.html` + `assets/x.png` → `../assets/x.png`.
#[must_use]
pub fn relative_url(page: &str, target: &str) -> String {
    let from: Vec<&str> = page.split('/').collect();
    let from = &from[..from.len().saturating_sub(1)];
    let to: Vec<&str> = target.split('/').collect();
    let common = from
        .iter()
        .zip(&to)
        .take_while(|(a, b)| a == b)
        .count()
        .min(to.len().saturating_sub(1));
    let mut parts: Vec<&str> = vec![".."; from.len() - common];
    parts.extend(&to[common..]);
    parts
        .iter()
        .map(|p| percent_segment(p))
        .collect::<Vec<_>>()
        .join("/")
}

/// The `src` that shows the picture `target` in `page`, where the source has
/// `was`: just that when it names the same file, however it is written
/// (`./a.png`, `a.png?v=1`, an unescaped name). It is no change then, and the
/// `srcset` stays. `same` compares two paths.
#[must_use]
pub fn picture_url(
    page: &str,
    target: &str,
    was: &str,
    same: impl Fn(&str, &str) -> bool,
) -> String {
    match project_path(page, was) {
        Some(path) if same(&path, target) => was.to_owned(),
        _ => relative_url(page, target),
    }
}

/// The project path of the file that `url` names in the page `page`: what
/// [`relative_url`] was made from. None for one of another site, or one that is
/// no file of the project.
#[must_use]
pub fn project_path(page: &str, url: &str) -> Option<String> {
    let url = url.trim().split(['?', '#']).next().unwrap_or_default();
    let scheme = url
        .split('/')
        .next()
        .is_some_and(|first| first.contains(':'));
    if url.is_empty() || url.starts_with('/') || scheme {
        return None;
    }
    let mut path: Vec<String> = page.split('/').map(str::to_owned).collect();
    path.pop();
    for part in url.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                path.pop()?;
            }
            name => path.push(decoded(name)?),
        }
    }
    Some(path.join("/"))
}

/// `segment` with its `%XX` read.
fn decoded(segment: &str) -> Option<String> {
    let mut out = Vec::with_capacity(segment.len());
    let mut bytes = segment.bytes();
    while let Some(b) = bytes.next() {
        if b != b'%' {
            out.push(b);
            continue;
        }
        let hex = |b: u8| char::from(b).to_digit(16);
        let (high, low) = (hex(bytes.next()?)?, hex(bytes.next()?)?);
        out.push(u8::try_from(high * 16 + low).ok()?);
    }
    String::from_utf8(out).ok()
}

/// The pictures to choose from, in the order that they stay in while an element
/// is picked: the one `now` in use, then the newest first. A new one comes after
/// those of `before`, so that none moves away from a press.
#[must_use]
pub fn picture_order(
    before: Option<&[String]>,
    files: &[(String, f64)],
    now: Option<&str>,
) -> Vec<String> {
    let kept: Vec<String> = before
        .unwrap_or_default()
        .iter()
        .filter(|p| files.iter().any(|(path, _)| path == *p))
        .cloned()
        .collect();
    let mut new: Vec<&(String, f64)> = files.iter().filter(|(p, _)| !kept.contains(p)).collect();
    new.sort_by(|(a, x), (b, y)| y.total_cmp(x).then_with(|| a.cmp(b)));
    if before.is_none() {
        new.sort_by_key(|(p, _)| Some(p.as_str()) != now);
    }
    let new = new.into_iter().map(|(p, _)| p.clone());
    kept.into_iter().chain(new).collect()
}

/// Encodes what a URL path segment cannot hold as is.
fn percent_segment(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(char::from(b));
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// One edit as versions: the one before it and the one it wrote.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Step {
    pub label: String,
    pub before: String,
    pub after: String,
    /// The texts it changed: put in the page before the version comes back,
    /// so the styles tried around them are told what they go with.
    pub texts: Vec<TextStep>,
    /// Where it left the elements other changes were kept for then.
    pub followed: Vec<Moved>,
    /// What it wrote: the daemon tells by it where an undo or a redo leaves
    /// the elements held by then, and what they are called.
    pub edits: Vec<SourceEdit>,
}

impl Step {
    /// What its undo, or its redo, does to those places: the file is then
    /// byte for byte what it was before the step, or after it. Not of one the
    /// step gave another name: only the daemon's answer says how it reads.
    #[must_use]
    pub fn moves(&self, undo: bool) -> Vec<Moved> {
        let mut out = self.followed.clone();
        out.retain(|f| !f.renames());
        for f in &mut out {
            f.to = None;
            if undo {
                (f.was, f.now) = (f.now, f.now.then(f.was));
            }
        }
        out
    }
}

/// A write of the app left `el`, held at `place`, where `moves` says, by the
/// name it says. Returns that move.
pub fn follow_place<'a>(
    moves: &'a [Moved],
    el: &mut ElementName,
    place: &mut Option<ElementPlace>,
) -> Option<&'a Moved> {
    let to = moves
        .iter()
        .find(|m| m.el == *el && Some(m.was) == *place)?;
    *place = Some(to.now);
    if let Some(reads) = &to.to {
        el.clone_from(&reads.el);
    }
    Some(to)
}

/// An element's text before and after a [`Step`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TextStep {
    pub el: ElementName,
    pub before: String,
    pub after: String,
}

/// Undo and redo stacks of the edits made in this panel.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct History {
    done: Vec<Step>,
    undone: Vec<Step>,
}

/// Most steps kept.
const MAX_STEPS: usize = 50;

impl History {
    /// A new edit: it can be undone, and nothing is left to redo.
    pub fn record(&mut self, step: Step) {
        self.done.push(step);
        if self.done.len() > MAX_STEPS {
            self.done.remove(0);
        }
        self.undone.clear();
    }

    /// The step to undo: restore `before`, expecting `after`.
    #[must_use]
    pub fn to_undo(&self) -> Option<&Step> {
        self.done.last()
    }

    /// The step to redo: restore `after`, expecting `before`.
    #[must_use]
    pub fn to_redo(&self) -> Option<&Step> {
        self.undone.last()
    }

    pub fn undone(&mut self) {
        if let Some(s) = self.done.pop() {
            self.undone.push(s);
        }
    }

    pub fn redone(&mut self) {
        if let Some(s) = self.undone.pop() {
            self.done.push(s);
        }
    }

    pub fn clear(&mut self) {
        *self = Self::default();
    }
}

/// What is typed for the picked element: the address of a link, the source
/// and the text of a picture, the attributes as JSON, the HTML.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Drafts {
    pub href: String,
    pub src: String,
    pub alt: String,
    pub attrs: String,
    pub html: String,
}

impl Drafts {
    /// As the source has them.
    #[must_use]
    pub fn of(el: &SourceElementResponse) -> Self {
        let attr = |name: &str| {
            el.attributes
                .iter()
                .find(|a| a.name == name)
                .map(|a| a.value.clone())
                .unwrap_or_default()
        };
        Self {
            href: attr("href"),
            src: attr("src"),
            alt: attr("alt"),
            attrs: attributes_json(&el.attributes),
            html: el.outer_html.clone(),
        }
    }
}

/// `s` as the source check reads a text: runs of blanks are one space.
#[must_use]
pub fn one_line(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// The same attributes, whatever the order of the keys and the layout.
fn json_same(a: &str, b: &str) -> bool {
    match (
        serde_json::from_str::<serde_json::Value>(a),
        serde_json::from_str::<serde_json::Value>(b),
    ) {
        (Ok(a), Ok(b)) => a == b,
        _ => a == b,
    }
}

/// The drafts once the same element is read again (a reload after a write,
/// often the Studio's own): a field the user changed since it was last
/// clean keeps what they typed, the others follow `after`. Refilling them
/// all lost the Attributes JSON being typed (the preview e2e's flake).
#[must_use]
pub fn refreshed(clean: &Drafts, typed: &Drafts, after: &Drafts) -> Drafts {
    let pick = |same: bool, t: &String, a: &String| if same { a.clone() } else { t.clone() };
    Drafts {
        href: pick(typed.href == clean.href, &typed.href, &after.href),
        src: pick(typed.src == clean.src, &typed.src, &after.src),
        alt: pick(typed.alt == clean.alt, &typed.alt, &after.alt),
        attrs: pick(
            json_same(&typed.attrs, &clean.attrs),
            &typed.attrs,
            &after.attrs,
        ),
        html: pick(typed.html == clean.html, &typed.html, &after.html),
    }
}

/// What tells an element from another one its path may name later.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct Ident {
    tag: String,
    attrs: BTreeMap<String, String>,
    text: String,
    html: String,
    place: Option<ElementPlace>,
    /// The app wrote its style since: the `style` read next is its own.
    restyled: bool,
}

impl Ident {
    fn of(el: &SourceElementResponse) -> Self {
        Self {
            tag: el.tag.clone(),
            attrs: el
                .attributes
                .iter()
                .map(|a| (a.name.clone(), a.value.clone()))
                .collect(),
            text: one_line(&el.text),
            html: el.outer_html.trim().to_owned(),
            place: el.place,
            restyled: false,
        }
    }

    /// Whether `now`, read later at the same path, is this element. Text
    /// alone does not say: most pages repeat a "Learn more".
    fn is(&self, now: &Self) -> bool {
        let name = |i: &Self, name: &str| i.attrs.get(name).cloned();
        let named = |n: &str| name(self, n).is_some() && name(self, n) == name(now, n);
        // Its own name says which one it is, wherever it is.
        if !(named("data-od-id") || named("id"))
            && !ElementPlace::same_element(self.place.as_ref(), now.place.as_ref())
        {
            return false;
        }
        if self.html == now.html {
            return true;
        }
        if self.tag != now.tag {
            return false;
        }
        for n in ["data-od-id", "id"] {
            match (name(self, n), name(now, n)) {
                (None, None) => {}
                (was, is) => return was == is,
            }
        }
        let style = |name: &str| self.restyled && name == "style";
        let attrs = |i: &Self| -> BTreeMap<String, String> {
            let mut attrs = i.attrs.clone();
            attrs.retain(|name, _| !style(name));
            attrs
        };
        self.text == now.text && attrs(self) == attrs(now)
    }
}

/// How many earlier forms of an element [`DraftBook`] knows (Undo brings
/// one back).
const PAST: usize = 8;

/// The drafts' bookkeeping across reads of the picked element: what each
/// field held when it was last clean, that is read from the source or just
/// written to it. Comparing with the source's own form instead kept a field
/// "changed" for good after an apply (the source answers pretty JSON, adds
/// `data-od-id`, trims), so it no longer followed an undo or an agent's edit.
#[derive(Debug, Clone, Default)]
pub struct DraftBook {
    clean: Option<Drafts>,
    /// The element the drafts are typed for, as it is now.
    ident: Ident,
    /// As it was before the app's own writes.
    past: Vec<Ident>,
    /// What the typed HTML was made from: it holds all of that, so it is not
    /// written over anything else, which it would take away. Known from the
    /// first read on, never what the element is at some later time.
    html_over: HtmlOver,
    /// Its HTML was just saved: the [`Self::follow`] of that write, which
    /// comes next, says what HTML typed from now on is made from.
    html_saved: bool,
}

/// The source of an element that HTML was made from.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct HtmlOver {
    /// None: only the app wrote it so far, nothing read it.
    text: Option<String>,
    /// [`ElementPlace::own`]: an image or an attribute that changed is not in
    /// the text.
    own: u64,
}

impl HtmlOver {
    fn of(el: &SourceElementResponse) -> Self {
        Self {
            text: Some(one_line(&el.text)),
            own: ElementPlace::hash(&el.outer_html),
        }
    }
}

impl DraftBook {
    /// The drafts after a read of the element: `same` when it is the
    /// element already picked, read again.
    pub fn read(&mut self, typed: &Drafts, el: &SourceElementResponse, same: bool) -> Drafts {
        let after = Drafts::of(el);
        let out = match (&self.clean, same) {
            (Some(clean), true) => refreshed(clean, typed, &after),
            _ => after.clone(),
        };
        if same && self.clean.is_some() && self.is_for(el) {
            self.keep_past();
        } else {
            self.past.clear();
        }
        let was = self.ident.place.filter(|_| !self.past.is_empty());
        let html_typed = out.html != after.html;
        let over = HtmlOver::of(el);
        if !html_typed || over.own == self.html_over.own {
            self.html_over = over;
        }
        self.clean = Some(after);
        self.ident = Ident::of(el);
        if let (Some(was), Some(now)) = (was, self.ident.place) {
            self.ident.place = Some(was.then(now));
        }
        out
    }

    fn keep_past(&mut self) {
        if self.past.last() != Some(&self.ident) {
            self.past.push(self.ident.clone());
        }
        if self.past.len() > PAST {
            self.past.remove(0);
        }
    }

    /// The same element with the same content, read at another place (the
    /// file changed around it).
    pub fn moved(&mut self, place: ElementPlace) {
        self.ident.place = Some(self.ident.place.map_or(place, |was| was.then(place)));
    }

    /// Where the element was when the drafts were typed, or since.
    #[must_use]
    pub fn place(&self) -> Option<ElementPlace> {
        self.ident.place
    }

    /// The app wrote the file: the element, `el`, is where `moves` says, by
    /// that name ([`follow_place`]). Not how it reads now: a change typed over
    /// what the element was is refused, not written over what it is. Called
    /// after each write, also with no `moves`: the write that saved the HTML
    /// of the element says what it left there, and no later one does.
    pub fn follow(&mut self, moves: &[Moved], el: &mut ElementName) {
        if std::mem::take(&mut self.html_saved)
            && let Some(saved) = moves.iter().find(|m| m.el == *el)
        {
            self.html_over = HtmlOver {
                text: None,
                own: saved.now.own,
            };
        }
        follow_place(moves, el, &mut self.ident.place);
    }

    /// What a write to the element expects of the source: its text and place.
    #[must_use]
    pub fn expects(&self) -> (String, Option<ElementPlace>) {
        (self.ident.text.clone(), self.ident.place)
    }

    /// Its HTML as the source had it when that field was last clean.
    #[must_use]
    pub fn html(&self) -> &str {
        self.clean.as_ref().map_or("", |clean| &clean.html)
    }

    /// The user said that what is typed is for `el`, the element last read,
    /// as it is there.
    pub fn agreed(&mut self, el: &SourceElementResponse) {
        self.html_over = HtmlOver::of(el);
    }

    /// The tag of the element last read.
    #[must_use]
    pub fn tag(&self) -> &str {
        &self.ident.tag
    }

    /// Whether `el`, read at the picked element's path, is still the element
    /// the drafts were typed for. A path names another one once a sibling
    /// before it is added or deleted (#666). It is the same with the same
    /// `data-od-id` or `id`; without one, with the same text and attributes,
    /// at the same place when another element reads the same.
    #[must_use]
    pub fn is_for(&self, el: &SourceElementResponse) -> bool {
        let now = Ident::of(el);
        self.clean.is_none() || self.ident.is(&now) || self.past.iter().any(|was| was.is(&now))
    }

    /// The app wrote `edit` to the element: it reads so from now on. Not
    /// when it read otherwise before: then it was another one's.
    pub fn wrote(&mut self, edit: &SourceEdit) {
        let only_style =
            edit.text.is_none() && edit.attributes.is_empty() && edit.outer_html.is_none();
        let expected = edit.expect_text.as_deref().map(one_line);
        if !only_style && expected.is_some_and(|t| t != self.ident.text) {
            return;
        }
        self.keep_past();
        let ident = &mut self.ident;
        if let Some(html) = &edit.outer_html {
            html.trim().clone_into(&mut ident.html);
            return;
        }
        if let Some(text) = &edit.text {
            ident.text = one_line(text);
        }
        for (name, value) in &edit.attributes {
            match value {
                Some(v) => ident.attrs.insert(name.clone(), v.clone()),
                None => ident.attrs.remove(name),
            };
        }
        ident.restyled |= !edit.style.is_empty();
    }

    /// The text of the element at the drafts' path was changed in the page
    /// from `before` to `text`. An element that did not read `before` is
    /// another one.
    pub fn retext(&mut self, before: &str, text: &str) {
        if self.clean.is_some() && self.ident.text == one_line(before) {
            self.ident.text = one_line(text);
        }
    }

    /// How many changes `typed` holds that are not written yet: the fields
    /// that differ from what they held when last clean.
    #[must_use]
    pub fn changes(&self, typed: &Drafts) -> usize {
        self.clean.as_ref().map_or(0, |clean| {
            [
                typed.href != clean.href,
                typed.src != clean.src,
                typed.alt != clean.alt,
                !json_same(&typed.attrs, &clean.attrs),
                typed.html != clean.html,
            ]
            .into_iter()
            .filter(|changed| *changed)
            .count()
        })
    }

    /// What the fields held when they were last clean.
    #[must_use]
    pub fn clean(&self) -> Option<&Drafts> {
        self.clean.as_ref()
    }

    /// True when `typed` holds a change not written yet.
    #[must_use]
    pub fn dirty(&self, typed: &Drafts) -> bool {
        self.changes(typed) > 0
    }

    /// The edit that writes only the picture of `typed`, if it is another
    /// one than the source has.
    #[must_use]
    pub fn picture(&self, typed: &Drafts) -> Option<SourceEdit> {
        let only = Drafts {
            src: typed.src.clone(),
            ..self.clean.clone()?
        };
        self.edit(&only).ok()?.map(|(edit, _)| edit)
    }

    /// The edit that writes `typed`, and which drafts it holds; `None` when
    /// nothing is to write. It says what the element read as: the tag, the
    /// text and the place. New HTML goes alone, and the other drafts of the
    /// element stay to write: they may say otherwise than that HTML does.
    ///
    /// # Errors
    /// The attributes are not a JSON object of strings.
    pub fn edit(&self, typed: &Drafts) -> Result<Option<(SourceEdit, Part)>, String> {
        let Some(clean) = self.clean.as_ref().filter(|_| self.dirty(typed)) else {
            return Ok(None);
        };
        let mut edit = SourceEdit {
            expect_tag: Some(self.ident.tag.clone()),
            expect_text: Some(self.ident.text.clone()),
            expect_place: self.ident.place,
            ..SourceEdit::default()
        };
        if typed.html != clean.html {
            edit.outer_html = Some(typed.html.clone());
            // The place goes with the element; its own source is the one
            // that this HTML was made from, never a later one.
            edit.expect_text.clone_from(&self.html_over.text);
            edit.expect_place = Some(ElementPlace {
                own: self.html_over.own,
                ..self.ident.place.unwrap_or_default()
            });
            return Ok(Some((edit, Part::Html)));
        }
        if !json_same(&typed.attrs, &clean.attrs) {
            let now: Vec<SourceAttribute> = self
                .ident
                .attrs
                .iter()
                .map(|(name, value)| SourceAttribute {
                    name: name.clone(),
                    value: value.clone(),
                })
                .collect();
            edit.attributes = attribute_changes(&now, &typed.attrs)?;
        }
        // A field of its own says more than the JSON, which holds it too.
        for (name, was, now) in [
            ("href", &clean.href, &typed.href),
            ("src", &clean.src, &typed.src),
            ("alt", &clean.alt, &typed.alt),
        ] {
            if was != now {
                let value = (!now.is_empty()).then(|| now.clone());
                edit.attributes.insert(name.to_owned(), value);
            }
        }
        edit.whole_picture = self.ident.tag == "img"
            && clean.src != typed.src
            && !typed.src.is_empty()
            && !edit.attributes.contains_key("srcset");
        if edit.whole_picture {
            // Said here too: it reads without them from then on (`wrote`).
            for name in ["srcset", "sizes"] {
                if self.ident.attrs.contains_key(name) {
                    edit.attributes.insert(name.to_owned(), None);
                }
            }
        }
        Ok((!edit.attributes.is_empty()).then_some((edit, Part::Attributes)))
    }

    /// Images uploaded for `page` and deleted since (`gone`: the page's
    /// draft session let them go, back from the back-forward cache): a
    /// `src` typed as one of them goes back to what it held when clean,
    /// as a comment draft loses the chip of such an image. Returns whether
    /// `typed` changed; its other fields stay.
    pub fn drop_images(&self, typed: &mut Drafts, page: &str, gone: &[String]) -> bool {
        let lost = gone.iter().any(|p| relative_url(page, p) == typed.src);
        let Some(clean) = self.clean.as_ref().filter(|c| lost && c.src != typed.src) else {
            return false;
        };
        typed.src.clone_from(&clean.src);
        true
    }

    /// A write of `part` succeeded with the drafts `sent` (as they were when
    /// the write started): those fields are clean now. The other fields keep
    /// their state, so what the user typed in another tab, or while the
    /// write was saving, stays when the element is read again.
    pub fn written(&mut self, part: Part, sent: &Drafts) {
        let Some(clean) = &mut self.clean else {
            return;
        };
        match part {
            Part::Attributes => {
                clean.href.clone_from(&sent.href);
                clean.src.clone_from(&sent.src);
                clean.alt.clone_from(&sent.alt);
                clean.attrs.clone_from(&sent.attrs);
            }
            Part::Picture => clean.src.clone_from(&sent.src),
            Part::Html => {
                clean.html.clone_from(&sent.html);
                self.html_saved = true;
            }
        }
    }
}

/// Which drafts of an element a write sends: its attributes (the JSON and
/// the fields of single ones), a picture just uploaded, or its HTML.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Part {
    Attributes,
    Picture,
    Html,
}

/// What a manual version did, as History shows it: `Image → x.png` for a
/// new image, `Text` for new text alone, else `step` (the change's own
/// name: Style, Attributes, HTML, Delete element); `· slide N` on a deck,
/// `slide` the one shown (0-based).
#[must_use]
pub fn version_label(edits: &[SourceEdit], step: &str, slide: Option<u32>) -> String {
    let image = edits.iter().find_map(|e| {
        let src = e.attributes.get("src")?.as_deref()?;
        let name = src.rsplit('/').next().unwrap_or(src);
        let name = name.split(['?', '#']).next().unwrap_or(name);
        let read = decoded(name);
        Some(tf(T::VersionImage, &[read.as_deref().unwrap_or(name)]))
    });
    let text_only = !edits.is_empty()
        && edits.iter().all(|e| {
            e.text.is_some()
                && e.style.is_empty()
                && e.attributes.is_empty()
                && e.outer_html.is_none()
                && !e.remove
        });
    let what = image.unwrap_or_else(|| {
        if text_only {
            t(T::VersionText).to_owned()
        } else {
            step.to_owned()
        }
    });
    match slide {
        Some(i) => tf(T::VersionOnSlide, &[&what, &(i + 1).to_string()]),
        None => what,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn attr(name: &str, value: &str) -> SourceAttribute {
        SourceAttribute {
            name: name.into(),
            value: value.into(),
        }
    }

    fn element(class: &str, style: Option<&str>) -> SourceElementResponse {
        let mut attributes = vec![attr("class", class)];
        attributes.extend(style.map(|s| attr("style", s)));
        SourceElementResponse {
            tag: "p".into(),
            attributes,
            outer_html: "<p>Fresh</p>".into(),
            text: "Fresh".into(),
            text_only: true,
            text_by_script: false,
            place: None,
        }
    }

    #[test]
    fn the_picture_that_the_source_has_keeps_its_url() {
        let url =
            |page: &str, target: &str, was: &str| picture_url(page, target, was, |a, b| a == b);
        for (was, target) in [
            ("ảnh trà.png", "ảnh trà.png"),
            ("./logo.png", "logo.png"),
            ("logo.png?v=1", "logo.png"),
            ("a%20b.png", "a b.png"),
        ] {
            assert_eq!(url("index.html", target, was), was);
            assert_eq!(url("index.html", "mug.png", was), "mug.png");
        }
        assert_eq!(
            url("p/x.html", "a/b c.png", "../a/b c.png?v=1"),
            "../a/b c.png?v=1"
        );
        // Another folder, another site, none.
        assert_eq!(url("p/x.html", "logo.png", "logo.png"), "../logo.png");
        assert_eq!(
            url("index.html", "logo.png", "https://a.example/logo.png"),
            "logo.png"
        );
        assert_eq!(url("index.html", "logo.png", ""), "logo.png");
    }

    #[test]
    fn the_url_of_a_picture_leads_back_to_its_file() {
        for (page, file) in [
            ("index.html", "assets/new.png"),
            ("pages/a/tea.html", "ảnh/Ấm trà 100%.png"),
            ("pages/tea.html", "pages/a#b?.png"),
        ] {
            let url = relative_url(page, file);
            assert_eq!(project_path(page, &url).as_deref(), Some(file), "{url}");
        }
        let of = |url| project_path("pages/tea.html", url);
        assert_eq!(of("./x.png?v=2#a").as_deref(), Some("pages/x.png"));
        assert_eq!(of("../ảnh trà.png").as_deref(), Some("ảnh trà.png"));
        for other in [
            "",
            "https://a.vn/x.png",
            "data:,",
            "//a.vn/x.png",
            "/x.png",
            "../../x.png",
            "%zz.png",
        ] {
            assert_eq!(of(other), None, "{other}");
        }
    }

    #[test]
    fn the_pictures_keep_their_places() {
        let files = |l: &[(&str, f64)]| {
            l.iter()
                .map(|(p, t)| ((*p).to_owned(), *t))
                .collect::<Vec<_>>()
        };
        let first = picture_order(
            None,
            &files(&[("a", 1.0), ("b", 3.0), ("c", 2.0)]),
            Some("a"),
        );
        assert_eq!(first, ["a", "b", "c"]);
        // One is changed, one is new, one went; another is in use now.
        let then = picture_order(
            Some(&first),
            &files(&[("a", 1.0), ("c", 9.0), ("d", 5.0)]),
            Some("c"),
        );
        assert_eq!(then, ["a", "c", "d"]);
        assert!(picture_order(None, &[], None).is_empty());
    }

    /// A description typed and not saved, and a picture written meanwhile: it is
    /// still the same element, which has no `srcset` any more.
    #[test]
    fn an_element_is_known_again_without_its_srcset() {
        let el = |list: &[(&str, &str)]| SourceElementResponse {
            tag: "img".into(),
            attributes: list.iter().map(|(n, v)| attr(n, v)).collect(),
            outer_html: format!("{list:?}"),
            place: Some(ElementPlace::default()),
            ..SourceElementResponse::default()
        };
        let mut book = DraftBook::default();
        let was = el(&[("src", "a.png"), ("srcset", "b.png 2x"), ("alt", "Tea")]);
        let mut typed = book.read(&Drafts::default(), &was, false);
        typed.alt = "Green tea".into();
        typed.src = "new.png".into();
        let edit = book.picture(&typed).unwrap();
        book.wrote(&edit);
        book.written(Part::Picture, &typed);
        let now = el(&[("src", "new.png"), ("alt", "Tea")]);
        assert!(book.is_for(&now));
        let typed = book.read(&typed, &now, true);
        let (next, _) = book.edit(&typed).unwrap().unwrap();
        assert_eq!(next.attributes.keys().collect::<Vec<_>>(), ["alt"]);
        assert!(!next.whole_picture);
    }

    #[test]
    fn a_picture_chosen_is_the_only_one_of_its_element() {
        let read = |tag: &str| SourceElementResponse {
            tag: tag.into(),
            attributes: vec![SourceAttribute {
                name: "srcset".into(),
                value: "a.png 2x".into(),
            }],
            ..SourceElementResponse::default()
        };
        let edit = |tag: &str, src: &str, attrs: Option<&str>| {
            let mut book = DraftBook::default();
            let mut typed = book.read(&Drafts::default(), &read(tag), false);
            typed.src = src.into();
            if let Some(attrs) = attrs {
                typed.attrs = attrs.into();
            }
            book.edit(&typed).unwrap().unwrap().0
        };
        let one = edit("img", "new.png", None);
        assert!(one.whole_picture && one.attributes["srcset"].is_none());
        assert!(!one.attributes.contains_key("sizes"), "it has none");
        assert!(!edit("img", "", Some("{\"title\":\"x\"}")).whole_picture);
        assert!(!edit("video", "new.webm", None).whole_picture);
        // The user said which others there are.
        assert!(!edit("img", "new.png", Some("{\"srcset\":\"b.png 2x\"}")).whole_picture);
    }

    #[test]
    fn an_image_deleted_with_its_session_leaves_the_src_typed_as_it() {
        let img = el_with(vec![attr("src", "../hero.png")], "<img>", "");
        let mut book = DraftBook::default();
        let mut ui = book.read(&Drafts::default(), &img, false);
        ui.src = "../assets/new.png".into();
        ui.alt = "typed".into();
        let gone = vec!["assets/new.png".to_owned()];
        assert!(!book.drop_images(&mut ui, "pages/a.html", &["assets/other.png".into()]));
        assert!(book.drop_images(&mut ui, "pages/a.html", &gone));
        assert_eq!(ui.src, "../hero.png", "back to the source's");
        assert_eq!(ui.alt, "typed", "the other fields stay");
        assert!(!book.drop_images(&mut ui, "pages/a.html", &gone));
    }

    #[test]
    fn a_reread_keeps_what_was_typed_and_follows_the_rest() {
        // Read, then the user types new attributes.
        let before = Drafts::of(&element("lead", None));
        let mut typed = before.clone();
        typed.attrs = r#"{"class": "lead big"}"#.into();
        // The same element read again after the Studio's own style write.
        let after = Drafts::of(&element("lead", Some("font-size: 30px")));
        let now = refreshed(&before, &typed, &after);
        assert_eq!(now.attrs, typed.attrs, "what the user typed stays");
        assert_eq!(now.html, after.html, "untouched fields follow the source");
        assert_eq!(now.alt, after.alt);
        // Nothing typed: everything follows the source.
        assert_eq!(refreshed(&before, &before, &after), after);
    }

    fn el_with(attributes: Vec<SourceAttribute>, html: &str, text: &str) -> SourceElementResponse {
        SourceElementResponse {
            tag: "p".into(),
            attributes,
            outer_html: html.into(),
            text: text.into(),
            text_only: true,
            text_by_script: false,
            place: None,
        }
    }

    /// Type, apply, read again, undo, read again: the field follows the
    /// source each time it was not changed since (a reviewer's case).
    fn apply_then_undo(
        original: &SourceElementResponse,
        written: &SourceElementResponse,
        part: Part,
        type_it: impl Fn(&mut Drafts),
        field: impl Fn(&Drafts) -> String,
    ) {
        let mut book = DraftBook::default();
        let mut ui = book.read(&Drafts::default(), original, false);
        type_it(&mut ui);
        book.written(part, &ui); // Apply succeeded.
        ui = book.read(&ui, written, true); // The reload's read.
        assert_eq!(field(&ui), field(&Drafts::of(written)), "after apply");
        ui = book.read(&ui, original, true);
        assert_eq!(field(&ui), field(&Drafts::of(original)), "after undo");
    }

    #[test]
    fn attributes_follow_the_source_after_apply_and_undo() {
        apply_then_undo(
            &el_with(
                vec![attr("class", "lead")],
                "<p class=\"lead\">Fresh</p>",
                "Fresh",
            ),
            &el_with(
                vec![attr("class", "lead big"), attr("title", "Fresh")],
                "<p class=\"lead big\" title=\"Fresh\">Fresh</p>",
                "Fresh",
            ),
            Part::Attributes,
            // Compact JSON; the source answers pretty and sorted.
            |d| d.attrs = r#"{"title":"Fresh","class":"lead big"}"#.into(),
            |d| d.attrs.clone(),
        );
    }

    #[test]
    fn html_follows_the_source_after_apply_and_undo() {
        apply_then_undo(
            &el_with(vec![], "<section data-od-id=\"hero\">Hi</section>", "Hi"),
            // The server keeps the element's data-od-id.
            &el_with(
                vec![],
                "<div class=\"hero\" data-od-id=\"hero\">Brewed</div>",
                "Brewed",
            ),
            Part::Html,
            |d| d.html = "<div class=\"hero\">Brewed</div>".into(),
            |d| d.html.clone(),
        );
    }

    #[test]
    fn an_address_follows_the_source_after_a_save_and_its_undo() {
        apply_then_undo(
            &el_with(vec![attr("href", "a.html")], "<a>Hi</a>", "Hi"),
            &el_with(vec![attr("href", "b.html")], "<a>Hi</a>", "Hi"),
            Part::Attributes,
            |d| d.href = "b.html".into(),
            |d| d.href.clone(),
        );
    }

    /// QA-006: a write of one field, or typing while it saves, must not
    /// wipe what was typed and not written in another field.
    #[test]
    fn a_write_keeps_what_another_field_has_typed() {
        let original = el_with(
            vec![attr("class", "lead")],
            "<p class=\"lead\">Fresh</p>",
            "Fresh",
        );
        let titled = el_with(
            vec![attr("class", "lead"), attr("title", "Fresh")],
            "<p class=\"lead\" title=\"Fresh\">Fresh</p>",
            "Fresh",
        );
        // HTML typed, then the attributes written.
        let mut book = DraftBook::default();
        let mut ui = book.read(&Drafts::default(), &original, false);
        ui.html = "Typed but not applied yet".into();
        ui.attrs = r#"{"class":"lead","title":"Fresh"}"#.into();
        let sent = ui.clone();
        book.written(Part::Attributes, &sent);
        ui = book.read(&ui, &titled, true);
        assert_eq!(ui.html, "Typed but not applied yet");
        assert_eq!(ui.attrs, Drafts::of(&titled).attrs);
        // Typed while the write saved: the drafts sent are what is clean.
        let mut book = DraftBook::default();
        let mut ui = book.read(&Drafts::default(), &original, false);
        ui.attrs = r#"{"class":"lead","title":"Fresh"}"#.into();
        let sent = ui.clone();
        ui.html = "Typed during the save".into();
        book.written(Part::Attributes, &sent);
        ui = book.read(&ui, &titled, true);
        assert_eq!(ui.html, "Typed during the save");
        // A style write marks no draft clean.
        let mut book = DraftBook::default();
        let mut ui = book.read(&Drafts::default(), &original, false);
        ui.html = "Still typing this".into();
        ui = book.read(
            &ui,
            &el_with(
                vec![attr("class", "lead"), attr("style", "font-size: 30px")],
                "<p>Fresh</p>",
                "Fresh",
            ),
            true,
        );
        assert_eq!(ui.html, "Still typing this");
    }

    #[test]
    fn a_draft_is_dirty_until_applied() {
        let el = el_with(
            vec![attr("class", "lead")],
            "<p class=\"lead\">Fresh</p>",
            "Fresh",
        );
        let mut book = DraftBook::default();
        assert!(!book.dirty(&Drafts::default()), "nothing read yet");
        let mut ui = book.read(&Drafts::default(), &el, false);
        assert!(!book.dirty(&ui));
        // Layout and spaces aside, the same values are not a change.
        ui.attrs = r#"{"class":"lead"}"#.into();
        assert!(!book.dirty(&ui));
        ui.alt = "Not applied".into();
        ui.href = "b.html".into();
        assert_eq!(book.changes(&ui), 2);
        book.written(Part::Attributes, &ui);
        assert!(!book.dirty(&ui));
    }

    /// What Save sends for an element: what is typed for it, with what tells
    /// it from another one.
    #[test]
    fn a_draft_makes_the_edit_that_writes_it() {
        let place = ElementPlace {
            twin: true,
            own: 1,
            before: 2,
            after: 3,
        };
        let mut link = el_with(
            vec![attr("class", "x"), attr("href", "a.html")],
            "<a class=\"x\" href=\"a.html\">Go</a>",
            "Go",
        );
        link.tag = "a".into();
        link.place = Some(place);
        let mut book = DraftBook::default();
        let clean = book.read(&Drafts::default(), &link, false);
        assert_eq!(book.edit(&clean), Ok(None), "nothing typed");
        let mut typed = clean.clone();
        typed.attrs = r#"{"class":"y","href":"json.html","title":"T"}"#.into();
        typed.href = "field.html".into();
        let (edit, part) = book.edit(&typed).unwrap().unwrap();
        assert_eq!(part, Part::Attributes);
        assert_eq!(edit.expect_tag.as_deref(), Some("a"));
        assert_eq!(edit.expect_text.as_deref(), Some("Go"));
        assert_eq!(edit.expect_place, Some(place), "every write says its place");
        assert_eq!(
            edit.attributes,
            BTreeMap::from([
                ("class".into(), Some("y".into())),
                ("href".into(), Some("field.html".into())),
                ("title".into(), Some("T".into())),
            ])
        );
        // An address emptied goes.
        let none = Drafts {
            href: String::new(),
            ..clean.clone()
        };
        let (edit, _) = book.edit(&none).unwrap().unwrap();
        assert_eq!(edit.attributes, BTreeMap::from([("href".into(), None)]));
        // New HTML goes alone; the address stays to write.
        typed.html = "<a>New</a>".into();
        let (edit, part) = book.edit(&typed).unwrap().unwrap();
        assert_eq!(part, Part::Html);
        assert_eq!(edit.outer_html.as_deref(), Some("<a>New</a>"));
        assert!(edit.attributes.is_empty() && edit.expect_place.is_some());
        book.written(part, &typed);
        assert_eq!(book.changes(&typed), 2, "the JSON and the address");
        typed.attrs = "{".into();
        assert!(book.edit(&typed).is_err());
    }

    #[test]
    fn attribute_json_round_trip_and_changes() {
        let current = [
            attr("id", "t"),
            attr("class", "big"),
            attr("data-od-id", "hero"),
        ];
        let json = attributes_json(&current);
        assert_eq!(attribute_changes(&current, &json), Ok(BTreeMap::new()));
        let edited = r#"{"class": "huge", "title": "Hi", "data-od-id": "hero", "id": ""}"#;
        let changes = attribute_changes(&current, edited).unwrap_or_default();
        assert_eq!(
            changes,
            BTreeMap::from([
                ("class".to_owned(), Some("huge".to_owned())),
                ("id".to_owned(), None),
                ("title".to_owned(), Some("Hi".to_owned())),
            ])
        );
        // A key left out goes too.
        let dropped =
            attribute_changes(&current, r#"{"id": "t", "data-od-id": "hero"}"#).unwrap_or_default();
        assert_eq!(dropped, BTreeMap::from([("class".to_owned(), None)]));
        assert!(attribute_changes(&current, "[1]").is_err());
        assert!(attribute_changes(&current, r#"{"a": 1}"#).is_err());
        assert!(attribute_changes(&current, "{").is_err());
    }

    #[test]
    fn image_urls_are_relative_to_the_page() {
        assert_eq!(relative_url("index.html", "assets/x.png"), "assets/x.png");
        assert_eq!(
            relative_url("pages/a.html", "assets/x.png"),
            "../assets/x.png"
        );
        assert_eq!(relative_url("pages/a.html", "pages/img/x.png"), "img/x.png");
        assert_eq!(relative_url("a/b/c.html", "a/x y.png"), "../x%20y.png");
    }

    #[test]
    fn undo_and_redo_walk_the_versions() {
        let step = |n: u32| Step {
            label: format!("e{n}"),
            before: format!("v{n}"),
            after: format!("v{}", n + 1),
            texts: Vec::new(),
            followed: Vec::new(),
            edits: Vec::new(),
        };
        let mut h = History::default();
        assert!(h.to_undo().is_none() && h.to_redo().is_none());
        h.record(step(1));
        h.record(step(2));
        assert_eq!(h.to_undo().map(|s| s.before.as_str()), Some("v2"));
        h.undone();
        assert_eq!(h.to_redo().map(|s| s.after.as_str()), Some("v3"));
        assert_eq!(h.to_undo().map(|s| s.label.as_str()), Some("e1"));
        h.redone();
        assert_eq!(h.to_undo().map(|s| s.label.as_str()), Some("e2"));
        h.undone();
        // A new edit drops what was left to redo.
        h.record(step(9));
        assert!(h.to_redo().is_none());
        for n in 0..60 {
            h.record(step(n));
        }
        assert_eq!(h.done.len(), MAX_STEPS);
    }

    #[test]
    fn a_manual_version_says_what_changed_and_on_which_slide() {
        let mut image = SourceEdit::default();
        image
            .attributes
            .insert("src".into(), Some("../assets/anh-quan.png?v=2".into()));
        image.attributes.insert("alt".into(), Some("Quán".into()));
        assert_eq!(
            version_label(&[image], "Attributes", Some(1)),
            "Image → anh-quan.png · slide 2"
        );
        let text = SourceEdit {
            text: Some("02 / 05".into()),
            ..SourceEdit::default()
        };
        assert_eq!(
            version_label(std::slice::from_ref(&text), "Style", Some(3)),
            "Text · slide 4"
        );
        assert_eq!(
            version_label(std::slice::from_ref(&text), "Style", None),
            "Text"
        );
        let mut styled = text;
        styled.style.insert("color".into(), Some("red".into()));
        assert_eq!(version_label(&[styled], "Style", None), "Style");
        let removed = SourceEdit {
            remove: true,
            ..SourceEdit::default()
        };
        assert_eq!(
            version_label(&[removed], "Delete element", Some(0)),
            "Delete element · slide 1"
        );
    }

    /// #666: a path names another element once a sibling is added or
    /// deleted before it; what was typed for the first is not the other's.
    #[test]
    fn drafts_know_the_element_they_were_typed_for() {
        let el = |tag: &str, attrs: &[(&str, &str)], text: &str| SourceElementResponse {
            tag: tag.into(),
            attributes: attrs.iter().map(|(n, v)| attr(n, v)).collect(),
            outer_html: format!("<{tag} {attrs:?}>{text}</{tag}>"),
            text: text.into(),
            text_only: true,
            text_by_script: false,
            place: None,
        };
        let book = |el: &SourceElementResponse| {
            let mut b = DraftBook::default();
            b.read(&Drafts::default(), el, true);
            b
        };
        let second = book(&el("p", &[("class", "x")], "Second"));
        assert!(second.is_for(&el("p", &[("class", "x")], "Second")));
        assert!(!second.is_for(&el("p", &[("class", "x")], "Third")));
        assert!(!second.is_for(&el("h2", &[("class", "x")], "Second")));
        // Named: its text may change.
        let named = book(&el("p", &[("data-od-id", "lead")], "Lead"));
        assert!(named.is_for(&el("p", &[("data-od-id", "lead")], "New lead")));
        assert!(!named.is_for(&el("p", &[("data-od-id", "note")], "Lead")));
        assert!(!named.is_for(&el("p", &[], "Lead")), "named, then not");
        // Links that read the same: their address says.
        let more = |href: &str| el("a", &[("href", href)], "Learn more");
        assert!(!book(&more("2.html")).is_for(&more("3.html")));
        // Elements alike in all: their place says.
        let price = |before, after, twin| SourceElementResponse {
            place: Some(ElementPlace {
                twin,
                own: 7,
                before,
                after,
            }),
            ..el("p", &[], "10 USD")
        };
        assert!(
            !book(&price(1, 2, true)).is_for(&price(3, 4, true)),
            "both sides changed: not known"
        );
        assert!(
            !book(&price(1, 2, true)).is_for(&price(3, 4, false)),
            "also with the other one gone"
        );
        assert!(book(&price(1, 2, true)).is_for(&price(1, 4, true)));
        assert!(book(&price(1, 2, true)).is_for(&price(3, 2, false)));
        assert!(
            book(&price(1, 2, false)).is_for(&price(3, 4, false)),
            "no other like it"
        );
        // One of two alike when it was typed for, then the only one.
        let mut only = book(&price(1, 2, true));
        only.moved(price(1, 4, false).place.unwrap());
        assert!(!only.is_for(&price(5, 6, false)));
        // An image has no text: its attributes say.
        let image = book(&el("img", &[("src", "a.png")], ""));
        assert!(image.is_for(&el("img", &[("src", "a.png")], "")));
        assert!(!image.is_for(&el("img", &[("src", "b.png")], "")));
    }

    /// The app's own write, and its Undo, do not make it another element.
    #[test]
    fn an_element_the_app_wrote_is_still_the_same() {
        let el = |attrs: &[(&str, &str)], text: &str| SourceElementResponse {
            tag: "a".into(),
            attributes: attrs.iter().map(|(n, v)| attr(n, v)).collect(),
            outer_html: format!("<a {attrs:?}>{text}</a>"),
            text: text.into(),
            text_only: true,
            text_by_script: false,
            ..SourceElementResponse::default()
        };
        let old = el(&[("href", "a.html")], "Old");
        let mut book = DraftBook::default();
        let typed = book.read(&Drafts::default(), &old, false);
        book.wrote(&SourceEdit {
            text: Some(" New ".into()),
            attributes: BTreeMap::from([("href".into(), Some("b.html".into()))]),
            ..SourceEdit::default()
        });
        let new = el(&[("href", "b.html")], "New");
        assert!(book.is_for(&new));
        assert!(book.is_for(&old), "undone before it was read");
        book.read(&typed, &new, true);
        assert!(book.is_for(&old), "undone");
        assert!(!book.is_for(&el(&[("href", "c.html")], "New")));
        let styled = el(&[("href", "b.html"), ("style", "color: red")], "New");
        assert!(!book.is_for(&styled));
        book.wrote(&SourceEdit {
            style: BTreeMap::from([("color".into(), Some("red".into()))]),
            ..SourceEdit::default()
        });
        assert!(book.is_for(&styled));
        book.wrote(&SourceEdit {
            outer_html: Some("<b>x</b>\n".into()),
            ..SourceEdit::default()
        });
        let html = SourceElementResponse {
            tag: "b".into(),
            outer_html: "<b>x</b>".into(),
            ..SourceElementResponse::default()
        };
        assert!(book.is_for(&html));
    }

    #[test]
    fn a_text_changed_in_the_page_keeps_the_other_changes_typed() {
        let el = SourceElementResponse {
            tag: "p".into(),
            text: "Old".into(),
            text_only: true,
            text_by_script: false,
            ..element("x", None)
        };
        let mut book = DraftBook::default();
        let mut typed = book.read(&Drafts::default(), &el, true);
        typed.attrs = "{\"id\":\"x\"}".into();
        book.retext("Old", "New");
        assert!(book.dirty(&typed), "the attributes are still to apply");
        let now = SourceElementResponse {
            text: "New".into(),
            ..el
        };
        assert!(book.is_for(&now));
        // Another element is at that path: nothing of it is this one's.
        book.retext("Third", "Third retyped");
        assert!(!book.is_for(&SourceElementResponse {
            text: "Third retyped".into(),
            outer_html: "<p>Third retyped</p>".into(),
            ..now
        }));
    }

    /// #675 review 3: a write of the app elsewhere, its undo and its redo.
    #[test]
    fn a_held_place_goes_with_the_apps_writes_and_back() {
        let at = |before, twin| ElementPlace {
            twin,
            own: 7,
            before,
            after: 2,
        };
        let mut p = ElementName::of_source("p");
        let step = Step {
            label: String::new(),
            before: "v1".into(),
            after: "v2".into(),
            texts: Vec::new(),
            followed: vec![Moved {
                el: p.clone(),
                was: at(1, false),
                now: at(9, true),
                to: None,
            }],
            edits: Vec::new(),
        };
        let mut a = ElementName::of_source("a");
        let mut place = Some(at(1, false));
        follow_place(&step.moves(false), &mut a, &mut place);
        assert_eq!(place, Some(at(1, false)), "another element's");
        follow_place(&step.moves(false), &mut p, &mut place);
        assert_eq!(place, Some(at(9, true)));
        follow_place(&step.moves(true), &mut p, &mut place);
        assert_eq!(place, Some(at(1, true)), "told by its place for good");
        let mut other = Some(at(5, true));
        follow_place(&step.moves(false), &mut p, &mut other);
        assert_eq!(other, Some(at(5, true)), "held at another place");
    }

    /// HTML holds the text it was made from: a text typed in the page since
    /// is not written over, however often the element is read again.
    #[test]
    fn typed_html_expects_the_text_it_was_made_from() {
        let read = |text: &str| SourceElementResponse {
            tag: "h1".into(),
            attributes: vec![SourceAttribute {
                name: "id".into(),
                value: "t".into(),
            }],
            outer_html: format!("<h1 id=\"t\">{text}</h1>"),
            text: text.into(),
            ..SourceElementResponse::default()
        };
        let expects = |book: &DraftBook, typed: &Drafts| {
            let (edit, _) = book.edit(typed).unwrap().unwrap();
            edit.expect_text.unwrap()
        };
        let mut book = DraftBook::default();
        let mut typed = book.read(&Drafts::default(), &read("Tea"), false);
        typed.html = "<h1 id=\"t\" class=\"x\">Tea</h1>".into();
        book.retext("Tea", "Coffee");
        assert_eq!(expects(&book, &typed), "Tea");
        for _ in 0..2 {
            typed = book.read(&typed, &read("Coffee"), true);
            assert_eq!(expects(&book, &typed), "Tea");
        }
        // The address of the element still goes with the text of now.
        let href = Drafts {
            html: book.html().to_owned(),
            href: "a.html".into(),
            ..typed.clone()
        };
        assert_eq!(expects(&book, &href), "Coffee");
        // The user said that it is for the element as it reads now.
        book.agreed(&read("Coffee"));
        assert_eq!(expects(&book, &typed), "Coffee");
        book.retext("Coffee", "Cocoa");
        assert_eq!(expects(&book, &typed), "Coffee", "not one typed after that");
        // Written: the next HTML is made from what is there then.
        book.written(Part::Html, &typed);
        let mut el = ElementName::of_source("h1");
        let saved = Moved {
            el: el.clone(),
            was: ElementPlace::default(),
            now: ElementPlace {
                own: ElementPlace::hash(&read("Tea").outer_html),
                ..ElementPlace::default()
            },
            to: None,
        };
        book.follow(&[saved], &mut el);
        typed.html = "<h1 id=\"t\">Milk</h1>".into();
        typed = book.read(&typed, &read("Tea"), true);
        assert_eq!(expects(&book, &typed), "Tea");
        // Nothing typed as HTML: it follows the source.
        let clean = book.read(&Drafts::default(), &read("Milk"), false);
        let clean = book.read(&clean, &read("Juice"), true);
        let typed = Drafts {
            html: "<h1>Juice!</h1>".into(),
            ..clean
        };
        assert_eq!(expects(&book, &typed), "Juice");
    }

    /// The app wrote in the element, or around it: the place goes with it,
    /// but its HTML still expects the source it was made from.
    #[test]
    fn typed_html_expects_the_source_it_was_made_from() {
        let read = |html: &str, before: u64| SourceElementResponse {
            tag: "div".into(),
            text: "Tea".into(),
            outer_html: html.into(),
            place: Some(ElementPlace {
                twin: true,
                own: ElementPlace::hash(html),
                before,
                after: 2,
            }),
            ..SourceElementResponse::default()
        };
        let was = read("<div><img src=\"a.png\">Tea</div>", 1);
        let now = read("<div>Tea</div>", 1);
        let place = |book: &DraftBook, typed: &Drafts| {
            let (edit, _) = book.edit(typed).unwrap().unwrap();
            edit.expect_place.unwrap()
        };
        let mut book = DraftBook::default();
        let mut typed = book.read(&Drafts::default(), &was, false);
        typed.html = "<div class=\"big\"><img src=\"a.png\">Tea</div>".into();
        let mut el = ElementName::of_source("div");
        let moved = |was: &SourceElementResponse, now: &SourceElementResponse| Moved {
            el: ElementName::of_source("div"),
            was: was.place.unwrap(),
            now: now.place.unwrap(),
            to: None,
        };
        book.follow(&[moved(&was, &now)], &mut el);
        assert_eq!(
            book.expects().1,
            now.place,
            "a style takes the place of now"
        );
        assert_eq!(place(&book, &typed).own, was.place.unwrap().own);
        typed = book.read(&typed, &now, true);
        assert_eq!(
            place(&book, &typed).own,
            was.place.unwrap().own,
            "read again"
        );
        // Undone, with another change before it: it is written again.
        let back = read(&was.outer_html, 9);
        book.follow(&[moved(&now, &back)], &mut el);
        assert_eq!(place(&book, &typed), back.place.unwrap());
        // The user said that it is for the element as it is.
        book.agreed(&now);
        assert_eq!(place(&book, &typed).own, now.place.unwrap().own);
    }

    /// HTML typed on while a Save of it was on its way is made from what that
    /// Save left, whatever is written in the element after it. The place that
    /// goes with the element is never what it expects.
    #[test]
    fn html_typed_on_during_a_save_expects_what_that_save_left() {
        let read = |html: &str| SourceElementResponse {
            tag: "div".into(),
            text: "Tea".into(),
            outer_html: html.into(),
            place: Some(ElementPlace {
                own: ElementPlace::hash(html),
                before: 1,
                after: 2,
                twin: false,
            }),
            ..SourceElementResponse::default()
        };
        let name = || ElementName::of_source("div");
        let moved = |was: &SourceElementResponse, now: &SourceElementResponse| Moved {
            el: name(),
            was: was.place.unwrap(),
            now: now.place.unwrap(),
            to: None,
        };
        let was = read("<div><img>Tea</div>");
        let saved = read("<div class=\"one\"><img>Tea</div>");
        let gone = read("<div class=\"one\">Tea</div>");
        let was_gone = read("<div>Tea</div>");
        let own = |el: &SourceElementResponse| el.place.unwrap().own;
        // Saved, and typed on before the answer.
        let after_save = || {
            let mut book = DraftBook::default();
            let mut typed = book.read(&Drafts::default(), &was, false);
            typed.html.clone_from(&saved.outer_html);
            let (edit, part) = book.edit(&typed).unwrap().unwrap();
            let sent = typed.clone();
            typed.html = "<div class=\"one two\"><img>Tea</div>".into();
            (book, typed, edit, part, sent)
        };
        let expects = |book: &DraftBook, typed: &Drafts| {
            let (edit, part) = book.edit(typed).unwrap().unwrap();
            assert_eq!(part, Part::Html);
            (edit.expect_place.unwrap().own, edit.expect_text)
        };
        let (mut book, mut typed, edit, part, sent) = after_save();
        book.wrote(&edit);
        book.written(part, &sent);
        assert_eq!(expects(&book, &typed).0, own(&was), "not known yet");
        book.follow(&[moved(&was, &saved)], &mut name());
        assert_eq!(expects(&book, &typed), (own(&saved), None));
        book.follow(&[moved(&saved, &gone)], &mut name());
        assert_eq!(expects(&book, &typed).0, own(&saved), "the image went");
        assert_eq!(book.expects().1, gone.place, "a style goes to it as it is");
        typed = book.read(&typed, &gone, true);
        assert_eq!(expects(&book, &typed).0, own(&saved), "read again");

        // That write does not say where the element is: no later one does.
        let (mut book, typed, edit, part, sent) = after_save();
        book.wrote(&edit);
        book.written(part, &sent);
        book.follow(&[], &mut name());
        book.follow(&[moved(&was, &was_gone)], &mut name());
        assert_eq!(expects(&book, &typed).0, own(&was), "undone, then changed");

        // The element was read before the answer came.
        let (mut book, mut typed, edit, part, sent) = after_save();
        typed = book.read(&typed, &saved, true);
        book.wrote(&edit);
        book.written(part, &sent);
        book.follow(&[moved(&was, &saved)], &mut name());
        assert_eq!(expects(&book, &typed).0, own(&saved));
        // Read as it was left: its text is known again.
        typed = book.read(&typed, &saved, true);
        assert_eq!(expects(&book, &typed), (own(&saved), Some("Tea".into())));
    }

    /// New HTML gave the element another name: a draft for it goes on by that
    /// name, still over what it read as. The step alone does not say how the
    /// element reads once it is undone, so it moves it nowhere.
    #[test]
    fn a_draft_goes_with_its_element_renamed() {
        let at = |own| ElementPlace {
            own,
            ..ElementPlace::default()
        };
        let source = SourceElementResponse {
            tag: "p".into(),
            text: "Two".into(),
            place: Some(at(1)),
            ..SourceElementResponse::default()
        };
        let mut book = DraftBook::default();
        let mut typed = book.read(&Drafts::default(), &source, false);
        typed.href = "a.html".into();
        let (mut el, now) = (
            ElementName::of_source("p:nth-of-type(2)"),
            ElementName::of_source("p:nth-of-type(1)"),
        );
        let moved = Moved {
            el: el.clone(),
            was: at(1),
            now: at(2),
            to: Some(crate::element_name::Reads {
                el: now.clone(),
                tag: "p".into(),
                text: "Black".into(),
            }),
        };
        book.follow(std::slice::from_ref(&moved), &mut el);
        assert_eq!(el, now);
        assert_eq!(book.expects(), ("Two".to_owned(), Some(at(2))));
        let step = Step {
            label: String::new(),
            before: "v1".into(),
            after: "v2".into(),
            texts: Vec::new(),
            followed: vec![moved],
            edits: Vec::new(),
        };
        assert_eq!((step.moves(true), step.moves(false)), (vec![], vec![]));
    }
}
