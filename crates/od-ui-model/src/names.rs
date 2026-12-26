//! What the Edit strip calls the element picked and the boxes around it (#696),
//! in the words of the page: "Section: Our tea", "Slide 3".

use crate::element_name::ElementName;
use crate::i18n::t;
use crate::preview_bridge::{Inspected, PageName, Parent};
use crate::strip::ElementKind;

/// A kind, and which one of it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Named {
    pub kind: ElementKind,
    /// Its heading or its label; empty for none.
    pub name: String,
    /// Said for one that has a number and no name; 0 for none.
    pub number: u32,
}

impl Named {
    /// Of a `kind`, as the page names it.
    #[must_use]
    pub fn new(kind: ElementKind, page: &PageName) -> Self {
        use ElementKind as K;
        let first = |of: [&str; 2]| {
            of.into_iter()
                .find(|s| !s.is_empty())
                .unwrap_or("")
                .to_owned()
        };
        let name = match kind {
            K::Section | K::Card => first([&page.heading, &page.label]),
            K::Box => page.label.clone(),
            _ => String::new(),
        };
        let numbered =
            kind == K::Slide || (matches!(kind, K::Section | K::Card) && name.is_empty());
        Self {
            kind,
            name,
            number: if numbered { page.number } else { 0 },
        }
    }

    /// The word for its kind, with its number: never cut.
    #[must_use]
    pub fn word(&self) -> String {
        let kind = t(self.kind.label());
        match self.number {
            0 => kind.to_owned(),
            n => format!("{kind} {n}"),
        }
    }

    /// The whole of it.
    #[must_use]
    pub fn full(&self) -> String {
        if self.name.is_empty() {
            self.word()
        } else {
            format!("{}: {}", self.word(), self.name)
        }
    }

    /// It is told from others: not one more "Box".
    fn told(&self) -> bool {
        use ElementKind as K;
        let part = matches!(
            self.kind,
            K::Section | K::Slide | K::Card | K::Navigation | K::PageHeader | K::PageFooter
        );
        part || !self.name.is_empty()
    }
}

/// A box around the element picked, with what it is called.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Outer {
    pub el: ElementName,
    pub named: Named,
}

/// The element picked and what is around it, as the strip shows them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Around {
    pub own: Named,
    /// Beside its name, two at most: the nearest one that is told from
    /// others, and the section or the slide.
    pub shown: Vec<Outer>,
    /// The others, in a menu; the nearest first.
    pub more: Vec<Outer>,
    /// All of them, the nearest first.
    pub all: Vec<ElementName>,
}

impl Around {
    /// `kind`: of the element itself, as the strip has it.
    #[must_use]
    pub fn of(kind: ElementKind, i: &Inspected) -> Self {
        let own = Named::new(kind, &i.name);
        let all = apart(&own, &i.around);
        let near = all.iter().position(|p| p.named.told());
        let part = |p: &Outer| matches!(p.named.kind, ElementKind::Section | ElementKind::Slide);
        let part = all.iter().position(part);
        let names = all.iter().map(|p| p.el.clone()).collect();
        let (mut shown, mut more) = (Vec::new(), Vec::new());
        for (at, one) in all.into_iter().enumerate() {
            if Some(at) == near || Some(at) == part {
                shown.push(one);
            } else {
                more.push(one);
            }
        }
        Self {
            own,
            shown,
            more,
            all: names,
        }
    }
}

