//! A root as an agent may leave it, drawn at random: folders, regular
//! files, FIFOs and links at any depth, the links pointing out of the
//! root (at a folder, a file, a FIFO), at themselves or their folder (a
//! loop), at nothing, or (an entry of the root only) at the user's own
//! folder elsewhere, which the app follows by decision.
//!
//! [`Planted::new`] makes it under a temp folder beside two folders no
//! call may reach through a link: `outside` (every file holds
//! [`MARKER`], plus a FIFO) and `own` (the user's folder an entry may
//! link to). A property then runs the calls of a crate over the root and
//! checks that `outside` keeps its bytes and times ([`Planted::outside_now`]),
//! that no answer holds [`MARKER`], and that no call waits on a FIFO
//! ([`within`]).
//!
//! Unix only: links and FIFOs.

#![cfg(unix)]

use proptest::prelude::*;
use std::collections::BTreeMap;
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

/// What every file outside the root holds: an answer that holds it read
/// a byte out of the root.
pub const MARKER: &str = "OUTSIDE-SECRET";

/// Where a link points.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Link {
    /// The folder `outside`.
    OutsideDir,
    /// The folder `outside/sub`.
    OutsideSub,
    /// The file `outside/secret.txt`.
    OutsideFile,
    /// The FIFO `outside/pipe`.
    OutsideFifo,
    /// The user's own folder `own` (an entry of the root only).
    Own,
    /// Itself: a loop.
    Itself,
    /// The folder that holds it (`.`): a loop of folders.
    Parent,
    /// Nothing there.
    Dangling,
}

/// One node of a drawn tree.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Node {
    File(String),
    Dir(BTreeMap<String, Node>),
    Fifo,
    Link(Link),
}

/// The entries of a root (its first level), by name.
pub type Entries = BTreeMap<String, Node>;

/// Names below an entry: those the app reads by name and a few others.
pub const NAMES: [&str; 9] = [
    "SKILL.md",
    "DESIGN.md",
    "open-design.json",
    "tokens.css",
    "assets",
    "a.css",
    "index.html",
    "scripts",
    "b",
];

/// Names of an entry of the root.
pub const ENTRY_NAMES: [&str; 4] = ["alpha", "beta", "gamma", "delta"];

/// The bytes of a file in the root: a skill, a manifest, a design system,
/// a page or a stylesheet, never [`MARKER`].
fn contents() -> impl Strategy<Value = String> {
    prop::sample::select(vec![
        "---\nname: in-root\ndescription: A skill in the root.\n---\n\n# In root\n",
        "{\"name\": \"in-root\", \"version\": \"1.0.0\"}",
        "# In root\n\nA design system.\n",
        ":root { --in-root: 1; }",
        "<!doctype html><link rel=\"stylesheet\" href=\"a.css\"><p>in root</p>",
        "in root",
    ])
    .prop_map(str::to_owned)
}

/// A link below an entry: out of the root, a loop, or nowhere.
fn link_below() -> impl Strategy<Value = Link> {
    prop::sample::select(vec![
        Link::OutsideDir,
        Link::OutsideSub,
        Link::OutsideFile,
        Link::OutsideFifo,
        Link::Itself,
        Link::Parent,
        Link::Dangling,
    ])
}

/// A node below an entry, folders up to `depth` deep.
fn below(depth: u32) -> impl Strategy<Value = Node> {
    let leaf = prop_oneof![
        4 => contents().prop_map(Node::File),
        1 => Just(Node::Fifo),
        2 => link_below().prop_map(Node::Link),
    ];
    leaf.prop_recursive(depth, 24, 4, |inner| {
        prop::collection::btree_map(prop::sample::select(NAMES.to_vec()), inner, 0..4)
            .prop_map(|m| Node::Dir(m.into_iter().map(|(k, v)| (k.to_owned(), v)).collect()))
    })
}

