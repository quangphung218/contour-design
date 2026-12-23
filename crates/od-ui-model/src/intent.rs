//! Home composer logic: chip → project kind and default skill, project
//! naming, and the create request (spec 1.1).

use crate::i18n::{T, t};
use od_contracts::{
    CreateProjectRequest, FilmFormat, Platform, ProjectKind, ProjectMetadata, SkillMode,
    SkillSummary, TemplateType,
};
use serde_json::{Map, Value, json};

/// Longest generated project name, in characters.
const NAME_CHARS: usize = 60;

/// Output-type chips under the brief box (the original's `home-hero/chips`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Chip {
    Prototype,
    WebClone,
    MobileApp,
    Deck,
    Image,
    Video,
    Audio,
    Motion,
}

/// What the Home media picker asks for a chip.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MediaSpec {
    pub aspect: bool,
    pub resolution: bool,
    /// Duration choices in seconds; empty: no duration.
    pub durations: &'static [u32],
    /// Speech, sound effect.
    pub audio_kind: bool,
    /// Media model of this surface (`/api/media/models`).
    pub model: Option<&'static str>,
    /// Free style notes.
    pub notes: bool,
}

pub const ASPECTS: [&str; 5] = ["1:1", "16:9", "9:16", "4:3", "3:4"];
pub const RESOLUTIONS: [&str; 2] = ["2k", "4k"];
pub const AUDIO_KINDS: [&str; 2] = ["speech", "sfx"];
const VIDEO_SECONDS: &[u32] = &[3, 5, 8, 10, 15, 30];
const AUDIO_SECONDS: &[u32] = &[5, 10, 15, 30, 60, 120];
/// Sound effects stay short (the original caps them at 30 s).
const SFX_MAX_SECONDS: u32 = 30;

/// The offered aspect closest to a `width`×`height` frame (by ratio, on a
/// log scale so 2:1 and 1:2 are as far from 1:1); `None` for an empty
/// frame.
#[must_use]
pub fn nearest_aspect(width: u32, height: u32) -> Option<&'static str> {
    if width == 0 || height == 0 {
        return None;
    }
    let ratio = (f64::from(width) / f64::from(height)).ln();
    ASPECTS
        .iter()
        .filter_map(|a| {
            let (w, h) = a.split_once(':')?;
            let r = (w.parse::<f64>().ok()? / h.parse::<f64>().ok()?).ln();
            Some((*a, (r - ratio).abs()))
        })
        .min_by(|a, b| a.1.total_cmp(&b.1))
        .map(|(a, _)| a)
}

impl Chip {
    pub const ALL: [Self; 8] = [
        Self::Prototype,
        Self::Deck,
        Self::MobileApp,
        Self::Motion,
        Self::WebClone,
        Self::Image,
        Self::Video,
        Self::Audio,
    ];
    /// Shown in the row; the rest sit under "More".
    pub const PRIMARY: [Self; 4] = [Self::Prototype, Self::Deck, Self::MobileApp, Self::Motion];

    #[must_use]
    pub fn mode(self) -> SkillMode {
        match self {
            Self::Prototype | Self::WebClone | Self::MobileApp => SkillMode::Prototype,
            Self::Deck => SkillMode::Deck,
            Self::Image => SkillMode::Image,
            Self::Video | Self::Motion => SkillMode::Video,
            Self::Audio => SkillMode::Audio,
        }
    }

    #[must_use]
    pub fn kind(self) -> ProjectKind {
        match self.mode() {
            SkillMode::Deck => ProjectKind::Deck,
            SkillMode::Image => ProjectKind::Image,
            SkillMode::Video => ProjectKind::Video,
            SkillMode::Audio => ProjectKind::Audio,
            _ => ProjectKind::Prototype,
        }
    }

    /// Stable id: `default_for` value in skills, `data-chip` in the UI.
    #[must_use]
    pub fn key(self) -> &'static str {
        match self {
            Self::Prototype => "prototype",
            Self::WebClone => "web-clone",
            Self::MobileApp => "mobile-app",
            Self::Deck => "deck",
            Self::Image => "image",
            Self::Video => "video",
            Self::Audio => "audio",
            Self::Motion => "motion-design",
        }
    }

    /// Bundled skills or templates the chip runs, first found wins.
    fn preferred(self) -> &'static [&'static str] {
        match self {
            Self::Prototype | Self::Deck | Self::Video => &[],
            Self::WebClone => &["web-clone"],
            Self::MobileApp => &["mobile-app", "wireframe-mobile-flow"],
            Self::Image => &["imagegen", "imagen"],
            Self::Audio => &["speech", "venice-audio-speech"],
            Self::Motion => &["motion-design", "video-hyperframes"],
        }
    }

    /// `metadata.intent`, as the original sets it.
    #[must_use]
    pub fn intent(self) -> Option<&'static str> {
        match self {
            Self::WebClone => Some("web-clone"),
            Self::MobileApp => Some("mobile-app"),
            Self::Motion => Some("motion-design"),
            _ => None,
        }
    }

    fn fidelity(self) -> Option<&'static str> {
        (self == Self::WebClone).then_some("high-fidelity")
    }

    fn platform(self) -> Option<&'static str> {
        (self == Self::MobileApp).then_some("mobile")
    }

    /// The media picker's fields; `None` for non-media chips.
    #[must_use]
    pub fn media(self) -> Option<MediaSpec> {
        let none = MediaSpec {
            aspect: false,
            resolution: false,
            durations: &[],
            audio_kind: false,
            model: None,
            notes: false,
        };
        match self {
            Self::Image => Some(MediaSpec {
                aspect: true,
                resolution: true,
                model: Some("image"),
                notes: true,
                ..none
            }),
            Self::Video => Some(MediaSpec {
                aspect: true,
                resolution: true,
                durations: VIDEO_SECONDS,
                model: Some("video"),
                ..none
            }),
            Self::Motion => Some(MediaSpec {
                aspect: true,
                durations: VIDEO_SECONDS,
                ..none
            }),
            Self::Audio => Some(MediaSpec {
                durations: AUDIO_SECONDS,
                audio_kind: true,
                model: Some("audio"),
                ..none
            }),
            _ => None,
        }
    }
}

