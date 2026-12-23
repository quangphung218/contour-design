//! Finding a template on Home without a model call: the name a card
//! shows, the purpose groups above the grid, the search box, and the three
//! templates the brief being typed suggests. Everything compares words:
//! lower case, without diacritics, singular ([`crate::mention::words_of`]).

use crate::i18n::T;
use crate::intent::{in_locale, template_name};
use crate::mention::{translated, words_of};
use od_contracts::text_fold::fold;
use od_contracts::{SkillSummary, TemplateType};

/// What a template is for; the chips above Home's grid.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Purpose {
    Pitch,
    Report,
    Training,
    Sales,
    Event,
    Story,
}

impl Purpose {
    pub const ALL: [Self; 6] = [
        Self::Pitch,
        Self::Report,
        Self::Training,
        Self::Sales,
        Self::Event,
        Self::Story,
    ];

    #[must_use]
    pub fn label_key(self) -> T {
        match self {
            Self::Pitch => T::PurposePitch,
            Self::Report => T::PurposeReport,
            Self::Training => T::PurposeTraining,
            Self::Sales => T::PurposeSales,
            Self::Event => T::PurposeEvent,
            Self::Story => T::PurposeStory,
        }
    }

    /// Stable id for tests and `data-purpose`.
    #[must_use]
    pub fn key(self) -> &'static str {
        match self {
            Self::Pitch => "pitch",
            Self::Report => "report",
            Self::Training => "training",
            Self::Sales => "sales",
            Self::Event => "event",
            Self::Story => "story",
        }
    }

    /// Phrases (in English) that file a template under this purpose, from
    /// its tags, category, Industry, id and English names; a brief that
    /// holds one asks for it.
    fn phrases(self) -> &'static [&'static str] {
        match self {
            Self::Pitch => &[
                "pitch",
                "fundraising",
                "investor",
                "business case",
                "proposal",
                "demo day",
                "series a",
                "seed round",
            ],
            Self::Report => &[
                "report",
                "review",
                "readout",
                "kpi",
                "analytics",
                "metric",
                "pre read",
                "consulting",
                "incident",
                "postmortem",
                "retro",
                "briefing",
                "memo",
                "standup",
                "quarterly",
            ],
            Self::Training => &[
                "training",
                "onboarding",
                "lecture",
                "coursework",
                "course",
                "workshop",
                "literacy",
                "capstone",
                "thesis",
                "lesson",
                "enablement",
                "class",
            ],
            Self::Sales => &[
                "sales",
                "marketing",
                "launch",
                "campaign",
                "gtm",
                "renewal",
                "menu",
                "announcement",
                "customer",
            ],
            Self::Event => &[
                "event",
                "exhibition",
                "conference",
                "talk",
                "festival",
                "season",
                "demo",
                "biennale",
                "keynote",
                "lecture",
                "meetup",
            ],
            Self::Story => &[
                "story",
                "portfolio",
                "photo",
                "essay",
                "manifesto",
                "life",
                "career",
                "hobby",
                "zine",
                "design craft",
                "identity",
                "promotion",
                "wedding",
                "travel",
            ],
        }
    }
}

/// Folded Vietnamese phrases a brief may use, put in English to meet the
/// templates' English metadata. Kept apart from the skill suggestions'
/// table (`mention::VI_EN`) so neither changes what the other suggests.
const VI_EN: &[(&str, &str)] = &[
    ("an toan", "safety"),
    ("bai giang", "lecture"),
    ("bai noi", "talk"),
    ("ban hang", "sales"),
    ("bang anh", "photo"),
    ("bao cao", "report"),
    ("bao ve", "defense"),
    ("ca phe", "cafe coffee"),
    ("chien dich", "campaign"),
    ("chien luoc", "strategy"),
    ("chinh sach", "policy"),
    ("dam cuoi", "wedding"),
    ("dao tao", "training"),
    ("do an", "capstone project"),
    ("doanh thu", "revenue"),
    ("du lich", "travel"),
    ("giao thong", "transit"),
    ("goi von", "pitch fundraising"),
    ("hang quy", "quarterly"),
    ("hang tuan", "weekly"),
    ("hoi nghi", "conference"),
    ("hoi nhap", "onboarding"),
    ("hoi thao", "workshop conference"),
    ("huan luyen", "training"),
    ("ke chuyen", "story"),
    ("khach hang", "customer"),
    ("ky niem", "anniversary"),
    ("luan van", "thesis"),
    ("mon moi", "menu launch"),
    ("nha dau tu", "investor"),
    ("nha hang", "restaurant"),
    ("nhan vien moi", "onboarding"),
    ("nghien cuu", "research"),
    ("ra mat", "launch"),
    ("san pham", "product"),
    ("su co", "incident"),
    ("su kien", "event"),
    ("tai chinh", "finance"),
    ("tai tro", "grant"),
    ("tang truong", "growth"),
    ("thuc don", "menu"),
    ("thuong hieu", "brand"),
    ("tiep thi", "marketing"),
    ("trien lam", "exhibition"),
    ("tuyen dung", "hiring"),
];