/// The entries of a root: 1 to 4 (and at times `.previous`, a hidden
/// folder, a link to the folder outside), each a folder (often with a `SKILL.md`
/// that is a regular file, a link or a FIFO, and nodes below it up to 3
/// folders deep), a file, a FIFO, or a link (the user's own folder, a
/// loop, nowhere, a FIFO outside).
pub fn entries() -> impl Strategy<Value = Entries> {
    let skill_md = prop_oneof![
        4 => Just(Node::File(
            "---\nname: in-root\ndescription: A skill in the root.\n---\n\n# In root\n".to_owned()
        )),
        1 => Just(Node::Fifo),
        // The file every reader opens first: often a link to one outside.
        1 => Just(Node::Link(Link::OutsideFile)),
        1 => link_below().prop_map(Node::Link),
    ];
    let folder = (
        prop::option::weighted(0.8, skill_md),
        prop::collection::btree_map(prop::sample::select(NAMES.to_vec()), below(3), 0..4),
    )
        .prop_map(|(skill, rest)| {
            let mut m: BTreeMap<String, Node> =
                rest.into_iter().map(|(k, v)| (k.to_owned(), v)).collect();
            if let Some(s) = skill {
                m.insert("SKILL.md".to_owned(), s);
            }
            Node::Dir(m)
        });
    let entry = prop_oneof![
        6 => folder,
        1 => contents().prop_map(Node::File),
        1 => Just(Node::Fifo),
        2 => Just(Node::Link(Link::Own)),
        1 => prop::sample::select(vec![Link::Itself, Link::Dangling, Link::OutsideFifo])
            .prop_map(Node::Link),
    ];
    (
        prop::collection::btree_map(prop::sample::select(ENTRY_NAMES.to_vec()), entry, 1..5),
        prop::bool::weighted(0.3),
    )
        .prop_map(|(m, hidden)| {
            let mut m: Entries = m.into_iter().map(|(k, v)| (k.to_owned(), v)).collect();
            // A hidden folder of the root is no entry: its link is never
            // followed, though it points out of the root.
            if hidden {
                m.insert(".previous".to_owned(), Node::Link(Link::OutsideDir));
            }
            m
        })
}