/// The media picker's choices; `None` fields were not asked.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct MediaOptions {
    pub aspect: Option<String>,
    pub resolution: Option<String>,
    pub duration: Option<u32>,
    pub audio_kind: Option<String>,
    /// Media model id; `None` lets the agent pick.
    pub model: Option<String>,
    pub notes: Option<String>,
}

impl MediaOptions {
    /// The original's defaults for `chip`.
    #[must_use]
    pub fn defaults(chip: Chip) -> Self {
        let Some(spec) = chip.media() else {
            return Self::default();
        };
        let duration = match chip {
            Chip::Video => Some(5),
            Chip::Audio | Chip::Motion => Some(10),
            _ => None,
        };
        Self {
            aspect: spec.aspect.then(|| "16:9".to_owned()),
            resolution: spec.resolution.then(|| "2k".to_owned()),
            duration: duration.filter(|_| !spec.durations.is_empty()),
            audio_kind: spec.audio_kind.then(|| "speech".to_owned()),
            model: None,
            notes: None,
        }
    }

    /// `chip`'s defaults with a film template's own ratio and length
    /// (QA-055): the nearest offered aspect and the length in whole
    /// seconds. What the film does not declare keeps the default.
    #[must_use]
    pub fn for_film(chip: Chip, film: Option<FilmFormat>) -> Self {
        let mut opts = Self::defaults(chip);
        let Some(film) = film else {
            return opts;
        };
        if let (Some(_), Some(a)) = (&opts.aspect, nearest_aspect(film.width, film.height)) {
            opts.aspect = Some(a.to_owned());
        }
        if let (Some(_), Some(seconds)) = (
            opts.duration,
            film.duration.filter(|s| s.is_finite() && *s > 0.0),
        ) {
            #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)] // clamped
            let whole = seconds.round().clamp(1.0, f64::from(u32::MAX)) as u32;
            opts.duration = Some(whole);
        }
        opts
    }

    /// Durations offered for `chip` with these options (sound effects are
    /// capped at 30 s), plus a film template's own length when it is none
    /// of them.
    #[must_use]
    pub fn durations(&self, chip: Chip) -> Vec<u32> {
        let all = chip.media().map_or(&[][..], |m| m.durations);
        let sfx = self.audio_kind.as_deref() == Some("sfx");
        let mut out: Vec<u32> = all
            .iter()
            .copied()
            .chain(self.duration.filter(|_| !all.is_empty()))
            .filter(|&d| !sfx || d <= SFX_MAX_SECONDS)
            .collect();
        out.sort_unstable();
        out.dedup();
        out
    }

    /// Switches the audio kind, pulling the duration under the sound
    /// effect cap.
    pub fn set_audio_kind(&mut self, kind: &str) {
        self.audio_kind = Some(kind.to_owned());
        if kind == "sfx" {
            self.duration = self.duration.map(|d| d.min(SFX_MAX_SECONDS));
        }
    }

    /// Writes the choices into `metadata.extra` under the original's keys
    /// (`imageAspect`, `videoLength`, `audioDuration`…).
    fn write(&self, chip: Chip, extra: &mut Map<String, Value>) {
        let (aspect, resolution, length, model) = match chip.kind() {
            ProjectKind::Image => ("imageAspect", "imageResolution", None, "imageModel"),
            ProjectKind::Video => (
                "videoAspect",
                "videoResolution",
                Some("videoLength"),
                "videoModel",
            ),
            ProjectKind::Audio => ("", "", Some("audioDuration"), "audioModel"),
            _ => return,
        };
        let text = |v: &Option<String>| {
            v.as_deref()
                .map(str::trim)
                .filter(|v| !v.is_empty())
                .map(str::to_owned)
        };
        if let Some(m) = text(&self.model) {
            extra.insert(model.to_owned(), json!(m));
        }
        if let Some(n) = text(&self.notes).filter(|_| chip.kind() == ProjectKind::Image) {
            extra.insert("imageStyle".to_owned(), json!(n));
        }
        if let Some(a) = self.aspect.as_ref().filter(|_| !aspect.is_empty()) {
            extra.insert(aspect.to_owned(), json!(a));
        }
        if let Some(r) = self.resolution.as_ref().filter(|_| !resolution.is_empty()) {
            extra.insert(resolution.to_owned(), json!(r));
        }
        if let (Some(key), Some(d)) = (length, self.duration) {
            extra.insert(key.to_owned(), json!(d));
        }
        if let Some(k) = &self.audio_kind {
            extra.insert("audioKind".to_owned(), json!(k));
        }
        if chip == Chip::Motion {
            extra.insert("videoModel".to_owned(), json!("hyperframes-html"));
        }
    }
}

impl Chip {
    /// What Home's title says it creates, with its article ("a slide
    /// deck", "an image"): the chip's entry in `HomeTitleNouns`, else its
    /// label in lower case.
    #[must_use]
    pub fn title_noun(self) -> String {
        let at = match self {
            Self::Prototype => 0,
            Self::WebClone => 1,
            Self::MobileApp => 2,
            Self::Deck => 3,
            Self::Image => 4,
            Self::Video => 5,
            Self::Audio => 6,
            Self::Motion => 7,
        };
        t(T::HomeTitleNouns)
            .split(',')
            .nth(at)
            .map(str::trim)
            .filter(|n| !n.is_empty())
            .map_or_else(|| t(self.label_key()).to_lowercase(), str::to_owned)
    }

