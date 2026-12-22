//! Finds the project files a page's scripts name, for the one-file HTML
//! export (#661): `<img src="${item.img}">` loads nothing beside the
//! exported file. The scripts are read as text, not run and not parsed: a
//! quote inside a comment or a regular expression would put a parser of
//! strings out of step for the rest of the file. So a file only named in a
//! caption is found too, and one whose name comes from elsewhere is not.

use crate::standalone::{Reference, classify, normalize};
use regex::Regex;
use std::collections::{BTreeSet, HashSet};
use std::sync::LazyLock;

/// Extensions of what a page loads. Pages (`.html`) are left out: a script
/// names one to link to it.
const LOADED: &[&str] = &[
    "png", "jpg", "jpeg", "gif", "webp", "avif", "svg", "ico", "bmp", "mp4", "webm", "mov", "m4v",
    "mp3", "wav", "ogg", "m4a", "aac", "flac", "woff", "woff2", "ttf", "otf", "json", "csv", "txt",
    "md", "xml", "css", "js", "mjs", "wasm", "glb", "gltf", "pdf", "vtt",
];

/// Longest text taken for a path.
const MAX_PATH_BYTES: usize = 1_024;

/// `img/${x}.png`, `img/a-${x}-${y}@2x.png`: the text before the first
/// `${…}` and after the last.
#[allow(clippy::unwrap_used)] // literal pattern
static TEMPLATE_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r#"([^"'`\s()<>=,;{}$]+)\$\{[^}`]*\}(?:[^"'`\s()<>,;{}$]*\$\{[^}`]*\})*([^"'`\s()<>,;{}$]*)"#,
    )
    .unwrap()
});

/// `'img/' + x + '.png'`: the text before the first quote and the start of
/// the string after `x`.
#[allow(clippy::unwrap_used)] // literal pattern
static CONCAT_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"([^"'`\s()<>=,;]+)["'`]\s*\+\s*[^"'`\n;]+\+\s*["'`]([^"'`\s()<>,;]*)"#).unwrap()
});

/// What the scripts of a page name, before it is compared with the files
/// there are.
#[derive(Default)]
pub(crate) struct ScriptRefs {
    /// Paths written whole, resolved from the page's folder.
    paths: BTreeSet<String>,
    /// File names written alone (`tea.png`), which a script may put behind
    /// one of `dirs`.
    names: BTreeSet<String>,
    /// The last folder of every path written (`img` of `img/`).
    dirs: BTreeSet<String>,
    /// Start and end of the paths a script puts together around a value.
    built: BTreeSet<(String, String)>,
    /// The same for a path that starts with a value too (`${CDN}/${id}.png`,
    /// `base + '/img/' + id + '.png'`): the start as written, whose folder
    /// is not known, nor whether it is one of the project.
    after_value: BTreeSet<(String, String)>,
}

impl ScriptRefs {
    pub(crate) fn is_empty(&self) -> bool {
        self.paths.is_empty() && self.built.is_empty() && self.after_value.is_empty()
    }

    /// Takes in `js`, whose paths are relative to `page_dir`.
    pub(crate) fn scan(&mut self, js: &str, page_dir: &str) {
        // JSON may write `/` as `\/`.
        let js = js.replace("\\/", "/");
        for line in js.lines() {
            if line.trim_start().starts_with("//") {
                continue;
            }
            for span in line.split(['"', '\'', '`', '(', ')', '<', '>']) {
                // Whole first: a file name may hold a space.
                self.note(span.trim(), page_dir);
                for word in span.split([' ', '\t', ',', ';', '=']) {
                    self.note(word, page_dir);
                }
            }
        }
        for re in [&*TEMPLATE_RE, &*CONCAT_RE] {
            for caps in re.captures_iter(&js) {
                let (start, end) = (&caps[1], &caps[2]);
                if !is_loaded(end) {
                    continue;
                }
                let end = bare(end).to_owned();
                let at = caps.get(1).map_or(0, |m| m.start());
                if follows_a_value(&js[..at]) {
                    self.after_value.insert((start.to_owned(), end));
                    continue;
                }
                match resolve_start(start, page_dir) {
                    // `./${id}.png` in the project's root: any file.
                    Some(s) if s.is_empty() => {
                        self.after_value.insert((s, end));
                    }
                    Some(s) => {
                        self.built.insert((s, end));
                    }
                    None => {}
                }
            }
        }
    }

