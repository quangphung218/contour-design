//! The Edit strip's pure parts (#696): what kind of element is picked, the
//! four controls it gets, and how a size typed or stepped is written.

use crate::i18n::T;
use crate::preview_bridge::{Facts, Override};
use std::collections::BTreeSet;

/// What the strip calls the picked element. Each has its controls.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ElementKind {
    Heading,
    Paragraph,
    Text,
    ListItem,
    Link,
    Button,
    Picture,
    Icon,
    Video,
    List,
    Cell,
    Row,
    Table,
    Card,
    Section,
    Slide,
    Navigation,
    PageHeader,
    PageFooter,
    Box,
    /// All others: a field, a canvas, an element of the page's own.
    Element,
}

/// One control of the strip.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Control {
    TextColor,
    Background,
    TextSize,
    Font,
    Align,
    /// Where a link goes.
    Opens,
    Corners,
    Picture,
    Width,
    /// The text of a picture.
    Description,
    InnerSpace,
    SpaceAbove,
    SpaceBelow,
    IconColor,
    IconSize,
}

impl Control {
    /// Its name.
    #[must_use]
    pub fn label(self) -> T {
        match self {
            Self::TextColor => T::PropColor,
            Self::Background => T::PropBackground,
            Self::TextSize => T::PropFontSize,
            Self::Font => T::PropFont,
            Self::Align => T::PropAlign,
            Self::Opens => T::EditOpens,
            Self::Corners => T::PropRadius,
            Self::Picture => T::EditPictures,
            Self::Width => T::PropWidth,
            Self::Description => T::EditDescription,
            Self::InnerSpace => T::PropPadding,
            Self::SpaceAbove => T::EditSpaceAbove,
            Self::SpaceBelow => T::EditSpaceBelow,
            Self::IconColor => T::EditColour,
            Self::IconSize => T::EditSize,
        }
    }

    /// The style property it sets; an attribute's control has none.
    #[must_use]
    pub fn prop(self) -> Option<&'static str> {
        Some(match self {
            Self::TextColor | Self::IconColor => "color",
            Self::Background => "background-color",
            Self::TextSize => "font-size",
            Self::Font => "font-family",
            Self::Align => "text-align",
            Self::Corners => "border-radius",
            Self::Width | Self::IconSize => "width",
            Self::InnerSpace => "padding",
            Self::SpaceAbove => "padding-top",
            Self::SpaceBelow => "padding-bottom",
            Self::Opens | Self::Picture | Self::Description => return None,
        })
    }
}

impl ElementKind {
    /// From the element's tag and what the bridge says of it.
    #[must_use]
    pub fn of(tag: &str, text_only: bool, facts: &Facts) -> Self {
        let text = text_only || facts.own_text;
        let role = |name: &str| facts.role.as_deref() == Some(name);
        if facts.slide {
            return Self::Slide;
        }
        match tag {
            "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => Self::Heading,
            "p" => Self::Paragraph,
            "li" => Self::ListItem,
            "button" => Self::Button,
            "a" if facts.own_box || role("button") => Self::Button,
            "a" => Self::Link,
            "img" | "picture" => Self::Picture,
            "svg" => Self::Icon,
            "video" => Self::Video,
            "ul" | "ol" | "dl" | "menu" => Self::List,
            "td" | "th" => Self::Cell,
            "tr" => Self::Row,
            "table" | "thead" | "tbody" | "tfoot" => Self::Table,
            "section" => Self::Section,
            "nav" => Self::Navigation,
            "header" => Self::PageHeader,
            "footer" => Self::PageFooter,
            "input" | "select" | "textarea" | "canvas" | "iframe" | "audio" | "object"
            | "embed" | "progress" | "meter" | "hr" => Self::Element,
            _ if tag.contains('-') => Self::Element,
            _ if role("button") => Self::Button,
            _ if text => Self::Text,
            "div" | "article" if facts.card => Self::Card,
            _ => Self::Box,
        }
    }

