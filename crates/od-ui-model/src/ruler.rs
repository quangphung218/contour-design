//! The ruler of the Edit strip (#696), for a size or a space: which marks it
//! has, where a value is on it, and where a drag and the arrow keys stop.
//! Pure: the bridge reads the sizes of the page ([`SizeUse`]), and
//! `od-ui-studio` draws.

use crate::preview_bridge::SizeUse;

/// The most marks, and the least.
const MOST: usize = 10;
const LEAST: usize = 4;
/// The width that a mark needs: of one digit of its label, and beside it.
const DIGIT: f64 = 6.5;
const BESIDE: f64 = 7.0;
/// A drag this near to a mark, in pixels, stops at it; between two marks near
/// to each other, a third of the way.
pub const NEAR: f64 = 6.0;
/// Half the handle, with a little beside it.
const HANDLE: f64 = 8.0;

/// A size to stop at.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Mark {
    /// In pixels.
    pub value: f64,
    /// The page uses it already.
    pub page: bool,
}

/// The marks, at even distances; between two of them the values are even too.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Scale {
    pub marks: Vec<Mark>,
}

/// What an element has for the property of a ruler.
#[derive(Debug, Clone, PartialEq)]
pub enum Reading {
    One(f64),
    /// Its four sides or corners are not the same: each size once.
    Mixed(Vec<f64>),
    /// No length in pixels, such as `50%`.
    Other(String),
}

/// The marks for a page that uses no size of its own. `deck`: the texts of a
/// slide are larger.
fn usual(prop: &str, icon: bool, deck: bool) -> &'static [f64] {
    match prop {
        "font-size" if deck => &[24.0, 30.0, 36.0, 48.0, 64.0, 84.0, 104.0, 128.0, 150.0],
        "font-size" => &[12.0, 14.0, 16.0, 20.0, 24.0, 32.0, 40.0, 50.0, 64.0, 80.0],
        "border-radius" => &[0.0, 4.0, 8.0, 12.0, 20.0, 32.0],
        "padding" => &[0.0, 8.0, 12.0, 16.0, 24.0, 32.0, 48.0],
        "padding-top" | "padding-bottom" => &[0.0, 24.0, 48.0, 64.0, 80.0, 96.0, 128.0],
        _ if icon => &[12.0, 16.0, 20.0, 24.0, 32.0, 40.0, 48.0, 64.0],
        _ => &[80.0, 160.0, 240.0, 320.0, 400.0, 480.0, 560.0, 720.0],
    }
}

/// Two marks so near are hard to tell apart, and to hit.
fn close(a: f64, b: f64) -> bool {
    (a - b).abs() < (0.12 * a.max(b)).max(2.0)
}

