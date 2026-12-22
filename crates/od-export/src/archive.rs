//! ZIP of a project (or one folder of it), written to a non-seekable sink so
//! the HTTP layer can stream it.

use std::fs::File;
use std::io::{self, Write};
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
/// put there meanwhile. An entry it has no file for is left out (a build tool
/// writes `dist` again).
///
/// # Errors
/// I/O or zip errors, and `open`'s.
pub fn write_zip<W: Write, T>(
    out: W,
    entries: &[(String, T)],
    open: impl Fn(&T) -> io::Result<Option<File>>,
) -> io::Result<W> {
    let mut zip = ZipWriter::new_stream(out);
    for (name, at) in entries {
        // Opened before its entry starts: an entry cannot be taken back.
        let Some(mut file) = open(at)? else {
            continue;
        };
        let method = if is_compressed(name) {
            zip::CompressionMethod::Stored
        } else {
            zip::CompressionMethod::Deflated
        };
        let options = SimpleFileOptions::default()
            .compression_method(method)
            .large_file(file.metadata()?.len() >= u64::from(u32::MAX));
        zip.start_file(name.as_str(), options)
            .map_err(io::Error::other)?;
        io::copy(&mut file, &mut zip)?;
    }
    Ok(zip.finish().map_err(io::Error::other)?.into_inner())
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
    use std::io::{Cursor, Read};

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
    fn a_file_deleted_meanwhile_is_left_out_and_the_zip_is_whole() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("b.css"), "b{}").unwrap();
        let entries = ["a.js", "b.css"].map(|n| (n.to_owned(), dir.path().join(n)));
        let sink = write_zip(Sink(Vec::new()), &entries, open).unwrap();
        let zip = zip::ZipArchive::new(Cursor::new(sink.0)).unwrap();
        let names: Vec<_> = zip.file_names().map(|n| n.unwrap().into_owned()).collect();
        assert_eq!(names, ["b.css"]);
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