    /// Its name.
    #[must_use]
    pub fn label(self) -> T {
        match self {
            Self::Heading => T::ElHeading,
            Self::Paragraph => T::ElParagraph,
            Self::Text => T::ElText,
            Self::ListItem => T::ElListItem,
            Self::Link => T::ElLink,
            Self::Button => T::ElButton,
            Self::Picture => T::ElPicture,
            Self::Icon => T::ElIcon,
            Self::Video => T::ElVideo,
            Self::List => T::ElList,
            Self::Cell => T::ElCell,
            Self::Row => T::ElRow,
            Self::Table => T::ElTable,
            Self::Card => T::ElCard,
            Self::Section => T::ElSection,
            Self::Slide => T::ElSlide,
            Self::Navigation => T::ElNavigation,
            Self::PageHeader => T::ElPageHeader,
            Self::PageFooter => T::ElPageFooter,
            Self::Box => T::ElBox,
            Self::Element => T::ElElement,
        }
    }

    /// The controls it gets, in order. `paints`: the icon has a part in the
    /// text colour. `opens`: it is an `<a>`, so it has an address.
    #[must_use]
    pub fn controls(self, paints: bool, opens: bool) -> &'static [Control] {
        use Control as C;
        match self {
            Self::Heading | Self::Paragraph | Self::Text | Self::ListItem => {
                &[C::TextColor, C::TextSize, C::Font, C::Align]
            }
            Self::Link => &[C::TextColor, C::TextSize, C::Font, C::Opens],
            Self::Button if opens => &[C::Background, C::TextColor, C::Corners, C::Opens],
            // It has no address: its page's script says what it does.
            Self::Button => &[C::Background, C::TextColor, C::Corners, C::InnerSpace],
            Self::Picture => &[C::Picture, C::Corners, C::Width, C::Description],
            Self::Box | Self::Card | Self::List | Self::Table | Self::Row => {
                &[C::Background, C::InnerSpace, C::Corners, C::Align]
            }
            Self::Section
            | Self::Slide
            | Self::Navigation
            | Self::PageHeader
            | Self::PageFooter => &[C::Background, C::SpaceAbove, C::SpaceBelow, C::Align],
            Self::Cell => &[C::Background, C::TextColor, C::InnerSpace, C::Align],
            Self::Icon if paints => &[C::IconColor, C::IconSize],
            Self::Icon => &[C::IconSize],
            Self::Video => &[C::Width, C::Corners],
            Self::Element => &[C::Background, C::TextColor, C::InnerSpace, C::Corners],
        }
    }
}

/// The value of four sides or corners as computed: one length when they are
/// all the same, `None` when they are not.
#[must_use]
pub fn even(value: &str) -> Option<&str> {
    let mut parts = value.split_whitespace();
    let first = parts.next()?;
    parts.all(|p| p == first).then_some(first)
}

/// A size as typed: a number alone is in pixels.
#[must_use]
pub fn sized(typed: &str) -> String {
    let typed = typed.trim();
    if typed.parse::<f64>().is_ok_and(|n| n != 0.0) {
        format!("{typed}px")
    } else {
        typed.to_owned()
    }
}

/// `value` with its number changed by `by`, not to below 0; `None` when it
/// does not start with a number. Several (`Mixed`) step from the first.
#[must_use]
pub fn stepped(value: &str, by: f64) -> Option<String> {
    let one = value.split_whitespace().next()?;
    let end = one
        .find(|c: char| !(c.is_ascii_digit() || matches!(c, '.' | '-')))
        .unwrap_or(one.len());
    let n: f64 = one[..end].parse().ok()?;
    let low = if n < 0.0 { f64::NEG_INFINITY } else { 0.0 };
    let next = ((n + by).max(low) * 100.0).round() / 100.0;
    let unit = if end == one.len() { "px" } else { &one[end..] };
    Some(format!("{next}{unit}"))
}

