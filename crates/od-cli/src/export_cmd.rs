//! `od export`: downloads an export from the daemon into a file.

use crate::client::{Client, Download};
use anyhow::Context;
use clap::{Args, ValueEnum};
use serde_json::json;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum Format {
    /// One self-contained HTML file.
    Html,
    /// Raster PDF, one page per slide (what you see; keeps CJK glyphs).
    Pdf,
    /// Vector PDF through the print pipeline.
    PdfVector,
    /// PowerPoint with one full-bleed image per slide.
    Pptx,
    /// PowerPoint with native text boxes, shapes and pictures.
    PptxEditable,
    /// PNG or JPEG: a slide, the stitched deck, or the full page.
    Image,
    /// ZIP of the project (or of --root).
    Zip,
    /// MP4 of a HyperFrames composition (needs Chrome and ffmpeg).
    Mp4,
}

#[derive(Debug, Args)]
pub struct ExportArgs {
    /// Project id.
    project: String,
    /// HTML entry file (default: the project's entry file). Not used by zip.
    file: Option<String>,
    #[arg(long, value_enum, default_value_t = Format::Html)]
    format: Format,
    /// Output path, or `-` for stdout (default: the server's file name in
    /// the current directory).
    #[arg(long, short, conflicts_with = "look")]
    out: Option<PathBuf>,
    /// Write under a new name into the agent turn's own folder
    /// (`$OD_LOOK_DIR`, outside the project, removed when the turn ends)
    /// and print the path: how an agent looks at its render.
    #[arg(long)]
    look: bool,
    /// Download name and PPTX title.
    #[arg(long)]
    title: Option<String>,
    /// Treat the file as a deck (default: detect slides).
    #[arg(long, conflicts_with = "page")]
    deck: bool,
    /// Treat the file as an ordinary page.
    #[arg(long)]
    page: bool,
    /// Image export: this slide (0-based) instead of the whole deck.
    #[arg(long)]
    index: Option<usize>,
    /// Image export format.
    #[arg(long, value_parser = ["png", "jpeg"])]
    image_format: Option<String>,
    /// Viewport width in CSS pixels (default 1920).
    #[arg(long)]
    width: Option<u32>,
    /// Viewport height in CSS pixels (default 1080).
    #[arg(long)]
    height: Option<u32>,
    /// Zip export: only this folder.
    #[arg(long)]
    root: Option<String>,
}

pub fn run(client: &Client, args: ExportArgs, json: bool) -> anyhow::Result<()> {
    // Before the export: outside a turn, `--look` is refused without a
    // render, and a render that fails cannot hide the refusal.
    let look_dir = if args.look {
        let dir = std::env::var_os(LOOK_DIR_ENV).filter(|d| !d.is_empty());
        Some(dir.ok_or_else(|| {
            anyhow::anyhow!("--look writes into ${LOOK_DIR_ENV}, which only an agent turn sets")
        })?)
    } else {
        None
    };
    let mut download = if args.format == Format::Zip {
        let mut query = Vec::new();
        if let Some(root) = &args.root {
            query.push(("root", root.as_str()));
        }
        client.get_download(&["api", "projects", &args.project, "archive"], &query)?
    } else {
        let route = match args.format {
            Format::Html => "html",
            Format::Pdf => "pdf-image",
            Format::PdfVector => "pdf",
            Format::Pptx => "pptx",
            Format::PptxEditable => "pptx-editable",
            Format::Image => "image",
            Format::Mp4 => "mp4",
            Format::Zip => unreachable!("handled above"),
        };
        let mut body = json!({});
        let fields = [
            ("fileName", args.file.as_ref().map(|f| json!(f))),
            ("title", args.title.as_ref().map(|t| json!(t))),
            ("deck", (args.deck || args.page).then(|| json!(args.deck))),
            ("index", args.index.map(|i| json!(i))),
            ("imageFormat", args.image_format.as_ref().map(|f| json!(f))),
            ("width", args.width.map(|w| json!(w))),
            ("height", args.height.map(|h| json!(h))),
        ];
        for (key, value) in fields {
            if let Some(value) = value {
                body[key] = value;
            }
        }
        client.post_download(&["api", "projects", &args.project, "export", route], &body)?
    };
    // A long page that did not fit is said on stderr (#450): stdout keeps
    // the image (`--out -`) or the one JSON line (`--json`).
    if let Some(fit) = &download.page_fit {
        eprintln!("note: {}", fit.describe());
    }
    if download.late_content {
        eprintln!("note: {}", od_contracts::late_content::NOTE);
    }
    if let Some(missing) = &download.missing_files {
        eprintln!("note: {}", missing.describe());
    }
    if let Some(absent) = &download.absent_files {
        eprintln!("note: {}", absent.describe_absent());
    }
    if let Some(left) = &download.left_out {
        eprintln!("note: not in the ZIP: {}", left.list(left.paths.len()));
    }
    // `--look` wins over `--out`. No `if let` guard in this `match`: the
    // workspace's `rust-version` does not have them (the `msrv` CI job).
    let (target, bytes) = match (look_dir.as_deref(), args.out) {
        (Some(dir), _) => {
            let name = download.name.clone();
            write_look(Path::new(dir), name.as_deref(), |f| download.copy_to(f))?
        }
        (None, Some(p)) if p.as_os_str() == "-" => {
            download.copy_to(&mut std::io::stdout())?;
            return Ok(());
        }
        (None, out) => {
            let named = || PathBuf::from(download.name.as_deref().unwrap_or("export"));
            let p = out.unwrap_or_else(named);
            let bytes = save(&mut download, &p)
                .with_context(|| format!("{} was not written", p.display()))?;
            (p, bytes)
        }
    };
    let Download {
        mime,
        audio_tracks,
        page_fit,
        late_content,
        missing_files,
        absent_files,
        left_out,
        ..
    } = download;
    if json {
        println!(
            "{}",
            json!({ "path": target, "bytes": bytes, "contentType": mime, "audioTracks": audio_tracks, "pageFit": page_fit, "lateContent": late_content, "missingFiles": missing_files, "absentFiles": absent_files, "leftOut": left_out })
        );
    } else {
        println!(
            "wrote {} ({} bytes){}",
            target.display(),
            bytes,
            audio_note(audio_tracks)
        );
    }
    Ok(())
}