/// `around` without each box that is as large as the one in it: to pick it
/// looks like nothing happened. Of such boxes the one with a name stays.
fn apart(own: &Named, around: &[Parent]) -> Vec<Outer> {
    let mut out: Vec<Outer> = Vec::new();
    // Whether one as large, inside, is told from others; and whether that one
    // is the last of `out`.
    let (mut told, mut last) = (own.told(), false);
    for p in around {
        let kind = ElementKind::of(&p.tag, false, &p.facts);
        let named = Named::new(kind, &p.name);
        if p.same {
            if told || !named.told() {
                continue;
            }
            if last {
                out.pop();
            }
        }
        told = named.told();
        last = true;
        out.push(Outer {
            el: p.el.clone(),
            named,
        });
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::preview_bridge::Facts;

    fn page(heading: &str, label: &str, number: u32) -> PageName {
        PageName {
            heading: heading.into(),
            label: label.into(),
            number,
        }
    }

    fn parent(tag: &str, heading: &str, same: bool) -> Parent {
        Parent {
            el: ElementName::of_source(&format!("{tag}.{heading}")),
            tag: tag.into(),
            name: page(heading, "", 2),
            same,
            facts: Facts {
                slide: tag == "slide",
                card: tag == "article",
                ..Facts::default()
            },
        }
    }

    fn around(tag: &str, list: Vec<Parent>) -> Around {
        let kind = ElementKind::of(tag, true, &Facts::default());
        let i = Inspected {
            around: list,
            name: page("Its own", "", 1),
            ..Inspected::default()
        };
        Around::of(kind, &i)
    }

    fn names(list: &[Outer]) -> Vec<String> {
        list.iter().map(|p| p.named.full()).collect()
    }

    #[test]
    fn a_section_is_called_by_its_heading_then_its_label_then_its_number() {
        let of = |kind, name: &PageName| Named::new(kind, name).full();
        use ElementKind as K;
        assert_eq!(
            of(K::Section, &page("Our tea", "Teas", 2)),
            "Section: Our tea"
        );
        assert_eq!(of(K::Card, &page("Green", "", 2)), "Card: Green");
        assert_eq!(of(K::Section, &page("", "Teas", 2)), "Section: Teas");
        assert_eq!(of(K::Section, &page("", "", 2)), "Section 2");
        assert_eq!(of(K::Slide, &page("Our tea", "Teas", 3)), "Slide 3");
        assert_eq!(of(K::Navigation, &page("Menu", "Main", 1)), "Navigation");
        assert_eq!(of(K::PageHeader, &page("Tea", "", 1)), "Page header");
        assert_eq!(of(K::PageFooter, &page("", "", 1)), "Page footer");
        assert_eq!(of(K::Box, &page("Our tea", "", 4)), "Box");
        assert_eq!(of(K::Box, &page("Our tea", "Prices", 4)), "Box: Prices");
        assert_eq!(of(K::Heading, &page("", "", 4)), "Heading");
    }

    #[test]
    fn two_boxes_at_most_are_beside_the_name() {
        let list = vec![
            parent("div", "", false),
            parent("article", "Green", false),
            parent("div", "", false),
            parent("section", "Our tea", false),
            parent("section", "All", false),
        ];
        let a = around("p", list);
        assert_eq!(names(&a.shown), ["Card: Green", "Section: Our tea"]);
        assert_eq!(names(&a.more), ["Box", "Box", "Section: All"]);
        assert_eq!(a.all.len(), 5);
        assert_eq!(a.own.full(), "Paragraph");
        // The nearest is the section: once.
        let a = around(
            "p",
            vec![
                parent("div", "", false),
                parent("section", "Our tea", false),
            ],
        );
        assert_eq!(
            (names(&a.shown), names(&a.more)),
            (vec!["Section: Our tea".into()], vec!["Box".into()])
        );
        let a = around("p", vec![parent("div", "", false)]);
        assert_eq!((a.shown.len(), a.more.len()), (0, 1));
    }

    #[test]
    fn a_box_as_large_as_the_one_in_it_is_left_out() {
        let all = |list| {
            let a = around("p", list);
            a.all
                .iter()
                .map(|e| e.shown().to_owned())
                .collect::<Vec<_>>()
        };
        assert_eq!(
            all(vec![parent("div", "a", true), parent("div", "b", false)]),
            ["div.b"]
        );
        assert_eq!(
            all(vec![
                parent("div", "a", false),
                parent("div", "b", true),
                parent("div", "c", true),
                parent("section", "d", false)
            ]),
            ["div.a", "section.d"]
        );
        // The section is the one to keep.
        assert_eq!(
            all(vec![
                parent("div", "a", false),
                parent("div", "b", true),
                parent("section", "d", true)
            ]),
            ["section.d"]
        );
        assert_eq!(all(vec![parent("section", "d", true)]), ["section.d"]);
        assert_eq!(
            all(vec![
                parent("article", "a", false),
                parent("section", "d", true)
            ]),
            ["article.a"]
        );
    }
}
