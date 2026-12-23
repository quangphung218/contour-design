use crate::projects::ProjectKind;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;

/// The eight skill modes. Anything else in frontmatter is re-inferred.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum SkillMode {
    Prototype,
    Deck,
    Template,
    DesignSystem,
    Image,
    Video,
    Audio,
    Utility,
}

impl SkillMode {
    pub const ALL: [Self; 8] = [
        Self::Prototype,
        Self::Deck,
        Self::Template,
        Self::DesignSystem,
        Self::Image,
        Self::Video,
        Self::Audio,
        Self::Utility,
    ];

    #[must_use]
    pub fn parse(s: &str) -> Option<Self> {
        Some(match s {
            "prototype" => Self::Prototype,
            "deck" => Self::Deck,
            "template" => Self::Template,
            "design-system" => Self::DesignSystem,
            "image" => Self::Image,
            "video" => Self::Video,
            "audio" => Self::Audio,
            "utility" => Self::Utility,
            _ => return None,
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Surface {
    Web,
    Image,
    Video,
    Audio,
}

impl Surface {
    #[must_use]
    pub fn parse(s: &str) -> Option<Self> {
        Some(match s {
            "web" => Self::Web,
            "image" => Self::Image,
            "video" => Self::Video,
            "audio" => Self::Audio,
            _ => return None,
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Platform {
    Desktop,
    Mobile,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Fidelity {
    Wireframe,
    HighFidelity,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum CritiquePolicy {
    Required,
    OptIn,
    OptOut,
}

/// Where a catalogue entry came from. User roots shadow built-in ones.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ContentSource {
    User,
    BuiltIn,
}

/// Normalized skill or design-template metadata (no body).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SkillInfo {
    pub id: String,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub display_name: Option<BTreeMap<String, String>>,
    pub description: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description_i18n: Option<BTreeMap<String, String>>,
    pub triggers: Vec<Value>,
    pub mode: SkillMode,
    pub surface: Surface,
    pub source: ContentSource,
    pub craft_requires: Vec<String>,
    pub platform: Option<Platform>,
    pub scenario: String,
    pub category: Option<String>,
    pub preview_type: String,
    pub design_system_required: bool,
    pub default_for: Vec<String>,
    pub upstream: Option<String>,
    pub featured: Option<f64>,
    pub fidelity: Option<Fidelity>,
    pub speaker_notes: Option<bool>,
    pub animations: Option<bool>,
    pub example_prompt: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub example_prompt_i18n: Option<BTreeMap<String, String>>,
    pub aggregates_examples: bool,
    pub critique_policy: Option<CritiquePolicy>,
    /// Contour only: the `tags` of the SKILL.md, for the Home template
    /// search and its purpose groups.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tags: Vec<String>,
    /// Contour only: a short card name by locale (`en_short_name`,
    /// `vi_short_name`), style and purpose in at most 30 characters; the
    /// long `display_name` then reads under it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub short_name: Option<BTreeMap<String, String>>,
}

/// What a template makes when its mode alone would call it a plain
/// prototype. Home had an output type for each of these (#665); a project
/// made from such a template (Home, Remix) gets the metadata that type set.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TemplateType {
    Wireframe,
    Document,
    WebGl,
}

/// The bundled templates that make a written document. Nothing in their
/// frontmatter (copied from OpenDesign) says so.
const DOCUMENT_TEMPLATES: [&str; 4] = ["docs-page", "eng-runbook", "meeting-notes", "pm-spec"];

impl TemplateType {
    /// The type of a design template; `None` for one its mode describes.
    #[must_use]
    pub fn of(info: &SkillInfo) -> Option<Self> {
        if !matches!(info.mode, SkillMode::Prototype | SkillMode::Template) {
            None
        } else if info.fidelity == Some(Fidelity::Wireframe) {
            Some(Self::Wireframe)
        } else if DOCUMENT_TEMPLATES.contains(&info.id.as_str()) {
            Some(Self::Document)
        } else if info.category.as_deref() == Some("webgl") || info.id == "webgl-experience" {
            Some(Self::WebGl)
        } else {
            None
        }
    }

    /// `metadata.kind` of its projects.
    #[must_use]
    pub fn kind(self) -> ProjectKind {
        match self {
            Self::Document => ProjectKind::Other,
            Self::Wireframe | Self::WebGl => ProjectKind::Prototype,
        }
    }

    /// `metadata.intent` of its projects.
    #[must_use]
    pub fn intent(self) -> &'static str {
        match self {
            Self::Wireframe => "wireframe",
            Self::Document => "document",
            Self::WebGl => "webgl-experience",
        }
    }

    /// `metadata.fidelity` of its projects.
    #[must_use]
    pub fn fidelity(self) -> Option<&'static str> {
        (self == Self::Wireframe).then_some("wireframe")
    }
}

/// Listing entry: metadata plus whether a body exists.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SkillSummary {
    #[serde(flatten)]
    pub info: SkillInfo,
    pub has_body: bool,
    /// The folder ships a rendered example (`example.html`, or
    /// `examples/<key>.html` for a derived entry), served at
    /// `GET /api/design-templates/:id/example`.
    #[serde(default)]
    pub has_example: bool,
    /// Contour only: the size and length a film's example declares on its
    /// composition root (`data-width`, `data-height`, `data-duration`), so
    /// Use template can show them (QA-055). `None` for anything else.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub film: Option<FilmFormat>,
}

/// A film's frame size in pixels and length in seconds.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct FilmFormat {
    pub width: u32,
    pub height: u32,
    /// `None` when the root leaves the length to its timelines.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub duration: Option<f64>,
}

/// Single-entry response: metadata plus the full prompt body.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SkillDetail {
    #[serde(flatten)]
    pub info: SkillInfo,
    pub body: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SkillsResponse {
    pub skills: Vec<SkillSummary>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DesignTemplatesResponse {
    pub design_templates: Vec<SkillSummary>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum DesignSystemStatus {
    Draft,
    Published,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DesignSystemSummary {
    pub id: String,
    pub title: String,
    pub category: String,
    pub summary: String,
    /// `[bg, support, fg, accent]` hex colors, or empty.
    pub swatches: Vec<String>,
    pub surface: Surface,
    pub source: ContentSource,
    pub status: DesignSystemStatus,
    pub is_editable: bool,
    /// What the system looks like, for people: `summary` unless that is the
    /// bundled maintainer note, then the first paragraph of `DESIGN.md`.
    /// Contour only; `summary` keeps the original app's value.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub description: String,
    /// The company or product a brand-named system is inspired by
    /// (`manifest.json` `brand`), for the trademark note.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub brand: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DesignSystemsResponse {
    #[serde(rename = "designSystems")]
    pub design_systems: Vec<DesignSystemSummary>,
}

/// `GET /api/design-systems/:id`: summary, raw `DESIGN.md` and manifest.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DesignSystemDetail {
    #[serde(flatten)]
    pub summary: DesignSystemSummary,
    pub body: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub manifest: Option<Value>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CraftEntry {
    pub id: String,
    pub label: String,
    pub bytes: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CraftResponse {
    pub craft: Vec<CraftEntry>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CraftDetail {
    pub id: String,
    pub body: String,
}

/// `od` subcommands: `od media …` in a skill is a Contour tool.
pub const OD_COMMANDS: &[&str] = &[
    "daemon",
    "design-system",
    "doctor",
    "export",
    "files",
    "lint",
    "mcp",
    "media",
    "plugin",
    "project",
    "run",
    "skill",
    "tools",
];

/// Variables a Contour run gives its agent; outside Contour they are unset.
const OD_VARS: &[&str] = &["OD_BIN", "OD_DAEMON_URL", "OD_TOOL_TOKEN"];

/// Whether a skill's text calls Contour's own tools: the `od` CLI as a
/// command (`od media generate`, `$OD_BIN`), the run's `OD_DAEMON_URL` or
/// `OD_TOOL_TOKEN`, or the daemon's `/api/` on loopback. Such a skill may
/// not work in an agent CLI outside Contour; "Copy to Claude Code" warns
/// before it copies (it still copies).
#[must_use]
pub fn calls_contour_tools(text: &str) -> bool {
    let word = |c: char| c.is_ascii_alphanumeric() || c == '_';
    let alone = |at: usize, len: usize| {
        !text[..at].chars().next_back().is_some_and(word)
            && !text[at + len..].chars().next().is_some_and(word)
    };
    let found =
        |needle: &str, ok: &dyn Fn(usize) -> bool| text.match_indices(needle).any(|(at, _)| ok(at));
    if OD_VARS.iter().any(|v| found(v, &|at| alone(at, v.len()))) {
        return true;
    }
    // `od` where a command starts: not part of a word, path or flag.
    let od_command = |at: usize| {
        let before = text[..at].chars().next_back();
        let starts = before.is_none_or(|c| {
            c.is_whitespace() || matches!(c, '`' | '(' | '|' | ';' | '&' | '$' | '"' | '\'')
        });
        let rest = text[at + 3..].trim_start_matches([' ', '\t']);
        starts
            && OD_COMMANDS.iter().any(|cmd| {
                rest.strip_prefix(cmd)
                    .is_some_and(|after| !after.chars().next().is_some_and(|c| word(c) || c == '-'))
            })
    };
    if found("od ", &od_command) || found("od\t", &od_command) {
        return true;
    }
    // `http://127.0.0.1:7456/api/…`: the daemon, not a site's API.
    found("/api/", &|at| {
        let host = text[..at].trim_end_matches(|c: char| c.is_ascii_digit());
        host.len() < at
            && host.strip_suffix(':').is_some_and(|h| {
                h.ends_with("localhost") || h.ends_with("127.0.0.1") || h.ends_with("[::1]")
            })
    })
}

#[cfg(test)]
mod contour_tools_tests {
    use super::calls_contour_tools;

    #[test]
    fn a_skill_that_calls_contour_tools_is_told_apart() {
        let calls = [
            "Run `od media generate --prompt x`.",
            "od files read index.html",
            "```sh\n$ od tools directions\n```",
            "cat a | od  files read tea.txt",
            "Call \"$OD_BIN\" media generate.",
            "Use ${OD_BIN} to export.",
            "curl \"$OD_DAEMON_URL/api/skills/install\"",
            "The token is OD_TOOL_TOKEN.",
            "curl http://127.0.0.1:7456/api/projects",
            "fetch('http://localhost:3000/api/health')",
            "(od plugin list)",
        ];
        for text in calls {
            assert!(calls_contour_tools(text), "{text:?}");
        }
        let plain = [
            "Use cream and leaf green.",
            "The period od 1990 ended.",
            "Run node media.js",
            "see https://example.com/api/users",
            "curl http://localhost/api/x",
            "Model od-media is a name.",
            "./od media generate",
            "--od files",
            "od mediaplayer",
            "od files-list",
            "GOOD_BIN and MY_OD_BIN_X",
            "OD_BINARY",
            "Prod run",
            "",
        ];
        for text in plain {
            assert!(!calls_contour_tools(text), "{text:?}");
        }
    }
}