/// Words in a brief that say nothing of what the template is for.
const FILLER: &[&str] = &[
    "about",
    "and",
    "build",
    "can",
    "cho",
    "create",
    "cua",
    "deck",
    "design",
    "for",
    "from",
    "help",
    "into",
    "lam",
    "like",
    "make",
    "mot",
    "new",
    "nhung",
    "our",
    "page",
    "presentation",
    "slide",
    "tao",
    "that",
    "the",
    "this",
    "voi",
    "want",
    "with",
    "write",
    "you",
    "your",
];

/// The name on a template's card and in the picker: its short name in the
/// UI language (else English), else its display name.
#[must_use]
pub fn card_name(s: &SkillSummary) -> String {
    in_locale(s.info.short_name.as_ref())
        .filter(|n| !n.trim().is_empty())
        .cloned()
        .unwrap_or_else(|| template_name(s))
}

/// The name of a template's own type (Wireframe, Document, WebGL), which
/// Home offered as an output type before #665.
#[must_use]
pub fn type_label(s: &SkillSummary) -> Option<T> {
    TemplateType::of(&s.info).map(|k| match k {
        TemplateType::Wireframe => T::ChipWireframe,
        TemplateType::Document => T::ChipDocument,
        TemplateType::WebGl => T::ChipWebGl,
    })
}

/// A template's row in the command palette: its type, unless the name says
/// it already, then the name on its card.
#[must_use]
pub fn palette_label(s: &SkillSummary) -> String {
    let name = card_name(s);
    match type_label(s).map(crate::i18n::t) {
        Some(kind) if !fold(&name).contains(&fold(kind)) => format!("{kind} · {name}"),
        _ => name,
    }
}

/// What the command palette finds a template by: its row, its type and
/// its id ("hyperframes" is the id of "HTML video composition").
#[must_use]
pub fn palette_words(s: &SkillSummary) -> String {
    let kind = type_label(s).map(crate::i18n::t).unwrap_or_default();
    format!("{} {kind} {}", card_name(s), s.info.id)
}

/// The long display name a short name stands in for, shown under it.
/// `None` when the card already shows the display name.
#[must_use]
pub fn role_name(s: &SkillSummary) -> Option<String> {
    let card = card_name(s);
    let full = template_name(s);
    (card != full).then_some(full)
}

/// The English text that files a template: tags, category, Industry, id
/// and English names (not the description: long and loose).
fn filing_words(s: &SkillSummary) -> Vec<String> {
    let i = &s.info;
    let mut text = i.tags.join(" ");
    for part in [
        i.category.as_deref().unwrap_or_default(),
        i.scenario.as_str(),
        i.id.as_str(),
        en(i.display_name.as_ref()).unwrap_or(&i.name),
        en(i.short_name.as_ref()).unwrap_or_default(),
    ] {
        text.push(' ');
        text.push_str(part);
    }
    words_of(&text)
}

fn en(map: Option<&std::collections::BTreeMap<String, String>>) -> Option<&str> {
    map.and_then(|m| m.get("en")).map(String::as_str)
}

fn holds(words: &[String], phrase: &[String]) -> bool {
    !phrase.is_empty() && words.windows(phrase.len()).any(|w| w == phrase)
}

fn purposes_in(words: &[String]) -> Vec<Purpose> {
    Purpose::ALL
        .into_iter()
        .filter(|p| p.phrases().iter().any(|ph| holds(words, &words_of(ph))))
        .collect()
}

/// The purposes a template is filed under (none, one or several).
#[must_use]
pub fn purposes_of(s: &SkillSummary) -> Vec<Purpose> {
    purposes_in(&filing_words(s))
}

/// Every word of `query` is in the template's names, description, tags,
/// category, Industry, its type ([`type_label`]) or the labels of the
/// purposes it is filed under, in the UI's language ("báo cáo" finds the report templates, #448), any
/// order, as a word start. An empty query matches everything.
#[must_use]
pub fn matches_query(s: &SkillSummary, query: &str) -> bool {
    matches_query_with(s, query, &[])
}

