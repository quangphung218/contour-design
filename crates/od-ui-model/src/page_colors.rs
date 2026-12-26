//! The swatches of the Edit strip (#696): which colours of the page they are,
//! in what order, and which of them the element has. Pure: the bridge reads
//! the page ([`PageColors`]), and `od-ui-studio` draws.

use crate::preview_bridge::PageColors;

/// The most swatches of one control, "None" and the present background among
/// them.
pub const ROOM: usize = 7;
/// The most colours behind "+".
pub const MORE: usize = 40;
/// The least that a swatch is wide, in pixels, and the width of "+": a target
/// of 24 px, but for the narrowest strip that has its controls in one row.
const LEAST: f64 = 22.0;
const PLUS: f64 = 24.0;
/// Two colours nearer than this in OKLab look the same.
const NEAR: f64 = 0.02;

/// How many swatches a control `width` pixels wide has room for; the others go
/// behind "+". 0: not measured yet.
#[must_use]
pub fn places(width: f64) -> usize {
    (3..ROOM)
        .find(|n| width > 0.0 && LEAST * (*n as f64 + 1.0) + PLUS > width)
        .unwrap_or(ROOM)
}

/// A colour to choose.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Swatch {
    /// `#rrggbb`, or `#rrggbbaa`.
    pub value: String,
    /// The custom property of the page that it is.
    pub var: Option<String>,
}

impl Swatch {
    /// What is written for it.
    #[must_use]
    pub fn css(&self) -> String {
        match &self.var {
            Some(name) => format!("var({name})"),
            None => self.value.clone(),
        }
    }

    fn is(&self, other: &Self) -> bool {
        self.var == other.var && (self.var.is_some() || self.value == other.value)
    }
}

/// A colour with a name, from the project's design system.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Named {
    pub name: String,
    pub value: String,
}

/// The design system of the project, as far as its colours go.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DesignColors {
    pub title: String,
    /// Named in its text.
    pub names: Vec<Named>,
    /// Its colour tokens.
    pub tokens: Vec<Named>,
}

impl DesignColors {
    /// What the design system calls `color`: the nearest that looks the same.
    #[must_use]
    pub fn name_of(&self, color: &str) -> Option<&str> {
        nearest(self.names.iter().map(|n| n.value.as_str()), color)
            .map(|at| self.names[at].name.as_str())
    }
}

/// `#rgb`, `#rrggbb` or `#rrggbbaa`: red, green, blue and alpha, from 0 to 1.
fn channels(hex: &str) -> Option<[f64; 4]> {
    let digits = hex.trim().strip_prefix('#')?;
    if !digits.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let wide: String = match digits.len() {
        3 | 4 => digits.chars().flat_map(|c| [c, c]).collect(),
        6 | 8 => digits.to_owned(),
        _ => return None,
    };
    let at = |i: usize| match wide.get(i * 2..i * 2 + 2) {
        Some(two) => u8::from_str_radix(two, 16).ok().map(f64::from),
        None => Some(255.0),
    };
    Some([
        at(0)? / 255.0,
        at(1)? / 255.0,
        at(2)? / 255.0,
        at(3)? / 255.0,
    ])
}

/// OKLab (Ottosson, 2020) of an sRGB colour, and its alpha.
fn oklab(hex: &str) -> Option<[f64; 4]> {
    let [r, g, b, alpha] = channels(hex)?;
    let line = |v: f64| {
        if v <= 0.04045 {
            v / 12.92
        } else {
            ((v + 0.055) / 1.055).powf(2.4)
        }
    };
    let (r, g, b) = (line(r), line(g), line(b));
    let l = (0.412_221_470_8 * r + 0.536_332_536_3 * g + 0.051_445_994_5 * b).cbrt();
    let m = (0.211_903_498_2 * r + 0.680_699_545_1 * g + 0.107_396_956_6 * b).cbrt();
    let s = (0.088_302_461_9 * r + 0.281_718_837_6 * g + 0.629_978_700_5 * b).cbrt();
    Some([
        0.210_454_255_3 * l + 0.793_617_785_0 * m - 0.004_072_046_8 * s,
        1.977_998_495_1 * l - 2.428_592_205_0 * m + 0.450_593_709_9 * s,
        0.025_904_037_1 * l + 0.782_771_766_2 * m - 0.808_675_766_0 * s,
        alpha,
    ])
}

