//! The order in which the app lists file names: natural, as Finder lists
//! them (#452). The Files tree, the quick switcher and Find in project
//! (`/api/search`) share it, so a page shows at the same place in each.

use std::cmp::Ordering;
use std::iter::Peekable;
use std::str::Chars;

/// Natural order: a run of digits compares by its value, so `page-2`
/// comes before `page-10`. Equal values with more leading zeros come
/// after (`a1` < `a01`). Case counts as it is; see [`by_name`].
#[must_use]
pub fn natural(a: &str, b: &str) -> Ordering {
    let (mut x, mut y) = (a.chars().peekable(), b.chars().peekable());
    loop {
        match (x.peek().copied(), y.peek().copied()) {
            (None, None) => return Ordering::Equal,
            (None, Some(_)) => return Ordering::Less,
            (Some(_), None) => return Ordering::Greater,
            (Some(c), Some(d)) if c.is_ascii_digit() && d.is_ascii_digit() => {
                let run = |it: &mut Peekable<Chars<'_>>| {
                    let mut s = String::new();
                    while let Some(c) = it.next_if(char::is_ascii_digit) {
                        s.push(c);
                    }
                    s
                };
                let (m, n) = (run(&mut x), run(&mut y));
                let (mt, nt) = (m.trim_start_matches('0'), n.trim_start_matches('0'));
                let by_value = mt.len().cmp(&nt.len()).then_with(|| mt.cmp(nt));
                let order = by_value.then_with(|| m.len().cmp(&n.len()));
                if order != Ordering::Equal {
                    return order;
                }
            }
            (Some(c), Some(d)) => {
                if c != d {
                    return c.cmp(&d);
                }
                x.next();
                y.next();
            }
        }
    }
}

/// Two names (or paths) in natural order, any case; names equal but for
/// case in a fixed order.
#[must_use]
pub fn by_name(a: &str, b: &str) -> Ordering {
    natural(&a.to_lowercase(), &b.to_lowercase()).then_with(|| a.cmp(b))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn digits_compare_by_value() {
        assert_eq!(natural("a1", "a01"), Ordering::Less);
        assert_eq!(natural("a01", "a1"), Ordering::Greater);
        assert_eq!(natural("v1.9", "v1.10"), Ordering::Less);
        assert_eq!(natural("b", "a10"), Ordering::Greater);
        assert_eq!(
            natural("x99999999999999999999999", "x100000000000000000000000"),
            Ordering::Less
        );
        let mut names = ["p-10.html", "P-2.html", "p-1.html", "p-11.html", "p-3.html"];
        names.sort_by(|a, b| by_name(a, b));
        assert_eq!(
            names,
            ["p-1.html", "P-2.html", "p-3.html", "p-10.html", "p-11.html"]
        );
    }
}
