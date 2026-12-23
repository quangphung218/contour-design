//! ZIP of a project (or one folder of it), written to a non-seekable sink so
//! the HTTP layer can stream it.

use od_contracts::name_key;
use std::fs::File;
use std::io::{self, Read, Write};
use zip::ZipWriter;
use zip::write::SimpleFileOptions;

/// Already-compressed formats are stored, everything else deflated.
fn is_compressed(name: &str) -> bool {
    let ext = name
        .rsplit_once('.')
        .map_or("", |(_, e)| e)
        .to_ascii_lowercase();
    matches!(
        ext.as_str(),
        "png"
            | "jpg"
            | "jpeg"
            | "gif"
            | "webp"
            | "avif"
            | "zip"
            | "gz"
            | "mp4"
            | "webm"
            | "mov"
            | "mp3"
            | "m4a"
            | "woff"
            | "woff2"
            | "pdf"
            | "pptx"
            | "docx"
            | "xlsx"
    )
}

/// Writes `entries` (`zip name`, what `open` takes) as a ZIP to `out`. Each
/// is opened only when its turn comes, long after the list was made when the
/// client reads slowly: so `open` says what may be read, following no link
/// put there meanwhile. An entry it has no file for (a build tool writes
/// `dist` again, a folder gets a new name) is left out and named in a last
/// entry, [`NOT_IN_ZIP`]: no header can tell it any more. Each is read up to
/// the length it has when opened: `out` may be one of them (`od export … -o -
/// > backup.zip` in the project's folder), which would never end.
///
/// # Errors
/// I/O or zip errors, and `open`'s.
pub fn write_zip<W: Write, T>(
    out: W,
    entries: &[(String, T)],
    open: impl Fn(&T) -> io::Result<Option<File>>,
) -> io::Result<W> {
    let mut zip = ZipWriter::new_stream(out);
    let mut gone = Vec::new();
    for (name, at) in entries {
        // Opened before its entry starts: an entry cannot be taken back.
        let Some(file) = open(at)? else {
            gone.push(name.as_str());
            continue;
        };
        let method = if is_compressed(name) {
            zip::CompressionMethod::Stored
        } else {
            zip::CompressionMethod::Deflated
        };
        let len = file.metadata()?.len();
        let options = SimpleFileOptions::default()
            .compression_method(method)
            .large_file(len >= u64::from(u32::MAX));
        zip.start_file(name.as_str(), options)
            .map_err(io::Error::other)?;
        io::copy(&mut file.take(len), &mut zip)?;
    }
    if !gone.is_empty() {
        zip.start_file(note_name(entries), SimpleFileOptions::default())
            .map_err(io::Error::other)?;
        writeln!(
            zip,
            "These files were moved, renamed or deleted while this ZIP was made, so they are not in it:\n"
        )?;
        for name in gone {
            writeln!(zip, "{name}")?;
        }
    }
    Ok(zip.finish().map_err(io::Error::other)?.into_inner())
}

/// The entry that names what was gone when its turn came ([`write_zip`]).
pub const NOT_IN_ZIP: &str = "NOT-IN-THIS-ZIP.txt";

/// [`NOT_IN_ZIP`], numbered past a file of the user's own of that name (in
/// any case: unpacked on macOS or Windows, one would replace the other). In
/// the one folder that holds every entry, if there is one: Import ZIP takes
/// such a folder for the project itself.
fn note_name<T>(entries: &[(String, T)]) -> String {
    let taken = |n: &str| entries.iter().any(|(e, _)| name_key(e) == name_key(n));
    let folder = entries
        .first()
        .and_then(|(e, _)| e.find('/').map(|at| &e[..=at]))
        .filter(|folder| entries.iter().all(|(e, _)| e.starts_with(folder)))
        .unwrap_or_default();
    let mut name = format!("{folder}{NOT_IN_ZIP}");
    let mut n = 1;
    while taken(&name) {
        n += 1;
        name = format!("{folder}NOT-IN-THIS-ZIP ({n}).txt");
    }
    name
}

/// Keeps file names ASCII-safe for `Content-Disposition` while the
/// `filename*` form carries the real name. A cut mark (`…`, `...`) is left
/// out: a project named from a long brief ends in one, and a file called
/// `Deck 5 slide … Sli….zip` reads as a name cut short. The word a final
/// cut mark ends (`Sli…`, cut mid-way) goes too, unless it is the only one:
/// `Deck 5 slide.zip`.
#[must_use]
pub fn sanitize_filename(raw: &str) -> String {
    let raw = raw.trim();
    let cut_short = raw.ends_with('…') || raw.ends_with("...");
    let uncut = raw.replace("...", " ").replace('…', " ");
    let mut words: Vec<&str> = uncut.split_whitespace().collect();
    if cut_short && words.len() > 1 {
        words.pop();
    }
    let cleaned: String = words
        .join(" ")
        .chars()
        .map(|c| match c {
            '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|' => '-',
            c if c.is_control() => '-',
            c => c,
        })
        .collect();
    let cleaned = cleaned.trim_matches(['.', ' ', '-']).to_owned();
    cleaned.chars().take(120).collect()
}