/// [`matches_query`], also over `labels` the page shows for the template
/// (the type chip of the Templates page).
#[must_use]
pub fn matches_query_with(s: &SkillSummary, query: &str, labels: &[&str]) -> bool {
    let wanted = words_of(query);
    if wanted.is_empty() {
        return true;
    }
    let i = &s.info;
    let mut text = filing_words(s).join(" ");
    for p in purposes_of(s) {
        text.push(' ');
        text.push_str(crate::i18n::t(p.label_key()));
    }
    if let Some(kind) = type_label(s) {
        text.push(' ');
        text.push_str(crate::i18n::t(kind));
    }
    for label in labels {
        text.push(' ');
        text.push_str(label);
    }
    for part in [
        card_name(s),
        template_name(s),
        in_locale(i.description_i18n.as_ref())
            .cloned()
            .unwrap_or_else(|| i.description.clone()),
    ] {
        text.push(' ');
        text.push_str(&part);
    }
    let words = words_of(&text);
    wanted
        .iter()
        .all(|w| words.iter().any(|x| x.starts_with(w.as_str())))
}

/// At most this many suggestions.
pub const SUGGEST_MAX: usize = 3;
/// A template needs this score to be suggested: one word of the brief in
/// its tags or names, or its purpose asked for.
const SUGGEST_MIN: u32 = 2;

