//! What a Duplicate or a ZIP of a project does not hold (#662): folders a
//! tool makes again (`node_modules`), hidden folders, links. Never the
//! app's own data, which is left out with no word. A ZIP route sends it as
//! the [`HEADER`], a Duplicate in its answer; the UI and the `od` CLI name
//! them, so nobody deletes the original thinking the copy is whole.

use crate::missing_files;

/// Response header of a ZIP; absent when nothing was left out.
pub const HEADER: &str = "x-od-left-out";

/// How many paths are named; the rest is a count.
pub const NAMED: usize = 20;

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LeftOut {
    /// Project paths, at most [`NAMED`].
    pub paths: Vec<String>,
    /// How many there are in all.
    pub total: usize,
}

impl LeftOut {
    /// `None` when nothing was left out.
    #[must_use]
    pub fn of(mut paths: Vec<String>) -> Option<Self> {
        let total = paths.len();
        paths.truncate(NAMED);
        (total > 0).then_some(Self { paths, total })
    }

    /// The [`HEADER`] value: `total=2; files=node_modules,b%C3%A1n/.git`.
    #[must_use]
    pub fn to_header(&self) -> String {
        missing_files::to_header(&self.paths, self.total)
    }

    /// Reads a [`HEADER`] value; `None` for anything else.
    #[must_use]
    pub fn parse(value: &str) -> Option<Self> {
        missing_files::parse(value).map(|(paths, total)| Self { paths, total })
    }

    /// At most `most` paths and how many more: `node_modules, .git +3`.
    #[must_use]
    pub fn list(&self, most: usize) -> String {
        missing_files::list(&self.paths, self.total, most)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_header_round_trips_and_a_long_list_is_counted() {
        let paths = vec!["node_modules".to_owned(), "bản, a/.git".to_owned()];
        let left = LeftOut::of(paths).unwrap();
        assert!(left.to_header().is_ascii());
        assert_eq!(LeftOut::parse(&left.to_header()), Some(left));
        assert_eq!(LeftOut::of(Vec::new()), None);
        assert_eq!(LeftOut::parse("garbage"), None);
        let many = LeftOut::of((0..25).map(|i| i.to_string()).collect()).unwrap();
        assert_eq!((many.paths.len(), many.total), (NAMED, 25));
        assert_eq!(many.list(2), "0, 1 +23");
    }
}