/// How far `a` is from `b`; none when they do not look the same. One that lets
/// the page through is another colour.
fn near(a: &str, b: &str) -> Option<f64> {
    let (a, b) = (oklab(a)?, oklab(b)?);
    let far = (0..3).map(|i| (a[i] - b[i]).powi(2)).sum::<f64>().sqrt();
    (far < NEAR && (a[3] - b[3]).abs() < NEAR).then_some(far)
}

/// The place in `of` of the colour nearest to `color`, if it looks the same.
fn nearest<'a>(of: impl Iterator<Item = &'a str>, color: &str) -> Option<usize> {
    of.enumerate()
        .filter_map(|(at, c)| Some((at, near(c, color)?)))
        .min_by(|a, b| a.1.total_cmp(&b.1))
        .map(|(at, _)| at)
}

/// The colours to choose from: the colour variables of the page and the
/// tokens of its design system, then the others; in each, those of the open
/// slide first, and the most used first. Of colours that look the same, the
/// first.
#[must_use]
pub fn ordered(page: &PageColors, design: Option<&DesignColors>) -> Vec<Swatch> {
    let uses = |value: &str| {
        page.colors
            .iter()
            .filter(|c| c.value == value)
            .fold((0, 0), |n, c| (n.0 + c.open, n.1 + c.other))
    };
    let mut first: Vec<((u32, u32), u32, Swatch)> = page
        .vars
        .iter()
        .map(|v| {
            let one = Swatch {
                value: v.value.clone(),
                var: Some(v.name.clone()),
            };
            (uses(&v.value), v.refs, one)
        })
        .collect();
    // The page has no such variable: the colour itself is written.
    let tokens = design.iter().flat_map(|d| &d.tokens);
    for token in tokens.filter(|t| page.vars.iter().all(|v| v.name != t.name)) {
        let value = token.value.to_ascii_lowercase();
        if channels(&value).is_some() {
            let one = Swatch {
                value: value.clone(),
                var: None,
            };
            first.push((uses(&value), 0, one));
        }
    }
    first.sort_by_key(|a| std::cmp::Reverse((a.0, a.1)));
    let mut others: Vec<_> = page.colors.iter().collect();
    others.sort_by_key(|c| std::cmp::Reverse((c.open, c.other)));
    let others = others.into_iter().map(|c| Swatch {
        value: c.value.clone(),
        var: None,
    });
    apart(first.into_iter().map(|(_, _, one)| one).chain(others))
}

/// Without those that look like one before them.
fn apart(all: impl Iterator<Item = Swatch>) -> Vec<Swatch> {
    let mut out: Vec<Swatch> = Vec::new();
    for one in all {
        if channels(&one.value).is_some()
            && out.iter().all(|o| near(&o.value, &one.value).is_none())
        {
            out.push(one);
        }
    }
    out
}

/// `now` read for the same element as `was`: those shown stay where they are,
/// and new ones go last. A variable that the page has no more is its colour; a
/// colour whose variable was told late (a style sheet in a file) gets it.
#[must_use]
pub fn kept_order(was: &[Swatch], now: Vec<Swatch>) -> Vec<Swatch> {
    let old = was.iter().map(|o| {
        let same = now.iter().find(|n| n.is(o)).cloned();
        let named = || {
            let same = |n: &&Swatch| n.var.is_some() && near(&n.value, &o.value).is_some();
            now.iter().find(same).filter(|_| o.var.is_none()).cloned()
        };
        same.or_else(named).unwrap_or_else(|| Swatch {
            value: o.value.clone(),
            var: None,
        })
    });
    apart(old.collect::<Vec<_>>().into_iter().chain(now))
}

/// What one control shows.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Row {
    pub shown: Vec<Swatch>,
    /// Behind "+".
    pub more: Vec<Swatch>,
}

/// The swatches of a control with room for `room`. `first`: the colour that
/// each of the elements had when they were picked, the picked one's at the
/// start; `now`: the one it has. All are there, also when the page hardly uses
/// them; a colour that is none (`transparent`) has no swatch. Only the last
/// swatch gives its place to another `now`.
#[must_use]
pub fn row(all: &[Swatch], first: &[String], now: &Swatch, room: usize) -> Row {
    let at = |list: &[Swatch], value: &str| nearest(list.iter().map(|s| s.value.as_str()), value);
    let has = |list: &[Swatch], value: &str| channels(value).is_none() || at(list, value).is_some();
    let mut shown: Vec<Swatch> = all.iter().take(room).cloned().collect();
    let place = |value: &str| {
        at(all, value).map_or_else(
            || Swatch {
                value: value.to_owned(),
                var: None,
            },
            |at| all[at].clone(),
        )
    };
    // The last swatch that none of the elements had gives its place.
    let make_room = |shown: &mut Vec<Swatch>| {
        let had: Vec<_> = first.iter().filter_map(|f| at(shown, f)).collect();
        if shown.len() >= room {
            let free = (0..shown.len()).rev().find(|i| !had.contains(i));
            shown.remove(free.unwrap_or(shown.len() - 1));
        }
    };
    for first in first.iter().take(room.max(1)).rev() {
        if !has(&shown, first) {
            make_room(&mut shown);
            shown.insert(0, place(first));
        }
    }
    if !has(&shown, &now.value) {
        make_room(&mut shown);
        shown.push(match &now.var {
            Some(_) => now.clone(),
            None => place(&now.value),
        });
    }
    let more = all
        .iter()
        .filter(|s| !shown.iter().any(|o| o.is(s)))
        .take(MORE)
        .cloned()
        .collect();
    Row { shown, more }
}