/// `attachment; filename="ascii"; filename*=UTF-8''percent-encoded`.
#[must_use]
pub fn content_disposition(filename: &str) -> String {
    let ascii: String = filename
        .chars()
        .map(|c| {
            if (' '..='~').contains(&c) && c != '"' {
                c
            } else {
                '_'
            }
        })
        .collect();
    let mut encoded = String::new();
    for b in filename.bytes() {
        if b.is_ascii_alphanumeric() || b"-._~".contains(&b) {
            encoded.push(char::from(b));
        } else {
            encoded.push_str(&format!("%{b:02X}"));
        }
    }
    format!("attachment; filename=\"{ascii}\"; filename*=UTF-8''{encoded}")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    fn open(path: &std::path::PathBuf) -> io::Result<Option<File>> {
        Ok(File::open(path).ok())
    }

    /// A sink without `Seek`, like the HTTP body channel.
    struct Sink(Vec<u8>);
    impl Write for Sink {
        fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
            self.0.extend_from_slice(buf);
            Ok(buf.len())
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    #[test]
    fn streams_readable_zip() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("index.html"), "<h1>hi</h1>").unwrap();
        std::fs::write(dir.path().join("a.png"), [0u8; 64]).unwrap();
        let entries = vec![
            ("index.html".to_owned(), dir.path().join("index.html")),
            ("img/a.png".to_owned(), dir.path().join("a.png")),
        ];
        let sink = write_zip(Sink(Vec::new()), &entries, open).unwrap();
        let mut zip = zip::ZipArchive::new(Cursor::new(sink.0)).unwrap();
        let mut html = String::new();
        zip.by_name("index.html")
            .unwrap()
            .read_to_string(&mut html)
            .unwrap();
        assert_eq!(html, "<h1>hi</h1>");
        assert_eq!(zip.by_name("img/a.png").unwrap().size(), 64);
    }

    #[test]
    fn a_file_gone_meanwhile_is_named_in_the_zip_and_the_zip_is_whole() {
        let dir = tempfile::tempdir().unwrap();
        let own = "not-in-this-zip.txt";
        std::fs::create_dir(dir.path().join("site")).unwrap();
        for name in ["b.css", own, "site/b.css"] {
            std::fs::write(dir.path().join(name), "mine").unwrap();
        }
        let in_folder = "site/NOT-IN-THIS-ZIP.txt";
        for (list, note, gone) in [
            (&["a.js", "b.css", "c.js"][..], NOT_IN_ZIP, "a.js\nc.js"),
            (&["a.js", own], "NOT-IN-THIS-ZIP (2).txt", "a.js"),
            (&["site/a.js", "site/b.css"], in_folder, "site/a.js"),
            (&["site/a.js", "b.css"], NOT_IN_ZIP, "site/a.js"),
        ] {
            let entries: Vec<_> = list
                .iter()
                .map(|n| ((*n).to_owned(), dir.path().join(n)))
                .collect();
            let sink = write_zip(Sink(Vec::new()), &entries, open).unwrap();
            let mut zip = zip::ZipArchive::new(Cursor::new(sink.0)).unwrap();
            assert_eq!(zip.len(), 2, "{list:?}");
            let mut said = String::new();
            zip.by_name(note)
                .unwrap()
                .read_to_string(&mut said)
                .unwrap();
            assert!(said.ends_with(&format!(":\n\n{gone}\n")), "{said}");
        }
    }

    /// `od export … -o - > backup.zip` in the project's folder: the ZIP is
    /// one of its own entries and grows as it is read. It ends.
    #[test]
    fn a_zip_written_into_a_file_it_holds_ends() {
        /// Appends to a file, up to a limit: a ZIP that reads on would fill
        /// the disk.
        struct Appended(File, usize);
        impl Write for Appended {
            fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
                self.1 = self
                    .1
                    .checked_sub(buf.len())
                    .ok_or_else(|| io::Error::other("it reads what it writes"))?;
                self.0.write(buf)
            }
            fn flush(&mut self) -> io::Result<()> {
                self.0.flush()
            }
        }
        let dir = tempfile::tempdir().unwrap();
        let own = dir.path().join("backup.zip");
        std::fs::write(&own, [7; 1 << 16]).unwrap();
        let out = File::options().append(true).open(&own).unwrap();
        let entries = [("backup.zip".to_owned(), own)];
        write_zip(Appended(out, 1 << 20), &entries, open).unwrap();
    }

    #[test]
    fn disposition_has_ascii_fallback() {
        assert_eq!(
            content_disposition("Bản đồ.zip"),
            "attachment; filename=\"B_n __.zip\"; filename*=UTF-8''B%E1%BA%A3n%20%C4%91%E1%BB%93.zip"
        );
        assert_eq!(sanitize_filename(" a/b:c. "), "a-b-c");
    }

    #[test]
    fn a_name_cut_short_loses_its_cut_marks() {
        assert_eq!(sanitize_filename("Deck 5 slide … Sli…"), "Deck 5 slide");
        assert_eq!(
            sanitize_filename("Tea shop for Hanoi st... "),
            "Tea shop for Hanoi"
        );
        assert_eq!(sanitize_filename("Deck … about tea"), "Deck about tea");
        assert_eq!(sanitize_filename("Landing…"), "Landing");
        assert_eq!(sanitize_filename("…"), "");
        assert_eq!(sanitize_filename("v1.2 final"), "v1.2 final");
    }
}