/// Writes `download` to `path`; how many bytes. What `path` holds changes
/// only once the export is whole: one that stops half way leaves the file
/// there as it was.
///
/// The export comes into a file beside `path` that then takes its name. That
/// file is hidden: left by an `od` killed meanwhile in a project's folder, no
/// ZIP or copy of the project takes it. A link's own file is the one written;
/// a device (`/dev/null`) is written as the export comes.
pub(crate) fn save(download: &mut Download, path: &Path) -> std::io::Result<u64> {
    use std::fs::File;
    let there = std::fs::metadata(path).ok();
    if there.as_ref().is_some_and(|m| !m.is_file()) {
        return download.copy_to(&mut File::create(path)?);
    }
    let real = if there.is_some() {
        // One set read-only is refused, before the export comes.
        File::options().write(true).open(path)?;
        std::fs::canonicalize(path)?
    } else {
        path.to_owned()
    };
    let to_nothing = real.is_symlink();
    let folder = real.parent().filter(|p| !p.as_os_str().is_empty());
    let mut temp = tempfile::Builder::new();
    temp.prefix(".od-export-").suffix(".part");
    // As a file made by its name: its own mode, or the user's umask.
    #[cfg(unix)]
    let mode = <std::fs::Permissions as std::os::unix::fs::PermissionsExt>::from_mode(0o666);
    #[cfg(unix)]
    temp.permissions(mode);
    match temp.tempfile_in(folder.unwrap_or(Path::new("."))) {
        Ok(mut file) if !to_nothing => {
            let bytes = download.copy_to(&mut file)?;
            #[cfg(unix)]
            if let Some(there) = there {
                file.as_file().set_permissions(there.permissions())?;
            }
            file.persist(&real).map_err(|e| e.error)?;
            return Ok(bytes);
        }
        Err(e) if there.is_none() && !to_nothing => return Err(e),
        _ => {}
    }
    // A folder that takes no new file (`/dev/stdout`'s too), or a link to a
    // file not made yet: whole elsewhere first, then into it.
    let mut whole = tempfile::tempfile()?;
    download.copy_to(&mut whole)?;
    std::io::Seek::rewind(&mut whole)?;
    std::io::copy(&mut whole, &mut File::create(path)?)
}

/// The agent turn's own folder for `--look` pictures, set by the daemon.
const LOOK_DIR_ENV: &str = "OD_LOOK_DIR";

/// Has `write` fill a file in `dir` under a new name (`look-<random>.<ext>`,
/// the extension of the server's file name): created exclusively, so a
/// file or link already there is never written over or through. Its path and
/// how many bytes; none is left when `write` fails.
fn write_look(
    dir: &Path,
    name: Option<&str>,
    write: impl FnOnce(&mut std::fs::File) -> std::io::Result<u64>,
) -> anyhow::Result<(PathBuf, u64)> {
    let ext = name
        .and_then(|n| Path::new(n).extension())
        .and_then(|e| e.to_str())
        .filter(|e| e.chars().all(|c| c.is_ascii_alphanumeric()))
        .map_or_else(String::new, |e| format!(".{e}"));
    let mut file = tempfile::Builder::new()
        .prefix("look-")
        .suffix(&ext)
        .tempfile_in(dir)
        .map_err(|e| anyhow::anyhow!("cannot write into {}: {e}", dir.display()))?;
    let bytes = write(file.as_file_mut())?;
    let (_, path) = file.keep()?;
    Ok((path, bytes))
}