impl Scale {
    /// The marks of a ruler `width` pixels wide for `prop`. `had`: what the
    /// element had when it was picked, which always has its mark. Then the
    /// sizes `used` on the page, the most used first, and with the room left
    /// the usual ones.
    #[must_use]
    pub fn new(
        prop: &str,
        icon: bool,
        deck: bool,
        had: &Reading,
        used: &[SizeUse],
        width: f64,
    ) -> Self {
        let usual = usual(prop, icon, deck);
        let most = usual.iter().chain(used.iter().map(|u| &u.value));
        let digits = if most.fold(0.0, |a: f64, b| a.max(*b)) >= 100.0 {
            3.0
        } else {
            2.0
        };
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)] // a few marks
        let room = ((width / (digits * DIGIT + BESIDE)) as usize).clamp(LEAST, MOST);
        let mut own: Vec<f64> = match had {
            Reading::One(v) => vec![*v],
            Reading::Mixed(all) => all.iter().copied().take(LEAST).collect(),
            Reading::Other(_) => Vec::new(),
        };
        let mut most_used: Vec<&SizeUse> = used.iter().collect();
        most_used.sort_by_key(|u| std::cmp::Reverse((u.open, u.other)));
        for size in most_used {
            // Two places are for the ends.
            if own.len() + 2 >= room {
                break;
            }
            if !own.iter().any(|o| close(*o, size.value)) {
                own.push(size.value);
            }
        }
        let mut all = own.clone();
        let free = |all: &[f64], v: f64| !all.iter().any(|o| close(*o, v));
        // The ends, then each time the one farthest from those there.
        for end in [usual.first(), usual.last()].into_iter().flatten() {
            let outside = all.iter().all(|o| o > end) || all.iter().all(|o| o < end);
            if outside && free(&all, *end) {
                all.push(*end);
            }
        }
        while all.len() < room {
            let apart = |v: f64| {
                let gap = |o: &f64| ((v + 8.0).ln() - (o + 8.0).ln()).abs();
                all.iter().map(gap).fold(f64::INFINITY, f64::min)
            };
            let next = usual
                .iter()
                .copied()
                .filter(|v| free(&all, *v))
                .max_by(|a, b| apart(*a).total_cmp(&apart(*b)));
            match next {
                Some(v) => all.push(v),
                None => break,
            }
        }
        all.sort_by(f64::total_cmp);
        let marks = all.into_iter().map(|value| Mark {
            value,
            page: own.contains(&value),
        });
        Self {
            marks: marks.collect(),
        }
    }

    #[must_use]
    pub fn low(&self) -> f64 {
        self.marks.first().map_or(0.0, |m| m.value)
    }

    #[must_use]
    pub fn high(&self) -> f64 {
        self.marks.last().map_or(0.0, |m| m.value)
    }

    /// Where the mark `at` is, from 0 to 1.
    #[must_use]
    pub fn place(&self, at: usize) -> f64 {
        at as f64 / (self.marks.len().max(2) - 1) as f64
    }

    /// Where `value` is, from 0 to 1. One past an end is at that end.
    #[must_use]
    pub fn at(&self, value: f64) -> f64 {
        let next = self.marks.iter().position(|m| m.value >= value);
        match next {
            None => 1.0,
            Some(0) => 0.0,
            Some(i) => {
                let (a, b) = (self.marks[i - 1].value, self.marks[i].value);
                self.place(i - 1) + (value - a) / (b - a) * (self.place(1) - self.place(0))
            }
        }
    }

    /// The value at `at` (0 to 1) of a ruler `width` pixels wide: that of a
    /// mark near it, else in whole pixels.
    #[must_use]
    pub fn stop(&self, at: f64, width: f64) -> f64 {
        let gaps = self.marks.len().saturating_sub(1);
        if gaps == 0 {
            return self.low();
        }
        let steps = at.clamp(0.0, 1.0) * gaps as f64;
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)] // a mark's number
        let (left, nearest) = (
            (steps as usize).min(gaps - 1),
            (steps.round() as usize).min(gaps),
        );
        let gap = width / gaps as f64;
        if (steps - nearest as f64).abs() * gap <= NEAR.min(gap / 3.0) {
            return self.marks[nearest].value;
        }
        let (a, b) = (self.marks[left].value, self.marks[left + 1].value);
        (a + (b - a) * (steps - left as f64)).round()
    }

    /// How far a press at `x`, in pixels, is from the middle of the handle at
    /// `value`; none beside it, or on a mark that is nearer.
    #[must_use]
    pub fn grip(&self, value: f64, x: f64, width: f64) -> Option<f64> {
        let off = x - self.at(value) * width;
        let nearer = |i: usize| (self.place(i) * width - x).abs() < off.abs();
        (off.abs() <= HANDLE && !(0..self.marks.len()).any(nearer)).then_some(off)
    }

    /// `value` as a drag on the page stops at it: at a mark `near` to it (in
    /// the pixels of the page), else in whole pixels, inside the ruler.
    #[must_use]
    pub fn snap(&self, value: f64, near: f64) -> f64 {
        let value = value.clamp(self.low(), self.high().max(self.low()));
        let marks = || self.marks.iter().map(|m| m.value);
        let nearest = marks().min_by(|a, b| (a - value).abs().total_cmp(&(b - value).abs()));
        let hit = |mark: &f64| {
            let others = marks().filter(|m| m != mark);
            let gap = others
                .map(|m| (m - mark).abs())
                .fold(f64::INFINITY, f64::min);
            (mark - value).abs() <= near.min(gap / 3.0)
        };
        nearest.filter(hit).unwrap_or_else(|| value.round())
    }

    /// The mark after `value`, or before it (`up` false); past the last one
    /// it stays.
    #[must_use]
    pub fn next(&self, value: f64, up: bool) -> f64 {
        let mut marks = self.marks.iter().map(|m| m.value);
        let next = if up {
            marks.find(|m| *m > value + 0.005)
        } else {
            marks.rfind(|m| *m < value - 0.005)
        };
        next.unwrap_or(value)
    }
}

