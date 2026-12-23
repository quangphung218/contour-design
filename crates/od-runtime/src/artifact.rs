//! `<artifact>` blocks in plain-text answers become project files (spec
//! 2.3 "plain"). Which blocks count is [`od_contracts::artifact`]'s, shared
//! with the chat, which leaves them out of the prose.

use std::path::{Path, PathBuf};

/// One block, ready to be written.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Artifact {
    pub identifier: String,
    pub title: String,
    pub artifact_type: String,
    pub content: String,
    /// `<identifier or title, slugged>.<ext>`; unique within one answer.
    pub file_name: String,
}

impl Artifact {
    /// What the block is called: its identifier, else its title.
    #[must_use]
    pub fn label(&self) -> &str {
        od_contracts::artifact::label(&self.identifier, &self.title).trim()
    }
}

/// Every well-formed block of `text`, in order.
#[must_use]
pub fn extract(text: &str) -> Vec<Artifact> {
    od_contracts::artifact::blocks(text)
        .whole
        .into_iter()
        .map(|b| Artifact {
            content: text[b.content].to_owned(),
            identifier: b.identifier,
            title: b.title,
            artifact_type: b.artifact_type,
            file_name: b.file_name,
        })
        .collect()
}

/// Writes each artifact into `dir`, replacing a file of the same name (the
/// next turn's `index.html` updates the preview). For an agent that reads
/// the project's files itself; an API-key run writes through
/// [`crate::pages::write`]. Returns the paths written.
///
/// # Errors
/// The first write error.
pub fn persist(dir: &Path, artifacts: &[Artifact]) -> std::io::Result<Vec<PathBuf>> {
    let mut written = Vec::with_capacity(artifacts.len());
    for a in artifacts {
        let path = dir.join(&a.file_name);
        write_no_follow(&path, a.content.as_bytes())?;
        written.push(path);
    }
    Ok(written)
}

/// Writes `path` but refuses a symlink there: an imported folder (or an
/// earlier run) may have linked `index.html` to a file outside the project.
fn write_no_follow(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create(true).truncate(true);
    // The open itself fails (ELOOP) on a symlink: no check-then-open gap.
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(nix::libc::O_NOFOLLOW);
    }
    #[cfg(not(unix))]
    if std::fs::symlink_metadata(path).is_ok_and(|m| m.file_type().is_symlink()) {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            format!("{} is a symlink", path.display()),
        ));
    }
    options.open(path)?.write_all(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    #[test]
    fn persist_never_writes_through_a_symlink() {
        let tmp = tempfile::tempdir().unwrap();
        let outside = tmp.path().join("outside.txt");
        std::fs::write(&outside, "keep me").unwrap();
        let project = tmp.path().join("project");
        std::fs::create_dir(&project).unwrap();
        std::os::unix::fs::symlink(&outside, project.join("index.html")).unwrap();
        let artifacts =
            extract("<artifact identifier=\"index\" type=\"text/html\"><p>x</p></artifact>");
        assert_eq!(artifacts[0].file_name, "index.html");
        assert!(persist(&project, &artifacts).is_err());
        assert_eq!(std::fs::read_to_string(&outside).unwrap(), "keep me");
    }

    #[test]
    fn extracts_typed_and_html_blocks() {
        let text = "Here you go.\n<artifact identifier=\"index\" type=\"text/html\" title=\"Home\">\
                    <!doctype html><p>a > b</p></artifact>\n\
                    <artifact title='Brand Notes' type=\"markdown\">\n# Notes\n</artifact>\n\
                    <artifact title=\"x\">\n<html></html></artifact>";
        let got = extract(text);
        let names: Vec<&str> = got.iter().map(|a| a.file_name.as_str()).collect();
        assert_eq!(names, ["index.html", "brand-notes.md", "x.html"]);
        assert_eq!(got[0].content, "<!doctype html><p>a > b</p>");
    }

    #[test]
    fn ignores_code_unknown_types_and_fake_tags() {
        let text = "```html\n<artifact type=\"html\">no</artifact>\n```\n\
                    Use `<artifact type=\"html\">x</artifact>` like this.\n\
                    <artifacts>no</artifacts>\n\
                    <artifact type=\"application/json\">{}</artifact>\n\
                    <artifact type=\"html\">unterminated";
        assert!(extract(text).is_empty());
    }

    #[test]
    fn duplicate_names_get_a_suffix_and_slugs_are_safe() {
        let text = "<artifact identifier=\"../../etc/passwd\" type=\"css\">a</artifact>\
                    <artifact identifier=\"../../etc/passwd\" type=\"css\">b</artifact>";
        let got = extract(text);
        assert_eq!(got[0].file_name, "etc-passwd.css");
        assert_eq!(got[1].file_name, "etc-passwd-2.css");
    }
}
