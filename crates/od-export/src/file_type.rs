//! What a project file is, so that each place of a page gets only a file it
//! can use ([`crate::standalone`]). The type comes from the file's name; for
//! many a name (`.woff2`, `.vtt`, `.ogg`, `.m4v`) it says nothing, and how
//! the format begins decides. No text begins as a font, a film or a sound
//! does here, so none passes for one.

use crate::image::is_picture;

const UTF8_BOM: &[u8] = b"\xef\xbb\xbf";

fn at(bytes: &[u8], from: usize, len: usize) -> &[u8] {
    bytes.get(from..from + len).unwrap_or_default()
}

/// A picture, or a film, which Safari shows in an `<img>` and a CSS `url()`.
pub(crate) fn shows_as_picture(mime: &str, bytes: &[u8]) -> bool {
    is_picture(mime, bytes) || mime.starts_with("video/")
}

pub(crate) fn is_font(mime: &str, bytes: &[u8]) -> bool {
    // The version of the font, then a number below 256 or a WOFF's length.
    const SFNT: &[&[u8]] = &[b"\0\x01\0\0", b"OTTO", b"true", b"typ1", b"ttcf"];
    let starts = |from| SFNT.contains(&at(bytes, from, 4));
    mime.starts_with("font/")
        || (starts(0) && at(bytes, 4, 1) == [0])
        || (matches!(at(bytes, 0, 4), b"wOFF" | b"wOF2") && starts(4))
        // EOT: its version, then `LP`.
        || (matches!(
            at(bytes, 8, 4),
            b"\0\0\x01\0" | b"\x01\0\x02\0" | b"\x02\0\x02\0"
        ) && at(bytes, 34, 2) == b"LP")
}

/// A film or a sound: `<video>` plays both, and so does `<audio>`.
pub(crate) fn is_media(mime: &str, bytes: &[u8]) -> bool {
    const STARTS: &[&[u8]] = &[
        b"OggS\0",
        b"fLaC\0",
        b"fLaC\x80",
        b"\x1a\x45\xdf\xa3", // WebM, Matroska
        b"\0\0\x01\xba",     // MPEG
        b"\0\0\x01\xb3",
        b"caff\0\x01",
        b"ID3\x02",
        b"ID3\x03",
        b"ID3\x04",
    ];
    mime.starts_with("video/")
        || mime.starts_with("audio/")
        || STARTS.iter().any(|start| bytes.starts_with(start))
        || (at(bytes, 0, 2) == [0; 2] && at(bytes, 4, 4) == b"ftyp" && !is_picture(mime, bytes))
        || (at(bytes, 0, 4) == b"RIFF" && matches!(at(bytes, 8, 4), b"WAVE" | b"AVI "))
        || (at(bytes, 0, 4) == b"FORM" && matches!(at(bytes, 8, 4), b"AIFF" | b"AIFC"))
        // A frame of MP3 or AAC. `FF FE` begins a UTF-16 text.
        || matches!(at(bytes, 0, 2), [0xff, 0xe2..=0xfd])
}

/// `WebVTT`, by the first line the format asks for.
pub(crate) fn is_captions(bytes: &[u8]) -> bool {
    bytes
        .strip_prefix(UTF8_BOM)
        .unwrap_or(bytes)
        .strip_prefix(b"WEBVTT")
        .is_some_and(|rest| matches!(rest.first(), None | Some(b' ' | b'\t' | b'\n' | b'\r')))
}

pub(crate) fn is_css(mime: &str, path: &str) -> bool {
    mime == "text/css" || path.ends_with(".css")
}

/// TypeScript too: Babel in the page compiles it. A script begins like any
/// text, so where the type says nothing the name must: `app.js.download`,
/// as a browser saves one, or `app.es6`.
pub(crate) fn is_script(mime: &str, path: &str) -> bool {
    let named = || {
        let name = path.rsplit('/').next().unwrap_or(path).to_ascii_lowercase();
        name.split('.')
            .skip(1)
            .any(|part| matches!(part, "js" | "mjs" | "cjs" | "es6"))
    };
    match mime {
        "text/javascript" | "application/javascript" | "text/typescript" => true,
        "" | "application/octet-stream" => named(),
        _ => false,
    }
}

/// What a frame, an `<object>` or an `<embed>` shows. A text file is shown
/// there too, but as text of the project's, not as a part of the page.
pub(crate) fn is_framed(mime: &str, bytes: &[u8]) -> bool {
    matches!(mime, "text/html" | "application/pdf")
        || bytes.starts_with(b"%PDF-")
        || is_picture(mime, bytes)
        || is_media(mime, bytes)
}