impl Reading {
    /// Of `value` as computed, or as it was tried: `12px`, `12px 20px`.
    #[must_use]
    pub fn of(value: &str) -> Self {
        let one = |part: &str| {
            let n = part.strip_suffix("px").unwrap_or(part).parse::<f64>().ok();
            // Of numbers alone only 0 is a length.
            n.filter(|n| n.is_finite() && (part.ends_with("px") || *n == 0.0))
        };
        let all: Option<Vec<f64>> = value.split_whitespace().map(one).collect();
        let Some(mut all) = all.filter(|a| !a.is_empty()) else {
            return Self::Other(value.to_owned());
        };
        all.sort_by(f64::total_cmp);
        all.dedup();
        match all[..] {
            [v] => Self::One(v),
            _ => Self::Mixed(all),
        }
    }

    /// Of several elements: what they all have, else each size once. One with
    /// no length in pixels has no size among them.
    #[must_use]
    pub fn all(list: Vec<Self>) -> Self {
        if list.windows(2).all(|w| w[0] == w[1]) {
            return list.into_iter().next().unwrap_or(Self::Mixed(Vec::new()));
        }
        let mut sizes: Vec<f64> = list
            .into_iter()
            .flat_map(|r| match r {
                Self::One(v) => vec![v],
                Self::Mixed(all) => all,
                Self::Other(_) => Vec::new(),
            })
            .collect();
        sizes.sort_by(f64::total_cmp);
        sizes.dedup();
        Self::Mixed(sizes)
    }

    /// The value that the arrow keys go on from.
    #[must_use]
    pub fn from(&self) -> Option<f64> {
        match self {
            Self::One(v) => Some(*v),
            Self::Mixed(all) => all.first().copied(),
            Self::Other(_) => None,
        }
    }

    /// In words, with `mixed` for sides that are not the same: `62 px`,
    /// `Mixed: 12, 20, 32`.
    #[must_use]
    pub fn words(&self, mixed: &str) -> String {
        match self {
            Self::One(v) => px(*v),
            Self::Mixed(all) if all.is_empty() => mixed.to_owned(),
            Self::Mixed(all) => {
                let all: Vec<String> = all.iter().map(|v| short(*v)).collect();
                format!("{mixed}: {}", all.join(", "))
            }
            Self::Other(words) => words.clone(),
        }
    }
}

/// `value` with two decimals at most.
#[must_use]
pub fn short(value: f64) -> String {
    ((value * 100.0).round() / 100.0 + 0.0).to_string()
}