/// Which of `shown` the element has: the variable that was picked, else the
/// colour nearest to `now`.
#[must_use]
pub fn chosen(shown: &[Swatch], now: &Swatch) -> Option<usize> {
    let var = now
        .var
        .as_ref()
        .and_then(|_| shown.iter().position(|s| s.var == now.var));
    var.or_else(|| nearest(shown.iter().map(|s| s.value.as_str()), &now.value))
}

/// The custom property of `var(--name)`, with nothing else in it.
#[must_use]
pub fn var_name(value: &str) -> Option<&str> {
    let name = value.trim().strip_prefix("var(")?.strip_suffix(')')?.trim();
    (name.starts_with("--") && !name.contains([',', '(', ' '])).then_some(name)
}

/// `image`, a computed `background-image`, if it is only gradients: the app
/// draws those. A picture would be loaded.
#[must_use]
pub fn gradient(image: &str) -> Option<&str> {
    let low = image.trim().to_ascii_lowercase();
    let drawn = ["linear-", "radial-", "conic-"].iter().any(|kind| {
        low.strip_prefix("repeating-")
            .unwrap_or(&low)
            .starts_with(&format!("{kind}gradient("))
    });
    let loads = [
        "url(",
        "image(",
        "image-set(",
        "element(",
        "cross-fade(",
        "paint(",
    ];
    (drawn && low.ends_with(')') && !loads.iter().any(|f| low.contains(f))).then_some(image)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::preview_bridge::{ColorUse, ColorVar};

    fn uses(list: &[(&str, u32, u32)]) -> Vec<ColorUse> {
        list.iter()
            .map(|(value, open, other)| ColorUse {
                value: (*value).into(),
                open: *open,
                other: *other,
            })
            .collect()
    }

    fn vars(list: &[(&str, &str, u32)]) -> Vec<ColorVar> {
        list.iter()
            .map(|(name, value, refs)| ColorVar {
                name: (*name).into(),
                value: (*value).into(),
                refs: *refs,
            })
            .collect()
    }

    fn page(v: &[(&str, &str, u32)], c: &[(&str, u32, u32)]) -> PageColors {
        PageColors {
            vars: vars(v),
            colors: uses(c),
            ..PageColors::default()
        }
    }

    fn plain(value: &str) -> Swatch {
        Swatch {
            value: value.into(),
            var: None,
        }
    }

    fn css(list: &[Swatch]) -> Vec<String> {
        list.iter().map(Swatch::css).collect()
    }

    /// `n` colours far apart.
    fn many(n: u32) -> Vec<Swatch> {
        (0..n)
            .map(|i| {
                plain(&format!(
                    "#{:02x}{:02x}{:02x}",
                    (i % 4) * 80,
                    (i / 4 % 4) * 80,
                    i / 16 * 80
                ))
            })
            .collect()
    }

    #[test]
    fn variables_come_first_then_the_most_used() {
        let p = page(
            &[
                ("--ink", "#101820", 1),
                ("--gold", "#c08a1e", 0),
                ("--sea", "#0a5a8a", 4),
            ],
            &[
                ("#ff0000", 0, 9),
                ("#101820", 0, 5),
                ("#c08a1e", 0, 7),
                ("#00aa00", 0, 20),
            ],
        );
        assert_eq!(
            css(&ordered(&p, None)),
            [
                "var(--gold)",
                "var(--ink)",
                "var(--sea)",
                "#00aa00",
                "#ff0000"
            ]
        );
    }

    /// The names of one colour: the one that the style sheets use most.
    #[test]
    fn a_colour_with_two_names_is_one_swatch() {
        let p = page(
            &[("--white", "#ffffff", 1), ("--paper", "#ffffff", 6)],
            &[("#ffffff", 0, 3), ("#fefefe", 0, 8)],
        );
        assert_eq!(css(&ordered(&p, None)), ["var(--paper)"]);
    }

    #[test]
    fn the_open_slide_goes_before_the_hidden_ones() {
        let p = page(
            &[],
            &[("#ff0000", 0, 50), ("#0000ff", 1, 0), ("#00ff00", 2, 0)],
        );
        assert_eq!(css(&ordered(&p, None)), ["#00ff00", "#0000ff", "#ff0000"]);
        let p = page(
            &[("--far", "#ff0000", 9), ("--here", "#0000ff", 0)],
            &[("#ff0000", 0, 50), ("#0000ff", 1, 0)],
        );
        assert_eq!(css(&ordered(&p, None)), ["var(--here)", "var(--far)"]);
    }

    /// Three cards, each with a colour that the page hardly uses.
    #[test]
    fn each_colour_that_the_cards_had_has_its_swatch() {
        let all = many(40);
        let had = [30, 35, 38].map(|i| all[i].value.clone());
        let r = row(&all, &had, &all[30], 6);
        assert_eq!(r.shown.len(), 6);
        for h in &had {
            assert!(
                r.shown.iter().any(|s| s.value == *h),
                "{h}: {:?}",
                css(&r.shown)
            );
        }
        // Another one for all: those stay where they are.
        let next = row(&all, &had, &all[20], 6);
        assert_eq!(css(&next.shown)[..5], css(&r.shown)[..5]);
        assert_eq!(next.shown[5].value, all[20].value);
        assert!(!row(&all, &had, &all[30], 2).shown.is_empty());
    }

    #[test]
    fn colours_that_look_the_same_are_one() {
        assert!(near("#1d3fae", "#1e40af").is_some());
        assert!(near("#1d3fae", "#2d4fbe").is_none());
        assert!(near("#000", "#000000").is_some());
        // The page is seen through it: another colour.
        assert!(near("#1d3fae", "#1d3fae80").is_none());
        assert!(near("red", "#ff0000").is_none(), "not a hex");
        // Against the numbers of the OKLab paper: white, and red.
        let [l, a, b, _] = oklab("#ffffff").unwrap();
        assert!((l - 1.0).abs() < 1e-3 && a.abs() < 1e-3 && b.abs() < 1e-3);
        let [l, a, b, _] = oklab("#ff0000").unwrap();
        assert!((l - 0.628).abs() < 1e-3 && (a - 0.225).abs() < 1e-3 && (b - 0.126).abs() < 1e-3);
    }

    /// A token that the page has no variable of is written as its colour.
    #[test]
    fn the_design_system_adds_its_tokens_and_names() {
        let token = |name: &str, value: &str| Named {
            name: name.into(),
            value: value.into(),
        };
        let design = DesignColors {
            title: "Men Lam".into(),
            names: vec![token("Indigo", "#1D3FAE"), token("Clay", "#b4532a")],
            tokens: vec![
                token("--accent", "#1d3fae"),
                token("--clay", "#B4532A"),
                token("--soft", "color-mix(in oklab, red, blue)"),
            ],
        };
        let p = page(
            &[("--accent", "#1d3fae", 2)],
            &[("#1d3fae", 0, 3), ("#222222", 0, 9)],
        );
        assert_eq!(
            css(&ordered(&p, Some(&design))),
            ["var(--accent)", "#b4532a", "#222222"]
        );
        assert_eq!(design.name_of("#1e40af"), Some("Indigo"));
        assert_eq!(design.name_of("#ffffff"), None);
    }

    #[test]
    fn seven_are_shown_and_forty_more() {
        let all = many(60);
        let r = row(&all, &["transparent".into()], &plain("transparent"), ROOM);
        assert_eq!((r.shown.len(), r.more.len()), (7, 40));
        assert_eq!(r.shown[..], all[..7]);
        assert_eq!(r.more[..], all[7..47]);
        let r = row(&all[..40], &[all[2].value.clone()], &all[2], ROOM);
        assert_eq!((r.shown.len(), r.more.len()), (7, 33));
        // "None" and a gradient have two of the seven places.
        assert_eq!(
            row(
                &all,
                &["transparent".into()],
                &plain("transparent"),
                ROOM - 2
            )
            .shown
            .len(),
            5
        );
        assert_eq!(
            row(&[], &["transparent".into()], &plain("transparent"), ROOM),
            Row::default()
        );
    }

    /// A button has two colours beside each other: at 681 px, the narrowest
    /// strip with four controls in a row, a control is 146 px wide.
    #[test]
    fn a_narrow_control_shows_fewer_and_no_smaller_ones() {
        for (width, n) in [
            (0.0, 7),
            (400.0, 7),
            (178.0, 7),
            (177.0, 6),
            (146.0, 5),
            (40.0, 3),
        ] {
            assert_eq!(places(width), n, "{width} px");
        }
    }

    /// The colour in use is there, and no other swatch moves for it.
    #[test]
    fn the_colour_in_use_is_always_shown() {
        let all = many(20);
        let had = &all[12];
        let r = row(&all, std::slice::from_ref(&had.value), had, ROOM);
        assert_eq!(r.shown.len(), 7);
        assert_eq!(r.shown[0], *had);
        assert_eq!(r.shown[1..], all[..6]);
        assert!(!r.more.contains(had));
        // Another one is picked behind "+": the one it had stays too.
        let next = row(&all, std::slice::from_ref(&had.value), &all[15], ROOM);
        assert_eq!(next.shown[..6], r.shown[..6]);
        assert_eq!(next.shown[6], all[15]);
        assert!(next.more.contains(&all[5]) && !next.more.contains(&all[15]));
        // It had the last one: that is not the one to go.
        let last = row(&all, &[all[6].value.clone()], &all[15], ROOM);
        assert_eq!(last.shown[5..], [all[6].clone(), all[15].clone()]);
        // A colour typed, which the page does not have.
        let typed = row(&all, &[all[0].value.clone()], &plain("#123456"), ROOM);
        assert_eq!(typed.shown[6], plain("#123456"));
        assert_eq!(typed.shown[..6], all[..6]);
    }

    #[test]
    fn the_order_stays_while_the_element_does() {
        let was = [
            Swatch {
                value: "#1d3fae".into(),
                var: Some("--accent".into()),
            },
            Swatch {
                value: "#c08a1e".into(),
                var: Some("--gone".into()),
            },
            plain("#777777"),
        ];
        let now = vec![
            plain("#00ff00"),
            Swatch {
                value: "#aa0000".into(),
                var: Some("--accent".into()),
            },
        ];
        let kept = kept_order(&was, now);
        assert_eq!(
            css(&kept),
            ["var(--accent)", "#c08a1e", "#777777", "#00ff00"]
        );
        assert_eq!(kept[0].value, "#aa0000");
    }

    /// The style sheet with the variables came late: the colour painted gets
    /// its name, at its place.
    #[test]
    fn a_colour_gets_its_variable_when_it_is_told() {
        let was = [plain("#777777"), plain("#c08a1e")];
        let gold = Swatch {
            value: "#c08a1e".into(),
            var: Some("--gold".into()),
        };
        let kept = kept_order(&was, vec![gold, plain("#777777")]);
        assert_eq!(css(&kept), ["#777777", "var(--gold)"]);
    }

    #[test]
    fn the_swatch_of_the_element_is_the_nearest() {
        let list = [plain("#1d3fae"), plain("#1f42b2"), plain("#ffffff")];
        assert_eq!(chosen(&list, &plain("#1f42b1")), Some(1));
        assert_eq!(chosen(&list, &plain("transparent")), None);
        assert_eq!(chosen(&list, &plain("#ff0000")), None);
        // Picked by its name, whatever colour it is.
        let named = Swatch {
            value: "#ffffff".into(),
            var: Some("--paper".into()),
        };
        let list = [plain("#fefefe"), named.clone()];
        assert_eq!(chosen(&list, &named), Some(1));
        assert_eq!(var_name("var(--paper)"), Some("--paper"));
        for other in ["var(--paper, red)", "red", "var(paper)", "calc(var(--a))"] {
            assert_eq!(var_name(other), None, "{other}");
        }
    }

    /// The app draws a gradient, and loads nothing that a page names.
    #[test]
    fn only_a_gradient_is_drawn() {
        for ok in [
            "linear-gradient(90deg, rgb(1, 2, 3), red)",
            "repeating-radial-gradient(red, blue 10px)",
            "linear-gradient(red, blue), conic-gradient(red, blue)",
        ] {
            assert_eq!(gradient(ok), Some(ok));
        }
        for no in [
            "url(\"a.png\")",
            "linear-gradient(red, blue), URL(http://x.test/a.png)",
            "linear-gradient(red, blue), image-set(\"a.png\" 1x)",
            "linear-gradient(red, bl",
            "none",
        ] {
            assert_eq!(gradient(no), None, "{no}");
        }
    }
}