    /// The chip's name in the UI.
    #[must_use]
    pub fn label_key(self) -> T {
        match self {
            Self::Prototype => T::ChipPrototype,
            Self::WebClone => T::ChipWebClone,
            Self::MobileApp => T::ChipMobileApp,
            Self::Deck => T::ChipDeck,
            Self::Image => T::ChipImage,
            Self::Video => T::ChipVideo,
            Self::Audio => T::ChipAudio,
            Self::Motion => T::ChipMotion,
        }
    }
}

/// The skill a chip runs when no template is picked: the chip's own
/// bundled skill or template, else one declaring `default_for` the chip,
/// else the most featured skill of that mode, else
/// the first by id.
#[must_use]
pub fn default_skill(chip: Chip, skills: &[SkillSummary]) -> Option<String> {
    let of_mode = || skills.iter().filter(|s| s.info.mode == chip.mode());
    if let Some(id) = chip
        .preferred()
        .iter()
        .find(|id| skills.iter().any(|s| s.info.id == **id))
    {
        return Some((*id).to_owned());
    }
    if let Some(s) = skills
        .iter()
        .find(|s| s.info.default_for.iter().any(|d| d == chip.key()))
    {
        return Some(s.info.id.clone());
    }
    of_mode()
        .filter(|s| s.info.featured.is_some())
        .min_by(|a, b| {
            let (fa, fb) = (
                a.info.featured.unwrap_or(0.0),
                b.info.featured.unwrap_or(0.0),
            );
            fa.total_cmp(&fb).then_with(|| a.info.id.cmp(&b.info.id))
        })
        .or_else(|| of_mode().min_by(|a, b| a.info.id.cmp(&b.info.id)))
        .map(|s| s.info.id.clone())
}

/// The skill a Home chip sends when no template is picked. A chip with a
/// skill of its own (Web clone, Motion…) runs it, as [`default_skill`]
/// finds it; Prototype, Deck and Video have none and send no `skillId`,
/// as the original's Home does (`activeSkill?.id ?? null`), so the daemon
/// does not run a featured skill the user never chose.
#[must_use]
pub fn home_skill(chip: Chip, skills: &[SkillSummary]) -> Option<String> {
    if chip.preferred().is_empty() {
        return None;
    }
    default_skill(chip, skills)
}

/// The entry of an i18n map for the UI language, else English.
#[must_use]
pub fn in_locale(map: Option<&std::collections::BTreeMap<String, String>>) -> Option<&String> {
    map.and_then(|m| m.get(crate::i18n::locale().tag()).or_else(|| m.get("en")))
}

/// The name a template shows: its display name in the UI language, else in
/// English, else its own name, a bare `kebab-case` id read as words.
#[must_use]
pub fn template_name(s: &SkillSummary) -> String {
    shown_name(&s.info)
}

/// The name a skill or template shows: its display name in the UI
/// language, else in English, else its id read as words
/// (`motion-design` → "Motion design"; a skill saved before it had a
/// display name has only its slug).
#[must_use]
pub fn shown_name(info: &od_contracts::SkillInfo) -> String {
    let name = in_locale(info.display_name.as_ref())
        .filter(|n| !n.trim().is_empty())
        .cloned()
        .unwrap_or_else(|| info.name.clone());
    if name.contains(' ') || !name.contains(['-', '_']) {
        return name;
    }
    let words = name.replace(['-', '_'], " ");
    let mut chars = words.chars();
    chars
        .next()
        .map(|c| c.to_uppercase().chain(chars).collect())
        .unwrap_or(words)
}

/// The chip a template opens under (`/?template=<id>`, the palette): a
/// deck under Deck, a film under Motion (its skill and intent run the
/// render), a clip a media model films under Video, a phone page under Mobile app, any other page under Prototype.
/// The chip must list the template ([`templates_for`]), or the composer
/// drops it.
#[must_use]
pub fn chip_for_template(s: &SkillSummary) -> Chip {
    match s.info.mode {
        SkillMode::Deck => Chip::Deck,
        SkillMode::Video if s.info.id == CLIP_TEMPLATE => Chip::Video,
        SkillMode::Video => Chip::Motion,
        SkillMode::Image => Chip::Image,
        SkillMode::Audio => Chip::Audio,
        _ if s.info.platform == Some(Platform::Mobile) => Chip::MobileApp,
        _ => Chip::Prototype,
    }
}

/// The template that stands in for an output type Home no longer offers
/// (#665), by the type's old key or the `metadata.intent` it saved.
#[must_use]
pub fn replacement_template(old: &str) -> Option<&'static str> {
    match old {
        "wireframe" => Some("wireframe-sketch"),
        "document" => Some("docs-page"),
        "webgl" | "webgl-experience" => Some("webgl-experience"),
        "hyperframes" => Some("hyperframes"),
        _ => None,
    }
}

/// Whether `brief` is still the sample text the pick of `template` put in
/// the box. With no template picked it never is: the text of a sample can be
/// the user's own, as the Templates page copies it ("Copy prompt").
#[must_use]
pub fn is_sample_of(template: Option<&str>, brief: &str, templates: &[SkillSummary]) -> bool {
    !brief.trim().is_empty()
        && template
            .and_then(|id| templates.iter().find(|t| t.info.id == id))
            .is_some_and(|t| t.info.example_prompt == brief)
}

/// Template cards on Home for a user with projects, and for one with none.
pub const CARDS: usize = 4;
pub const CARDS_NEW_USER: usize = 12;

/// The one video template a media model films. The others are pages
/// rendered to MP4: Motion's.
const CLIP_TEMPLATE: &str = "video-shortform";