/// A web app manifest: JSON like any data file, told by the members that
/// make an app installable. Data that has them passes for one.
pub(crate) fn is_manifest(bytes: &[u8]) -> bool {
    let json = bytes.strip_prefix(UTF8_BOM).unwrap_or(bytes);
    let Ok(serde_json::Value::Object(members)) = serde_json::from_slice(json) else {
        return false;
    };
    let any = |names: &[&str]| names.iter().any(|name| members.contains_key(*name));
    any(&["name", "short_name"]) && any(&["icons", "start_url", "display"])
}

#[cfg(test)]
mod tests {
    use super::*;

    const UNKNOWN: &str = "application/octet-stream";

    #[test]
    fn a_font_or_a_film_is_told_by_how_it_begins() {
        let eot = |version: &[u8]| [&[7; 8], version, &[0; 22], b"LP"].concat();
        for font in [
            &b"\0\x01\0\0\0\x0c"[..],
            b"OTTO\0\x0c",
            b"true\0\x0c",
            b"ttcf\0\x02",
            b"wOFFOTTO\0\0",
            b"wOF2\0\x01\0\0",
            b"wOF2ttcf",
            &eot(b"\0\0\x01\0"),
            &eot(b"\x02\0\x02\0"),
        ] {
            assert!(is_font(UNKNOWN, font), "{font:?}");
            assert!(!is_media(UNKNOWN, font), "{font:?}");
        }
        for media in [
            &b"OggS\0\x02"[..],
            b"fLaC\0\0\0\x22",
            b"\x1a\x45\xdf\xa3\x01",
            b"\0\0\0\x20ftypM4V ",
            b"\0\0\0\x20ftypisom",
            b"RIFF\x24\0\0\0WAVEfmt ",
            b"FORM\0\0\0\x24AIFFCOMM",
            b"ID3\x04\0",
            b"\xff\xfb\x90",
            b"\xff\xf1\x50",
            b"\xff\xf9\x50",
        ] {
            assert!(is_media(UNKNOWN, media), "{media:?}");
            assert!(!is_font(UNKNOWN, media), "{media:?}");
        }
    }

    #[test]
    fn a_text_is_neither() {
        for text in [
            &b""[..],
            b"true,false",
            b"OTTO, 41, Berlin",
            b"wOFF is a font format",
            b"typ1 ttcf",
            b"OggS and fLaC",
            b"ID3 tags of the album",
            b"caffeine",
            b"FORM 27B/6",
            b"RIFF and other words",
            b"....ftyp",
            b"\xff\xfeh\0i\0", // UTF-16
            b"\xfe\xff\0h\0i",
            b"\xef\xbb\xbfname,price",
        ] {
            assert!(!is_font(UNKNOWN, text), "{text:?}");
            assert!(!is_media(UNKNOWN, text), "{text:?}");
            assert!(!is_framed(UNKNOWN, text), "{text:?}");
            assert!(!is_captions(text), "{text:?}");
        }
        // A picture that begins as a film does is no film.
        assert!(!is_media(UNKNOWN, b"\0\0\0\x20ftypavif"));
    }

    #[test]
    fn a_script_is_told_by_its_type_or_its_name() {
        for name in ["js/app.js.download", "app.ES6", "a.min.mjs.txt.1", "b.cjs"] {
            assert!(is_script(UNKNOWN, name), "{name}");
        }
        for name in ["js", "notes.js/data", "app.json", "notes", ".rst"] {
            assert!(!is_script(UNKNOWN, name), "{name}");
        }
        assert!(is_script("text/typescript", "a.ts"));
        assert!(!is_script("text/plain", "app.js.txt"));
    }

    #[test]
    fn captions_and_manifests_are_told_from_other_texts() {
        for text in ["WEBVTT", "WEBVTT\r\n", "\u{feff}WEBVTT\tmenu\n"] {
            assert!(is_captions(text.as_bytes()), "{text:?}");
        }
        for text in ["WEBVTTs", "webvtt\n", "1\n00:00:01,000 --> 00:00:02,000\n"] {
            assert!(!is_captions(text.as_bytes()), "{text:?}");
        }
        for json in [
            r#"{"name":"Tea","icons":[]}"#,
            "\u{feff}{\"short_name\":\"Tea\",\"start_url\":\"/\"}",
        ] {
            assert!(is_manifest(json.as_bytes()), "{json}");
        }
        for json in [
            r#"{"name":"Lan","phone":"1"}"#,
            r#"{"icons":[]}"#,
            "[]",
            "x",
        ] {
            assert!(!is_manifest(json.as_bytes()), "{json}");
        }
    }
}