    fn note(&mut self, text: &str, page_dir: &str) {
        if text.is_empty() || text.len() > MAX_PATH_BYTES {
            return;
        }
        if let Some((dirs, _)) = text.rsplit_once('/')
            && let Some(dir) = dirs.rsplit('/').next().filter(|d| !d.is_empty())
            && !self.dirs.contains(dir)
        {
            self.dirs.insert(dir.to_owned());
        }
        if !is_loaded(text) {
            return;
        }
        if let Ok(Reference::Local { path, .. }) = classify(text, page_dir) {
            self.paths.insert(path);
        }
        if !text.contains('/') {
            self.names.insert(bare(text).to_owned());
        }
    }

    /// The files of `all` the scripts name, sorted. One of which only the
    /// name and a folder are written apart is left out when `embedded` holds
    /// it: that is the weakest sign, and the page shows the file some other
    /// way. So is one that only fits a path of an unknown folder: the script
    /// may ask a server for it. Any other path put together is named all the
    /// same: what the script asks for is not in the export under that path.
    pub(crate) fn found_in(&self, all: &[String], embedded: &HashSet<String>) -> Vec<String> {
        let apart = |path: &str| {
            let (dir, name) = path.rsplit_once('/').unwrap_or(("", path));
            let folder = dir.rsplit('/').next().unwrap_or("");
            self.dirs.contains(folder) && self.names.contains(name)
        };
        let built = |path: &str| {
            self.built.iter().any(|(start, end)| {
                path.len() >= start.len() + end.len()
                    && path.starts_with(start.as_str())
                    && path.ends_with(end.as_str())
            })
        };
        let after_value = |path: &str| {
            self.after_value.iter().any(|(start, end)| {
                path.strip_suffix(end.as_str())
                    .is_some_and(|rest| holds_start(rest, start))
            })
        };
        let found: BTreeSet<&String> = all
            .iter()
            .filter(|p| {
                self.paths.contains(*p)
                    || built(p)
                    || (!embedded.contains(*p) && (apart(p) || after_value(p)))
            })
            .collect();
        found.into_iter().cloned().collect()
    }
}

/// `text` without its query and fragment.
fn bare(text: &str) -> &str {
    text.split(['?', '#']).next().unwrap_or("")
}

/// Whether `text` ends in an extension of [`LOADED`].
fn is_loaded(text: &str) -> bool {
    bare(text)
        .rsplit_once('.')
        .is_some_and(|(_, ext)| LOADED.iter().any(|l| l.eq_ignore_ascii_case(ext)))
}

/// Whether what comes after `before` in a script goes on from a value:
/// `${base}` in a template, or `base + '` before a string.
fn follows_a_value(before: &str) -> bool {
    before.ends_with('}')
        || before
            .strip_suffix(['"', '\'', '`'])
            .is_some_and(|b| b.trim_end().ends_with('+'))
}

/// Whether the path `rest` has `start` (`/img/photo-`) somewhere in it: from
/// a folder on when it starts with `/`.
fn holds_start(rest: &str, start: &str) -> bool {
    let tail = start.rsplit("../").next().unwrap_or(start);
    if start.starts_with('/') || tail.len() < start.len() {
        format!("/{rest}").contains(&format!("/{}", tail.trim_start_matches('/')))
    } else {
        rest.contains(tail)
    }
}