impl Chip {
    /// The templates Home shows first for this type, best first; the
    /// others of the type come after them.
    fn first_cards(self) -> &'static [&'static str] {
        match self {
            Self::Prototype => &[
                "saas-landing",
                "landing-tea-subscription",
                "landing-architecture-studio",
                "landing-riso-bike-coop",
                "dashboard",
                "docs-page",
                "wireframe-greybox",
                "webgl-experience",
                "pricing-page",
                "landing-farm-box",
                "blog-post",
                "kanban-board",
            ],
            Self::Deck => &[
                "deck-menu-cards",
                "deck-museum-wall",
                "deck-field-notebook",
                "deck-transit-lines",
                "deck-moodboard-tape",
                "deck-type-specimen",
                "deck-departure-board",
                "deck-star-chart",
                "deck-lab-notebook",
                "deck-match-report",
                "deck-member-ledger",
                "deck-clinic-flow",
            ],
            Self::MobileApp => &[
                "mobile-app",
                "mobile-onboarding",
                "gamified-app",
                "wireframe-mobile-flow",
            ],
            // Films with something to see at any moment of their loop.
            Self::Motion => &[
                "motion-kinetic-type",
                "motion-app-feature-tour",
                "motion-channel-intro",
                "motion-countdown",
            ],
            Self::WebClone | Self::Image | Self::Video | Self::Audio => &[],
        }
    }

    /// Whether Home offers `t` as a card for this type. Narrower than the
    /// picker ([`templates_for`]), which lists every template of the mode.
    /// A website clone starts from its address, not from a template.
    fn offers(self, t: &SkillSummary) -> bool {
        match self {
            Self::WebClone => false,
            _ => chip_for_template(t) == self || self.first_cards().contains(&t.info.id.as_str()),
        }
    }
}

/// The template cards Home shows for `chip`, at most `max`: the chosen
/// ones first, then those with a picture.
#[must_use]
pub fn home_cards(chip: Chip, templates: &[SkillSummary], max: usize) -> Vec<SkillSummary> {
    let first = chip.first_cards();
    let mut out: Vec<SkillSummary> = templates_for(chip, templates)
        .into_iter()
        .filter(|t| chip.offers(t))
        .collect();
    // Stable: the rest keeps the order of the picker.
    out.sort_by_key(|t| {
        let at = first.iter().position(|id| *id == t.info.id);
        (at.unwrap_or(first.len()), !t.has_example)
    });
    out.truncate(max);
    out
}

/// Templates offered for a chip (same mode; a `template`-mode page counts
/// as a prototype), featured first, then by the name on the card
/// ([`crate::template_find::card_name`]).
#[must_use]
pub fn templates_for(chip: Chip, templates: &[SkillSummary]) -> Vec<SkillSummary> {
    let of_chip = |mode: SkillMode| {
        mode == chip.mode() || (mode == SkillMode::Template && chip.mode() == SkillMode::Prototype)
    };
    let mut out: Vec<SkillSummary> = templates
        .iter()
        .filter(|t| of_chip(t.info.mode))
        .cloned()
        .collect();
    out.sort_by_cached_key(|t| {
        (
            OrdF64(t.info.featured.unwrap_or(f64::MAX)),
            crate::template_find::card_name(t).to_lowercase(),
        )
    });
    out
}

/// `f64` ordered by `total_cmp`, for sort keys.
#[derive(PartialEq)]
struct OrdF64(f64);

impl Eq for OrdF64 {}

impl PartialOrd for OrdF64 {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for OrdF64 {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        self.0.total_cmp(&other.0)
    }
}

/// Project name from the brief's first non-empty line.
#[must_use]
pub fn project_name(brief: &str) -> String {
    let line = brief
        .lines()
        .map(str::trim)
        .find(|l| !l.is_empty())
        .unwrap_or("Untitled");
    if line.chars().count() <= NAME_CHARS {
        return line.to_owned();
    }
    let cut: String = line.chars().take(NAME_CHARS - 1).collect();
    format!("{}…", cut.trim_end())
}

/// Everything the Home composer collected.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HomeIntent {
    pub brief: String,
    pub chip: Chip,
    pub design_system_id: Option<String>,
    /// A picked template replaces the chip's default skill.
    pub template_id: Option<String>,
    pub media: MediaOptions,
    /// Folders the agent may read (`metadata.linkedDirs`), already checked.
    pub linked_dirs: Vec<String>,
}

impl HomeIntent {
    /// `POST /api/projects` body. The brief rides along as `pendingPrompt`;
    /// the Studio sends it as the first turn.
    #[must_use]
    pub fn create_request(&self, skills: &[SkillSummary]) -> CreateProjectRequest {
        CreateProjectRequest {
            name: project_name(&self.brief),
            skill_id: self
                .template_id
                .clone()
                .or_else(|| home_skill(self.chip, skills)),
            design_system_id: self.design_system_id.clone(),
            pending_prompt: Some(self.brief.trim().to_owned()).filter(|p| !p.is_empty()),
            metadata: Some(self.metadata(skills)),
            ..CreateProjectRequest::default()
        }
    }

