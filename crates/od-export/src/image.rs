//! PNG helpers: read dimensions, decode to RGB, stitch slides vertically.
//! Also whether a file is a picture at all ([`is_picture`]).

use std::io::Cursor;

#[derive(Debug, thiserror::Error)]
pub enum ImageError {
    #[error("invalid PNG: {0}")]
    Decode(#[from] png::DecodingError),
    #[error("PNG encoding failed: {0}")]
    Encode(#[from] png::EncodingError),
    #[error("unsupported PNG layout: {0}")]
    Unsupported(String),
    #[error("cannot stitch images of different widths ({0} and {1})")]
    WidthMismatch(u32, u32),
    #[error(transparent)]
    Io(#[from] std::io::Error),
}

/// An 8-bit RGB raster.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Rgb {
    pub width: u32,
    pub height: u32,
    /// `width * height * 3` bytes, row-major.
    pub pixels: Vec<u8>,
}

/// Whether a file of type `mime` holding `bytes` is a picture. The type comes
/// from the file's name: one that says nothing (`.bmp`, `.ico`, no extension)
/// leaves it to how the formats browsers show begin. Text is none, so what
/// this lets through gives a script no text of a project file.
#[must_use]
pub fn is_picture(mime: &str, bytes: &[u8]) -> bool {
    const STARTS: &[&[u8]] = &[
        b"\x89PNG\r\n\x1a\n",
        b"\xff\xd8\xff",
        b"GIF87a",
        b"GIF89a",
        b"\0\0\x01\0", // ICO
        b"\0\0\x02\0", // CUR
        b"II*\0",      // TIFF
        b"MM\0*",
        b"\0\0\0\x0cJXL \r\n\x87\n",
        b"\xff\x0a", // JPEG XL with no container, as `cjxl` writes it
    ];
    // AVIF and HEIC; an MP4 has a brand of its own.
    const BRANDS: &[&[u8]] = &[b"avif", b"avis", b"heic", b"heix", b"mif1", b"msf1"];
    let at = |from: usize, len: usize| bytes.get(from..from + len).unwrap_or_default();
    mime.trim_start()
        .get(..6)
        .is_some_and(|m| m.eq_ignore_ascii_case("image/"))
        || STARTS.iter().any(|start| bytes.starts_with(start))
        || (at(0, 4) == b"RIFF" && at(8, 4) == b"WEBP")
        // `BM` alone begins a text too; the four reserved bytes do not.
        || (at(0, 2) == b"BM" && at(6, 4) == [0; 4])
        || (at(4, 4) == b"ftyp" && BRANDS.contains(&at(8, 4)))
}

/// Width and height from the IHDR chunk, without decoding pixels.
#[must_use]
pub fn png_size(bytes: &[u8]) -> Option<(u32, u32)> {
    const SIGNATURE: &[u8] = b"\x89PNG\r\n\x1a\n";
    if bytes.len() < 24 || !bytes.starts_with(SIGNATURE) || &bytes[12..16] != b"IHDR" {
        return None;
    }
    let w = u32::from_be_bytes(bytes[16..20].try_into().ok()?);
    let h = u32::from_be_bytes(bytes[20..24].try_into().ok()?);
    Some((w, h))
}

/// Decodes any 8-bit PNG to RGB, compositing alpha over white.
///
/// # Errors
/// Invalid or 16-bit/indexed-without-expansion PNGs.
pub fn decode_rgb(bytes: &[u8]) -> Result<Rgb, ImageError> {
    let mut decoder = png::Decoder::new(Cursor::new(bytes));
    decoder.set_transformations(png::Transformations::EXPAND | png::Transformations::STRIP_16);
    let mut reader = decoder.read_info()?;
    let mut buf = vec![0; reader.output_buffer_size().unwrap_or(0)];
    let info = reader.next_frame(&mut buf)?;
    buf.truncate(info.buffer_size());
    let (w, h) = (info.width, info.height);
    let pixels = match info.color_type {
        png::ColorType::Rgb => buf,
        png::ColorType::Rgba => buf
            .as_chunks::<4>()
            .0
            .iter()
            .flat_map(|p| {
                let a = u16::from(p[3]);
                let over = |c: u8| -> u8 {
                    // c*a + 255*(255-a), rounded, over 255.
                    let v = (u16::from(c) * a + 255 * (255 - a) + 127) / 255;
                    u8::try_from(v).unwrap_or(u8::MAX)
                };
                [over(p[0]), over(p[1]), over(p[2])]
            })
            .collect(),
        png::ColorType::Grayscale => buf.iter().flat_map(|&g| [g, g, g]).collect(),
        png::ColorType::GrayscaleAlpha => buf
            .as_chunks::<2>()
            .0
            .iter()
            .flat_map(|p| {
                let a = u16::from(p[1]);
                let v = (u16::from(p[0]) * a + 255 * (255 - a) + 127) / 255;
                let g = u8::try_from(v).unwrap_or(u8::MAX);
                [g, g, g]
            })
            .collect(),
        png::ColorType::Indexed => {
            return Err(ImageError::Unsupported("indexed colour".to_owned()));
        }
    };
    Ok(Rgb {
        width: w,
        height: h,
        pixels,
    })
}

/// Encodes an RGB raster as PNG.
///
/// # Errors
/// Encoder errors.
pub fn encode_png(image: &Rgb) -> Result<Vec<u8>, ImageError> {
    let mut out = Vec::new();
    let mut encoder = png::Encoder::new(&mut out, image.width, image.height);
    encoder.set_color(png::ColorType::Rgb);
    encoder.set_depth(png::BitDepth::Eight);
    let mut writer = encoder.write_header()?;
    writer.write_image_data(&image.pixels)?;
    writer.finish()?;
    Ok(out)
}

/// A single-colour PNG (placeholders and tests).
///
/// # Errors
/// Encoder errors.
pub fn solid_png(width: u32, height: u32, rgb: [u8; 3]) -> Result<Vec<u8>, ImageError> {
    let pixels = (0..u64::from(width) * u64::from(height))
        .flat_map(|_| rgb)
        .collect();
    encode_png(&Rgb {
        width,
        height,
        pixels,
    })
}

/// Stacks PNGs of equal width top to bottom into one PNG.
///
/// # Errors
/// Decode errors or differing widths.
pub fn stitch_vertical(pngs: &[Vec<u8>]) -> Result<Vec<u8>, ImageError> {
    let mut width = None;
    let mut height = 0;
    let mut pixels = Vec::new();
    for png in pngs {
        let rgb = decode_rgb(png)?;
        match width {
            None => width = Some(rgb.width),
            Some(w) if w != rgb.width => return Err(ImageError::WidthMismatch(w, rgb.width)),
            Some(_) => {}
        }
        height += rgb.height;
        pixels.extend_from_slice(&rgb.pixels);
    }
    encode_png(&Rgb {
        width: width.unwrap_or(0),
        height,
        pixels,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn size_reads_ihdr() {
        assert_eq!(png_size(&solid_png(7, 3, [1, 2, 3]).unwrap()), Some((7, 3)));
        assert_eq!(png_size(b"not a png"), None);
    }

    #[test]
    fn a_picture_is_told_by_its_type_or_its_first_bytes() {
        for mime in ["image/svg+xml", "image/png; x=y", "IMAGE/PNG"] {
            assert!(is_picture(mime, b"<svg/>"), "{mime}");
        }
        let unnamed = "application/octet-stream";
        for bytes in [
            &solid_png(1, 1, [0; 3]).unwrap()[..],
            b"\xff\xd8\xff\xe0",
            b"GIF89a\x01\0",
            b"RIFF\x24\0\0\0WEBPVP8 ",
            b"BM\x46\0\0\0\0\0\0\0\x36",
            b"\0\0\x01\0\x01\0",
            b"\0\0\0\x20ftypavif",
            b"\0\0\0\x20ftypheic",
            b"II*\0\x08\0\0\0",
            b"MM\0*\0\0\0\x08",
            b"\0\0\0\x0cJXL \r\n\x87\n",
            b"\xff\x0a\xfa\x1f",
            b"\0\0\x02\0\x01\0",
        ] {
            assert!(is_picture(unnamed, bytes), "{bytes:?}");
        }
        for bytes in [
            &b""[..],
            b"BM",
            b"BMW 320i, 41000 EUR",
            b"BMI,weight,height",
            b"GIF",
            b"RIFF and other words",
            b"RIFF\x24\0\0\0WAVEfmt ",
            b"{\"note\":\"for us only\"}",
            b"\0\0\0\x20ftypisom",
            b"%PDF-1.7",
        ] {
            assert!(!is_picture(unnamed, bytes), "{bytes:?}");
        }
        assert!(!is_picture("application/json", b"{}"));
        assert!(!is_picture("", b"image/png"));
    }

    #[test]
    fn stitch_stacks_rows() {
        let out = stitch_vertical(&[
            solid_png(4, 2, [255, 0, 0]).unwrap(),
            solid_png(4, 3, [0, 0, 255]).unwrap(),
        ])
        .unwrap();
        let rgb = decode_rgb(&out).unwrap();
        assert_eq!((rgb.width, rgb.height), (4, 5));
        assert_eq!(&rgb.pixels[..3], &[255, 0, 0]);
        assert_eq!(&rgb.pixels[rgb.pixels.len() - 3..], &[0, 0, 255]);
    }

    #[test]
    fn stitch_rejects_mixed_widths() {
        assert!(matches!(
            stitch_vertical(&[
                solid_png(4, 2, [0; 3]).unwrap(),
                solid_png(5, 2, [0; 3]).unwrap()
            ]),
            Err(ImageError::WidthMismatch(4, 5))
        ));
    }
}