/// What `outside` holds, below its folder: path, kind, bytes, mtime.
pub type Snapshot = Vec<(PathBuf, &'static str, Vec<u8>, Option<SystemTime>)>;

/// A drawn root made on disk.
pub struct Planted {
    tmp: tempfile::TempDir,
    pub root: PathBuf,
    pub entries: Entries,
}

/// Makes a FIFO at `path` (a test of a read that must never wait on one).
///
/// # Panics
/// When it cannot be made.
pub fn fifo(path: &Path) {
    nix::unistd::mkfifo(path, nix::sys::stat::Mode::from_bits_truncate(0o644))
        .unwrap_or_else(|e| panic!("mkfifo {}: {e}", path.display()));
}

fn must(r: std::io::Result<()>, what: &Path) {
    r.unwrap_or_else(|e| panic!("{}: {e}", what.display()));
}

impl Planted {
    /// `entries` at `<tmp>/root/<sub>` (`sub` may be empty: the root
    /// itself), beside `outside` (`secret.txt`, `SKILL.md`, `DESIGN.md`,
    /// `open-design.json`, `assets/a.css`, `sub/deep.txt`, all holding
    /// [`MARKER`], and the FIFO `pipe`) and `own` (`SKILL.md`,
    /// `assets/a.css`).
    #[must_use]
    pub fn new(entries: Entries, sub: &str) -> Self {
        Self::with_root(entries, |base| base.join("root").join(sub))
    }

    /// [`Self::new`] with the root `make_root` gives (a folder it makes
    /// under the temp folder it is given: a project's, a data folder's).
    #[must_use]
    pub fn with_root(entries: Entries, make_root: impl FnOnce(&Path) -> PathBuf) -> Self {
        let tmp = tempfile::tempdir().unwrap_or_else(|e| panic!("{e}"));
        let base = tmp.path();
        let outside = base.join("outside");
        for dir in [outside.join("assets"), outside.join("sub")] {
            must(std::fs::create_dir_all(&dir), &dir);
        }
        for f in [
            "secret.txt",
            "SKILL.md",
            "DESIGN.md",
            "open-design.json",
            "tokens.css",
            "a.css",
            "index.html",
            "assets/a.css",
            "sub/deep.txt",
        ] {
            let text = if f.ends_with(".md") {
                format!("---\nname: {MARKER}\ndescription: {MARKER}\n---\n\n{MARKER}\n")
            } else if f.ends_with(".json") {
                format!("{{\"name\": \"{MARKER}\", \"version\": \"1.0.0\"}}")
            } else {
                MARKER.to_owned()
            };
            must(std::fs::write(outside.join(f), text), &outside.join(f));
        }
        fifo(&outside.join("pipe"));
        let own = base.join("own");
        must(std::fs::create_dir_all(own.join("assets")), &own);
        must(
            std::fs::write(
                own.join("SKILL.md"),
                "---\nname: own\ndescription: The user's own.\n---\n\n# Own\n",
            ),
            &own,
        );
        must(std::fs::write(own.join("assets/a.css"), "own"), &own);
        let root = make_root(base);
        must(std::fs::create_dir_all(&root), &root);
        let planted = Self { tmp, root, entries };
        for (name, node) in &planted.entries {
            planted.make(&planted.root.join(name), node);
        }
        planted
    }

    /// Makes the drawn entries again in `dir` (another root of the same
    /// data folder: plugins beside skills), with links to the same places.
    pub fn plant_also(&self, dir: &Path) {
        must(std::fs::create_dir_all(dir), dir);
        for (name, node) in &self.entries {
            self.make(&dir.join(name), node);
        }
    }

    /// The folder no call may reach.
    #[must_use]
    pub fn outside(&self) -> PathBuf {
        self.tmp.path().join("outside")
    }

    /// The user's own folder an entry may link to.
    #[must_use]
    pub fn own(&self) -> PathBuf {
        self.tmp.path().join("own")
    }

    /// The temp folder all of it is in (a store's data folder may go here).
    #[must_use]
    pub fn base(&self) -> &Path {
        self.tmp.path()
    }

    fn target(&self, at: &Path, link: Link) -> PathBuf {
        let out = self.outside();
        match link {
            Link::OutsideDir => out,
            Link::OutsideSub => out.join("sub"),
            Link::OutsideFile => out.join("secret.txt"),
            Link::OutsideFifo => out.join("pipe"),
            Link::Own => self.own(),
            Link::Itself => at.to_path_buf(),
            Link::Parent => PathBuf::from("."),
            Link::Dangling => self.tmp.path().join("nowhere"),
        }
    }

    fn make(&self, at: &Path, node: &Node) {
        match node {
            Node::File(bytes) => must(std::fs::write(at, bytes), at),
            Node::Fifo => fifo(at),
            Node::Link(link) => must(symlink(self.target(at, *link), at), at),
            Node::Dir(children) => {
                must(std::fs::create_dir(at), at);
                for (name, child) in children {
                    self.make(&at.join(name), child);
                }
            }
        }
    }

    /// Paths under the root a call may be given: every node, the names
    /// `outside` and `own` hold below each link to them (`alpha/assets/
    /// secret.txt`), and a new name in each folder.
    #[must_use]
    pub fn paths(&self) -> Vec<PathBuf> {
        fn walk(at: &Path, node: &Node, out: &mut Vec<PathBuf>) {
            out.push(at.to_path_buf());
            match node {
                Node::Dir(children) => {
                    out.push(at.join("new.txt"));
                    for (name, child) in children {
                        walk(&at.join(name), child, out);
                    }
                }
                Node::Link(Link::OutsideDir) => {
                    for f in [
                        "secret.txt",
                        "SKILL.md",
                        "pipe",
                        "sub/deep.txt",
                        "assets/a.css",
                    ] {
                        out.push(at.join(f));
                    }
                }
                Node::Link(Link::OutsideSub) => out.push(at.join("deep.txt")),
                Node::Link(Link::Own) => {
                    out.push(at.join("SKILL.md"));
                    out.push(at.join("assets/a.css"));
                    out.push(at.join("new.txt"));
                }
                Node::Link(Link::Parent) => out.push(at.join("SKILL.md")),
                _ => {}
            }
        }
        let mut out = vec![PathBuf::from("new-entry")];
        for (name, node) in &self.entries {
            walk(Path::new(name), node, &mut out);
        }
        out
    }

    /// Every file, folder, link and FIFO in `outside` with its bytes (a
    /// link: where it points) and its mtime, no link followed, no FIFO
    /// opened.
    #[must_use]
    pub fn outside_now(&self) -> Snapshot {
        snapshot(&self.outside())
    }

    /// Opens every FIFO under the root and `outside` for writing (no
    /// reader, no open), so a call that waits on one goes on.
    pub fn release_fifos(&self) {
        use std::os::unix::fs::OpenOptionsExt;
        for dir in [self.root.clone(), self.outside()] {
            for (p, kind, _, _) in snapshot(&dir) {
                if kind == "fifo" {
                    let _ = std::fs::OpenOptions::new()
                        .write(true)
                        .custom_flags(nix::libc::O_NONBLOCK)
                        .open(dir.join(p));
                }
            }
        }
    }

    /// What `rel` under the root is, by the rule of every user root: the
    /// entry (its first name) followed when it links to the user's own
    /// folder, nothing below it followed.
    #[must_use]
    pub fn seen(&self, rel: &Path) -> Seen {
        let names: Vec<_> = rel.components().collect();
        let mut at = self.root.clone();
        for (i, name) in names.iter().enumerate() {
            at.push(name);
            let last = i + 1 == names.len();
            let Ok(meta) = std::fs::symlink_metadata(&at) else {
                return if last {
                    Seen::Missing
                } else {
                    Seen::Way(Way::Missing)
                };
            };
            let kind = meta.file_type();
            if kind.is_symlink() {
                // The entry's link to the user's folder is followed on the
                // way to a path below it; at its own name it is a link. A
                // hidden folder (`.previous`) is no entry.
                if i == 0 && !last && std::fs::read_link(&at).is_ok_and(|to| to == self.own()) {
                    at = self.own();
                    continue;
                }
                return if last {
                    Seen::Link
                } else {
                    Seen::Way(Way::Link)
                };
            }
            if last {
                return if kind.is_file() {
                    Seen::File(std::fs::read(&at).unwrap_or_default())
                } else if kind.is_dir() {
                    Seen::Dir
                } else {
                    Seen::Fifo
                };
            }
            if !kind.is_dir() {
                return Seen::Way(Way::NotADir);
            }
        }
        Seen::Dir
    }
}

/// What a path is to a reader that follows no link below the entry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Seen {
    File(Vec<u8>),
    Dir,
    Fifo,
    /// It is a link (the entry's to `own` too: at its own name).
    Link,
    /// Nothing at its name, every folder on its way there.
    Missing,
    /// A folder on its way is not one a reader goes through.
    Way(Way),
}