/// The side of the text: `text-align` as computed.
#[must_use]
pub fn side(align: &str, rtl: bool) -> &str {
    match (align, rtl) {
        ("start", false) | ("end", true) | ("-webkit-auto", false) => "left",
        ("end", false) | ("start", true) | ("-webkit-auto", true) => "right",
        ("-webkit-left", _) => "left",
        ("-webkit-center", _) => "center",
        ("-webkit-right", _) => "right",
        (other, _) => other,
    }
}

/// A value the page computed (`56.0781px`), with two decimals at most in each
/// of its numbers. One that is not all numbers and `px` stays as it is.
#[must_use]
pub fn rounded(value: &str) -> String {
    let short = |part: &str| {
        let (n, unit) = part.strip_suffix("px").map_or((part, ""), |n| (n, "px"));
        let n: f64 = n.parse().ok().filter(|n: &f64| n.is_finite())?;
        // Not `-0`.
        let n = (n * 100.0).round() / 100.0 + 0.0;
        Some(format!("{n}{unit}"))
    };
    let parts: Option<Vec<String>> = value.split_whitespace().map(short).collect();
    parts.map_or_else(|| value.to_owned(), |p| p.join(" "))
}

/// `value` without the `!important` of "Change it".
#[must_use]
pub fn plain_value(value: &str) -> &str {
    let v = value.trim_end();
    let cut = v.len().checked_sub("important".len());
    cut.and_then(|at| {
        let (head, tail) = (v.get(..at)?, v.get(at..)?);
        let head = head.trim_end();
        tail.eq_ignore_ascii_case("important")
            .then(|| head.strip_suffix('!'))?
    })
    .map_or(value, str::trim_end)
}

/// The sides that the property `prop` sets with one value.
#[must_use]
pub fn sides(prop: &str) -> &'static [&'static str] {
    match prop {
        "padding" => &[
            "padding-top",
            "padding-right",
            "padding-bottom",
            "padding-left",
        ],
        "margin" => &["margin-top", "margin-right", "margin-bottom", "margin-left"],
        "border-radius" => &[
            "border-top-left-radius",
            "border-top-right-radius",
            "border-bottom-right-radius",
            "border-bottom-left-radius",
        ],
        _ => &[],
    }
}

/// The background's colour, and its gradient or picture: a colour picked
/// takes the place of both, so the two are one change.
pub const BACKGROUND: [&str; 2] = ["background-color", "background-image"];

/// A page that keeps one part of a background tried shows nothing of it: it
/// follows neither part.
pub fn pair_backgrounds(tried: &mut [Override]) {
    let part = |o: &Override| BACKGROUND.contains(&o.prop.as_str());
    let kept: Vec<_> = tried
        .iter()
        .filter(|o| o.unfollowed && part(o))
        .map(|o| o.el.clone())
        .collect();
    for o in tried.iter_mut().filter(|o| part(o)) {
        o.unfollowed |= kept.contains(&o.el);
    }
}