/// Up to [`SUGGEST_MAX`] templates of `list` that the brief's words fit,
/// best first, ties in `list` order. A word of the brief scores 2 in a
/// template's tags, category, Industry or names and 1 in its description;
/// a purpose the brief names ([`Purpose`]) adds 2 to the templates filed
/// under it. Vietnamese phrases count in English too ([`VI_EN`]).
#[must_use]
pub fn suggest(brief: &str, list: &[SkillSummary]) -> Vec<SkillSummary> {
    let typed = words_of(brief);
    let mut words = translated(typed.clone(), VI_EN);
    words.extend(typed);
    let asked = purposes_in(&words);
    words.retain(|w| w.chars().count() >= 3 && !FILLER.contains(&w.as_str()));
    words.sort();
    words.dedup();
    if words.is_empty() {
        return Vec::new();
    }
    let mut scored: Vec<(u32, usize, &SkillSummary)> = list
        .iter()
        .enumerate()
        .filter_map(|(at, s)| {
            let filing = filing_words(s);
            let about =
                words_of(en(s.info.description_i18n.as_ref()).unwrap_or(&s.info.description));
            let mut score: u32 = words
                .iter()
                .map(|w| {
                    if filing.contains(w) {
                        2
                    } else if about.contains(w) {
                        1
                    } else {
                        0
                    }
                })
                .sum();
            let filed = purposes_in(&filing);
            score +=
                2 * u32::try_from(asked.iter().filter(|p| filed.contains(p)).count()).unwrap_or(0);
            (score >= SUGGEST_MIN).then_some((score, at, s))
        })
        .collect();
    scored.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
    scored
        .into_iter()
        .take(SUGGEST_MAX)
        .map(|(_, _, s)| s.clone())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tpl(id: &str, en_name: &str, short: Option<&str>, tags: &[&str]) -> SkillSummary {
        let mut v = serde_json::json!({
            "id": id, "name": id, "description": format!("About {id}."), "triggers": [],
            "mode": "deck", "surface": "web", "source": "built-in", "craftRequires": [],
            "platform": null, "scenario": "", "category": null, "previewType": "html",
            "designSystemRequired": false, "defaultFor": [], "upstream": null, "featured": null,
            "fidelity": null, "speakerNotes": null, "animations": null, "examplePrompt": "",
            "aggregatesExamples": false, "critiquePolicy": null, "hasBody": true,
            "displayName": {"en": en_name}, "tags": tags,
        });
        if let Some(s) = short {
            v["shortName"] = serde_json::json!({"en": s, "vi": format!("{s} (vi)")});
        }
        serde_json::from_value(v).unwrap()
    }

    /// Wireframe, Document and WebGL are found by the name they had as an
    /// output type, in the UI's language, on the Templates page and in the
    /// palette (#665).
    #[test]
    fn a_removed_type_finds_its_templates_by_name() {
        use crate::i18n::{Locale, set_locale};
        let page = |id: &str, name: &str| {
            let mut s = tpl(id, name, None, &[]);
            s.info.mode = od_contracts::SkillMode::Prototype;
            s.info.description = String::new();
            s
        };
        let docs = page("docs-page", "Documentation page");
        let spec = page("pm-spec", "Product spec (PRD)");
        let mut globe = page("webgl-data-globe", "Data globe with routes");
        globe.info.category = Some("webgl".into());
        let mut wire = page("wireframe-sketch", "Hand-drawn wireframe");
        wire.info.fidelity = Some(od_contracts::Fidelity::Wireframe);
        let mut film = page("hyperframes", "HTML video composition");
        film.info.mode = od_contracts::SkillMode::Video;
        let found = |s: &SkillSummary, q: &str| {
            assert!(matches_query(s, q), "Templates: {q} misses {}", s.info.id);
            assert!(
                crate::fuzzy::contains_words(q, &palette_words(s)),
                "palette: {q} misses {}",
                s.info.id
            );
        };
        set_locale(Locale::En);
        found(&docs, "document");
        found(&spec, "document");
        found(&globe, "webgl");
        found(&wire, "Wireframe");
        found(&film, "HyperFrames");
        assert_eq!(palette_label(&globe), "WebGL · Data globe with routes");
        assert_eq!(palette_label(&wire), "Hand-drawn wireframe");
        assert_eq!(palette_label(&docs), "Documentation page");
        assert_eq!(palette_label(&film), "HTML video composition");
        set_locale(Locale::Vi);
        found(&docs, "tài liệu");
        found(&spec, "tai lieu");
        assert_eq!(palette_label(&docs), "Tài liệu · Documentation page");
        set_locale(Locale::En);
        assert!(!matches_query(&globe, "wireframe"));
    }

    #[test]
    fn a_short_name_goes_on_the_card_and_the_long_one_under_it() {
        let s = tpl(
            "coral",
            "Plan a Community-Growth Campaign like a Head of Growth",
            Some("Coral · Growth campaign"),
            &[],
        );
        assert_eq!(card_name(&s), "Coral · Growth campaign");
        assert_eq!(
            role_name(&s).as_deref(),
            Some("Plan a Community-Growth Campaign like a Head of Growth")
        );
        let plain = tpl("menu", "Seasonal menu launch deck", None, &[]);
        assert_eq!(card_name(&plain), "Seasonal menu launch deck");
        assert_eq!(role_name(&plain), None);
    }

    #[test]
    fn purposes_come_from_tags_and_names() {
        let pitch = tpl("a", "Write a Demo Day Pitch", None, &["fundraising-pitch"]);
        assert!(purposes_of(&pitch).contains(&Purpose::Pitch));
        let training = tpl("b", "Onboard new hires", None, &["professional-training"]);
        assert_eq!(purposes_of(&training), [Purpose::Training]);
        let none = tpl("c", "Brutalist deck", None, &[]);
        assert!(purposes_of(&none).is_empty());
    }

    #[test]
    fn a_query_needs_every_word_in_any_order_and_diacritics_aside() {
        let s = tpl(
            "menu",
            "Seasonal menu launch deck",
            Some("Menu cards · Launch"),
            &["food-and-drink"],
        );
        assert!(matches_query(&s, ""));
        assert!(matches_query(&s, "launch MENU"));
        assert!(matches_query(&s, "seas"));
        assert!(matches_query(&s, "food"));
        assert!(!matches_query(&s, "menu pitch"));
    }

    #[test]
    fn a_query_finds_the_purpose_label_in_the_ui_language() {
        let report = tpl("weekly", "Weekly KPI report", None, &["report"]);
        let other = tpl("menu", "Seasonal menu launch deck", None, &[]);
        assert!(purposes_of(&report).contains(&Purpose::Report));
        crate::i18n::set_locale(crate::i18n::Locale::Vi);
        let vi = (
            matches_query(&report, "báo cáo"),
            matches_query(&report, "bao cao"),
            matches_query(&other, "báo cáo"),
            matches_query_with(&other, "trinh chieu", &["Trình chiếu"]),
        );
        crate::i18n::set_locale(crate::i18n::Locale::En);
        assert_eq!(vi, (true, true, false, true));
        assert!(matches_query(&report, "report"));
    }

    #[test]
    fn the_brief_suggests_at_most_three_best_first_in_english_and_vietnamese() {
        let list = vec![
            tpl("brutal", "Brutalist deck", None, &[]),
            tpl(
                "menu",
                "Seasonal menu launch deck",
                None,
                &["food-and-drink"],
            ),
            tpl(
                "demo",
                "Write a Demo Day Pitch",
                None,
                &["fundraising-pitch"],
            ),
            tpl("book", "Investor Pitch Book", None, &["fundraising-pitch"]),
            tpl(
                "bold",
                "Series A Growth Story",
                None,
                &["series-a-pitch-deck"],
            ),
            tpl("week", "Weekly growth review", None, &["kpi"]),
        ];
        let ids = |brief: &str| -> Vec<String> {
            suggest(brief, &list)
                .into_iter()
                .map(|s| s.info.id)
                .collect()
        };
        assert_eq!(
            ids("An investor pitch for our seed round"),
            ["book", "demo", "bold"]
        );
        assert_eq!(ids("Deck gọi vốn cho nhà đầu tư"), ["book", "demo", "bold"]);
        assert_eq!(ids("Launch our new seasonal menu"), ["menu"]);
        assert_eq!(ids("Báo cáo KPI hàng tuần"), ["week"]);
        assert!(
            ids("make a deck").is_empty(),
            "filler words suggest nothing"
        );
        assert!(ids("").is_empty());
    }
}