/// The start of a path (`img/photo-`) as project paths begin; `None` for
/// one elsewhere (`https://…`) or outside the project.
fn resolve_start(start: &str, page_dir: &str) -> Option<String> {
    let (dirs, name) = start.rsplit_once('/').unwrap_or(("", start));
    if start.contains(':') || start.starts_with("//") {
        return None;
    }
    let dir = if start.starts_with('/') {
        normalize(dirs)?
    } else {
        normalize(&format!("{page_dir}/{dirs}"))?
    };
    Some(if dir.is_empty() {
        name.to_owned()
    } else {
        format!("{dir}/{name}")
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const FILES: &[&str] = &[
        "deck/index.html",
        "deck/about.html",
        "deck/img/tea.png",
        "deck/img/my cup.png",
        "deck/img/photo-1.jpg",
        "deck/img/photo-2.jpg",
        "deck/img/unused.gif",
        "deck/other/tea.png",
        "deck/menu.json",
        "logo.svg",
    ];

    fn found(js: &str) -> Vec<String> {
        found_beside(js, &[])
    }

    fn found_beside(js: &str, embedded: &[&str]) -> Vec<String> {
        let mut refs = ScriptRefs::default();
        refs.scan(js, "deck");
        let all: Vec<String> = FILES.iter().map(|f| (*f).to_owned()).collect();
        refs.found_in(&all, &embedded.iter().map(|f| (*f).to_owned()).collect())
    }

    #[test]
    fn a_path_written_whole_is_found_in_any_string() {
        for js in [
            "const items = [{ t: 'Tea', img: 'img/tea.png' }];",
            r#"hero.style.backgroundImage = "url('img/tea.png')";"#,
            "el.innerHTML = `<img src=img/tea.png>`;",
            "el.innerHTML = '<img src=\"./img/tea.png?v=2\" alt=\"\">';",
            r#"{"img":"img\/tea.png"}"#,
            "// don't\nlet a = /[\"']/; pic.src = 'img/tea.png'",
        ] {
            assert_eq!(found(js), ["deck/img/tea.png"], "{js}");
        }
        assert_eq!(found("a.src = 'img/my cup.png'"), ["deck/img/my cup.png"]);
        assert_eq!(found("fetch('menu.json')"), ["deck/menu.json"]);
        assert_eq!(found("a.src = '../logo.svg'"), ["logo.svg"]);
    }

    #[test]
    fn a_path_put_together_is_found_by_its_parts() {
        let photos = ["deck/img/photo-1.jpg", "deck/img/photo-2.jpg"];
        for js in [
            "`<img src=\"img/photo-${i}.jpg\">`",
            "'img/photo-' + i + '.jpg'",
            "'<img src=\"img/photo-' + (i + 1) + '.jpg\">'",
        ] {
            assert_eq!(found(js), photos, "{js}");
        }
        for js in [
            "const f = ['tea.png']; pic.src = `img/${f[0]}`",
            "pic.src = 'img/' + 'tea.png'",
        ] {
            assert_eq!(found(js), ["deck/img/tea.png"], "{js}");
        }
        // Embedded elsewhere, the script still finds nothing.
        assert_eq!(
            found_beside("`img/photo-${i}.jpg`", &["deck/img/photo-1.jpg"]),
            photos
        );
        // Its name and folder apart, and the page has it embedded.
        assert_eq!(
            found_beside("a = 'img/x'; b = 'tea.png'", &["deck/img/tea.png"]),
            Vec::<String>::new()
        );
        // So does one named whole.
        assert_eq!(
            found_beside("a.src = 'img/tea.png'", &["deck/img/tea.png"]),
            ["deck/img/tea.png"]
        );
    }

    /// The script asks a server for its pictures, the page has its own
    /// embedded: nothing is missing. One the page does not hold is named,
    /// as the value may be a folder of the project.
    #[test]
    fn a_path_from_an_unknown_folder_names_no_embedded_file() {
        let embedded = [
            "deck/img/tea.png",
            "deck/img/my cup.png",
            "deck/other/tea.png",
            "deck/img/photo-1.jpg",
        ];
        for js in [
            "const CDN = 'https://cdn.example'; pic.src = `${CDN}/${id}.png`",
            "const CDN = 'https://cdn.example'; pic.src = CDN + '/' + id + '.png'",
            "pic.src = `${CDN}/img/${id}.png`",
            "pic.src = CDN + \"/img/\" + id + \".png\"",
            "pic.src = `${CDN}img/w-${w}/${id}.jpg`",
        ] {
            assert_eq!(found_beside(js, &embedded), Vec::<String>::new(), "{js}");
        }
        for js in [
            "pic.src = `${base}/img/photo-${i}.jpg`",
            "pic.src = base + 'img/photo-' + i + '.jpg'",
            "pic.src = `${base}/../img/photo-${i}.jpg`",
        ] {
            assert_eq!(
                found_beside(js, &embedded),
                ["deck/img/photo-2.jpg"],
                "{js}"
            );
        }
        assert_eq!(
            found_beside("pic.src = `${base}/mg/photo-${i}.jpg`", &[]),
            Vec::<String>::new()
        );
        // The page in the project's root, and any file of it.
        let mut refs = ScriptRefs::default();
        refs.scan("pic.src = `./${id}.png`", "");
        let all = ["a.png".to_owned(), "b.png".to_owned()];
        assert_eq!(
            refs.found_in(&all, &HashSet::from(["a.png".to_owned()])),
            ["b.png"]
        );
    }

    #[test]
    fn what_loads_nothing_of_the_project_is_not_found() {
        for js in [
            "location.href = 'about.html'",
            "a.src = 'https://cdn.example/img/tea.png'",
            "`https://cdn.example/img/photo-${i}.jpg`",
            "a.src = 'img/gone.png'",
            "a.src = '../../deck/img/tea.png'",
            "// a.src = 'img/tea.png'",
            "caption.textContent = 'tea.png'",
            "a.src = 'data:image/png;base64,AAAA'",
        ] {
            assert_eq!(found(js), Vec::<String>::new(), "{js}");
        }
    }
}