/// ` · no audio` or ` · N audio tracks` for an MP4 export; empty for
/// other formats (no header).
fn audio_note(tracks: Option<u32>) -> String {
    match tracks {
        None => String::new(),
        Some(0) => " · no audio".to_owned(),
        Some(1) => " · 1 audio track".to_owned(),
        Some(n) => format!(" · {n} audio tracks"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};
    use std::time::{Duration, Instant};

    /// The names in `dir`, sorted.
    fn names(dir: &Path) -> Vec<String> {
        let mut names: Vec<_> = std::fs::read_dir(dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .collect();
        names.sort();
        names
    }

    /// A daemon that answers one request with a body of `PART` twice, and
    /// calls `between` after the first; it goes on when that says so, else
    /// it hangs up there.
    fn daemon(between: impl FnOnce() -> bool + Send + 'static) -> String {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        std::thread::spawn(move || {
            let (mut to, _) = listener.accept().unwrap();
            let mut asked = Vec::new();
            while !asked.ends_with(b"\r\n\r\n") {
                let mut byte = [0];
                to.read_exact(&mut byte).unwrap();
                asked.push(byte[0]);
            }
            let head = "HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n";
            let part = format!("{:x}\r\n{PART}\r\n", PART.len());
            write!(to, "{head}{part}").unwrap();
            if between() {
                write!(to, "{part}0\r\n\r\n").unwrap();
            }
        });
        url
    }

    const PART: &str = "half of a ZIP";

    /// A ZIP goes to the disk as it comes, past the limit of any other
    /// request, and has its name only once whole.
    #[test]
    fn a_zip_goes_to_the_disk_as_it_comes_however_long_it_takes() {
        let dir = tempfile::tempdir().unwrap();
        let to = dir.path().join("p.zip");
        std::fs::write(&to, "old").unwrap();
        let limit = Duration::from_millis(300);
        let (seen, folder) = (Instant::now(), dir.path().to_owned());
        let url = daemon(move || {
            // The first half is on the disk, under another name.
            let half = || {
                let part = names(&folder)
                    .into_iter()
                    .find(|n| n.starts_with(".od-export-"));
                part.is_some_and(|n| std::fs::read(folder.join(n)).unwrap() == PART.as_bytes())
            };
            while !half() && seen.elapsed() < Duration::from_secs(30) {
                std::thread::sleep(Duration::from_millis(10));
            }
            let old = std::fs::read(folder.join("p.zip")).unwrap() == b"old";
            // What is tested is a wait longer than the limit.
            std::thread::sleep(limit * 3);
            half() && old
        });
        let client = Client::with_timeout(&url, limit).unwrap();
        let mut zip = client.get_download(&["zip"], &[]).unwrap();
        assert_eq!(save(&mut zip, &to).unwrap(), 2 * PART.len() as u64);
        assert_eq!(std::fs::read_to_string(&to).unwrap(), PART.repeat(2));
        assert_eq!(names(dir.path()), ["p.zip"]);
    }

    /// The daemon gone half way: an error, no ZIP cut short under the name,
    /// and the one there before as it was, by its name or through a link, in
    /// a folder that takes no new file too.
    #[test]
    fn a_zip_cut_short_leaves_what_was_there() {
        for case in ["new", "over", "link", "locked folder"] {
            let dir = tempfile::tempdir().unwrap();
            let (folder, to) = (dir.path().join("in"), dir.path().join("in/p.zip"));
            std::fs::create_dir(&folder).unwrap();
            let before = (case != "new").then_some("old");
            #[cfg(unix)]
            if case == "link" {
                std::os::unix::fs::symlink("../real.zip", &to).unwrap();
            }
            if let Some(text) = before {
                std::fs::write(&to, text).unwrap();
            }
            #[cfg(unix)]
            let mode = |to| {
                use std::os::unix::fs::PermissionsExt;
                std::fs::set_permissions(&folder, std::fs::Permissions::from_mode(to)).unwrap();
            };
            #[cfg(unix)]
            if case == "locked folder" {
                mode(0o555);
            }
            let client = Client::new(&daemon(|| false)).unwrap();
            let mut zip = client.get_download(&["zip"], &[]).unwrap();
            let saved = save(&mut zip, &to);
            #[cfg(unix)]
            mode(0o755);
            assert!(saved.is_err(), "{case}");
            assert_eq!(
                std::fs::read_to_string(&to).ok().as_deref(),
                before,
                "{case}"
            );
            assert_eq!(names(&folder).len(), usize::from(before.is_some()));
            assert_eq!(to.is_symlink(), cfg!(unix) && case == "link");
        }
    }

    /// As `std::fs::write` did: through a link, with the mode of the file
    /// there, a new file not private, and never over a read-only one.
    #[cfg(unix)]
    #[test]
    fn a_saved_export_keeps_the_link_and_the_mode_there() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let at = |name: &str| dir.path().join(name);
        let mode = |name: &str| at(name).metadata().unwrap().permissions().mode() & 0o777;
        let set = |name: &str, to| {
            std::fs::set_permissions(at(name), std::fs::Permissions::from_mode(to)).unwrap();
        };
        let get = |name: &str| {
            let client = Client::new(&daemon(|| true)).unwrap();
            save(&mut client.get_download(&["zip"], &[]).unwrap(), &at(name))
        };
        for name in ["real", "tight", "plain", "locked"] {
            std::fs::write(at(name), "old").unwrap();
        }
        set("tight", 0o640);
        set("locked", 0o444);
        std::os::unix::fs::symlink("real", at("link")).unwrap();
        std::os::unix::fs::symlink("made", at("to-nothing")).unwrap();
        for name in ["link", "tight", "new", "to-nothing"] {
            get(name).unwrap();
            assert_eq!(std::fs::read_to_string(at(name)).unwrap(), PART.repeat(2));
        }
        assert!(at("link").is_symlink() && at("to-nothing").is_symlink());
        // A folder that takes no new file: into the file there.
        std::fs::create_dir(at("shut")).unwrap();
        std::fs::write(at("shut/p.zip"), "old").unwrap();
        set("shut", 0o555);
        let saved = get("shut/p.zip");
        let none = get("shut/new.zip");
        set("shut", 0o755);
        assert_eq!(saved.unwrap(), 2 * PART.len() as u64);
        assert_eq!(
            std::fs::read_to_string(at("shut/p.zip")).unwrap(),
            PART.repeat(2)
        );
        assert!(none.is_err());
        assert_eq!(get("/dev/null").unwrap(), 2 * PART.len() as u64);
        assert_eq!(mode("tight"), 0o640);
        assert_eq!(mode("new"), mode("plain"));
        assert!(get("locked").is_err());
        assert_eq!(std::fs::read_to_string(at("locked")).unwrap(), "old");
    }

    /// `--look` takes a new file each time, named by the server's
    /// extension, never one already there.
    #[test]
    fn a_look_is_a_new_file_in_the_turns_folder() {
        let dir = tempfile::tempdir().unwrap();
        let look = |dir: &Path, name, body: &str| {
            let write = |f: &mut std::fs::File| f.write_all(body.as_bytes()).map(|()| 1);
            write_look(dir, name, write).unwrap().0
        };
        let a = look(dir.path(), Some("deck.png"), "one");
        let b = look(dir.path(), Some("deck.png"), "two");
        assert_ne!(a, b);
        for (path, body) in [(&a, "one"), (&b, "two")] {
            assert_eq!(path.parent(), Some(dir.path()));
            let name = path.file_name().unwrap().to_str().unwrap();
            assert!(
                name.starts_with("look-") && name.ends_with(".png"),
                "{name}"
            );
            assert_eq!(std::fs::read_to_string(path).unwrap(), body);
        }
        let odd = look(dir.path(), Some("x.p/ng"), "x");
        assert!(odd.extension().is_none(), "{}", odd.display());
        let none = look(dir.path(), None, "x");
        assert_eq!(none.parent(), Some(dir.path()));
        // The turn's folder gone (the turn ended): an error, nothing made.
        let gone = dir.path().join("gone");
        assert!(write_look(&gone, Some("a.png"), |_| Ok(0)).is_err());
        assert!(!gone.exists());
        // An export that stops half way leaves nothing.
        let empty = tempfile::tempdir().unwrap();
        let cut = |_: &mut std::fs::File| Err(std::io::Error::other("cut"));
        assert!(write_look(empty.path(), Some("a.png"), cut).is_err());
        assert_eq!(names(empty.path()), [""; 0]);
    }

    #[test]
    fn mp4_exports_say_how_much_sound_they_carry() {
        assert_eq!(audio_note(None), "");
        assert_eq!(audio_note(Some(0)), " · no audio");
        assert_eq!(audio_note(Some(1)), " · 1 audio track");
        assert_eq!(audio_note(Some(3)), " · 3 audio tracks");
    }
}