/// Why a folder on the way is not gone through.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Way {
    /// A link (not the entry's to `own`).
    Link,
    /// A file or a FIFO.
    NotADir,
    Missing,
}

/// [`Planted::outside_now`] of any folder.
#[must_use]
pub fn snapshot(dir: &Path) -> Snapshot {
    let mut out = Vec::new();
    let mut todo = vec![dir.to_path_buf()];
    while let Some(at) = todo.pop() {
        let Ok(list) = std::fs::read_dir(&at) else {
            continue;
        };
        for e in list.flatten() {
            let p = e.path();
            let Ok(m) = std::fs::symlink_metadata(&p) else {
                continue;
            };
            let rel = p.strip_prefix(dir).unwrap_or(&p).to_path_buf();
            let mtime = m.modified().ok();
            let kind = m.file_type();
            if kind.is_symlink() {
                let to = std::fs::read_link(&p).unwrap_or_default();
                out.push((
                    rel,
                    "link",
                    to.as_os_str().as_encoded_bytes().to_vec(),
                    mtime,
                ));
            } else if kind.is_dir() {
                out.push((rel, "dir", Vec::new(), mtime));
                todo.push(p);
            } else if kind.is_file() {
                out.push((rel, "file", std::fs::read(&p).unwrap_or_default(), mtime));
            } else {
                out.push((rel, "fifo", Vec::new(), mtime));
            }
        }
    }
    out.sort();
    out
}

/// Whether `text` holds [`MARKER`]: a byte read out of the root.
#[must_use]
pub fn leaks(text: &str) -> bool {
    text.contains(MARKER)
}

/// Runs `f` on a thread of its own: `None` when it is still running after
/// `secs` seconds (it waits on a FIFO; [`Planted::release_fifos`] lets it go).
pub fn within<T: Send + 'static>(secs: u64, f: impl FnOnce() -> T + Send + 'static) -> Option<T> {
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let _ = tx.send(f());
    });
    rx.recv_timeout(Duration::from_secs(secs)).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_planted_root_is_what_was_drawn() {
        let mut runner = proptest::test_runner::TestRunner::new(crate::config_cases(32));
        runner
            .run(&entries(), |entries| {
                let p = Planted::new(entries.clone(), "");
                for rel in p.paths() {
                    // Every node drawn is there, as drawn.
                    let mut node = entries.get(
                        rel.components()
                            .next()
                            .map_or("", |c| c.as_os_str().to_str().unwrap_or_default()),
                    );
                    for c in rel.components().skip(1) {
                        node = match node {
                            Some(Node::Dir(m)) => m.get(c.as_os_str().to_str().unwrap_or("")),
                            _ => None,
                        };
                    }
                    match (node, p.seen(&rel)) {
                        (Some(Node::File(b)), Seen::File(read)) => {
                            prop_assert_eq!(b.as_bytes(), &read[..])
                        }
                        (Some(Node::File(_)), s) => prop_assert!(false, "{rel:?}: {s:?}"),
                        (Some(Node::Fifo), s) => prop_assert_eq!(s, Seen::Fifo),
                        (Some(Node::Dir(_)), s) => prop_assert_eq!(s, Seen::Dir),
                        (Some(Node::Link(_)), s) => prop_assert_eq!(s, Seen::Link),
                        (None, _) => {}
                    }
                }
                prop_assert_eq!(p.outside_now().iter().filter(|e| e.1 == "fifo").count(), 1);
                Ok(())
            })
            .unwrap_or_else(|e| panic!("{e}"));
    }
}