/// How many changes the styles tried are. One that the page does not follow
/// is none; the two sides of an icon's Size are one, and so are the two parts
/// of a background. One press that went to several cards is one too.
#[must_use]
pub fn style_changes(tried: &[Override]) -> usize {
    let with = |o: &Override, prop: &str| {
        let mut others = tried.iter().filter(|w| w.prop == prop && w.el == o.el);
        others.next().cloned()
    };
    let counts = |o: &&Override| {
        let same_size = o.tag == "svg"
            && o.prop == "height"
            && with(o, "width").is_some_and(|w| w.value == o.value);
        let same_background = o.prop == BACKGROUND[1] && with(o, BACKGROUND[0]).is_some();
        !o.unfollowed && !same_size && !same_background
    };
    let mut presses = BTreeSet::new();
    tried
        .iter()
        .filter(counts)
        .filter(|o| o.together == 0 || presses.insert((o.together, &o.prop)))
        .count()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::element_name::ElementName;

    fn kind(tag: &str, text_only: bool, facts: &Facts) -> ElementKind {
        ElementKind::of(tag, text_only, facts)
    }

    /// The table "Controls for each kind" of #696, line by line.
    #[test]
    fn each_kind_gets_the_controls_of_the_design() {
        use Control as C;
        let none = Facts::default();
        let boxed = Facts {
            own_box: true,
            ..Facts::default()
        };
        let text = [C::TextColor, C::TextSize, C::Font, C::Align];
        let area = [C::Background, C::InnerSpace, C::Corners, C::Align];
        let band = [C::Background, C::SpaceAbove, C::SpaceBelow, C::Align];
        let rows: &[(&[&str], &Facts, &[Control])] = &[
            (&["h1", "h6", "p", "li", "span", "blockquote"], &none, &text),
            (
                &["a"],
                &none,
                &[C::TextColor, C::TextSize, C::Font, C::Opens],
            ),
            (
                &["a"],
                &boxed,
                &[C::Background, C::TextColor, C::Corners, C::Opens],
            ),
            (
                &["img"],
                &none,
                &[C::Picture, C::Corners, C::Width, C::Description],
            ),
            (&["ul", "ol", "table", "tr"], &none, &area),
            (&["section", "nav", "header", "footer"], &none, &band),
            (
                &["td", "th"],
                &none,
                &[C::Background, C::TextColor, C::InnerSpace, C::Align],
            ),
            (&["video"], &none, &[C::Width, C::Corners]),
            (
                &["input", "canvas", "my-chart"],
                &none,
                &[C::Background, C::TextColor, C::InnerSpace, C::Corners],
            ),
        ];
        for (tags, facts, want) in rows {
            for tag in *tags {
                let kind = kind(tag, true, facts);
                assert_eq!(kind.controls(false, *tag == "a"), *want, "{tag}: {kind:?}");
            }
        }
        for tag in ["div", "article", "main"] {
            assert_eq!(kind(tag, false, &none), ElementKind::Box);
            assert_eq!(kind(tag, false, &none).controls(false, false), area);
        }
        assert_eq!(ElementKind::Icon.controls(false, false), [C::IconSize]);
        assert_eq!(
            ElementKind::Icon.controls(true, false),
            [C::IconColor, C::IconSize]
        );
        // A `<button>` has no address to change.
        let button = kind("button", true, &none).controls(false, false);
        assert!(!button.contains(&C::Opens) && button.len() == 4);
    }

    #[test]
    fn the_page_tells_a_card_a_slide_and_a_text_apart() {
        let card = Facts {
            card: true,
            ..Facts::default()
        };
        assert_eq!(kind("div", false, &card), ElementKind::Card);
        assert_eq!(kind("div", true, &card), ElementKind::Text);
        assert_eq!(kind("section", false, &card), ElementKind::Section);
        let slide = Facts {
            slide: true,
            ..Facts::default()
        };
        assert_eq!(kind("section", false, &slide), ElementKind::Slide);
        assert_eq!(kind("div", false, &slide), ElementKind::Slide);
        let mixed = Facts {
            own_text: true,
            ..Facts::default()
        };
        assert_eq!(kind("div", false, &mixed), ElementKind::Text);
        let role = Facts {
            role: Some("button".into()),
            ..Facts::default()
        };
        for tag in ["a", "div", "span"] {
            assert_eq!(kind(tag, true, &role), ElementKind::Button, "{tag}");
        }
    }

    #[test]
    fn sizes_are_typed_and_stepped_in_pixels() {
        assert_eq!(sized(" 40 "), "40px");
        for same in ["0", "2em", "50%", "auto", "10px 4px", "calc(1px + 2px)"] {
            assert_eq!(sized(same), same);
        }
        assert_eq!(stepped("62px", 1.0).as_deref(), Some("63px"));
        assert_eq!(stepped("1.5em", 0.1).as_deref(), Some("1.6em"));
        assert_eq!(stepped("0px", -1.0).as_deref(), Some("0px"));
        assert_eq!(stepped("12px 20px", 1.0).as_deref(), Some("13px"));
        assert_eq!(stepped("0", 1.0).as_deref(), Some("1px"));
        assert_eq!(stepped("auto", 1.0), None);
        assert_eq!(stepped("", 1.0), None);
        assert_eq!(even("12px 12px"), Some("12px"));
        assert_eq!(even("28px 10px 72px"), None);
    }

    #[test]
    fn the_side_of_a_text_follows_its_direction() {
        assert_eq!(side("start", false), "left");
        assert_eq!(side("start", true), "right");
        assert_eq!(side("end", true), "left");
        assert_eq!(side("center", true), "center");
        assert_eq!(side("justify", false), "justify");
    }

    #[test]
    fn a_value_is_shown_without_its_priority() {
        assert_eq!(plain_value("red !important"), "red");
        assert_eq!(plain_value("red ! IMPORTANT "), "red");
        assert_eq!(plain_value("red"), "red");
        assert_eq!(plain_value("important"), "important");
        assert_eq!(plain_value("Được rồi nhé bạn"), "Được rồi nhé bạn");
    }

    #[test]
    fn a_computed_value_shows_two_decimals_at_most() {
        for (value, shown) in [
            ("56.0781px", "56.08px"),
            ("12px", "12px"),
            ("0.333333", "0.33"),
            ("-0.001px", "0px"),
            ("28.125px 40px 9.5px 40.999px", "28.13px 40px 9.5px 41px"),
            ("", ""),
            ("normal", "normal"),
            ("inf", "inf"),
            ("calc(100% - 3.14159px)", "calc(100% - 3.14159px)"),
            ("rgba(1, 2, 3, 0.123456)", "rgba(1, 2, 3, 0.123456)"),
        ] {
            assert_eq!(rounded(value), shown, "{value}");
        }
    }

    /// One press on "All 3" is one change; one of the three that goes its own
    /// way since is one more.
    #[test]
    fn a_press_on_several_cards_is_one_change() {
        let on = |el: &str, prop: &str, together: u32| Override {
            el: ElementName::of_source(el),
            prop: prop.into(),
            together,
            ..Override::default()
        };
        let mut all = vec![
            on("a", "padding", 1),
            on("b", "padding", 1),
            on("c", "padding", 1),
        ];
        assert_eq!(style_changes(&all), 1);
        all.extend([on("a", "border-radius", 2), on("b", "border-radius", 2)]);
        assert_eq!(style_changes(&all), 2);
        all[1] = on("b", "padding", 0);
        assert_eq!(style_changes(&all), 3);
        all[0].unfollowed = true;
        assert_eq!(style_changes(&all), 3, "the third still follows");
        // Its gradient goes with the colour, on that card alone.
        let image = [
            on("a", BACKGROUND[0], 3),
            on("b", BACKGROUND[0], 3),
            on("b", BACKGROUND[1], 3),
        ];
        assert_eq!(style_changes(&image), 1);
    }

    #[test]
    fn a_style_the_page_does_not_follow_is_no_change() {
        let tried = |tag: &str, prop: &str, unfollowed: bool| Override {
            el: ElementName::of_source("x"),
            prop: prop.into(),
            value: "24px".into(),
            tag: tag.into(),
            text: String::new(),
            place: None,
            scripted: false,
            unfollowed,
            asked: false,
            together: 0,
        };
        assert_eq!(style_changes(&[tried("p", "color", true)]), 0);
        assert_eq!(
            style_changes(&[tried("svg", "width", false), tried("svg", "height", false)]),
            1
        );
        assert_eq!(
            style_changes(&[tried("img", "width", false), tried("img", "height", false)]),
            2
        );
        assert_eq!(style_changes(&[tried("svg", "height", false)]), 1);
        let mut background = [
            tried("div", "background-color", false),
            tried("div", "background-image", false),
        ];
        assert_eq!(style_changes(&background), 1);
        // The gradient stays (`!important`): the colour under it is not seen.
        background[1].unfollowed = true;
        pair_backgrounds(&mut background);
        assert!(background[0].unfollowed);
        assert_eq!(style_changes(&background), 0);
    }
}