/// `62 px`, the two together in one line.
#[must_use]
pub fn px(value: f64) -> String {
    format!("{}\u{a0}px", short(value))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn used(list: &[(f64, u32)]) -> Vec<SizeUse> {
        list.iter()
            .map(|(value, other)| SizeUse {
                value: *value,
                open: 0,
                other: *other,
            })
            .collect()
    }

    fn values(scale: &Scale) -> Vec<f64> {
        scale.marks.iter().map(|m| m.value).collect()
    }

    fn of_page(scale: &Scale) -> Vec<f64> {
        let page = scale.marks.iter().filter(|m| m.page);
        page.map(|m| m.value).collect()
    }

    fn text(had: f64, list: &[(f64, u32)], width: f64) -> Scale {
        let had = Reading::One(had);
        Scale::new("font-size", false, false, &had, &used(list), width)
    }

    #[test]
    fn the_sizes_of_the_page_have_their_marks_among_the_usual_ones() {
        let scale = text(62.0, &[(16.0, 20), (38.0, 3), (62.0, 1)], 240.0);
        assert_eq!(of_page(&scale), [16.0, 38.0, 62.0]);
        assert_eq!((scale.low(), scale.high()), (12.0, 80.0));
        assert_eq!(scale.marks.len(), 10);
        // One almost as large would be hard to hit.
        assert!(!values(&scale).contains(&64.0) && !values(&scale).contains(&40.0));
        let gaps = |s: &Scale| values(s).windows(2).all(|w| !close(w[0], w[1]));
        assert!(gaps(&scale), "{scale:?}");
    }

    #[test]
    fn a_narrow_ruler_has_fewer_marks_and_that_of_the_element() {
        let list: Vec<(f64, u32)> = (0..12)
            .map(|i| (12.0 + 5.0 * f64::from(i), 50 - i))
            .collect();
        for width in [0.0, 90.0, 120.0, 160.0, 220.0, 400.0] {
            let scale = text(71.0, &list, width);
            let n = scale.marks.len();
            assert!((LEAST..=MOST).contains(&n), "{width}: {n}");
            assert!(width < 90.0 || n as f64 * (2.0 * DIGIT + BESIDE) <= width.max(80.0));
            assert!(of_page(&scale).contains(&71.0), "{width}: {scale:?}");
            assert!(values(&scale).windows(2).all(|w| w[0] < w[1]));
        }
    }

    #[test]
    fn a_page_with_no_sizes_has_the_usual_marks() {
        let none = Reading::Other("50%".into());
        let of = |prop: &str, icon: bool, deck: bool| {
            values(&Scale::new(prop, icon, deck, &none, &[], 400.0))
        };
        assert_eq!(
            of("border-radius", false, false),
            [0.0, 4.0, 8.0, 12.0, 20.0, 32.0]
        );
        assert_eq!(
            of("padding-top", false, false),
            [0.0, 24.0, 48.0, 64.0, 80.0, 96.0, 128.0]
        );
        assert_eq!(of("font-size", false, true)[0], 24.0);
        assert_eq!(of("width", true, false)[0], 12.0);
        assert_eq!(of("width", false, false)[0], 80.0);
    }

    /// Past the usual ones the element's own is the end.
    #[test]
    fn a_large_size_is_the_end() {
        let scale = text(200.0, &[], 240.0);
        assert_eq!((scale.low(), scale.high()), (12.0, 200.0));
        let scale = text(8.0, &[], 240.0);
        assert_eq!((scale.low(), scale.high()), (8.0, 80.0));
    }

    #[test]
    fn a_value_and_its_place_go_together() {
        let scale = text(62.0, &[(16.0, 20), (38.0, 3)], 240.0);
        for i in 0..scale.marks.len() {
            let v = scale.marks[i].value;
            assert!((scale.at(v) - scale.place(i)).abs() < 1e-9);
            assert_eq!(scale.stop(scale.place(i), 240.0), v);
        }
        assert_eq!((scale.at(3.0), scale.at(900.0)), (0.0, 1.0));
        // Half way between two marks.
        let (a, b) = (scale.marks[7].value, scale.marks[8].value);
        let middle = f64::midpoint(scale.place(7), scale.place(8));
        assert!((scale.at(f64::midpoint(a, b)) - middle).abs() < 1e-9);
        assert_eq!(scale.stop(middle, 240.0), f64::midpoint(a, b).round());
    }

    #[test]
    fn a_drag_stops_at_a_mark_near_it() {
        let scale = text(62.0, &[], 270.0);
        // Ten marks, 30 px apart.
        let mark = scale.marks[4].value;
        let at = |px: f64| scale.stop((120.0 + px) / 270.0, 270.0);
        assert_eq!((at(-5.9), at(0.0), at(5.9)), (mark, mark, mark));
        assert!(at(12.0) > mark && at(12.0) < scale.marks[5].value);
        // Marks 9 px apart: there is still a way between two of them.
        assert_eq!(scale.stop((36.0 + 2.9) / 81.0, 81.0), mark);
        assert_ne!(scale.stop((36.0 + 4.0) / 81.0, 81.0), mark);
        assert_eq!(
            (scale.stop(-3.0, 270.0), scale.stop(9.0, 270.0)),
            (scale.low(), scale.high())
        );
    }

    #[test]
    fn the_handle_is_pressed_only_on_it() {
        let scale = text(62.0, &[], 270.0);
        // Ten marks, 30 px apart; the handle is half way between two.
        let (a, b) = (scale.marks[4].value, scale.marks[5].value);
        let value = f64::midpoint(a, b);
        assert_eq!(scale.grip(value, 135.0, 270.0), Some(0.0));
        assert_eq!(scale.grip(value, 131.0, 270.0), Some(-4.0));
        assert_eq!(scale.grip(value, 144.0, 270.0), None);
        // A mark near to it, pressed itself.
        assert_eq!(scale.grip(a + (b - a) * 0.2, 120.0, 270.0), None);
        assert_eq!(scale.grip(a, 121.0, 270.0), Some(1.0));
    }

    #[test]
    fn a_drag_on_the_page_stops_at_the_marks_near_to_it() {
        let marks = [0.0, 28.0, 60.0, 64.0, 96.0].map(|value| Mark { value, page: false });
        let scale = Scale {
            marks: marks.into(),
        };
        assert_eq!(scale.snap(23.0, 6.0), 28.0);
        assert_eq!(scale.snap(21.4, 6.0), 21.0, "not near: whole pixels");
        // Between two marks near to each other there are sizes too.
        assert_eq!(scale.snap(61.0, 6.0), 60.0);
        assert_eq!(scale.snap(62.0, 6.0), 62.0);
        assert_eq!((scale.snap(-9.0, 6.0), scale.snap(500.0, 6.0)), (0.0, 96.0));
        assert_eq!(Scale::default().snap(9.0, 6.0), 0.0);
    }

    #[test]
    fn several_elements_have_one_size_or_each_of_theirs() {
        let of = |list: &[&str]| Reading::all(list.iter().map(|v| Reading::of(v)).collect());
        assert_eq!(of(&["12px", "12px"]), Reading::One(12.0));
        assert_eq!(
            of(&["24px", "8px", "24px"]),
            Reading::Mixed(vec![8.0, 24.0])
        );
        assert_eq!(of(&["8px 20px", "8px"]), Reading::Mixed(vec![8.0, 20.0]));
        assert_eq!(of(&["50%", "50%"]), Reading::Other("50%".into()));
        let odd = of(&["50%", "8px"]);
        assert_eq!(odd, Reading::Mixed(vec![8.0]));
        assert_eq!(odd.words("Mixed"), "Mixed: 8");
        assert_eq!(of(&["50%", "auto"]).words("Mixed"), "Mixed");
    }

    #[test]
    fn the_arrow_keys_go_from_mark_to_mark() {
        let scale = text(62.0, &[], 240.0);
        assert_eq!(
            (scale.next(62.0, true), scale.next(62.0, false)),
            (80.0, 50.0)
        );
        assert_eq!(
            (scale.next(70.0, true), scale.next(70.0, false)),
            (80.0, 62.0)
        );
        assert_eq!(
            (scale.next(80.0, true), scale.next(12.0, false)),
            (80.0, 12.0)
        );
        assert_eq!(
            (scale.next(300.0, true), scale.next(300.0, false)),
            (300.0, 80.0)
        );
    }

    #[test]
    fn four_sides_are_one_value_or_mixed() {
        assert_eq!(Reading::of("12px"), Reading::One(12.0));
        assert_eq!(Reading::of("12px 12px"), Reading::One(12.0));
        assert_eq!(Reading::of("0"), Reading::One(0.0));
        let mixed = Reading::of("20px 32px 12px 20px");
        assert_eq!(mixed, Reading::Mixed(vec![12.0, 20.0, 32.0]));
        assert_eq!(mixed.words("Mixed"), "Mixed: 12, 20, 32");
        assert_eq!(mixed.from(), Some(12.0));
        for other in ["50%", "auto", "10px / 5px", "", "3em", "2"] {
            assert_eq!(Reading::of(other), Reading::Other(other.to_owned()));
        }
        assert_eq!(Reading::One(62.0).words("Mixed"), "62\u{a0}px");
        assert_eq!(Reading::of("56.0781px").words(""), "56.08\u{a0}px");
    }
}
