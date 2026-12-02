//! How a long page went into a full-page image export (#450): scaled down
//! to fit, or cut. The daemon sends it as the [`HEADER`] of
//! `POST …/export/image` and `…/export/pdf-image` when the image is not the
//! page as is; the UI's export toast and `od export` say it in words.

/// Response header naming the fit; absent when the page went in as is.
pub const HEADER: &str = "x-od-page-fit";

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PageFit {
    /// The page's full height, CSS px.
    pub page_height: u32,
    /// Image size against the page, in whole percent (100: not scaled).
    pub scale_percent: u32,
    /// Where the image stops, CSS px, when the page is taller than fits.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cut_at: Option<u32>,
}

impl PageFit {
    /// The [`HEADER`] value: `page=30379; scale=66` and, when cut,
    /// `; cut=40000`.
    #[must_use]
    pub fn to_header(&self) -> String {
        let mut out = format!("page={}; scale={}", self.page_height, self.scale_percent);
        if let Some(cut) = self.cut_at {
            out.push_str(&format!("; cut={cut}"));
        }
        out
    }

    /// Reads a [`HEADER`] value; `None` for anything else.
    #[must_use]
    pub fn parse(value: &str) -> Option<Self> {
        let (mut page, mut scale, mut cut) = (None, None, None);
        for part in value.split(';') {
            let (key, v) = part.trim().split_once('=')?;
            let n: u32 = v.trim().parse().ok()?;
            match key.trim() {
                "page" => page = Some(n),
                "scale" => scale = Some(n),
                "cut" => cut = Some(n),
                _ => {}
            }
        }
        Some(Self {
            page_height: page?,
            scale_percent: scale?,
            cut_at: cut,
        })
    }

    /// The note in English, for `od export`: what happened and how to get
    /// the whole page.
    #[must_use]
    pub fn describe(&self) -> String {
        match self.cut_at {
            Some(cut) => format!(
                "image cut at {} px (page is {} px); export PDF for the whole page",
                group(cut),
                group(self.page_height)
            ),
            None => format!(
                "page is {} px tall: image scaled to {}% to fit",
                group(self.page_height),
                self.scale_percent
            ),
        }
    }
}

/// `30379` as `30,379`.
#[must_use]
pub fn group(n: u32) -> String {
    let digits = n.to_string();
    let mut out = String::new();
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_header_round_trips() {
        let scaled = PageFit {
            page_height: 30_379,
            scale_percent: 66,
            cut_at: None,
        };
        assert_eq!(scaled.to_header(), "page=30379; scale=66");
        assert_eq!(PageFit::parse(&scaled.to_header()), Some(scaled));
        let cut = PageFit {
            page_height: 100_000,
            scale_percent: 50,
            cut_at: Some(40_000),
        };
        assert_eq!(cut.to_header(), "page=100000; scale=50; cut=40000");
        assert_eq!(PageFit::parse(&cut.to_header()), Some(cut));
        assert_eq!(PageFit::parse("page=1"), None);
        assert_eq!(PageFit::parse("page=x; scale=1"), None);
        assert_eq!(PageFit::parse(""), None);
    }

    #[test]
    fn the_note_names_the_heights() {
        let cut = PageFit {
            page_height: 100_000,
            scale_percent: 50,
            cut_at: Some(40_000),
        };
        assert_eq!(
            cut.describe(),
            "image cut at 40,000 px (page is 100,000 px); export PDF for the whole page"
        );
        let scaled = PageFit {
            page_height: 30_379,
            scale_percent: 66,
            cut_at: None,
        };
        assert_eq!(
            scaled.describe(),
            "page is 30,379 px tall: image scaled to 66% to fit"
        );
        assert_eq!(group(999), "999");
        assert_eq!(group(1_000), "1,000");
    }
}