    /// A template with a type of its own ([`TemplateType`]) says what the
    /// project is; the chip does for any other. A website clone stays one
    /// whatever it starts from, and a mobile app keeps its platform.
    fn metadata(&self, skills: &[SkillSummary]) -> ProjectMetadata {
        let mut extra = Map::new();
        self.media.write(self.chip, &mut extra);
        let typed = self
            .template_id
            .as_ref()
            .and_then(|id| skills.iter().find(|s| s.info.id == *id))
            .and_then(|s| TemplateType::of(&s.info))
            .filter(|_| self.chip != Chip::WebClone);
        let (kind, intent, fidelity) = match typed {
            Some(k) => (k.kind(), Some(k.intent()), k.fidelity()),
            None => (self.chip.kind(), self.chip.intent(), self.chip.fidelity()),
        };
        ProjectMetadata {
            kind: Some(kind),
            intent: intent.map(str::to_owned),
            fidelity: fidelity.map(str::to_owned),
            platform: self.chip.platform().map(str::to_owned),
            linked_dirs: self.linked_dirs.clone(),
            extra,
            ..ProjectMetadata::default()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn the_home_title_names_each_chip_with_its_article_in_every_language() {
        use crate::i18n::{Locale, set_locale};
        set_locale(Locale::En);
        assert_eq!(Chip::Deck.title_noun(), "a slide deck");
        assert_eq!(Chip::Image.title_noun(), "an image");
        assert_eq!(Chip::Motion.title_noun(), "a motion graphic");
        set_locale(Locale::Vi);
        assert_eq!(Chip::Deck.title_noun(), "slide deck");
        set_locale(Locale::En);
        // One entry per chip in every language, none empty.
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../od-ui/locales");
        let mut texts = vec![
            (
                "en".to_owned(),
                T::HomeTitleNouns.text(Locale::En).to_owned(),
            ),
            (
                "vi".to_owned(),
                T::HomeTitleNouns.text(Locale::Vi).to_owned(),
            ),
        ];
        for entry in std::fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            let text = std::fs::read_to_string(&path).unwrap();
            let line = text
                .lines()
                .find_map(|l| l.strip_prefix("HomeTitleNouns = "))
                .unwrap_or_default()
                .to_owned();
            texts.push((path.display().to_string(), line));
        }
        for (tag, text) in texts {
            let n: Vec<&str> = text.split(',').map(str::trim).collect();
            assert_eq!(n.len(), Chip::ALL.len(), "{tag}: {text}");
            assert!(n.iter().all(|w| !w.is_empty()), "{tag}: {text}");
        }
    }

    fn skill(id: &str, mode: &str, featured: Option<f64>, default_for: &[&str]) -> SkillSummary {
        serde_json::from_value(json!({
            "id": id, "name": id, "description": "", "triggers": [], "mode": mode,
            "surface": "web", "source": "built-in", "craftRequires": [], "platform": null,
            "scenario": "", "category": null, "previewType": "html",
            "designSystemRequired": false, "defaultFor": default_for, "upstream": null,
            "featured": featured, "fidelity": null, "speakerNotes": null, "animations": null,
            "examplePrompt": "", "aggregatesExamples": false, "critiquePolicy": null,
            "hasBody": true
        }))
        .unwrap_or_else(|e| panic!("{e}"))
    }

    #[test]
    fn default_skill_prefers_default_for_then_featured() {
        let skills = vec![
            skill("b-proto", "prototype", None, &[]),
            skill("a-proto", "prototype", None, &[]),
            skill("feat-proto", "prototype", Some(2.0), &[]),
            skill("top-proto", "prototype", Some(1.0), &[]),
            skill("my-deck", "deck", None, &["deck"]),
        ];
        assert_eq!(
            default_skill(Chip::Prototype, &skills).as_deref(),
            Some("top-proto")
        );
        assert_eq!(
            default_skill(Chip::Deck, &skills).as_deref(),
            Some("my-deck")
        );
        let plain = vec![
            skill("b", "prototype", None, &[]),
            skill("a", "prototype", None, &[]),
        ];
        assert_eq!(default_skill(Chip::Prototype, &plain).as_deref(), Some("a"));
        assert_eq!(default_skill(Chip::Deck, &plain), None);
    }

    #[test]
    fn plain_chips_send_no_skill_without_a_template() {
        // The original's Home sends `skillId: activeSkill?.id ?? null`: a chip
        // with no skill of its own leaves the pick to the daemon.
        let skills = vec![
            skill("top-proto", "prototype", Some(1.0), &["prototype"]),
            skill("my-deck", "deck", Some(1.0), &["deck"]),
            skill("my-video", "video", Some(1.0), &["video"]),
            skill("web-clone", "prototype", None, &[]),
            skill("motion-design", "video", None, &[]),
        ];
        let intent = |chip| HomeIntent {
            brief: "Tea shop".into(),
            chip,
            design_system_id: None,
            template_id: None,
            media: MediaOptions::defaults(chip),
            linked_dirs: Vec::new(),
        };
        for chip in [Chip::Prototype, Chip::Deck, Chip::Video] {
            assert_eq!(
                intent(chip).create_request(&skills).skill_id,
                None,
                "{chip:?}"
            );
            let picked = HomeIntent {
                template_id: Some("tpl".into()),
                ..intent(chip)
            };
            assert_eq!(
                picked.create_request(&skills).skill_id.as_deref(),
                Some("tpl")
            );
        }
        assert_eq!(
            intent(Chip::WebClone)
                .create_request(&skills)
                .skill_id
                .as_deref(),
            Some("web-clone")
        );
        assert_eq!(
            intent(Chip::Motion)
                .create_request(&skills)
                .skill_id
                .as_deref(),
            Some("motion-design")
        );
    }

    #[test]
    fn names_from_brief() {
        assert_eq!(
            project_name("\n  A landing page for tea\nmore"),
            "A landing page for tea"
        );
        assert_eq!(project_name("   "), "Untitled");
        let long = "word ".repeat(30);
        let name = project_name(&long);
        assert_eq!(name.chars().count(), NAME_CHARS);
        assert!(name.ends_with('…'));
    }

    #[test]
    fn template_replaces_default_skill() {
        let skills = vec![skill("proto", "prototype", None, &[])];
        let mut intent = HomeIntent {
            brief: "Tea shop".into(),
            chip: Chip::Prototype,
            design_system_id: Some("ds1".into()),
            template_id: None,
            media: MediaOptions::default(),
            linked_dirs: Vec::new(),
        };
        let req = intent.create_request(&skills);
        assert_eq!(req.skill_id, None);
        assert_eq!(req.pending_prompt.as_deref(), Some("Tea shop"));
        assert_eq!(
            req.metadata.and_then(|m| m.kind),
            Some(ProjectKind::Prototype)
        );
        intent.template_id = Some("tpl".into());
        assert_eq!(
            intent.create_request(&skills).skill_id.as_deref(),
            Some("tpl")
        );
    }

    #[test]
    fn chips_pick_their_own_skill_and_metadata() {
        let skills = vec![
            skill("proto", "prototype", None, &[]),
            skill("mobile-app", "prototype", None, &[]),
            skill("video-hyperframes", "video", None, &[]),
        ];
        assert_eq!(
            default_skill(Chip::MobileApp, &skills).as_deref(),
            Some("mobile-app")
        );
        // Missing preferred skill: the mode's default (first by id).
        assert_eq!(
            default_skill(Chip::WebClone, &skills).as_deref(),
            Some("mobile-app")
        );
        let intent = HomeIntent {
            brief: "Logo sting".into(),
            chip: Chip::Motion,
            design_system_id: None,
            template_id: None,
            media: MediaOptions::defaults(Chip::Motion),
            linked_dirs: vec!["/work/site".into()],
        };
        let req = intent.create_request(&skills);
        assert_eq!(req.skill_id.as_deref(), Some("video-hyperframes"));
        let meta = req.metadata.unwrap_or_default();
        assert_eq!(meta.kind, Some(ProjectKind::Video));
        assert_eq!(meta.intent.as_deref(), Some("motion-design"));
        assert_eq!(meta.linked_dirs, ["/work/site"]);
        assert_eq!(
            Value::Object(meta.extra),
            json!({ "videoAspect": "16:9", "videoLength": 10, "videoModel": "hyperframes-html" })
        );
    }

    /// Each of the 8 types makes the project it made before #665.
    #[test]
    fn each_type_makes_the_same_project_as_before() {
        let skills = vec![
            skill("web-clone", "prototype", None, &[]),
            skill("mobile-app", "prototype", None, &[]),
            skill("motion-design", "video", None, &[]),
            skill("imagegen", "image", None, &[]),
            skill("speech", "audio", None, &[]),
        ];
        let made = |chip: Chip| {
            let req = HomeIntent {
                brief: "Tea shop".into(),
                chip,
                design_system_id: None,
                template_id: None,
                media: MediaOptions::defaults(chip),
                linked_dirs: Vec::new(),
            }
            .create_request(&skills);
            json!({ "skill": req.skill_id, "meta": req.metadata })
        };
        let want = [
            (
                Chip::Prototype,
                json!({"skill": null, "meta": {"kind": "prototype"}}),
            ),
            (Chip::Deck, json!({"skill": null, "meta": {"kind": "deck"}})),
            (
                Chip::MobileApp,
                json!({"skill": "mobile-app", "meta": {"kind": "prototype", "intent": "mobile-app",
                    "platform": "mobile"}}),
            ),
            (
                Chip::Motion,
                json!({"skill": "motion-design", "meta": {"kind": "video", "intent": "motion-design",
                    "videoAspect": "16:9", "videoLength": 10, "videoModel": "hyperframes-html"}}),
            ),
            (
                Chip::WebClone,
                json!({"skill": "web-clone", "meta": {"kind": "prototype", "intent": "web-clone",
                    "fidelity": "high-fidelity"}}),
            ),
            (
                Chip::Image,
                json!({"skill": "imagegen", "meta": {"kind": "image", "imageAspect": "16:9",
                    "imageResolution": "2k"}}),
            ),
            (
                Chip::Video,
                json!({"skill": null, "meta": {"kind": "video", "videoAspect": "16:9",
                    "videoResolution": "2k", "videoLength": 5}}),
            ),
            (
                Chip::Audio,
                json!({"skill": "speech", "meta": {"kind": "audio", "audioDuration": 10,
                    "audioKind": "speech"}}),
            ),
        ];
        assert_eq!(want.each_ref().map(|(c, _)| *c), Chip::ALL);
        for (chip, want) in want {
            assert_eq!(made(chip), want, "{chip:?}");
        }
    }

    /// The bundled templates, as `GET /api/design-templates` files them.
    fn bundled() -> Vec<SkillSummary> {
        let wireframe = |id: &str| {
            let mut s = skill(id, "prototype", None, &[]);
            s.info.fidelity = Some(od_contracts::Fidelity::Wireframe);
            s
        };
        let mut globe = skill("webgl-data-globe", "prototype", None, &[]);
        globe.info.category = Some("webgl".into());
        vec![
            wireframe("wireframe-sketch"),
            wireframe("wireframe-greybox"),
            wireframe("wireframe-mobile-flow"),
            globe,
            skill("webgl-experience", "prototype", None, &[]),
            skill("docs-page", "prototype", None, &[]),
            skill("pm-spec", "prototype", None, &[]),
            skill("saas-landing", "prototype", None, &[]),
            skill("hyperframes", "video", None, &[]),
        ]
    }

    /// Document, Wireframe and WebGL were output types; a project of their
    /// templates is still one, never a plain Prototype (#665).
    #[test]
    fn a_typed_template_keeps_its_type() {
        let made = |chip: Chip, id: &str| {
            let req = HomeIntent {
                brief: "Tea shop".into(),
                chip,
                design_system_id: None,
                template_id: Some(id.into()),
                media: MediaOptions::defaults(chip),
                linked_dirs: Vec::new(),
            }
            .create_request(&bundled());
            assert_eq!(req.skill_id.as_deref(), Some(id));
            serde_json::to_value(req.metadata).unwrap()
        };
        let wireframe =
            json!({"kind": "prototype", "intent": "wireframe", "fidelity": "wireframe"});
        assert_eq!(made(Chip::Prototype, "wireframe-sketch"), wireframe);
        let document = json!({"kind": "other", "intent": "document"});
        assert_eq!(made(Chip::Prototype, "docs-page"), document);
        assert_eq!(made(Chip::Prototype, "pm-spec"), document);
        let webgl = json!({"kind": "prototype", "intent": "webgl-experience"});
        assert_eq!(made(Chip::Prototype, "webgl-experience"), webgl);
        assert_eq!(made(Chip::Prototype, "webgl-data-globe"), webgl);
        // A phone wireframe is both; a website clone stays a clone.
        assert_eq!(
            made(Chip::MobileApp, "wireframe-mobile-flow"),
            json!({"kind": "prototype", "intent": "wireframe", "fidelity": "wireframe",
                "platform": "mobile"})
        );
        for id in ["docs-page", "wireframe-sketch"] {
            assert_eq!(
                made(Chip::WebClone, id),
                json!({"kind": "prototype", "intent": "web-clone", "fidelity": "high-fidelity"})
            );
        }
        // Any other template is what the chip says.
        assert_eq!(
            made(Chip::Prototype, "saas-landing"),
            json!({"kind": "prototype"})
        );
        // HyperFrames runs as Motion: rendered here, exported as MP4.
        assert_eq!(
            made(Chip::Motion, "hyperframes"),
            json!({"kind": "video", "intent": "motion-design", "videoAspect": "16:9",
                "videoLength": 10, "videoModel": "hyperframes-html"})
        );
    }

    #[test]
    fn a_removed_type_leads_to_a_template_of_that_type() {
        let all = bundled();
        for (old, kind) in [
            ("wireframe", Some(TemplateType::Wireframe)),
            ("document", Some(TemplateType::Document)),
            ("webgl", Some(TemplateType::WebGl)),
            ("webgl-experience", Some(TemplateType::WebGl)),
            ("hyperframes", None),
        ] {
            let id = replacement_template(old).unwrap();
            let t = all.iter().find(|s| s.info.id == id).unwrap();
            assert_eq!(TemplateType::of(&t.info), kind, "{old}");
            let chip = chip_for_template(t);
            assert!(
                templates_for(chip, &all).iter().any(|l| l.info.id == id),
                "{old}: {chip:?} does not list {id}"
            );
        }
        assert_eq!(replacement_template("prototype"), None);
        assert_eq!(replacement_template(""), None);
    }

    #[test]
    fn home_cards_follow_the_type_with_the_chosen_ones_first() {
        let mut t = bundled();
        let pictured = |id: &str, mode: &str| {
            let mut s = skill(id, mode, None, &[]);
            s.has_example = true;
            s
        };
        let mut phone = pictured("gamified-app", "prototype");
        phone.info.platform = Some(Platform::Mobile);
        t.extend([
            pictured("aster", "prototype"),
            phone,
            pictured("zeta-deck", "deck"),
            skill("alpha-deck", "deck", None, &[]),
            pictured("motion-countdown", "video"),
            pictured("video-shortform", "video"),
            pictured("image-poster", "image"),
        ]);
        let ids = |chip, max| -> Vec<String> {
            home_cards(chip, &t, max)
                .into_iter()
                .map(|s| s.info.id)
                .collect()
        };
        assert_eq!(
            ids(Chip::Prototype, CARDS),
            [
                "saas-landing",
                "docs-page",
                "wireframe-greybox",
                "webgl-experience"
            ]
        );
        // Not chosen: a picture goes before none, a phone page elsewhere.
        assert_eq!(ids(Chip::Prototype, CARDS_NEW_USER)[4], "aster");
        assert_eq!(
            ids(Chip::MobileApp, CARDS),
            ["gamified-app", "wireframe-mobile-flow"]
        );
        assert_eq!(ids(Chip::Deck, CARDS), ["zeta-deck", "alpha-deck"]);
        assert_eq!(
            ids(Chip::Motion, CARDS),
            ["motion-countdown", "hyperframes"]
        );
        assert_eq!(ids(Chip::Video, CARDS), ["video-shortform"]);
        assert_eq!(ids(Chip::Image, CARDS), ["image-poster"]);
        assert!(ids(Chip::WebClone, CARDS).is_empty());
        // A card is of a type whose picker lists it, so its name shows.
        for chip in Chip::ALL {
            let listed = templates_for(chip, &t);
            for id in ids(chip, 99) {
                assert!(listed.iter().any(|l| l.info.id == id), "{chip:?}: {id}");
            }
        }
    }

    #[test]
    fn film_template_sets_its_own_ratio_and_length() {
        let film = |width, height, duration| {
            Some(FilmFormat {
                width,
                height,
                duration,
            })
        };
        // App feature tour: 1080×1920, 12 s; 12 s is offered for it.
        let tour = MediaOptions::for_film(Chip::Motion, film(1080, 1920, Some(12.0)));
        assert_eq!(tour.aspect.as_deref(), Some("9:16"));
        assert_eq!(tour.duration, Some(12));
        assert_eq!(tour.durations(Chip::Motion), [3, 5, 8, 10, 12, 15, 30]);
        let mut extra = Map::new();
        tour.write(Chip::Motion, &mut extra);
        assert_eq!(extra["videoAspect"], "9:16");
        assert_eq!(extra["videoLength"], 12);
        // Nearest ratio and whole seconds.
        let wide = MediaOptions::for_film(Chip::Motion, film(1920, 1080, Some(7.6)));
        assert_eq!(
            (wide.aspect.as_deref(), wide.duration),
            (Some("16:9"), Some(8))
        );
        assert_eq!(nearest_aspect(1080, 1080), Some("1:1"));
        assert_eq!(nearest_aspect(1000, 1300), Some("3:4"));
        assert_eq!(nearest_aspect(2560, 1080), Some("16:9"));
        assert_eq!(nearest_aspect(0, 1080), None);
        // Nothing declared: Motion's defaults.
        let defaults = MediaOptions::defaults(Chip::Motion);
        assert_eq!(MediaOptions::for_film(Chip::Motion, None), defaults);
        let timed = MediaOptions::for_film(Chip::Motion, film(1080, 1920, None));
        assert_eq!(
            (timed.aspect.as_deref(), timed.duration),
            (Some("9:16"), Some(10))
        );
        assert_eq!(
            MediaOptions::for_film(Chip::Motion, film(0, 0, Some(-1.0))),
            defaults
        );
        // A non-media chip takes nothing from a film.
        assert_eq!(
            MediaOptions::for_film(Chip::Prototype, film(1080, 1920, Some(12.0))),
            MediaOptions::default()
        );
        // Offered lengths do not change for other films.
        assert_eq!(defaults.durations(Chip::Motion), [3, 5, 8, 10, 15, 30]);
    }

    #[test]
    fn media_defaults_and_sound_effect_cap() {
        assert_eq!(
            MediaOptions::defaults(Chip::Prototype),
            MediaOptions::default()
        );
        let image = MediaOptions::defaults(Chip::Image);
        assert_eq!(image.aspect.as_deref(), Some("16:9"));
        assert_eq!(image.resolution.as_deref(), Some("2k"));
        assert_eq!(image.duration, None);
        assert_eq!(MediaOptions::defaults(Chip::Video).duration, Some(5));
        let mut audio = MediaOptions::defaults(Chip::Audio);
        audio.duration = Some(120);
        assert!(audio.durations(Chip::Audio).contains(&120));
        audio.set_audio_kind("sfx");
        assert_eq!(audio.duration, Some(30));
        assert_eq!(audio.durations(Chip::Audio), [5, 10, 15, 30]);
        let mut extra = Map::new();
        audio.write(Chip::Audio, &mut extra);
        let mut image = MediaOptions::defaults(Chip::Image);
        image.model = Some("gpt-image-2".into());
        image.notes = Some("  soft light ".into());
        let mut img = Map::new();
        image.write(Chip::Image, &mut img);
        assert_eq!(
            Value::Object(img),
            json!({ "imageAspect": "16:9", "imageResolution": "2k", "imageModel": "gpt-image-2", "imageStyle": "soft light" })
        );
        assert_eq!(
            Value::Object(extra),
            json!({ "audioDuration": 30, "audioKind": "sfx" })
        );
    }

    #[test]
    fn every_chip_has_a_unique_key_and_primary_chips_come_first() {
        let keys: std::collections::HashSet<_> = Chip::ALL.iter().map(|c| c.key()).collect();
        assert_eq!(keys.len(), Chip::ALL.len());
        assert_eq!(Chip::ALL[..Chip::PRIMARY.len()], Chip::PRIMARY);
    }

    #[test]
    fn a_template_opens_under_a_chip_that_lists_it() {
        let mut phone = skill("mobile-app", "prototype", None, &[]);
        phone.info.platform = Some(Platform::Mobile);
        let t = vec![
            skill("motion-countdown", "video", None, &[]),
            skill(CLIP_TEMPLATE, "video", None, &[]),
            skill("deck-a", "deck", None, &[]),
            skill("page-a", "prototype", None, &[]),
            skill("tracker", "template", None, &[]),
            skill("image-poster", "image", None, &[]),
            skill("audio-jingle", "audio", None, &[]),
            phone,
        ];
        let want = [
            Chip::Motion,
            Chip::Video,
            Chip::Deck,
            Chip::Prototype,
            Chip::Prototype,
            Chip::Image,
            Chip::Audio,
            Chip::MobileApp,
        ];
        for (s, want) in t.iter().zip(want) {
            let chip = chip_for_template(s);
            assert_eq!(chip, want, "{}", s.info.id);
            assert!(
                templates_for(chip, &t)
                    .iter()
                    .any(|l| l.info.id == s.info.id),
                "{}",
                s.info.id
            );
        }
    }

    #[test]
    fn a_brief_is_a_sample_only_of_the_template_picked() {
        let mut a = skill("a", "prototype", None, &[]);
        a.info.example_prompt = "A tea shop page".into();
        let list = vec![a, skill("b", "prototype", None, &[])];
        assert!(is_sample_of(Some("a"), "A tea shop page", &list));
        // The same text with no template picked, or another one: the user's.
        assert!(!is_sample_of(None, "A tea shop page", &list));
        assert!(!is_sample_of(Some("b"), "A tea shop page", &list));
        assert!(!is_sample_of(Some("gone"), "A tea shop page", &list));
        // Typed, or changed by the user: kept.
        assert!(!is_sample_of(Some("a"), "A tea shop page, in green", &list));
        // `b` has no sample text: an empty box is no sample.
        assert!(!is_sample_of(Some("b"), "", &list));
    }

    #[test]
    fn templates_filtered_and_sorted() {
        let t = vec![
            skill("z", "deck", None, &[]),
            skill("y", "prototype", None, &[]),
            skill("x", "deck", Some(1.0), &[]),
        ];
        let ids: Vec<_> = templates_for(Chip::Deck, &t)
            .into_iter()
            .map(|s| s.info.id)
            .collect();
        assert_eq!(ids, vec!["x", "z"]);
    }

    #[test]
    fn templates_sort_by_the_name_shown() {
        let named = |id: &str, en: &str| {
            let mut s = skill(id, "deck", None, &[]);
            s.info.display_name = Some([("en".to_owned(), en.to_owned())].into());
            s
        };
        let t = vec![
            named("a-replit-deck", "Themed decision deck"),
            named("z-pitch", "Demo day pitch"),
            skill("m-plain", "deck", None, &[]),
        ];
        let names: Vec<_> = templates_for(Chip::Deck, &t)
            .iter()
            .map(template_name)
            .collect();
        assert_eq!(names, ["Demo day pitch", "M plain", "Themed decision deck"]);
    }
}
