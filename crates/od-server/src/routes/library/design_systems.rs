//! The design-system library (spec 1.4 "Design system"): kit data, the
//! showcase, user packages (import, copy, edit, status, delete, assets,
//! archive), the token contract and revisions, and "Edit with agent".
//!
//! Bundled packages are read-only; a write to one is 403 (copy it first).
//!
//! - `GET    /api/design-systems/brands`: brands to start from.
//! - `POST   /api/design-systems/reload`: rescan after an agent edited a
//!   package in place.
//! - `POST   /api/design-systems/import` `{name, category?, designMd?, css?}`:
//!   a package from a pasted `DESIGN.md` and/or CSS variables (shadcn,
//!   Tailwind `@theme`, `:root`), no agent.
//! - `GET    /api/design-systems/:id/kit`: body (fresh from disk), tokens,
//!   palette, token score, assets, files, pending revisions.
//! - `GET    /api/design-systems/:id/showcase`: `components.html`, else a
//!   page built from the tokens.
//! - `GET    /api/design-systems/:id/file/*path`: a package file (assets,
//!   preview pages), sandboxed.
//! - `PUT    /api/design-systems/:id/design-md` `{body}`; with `If-Match`
//!   (the `ETag` of `GET …/kit`) only over that same DESIGN.md, else 412.
//! - `POST   /api/design-systems/:id/status` `{status: draft|published}`.
//! - `POST   /api/design-systems/:id/delete`.
//! - `POST   /api/design-systems/:id/copy` `{name?}`: an editable copy.
//! - `GET    /api/design-systems/:id/archive`: ZIP of the package.
//! - `POST   /api/design-systems/:id/assets` (multipart) and
//!   `POST /api/design-systems/:id/assets/:name/delete`: logos, fonts, images
//!   under `assets/`.
//! - `POST   /api/design-systems/:id/token-contract/rebuild`: a pending
//!   revision whose `tokens.css` binds every missing token to its fallback.
//! - `POST   /api/design-systems/:id/revisions` `{feedback, section?, agentId?}`:
//!   "Needs work": an agent revises a copy; the result waits for review.
//! - `GET    /api/design-systems/:id/revisions`,
//!   `POST /api/design-systems/:id/revisions/:rid` `{status: accepted|rejected}`.
//! - `POST   /api/design-systems/:id/workspace`: a project whose folder is
//!   the package, for "Edit with agent".

use super::write_and_reload;
use crate::cas::IfMatch;
use crate::error::{ApiErr, ApiJson, ApiResult};
use crate::routes::content::rebrand_example;
use crate::state::AppState;
use axum::extract::{Multipart, Path, Query, State};
use axum::http::{StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post, put};
use axum::{Json, Router};
use od_content::DesignSystemEntry;
use od_content::design_kit::{self, Swatch, Token, TokenScore};
use od_content::design_system_gen::{self, GenerateRequest};
use od_content::user_content;
use od_content::user_store::{self, Expect, Found, Guard, UserRoot};
use od_contracts::{ContentSource, CreateProjectRequest, ProjectMetadata, RunStatus};
use od_runs::RunMeta;
use od_runtime::env::{RunEnv, agent_env};
use od_runtime::{LaunchSpec, McpLaunch, PermissionMode};
use od_store::paths::name_key;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{BTreeMap, HashMap};
use std::path::{Component, PathBuf};
use std::sync::Arc;

const REVISIONS_DIR: &str = "revisions";
const ASSETS_DIR: &str = "assets";
const REVISION_FILE: &str = "revision.json";
const MAX_ASSET_BYTES: usize = 20 * 1024 * 1024;
/// The most one package file read here holds (an asset at most).
const MAX_READ_BYTES: u64 = MAX_ASSET_BYTES as u64;
/// Files a revision may propose.
const REVISABLE: [&str; 2] = ["DESIGN.md", "tokens.css"];

/// Pages in a package are rendered without scripts or network.
const PAGE_CSP: &str = "default-src 'none'; style-src 'unsafe-inline'; img-src data: 'self'; \
     font-src data: 'self'; media-src data: 'self'; sandbox";

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/api/design-systems/brands", get(brands))
        .route("/api/design-systems/reload", post(reload))
        .route("/api/design-systems/import", post(import))
        .route("/api/design-systems/{id}/kit", get(kit))
        .route("/api/design-systems/{id}/showcase", get(showcase))
        .route("/api/design-systems/{id}/file/{*path}", get(file))
        .route("/api/design-systems/{id}/design-md", put(save_design_md))
        .route("/api/design-systems/{id}/status", post(set_status))
        .route("/api/design-systems/{id}/delete", post(delete))
        .route("/api/design-systems/{id}/copy", post(copy))
        .route("/api/design-systems/{id}/archive", get(archive))
        .route("/api/design-systems/{id}/tokens", get(tokens))
        .route("/api/design-systems/{id}/assets", post(upload_assets))
        .route(
            "/api/design-systems/{id}/assets/{name}/delete",
            post(delete_asset),
        )
        .route(
            "/api/design-systems/{id}/token-contract/rebuild",
            post(rebuild),
        )
        .route(
            "/api/design-systems/{id}/revisions",
            get(list_revisions).post(revise),
        )
        .route("/api/design-systems/{id}/revisions/{rid}", post(decide))
        .route("/api/design-systems/{id}/workspace", post(workspace))
}

// ------------------------------------------------------------------ helpers

fn entry(state: &AppState, id: &str) -> ApiResult<DesignSystemEntry> {
    state
        .content
        .snapshot()
        .find_design_system(id)
        .cloned()
        .ok_or_else(|| ApiErr::not_found("design system not found"))
}

/// The entry when the user may change it.
fn editable(state: &AppState, id: &str) -> ApiResult<DesignSystemEntry> {
    let e = entry(state, id)?;
    if e.summary.source != ContentSource::User || !e.summary.is_editable {
        return Err(ApiErr::forbidden(
            "bundled design systems are read-only; copy it to your systems first",
        ));
    }
    Ok(e)
}

fn a2(state: &AppState) -> Vec<Token> {
    let path = state
        .config
        .resource_root
        .join("design-systems/_schema/defaults.css");
    design_kit::a2_defaults(&read_text(path).unwrap_or_default())
}

fn user_root(state: &AppState) -> PathBuf {
    state.store.data_dir().root().join("design-systems")
}

/// The real path of `rel` inside a package: no `..`, no hidden segment,
/// and, like project files, resolved through the store's guard so a
/// symlink in the package (an agent editing it in place can plant one)
/// never takes a read or write outside it. Every package read and write
/// goes through here.
fn inside(dir: &std::path::Path, rel: &str) -> ApiResult<PathBuf> {
    let mut parts = 0;
    for c in std::path::Path::new(rel).components() {
        match c {
            Component::Normal(s) if !s.to_string_lossy().starts_with('.') => parts += 1,
            _ => return Err(ApiErr::bad_request("invalid path")),
        }
    }
    if parts == 0 {
        return Err(ApiErr::bad_request("invalid path"));
    }
    Ok(od_store::paths::resolve_safe_real(dir, rel)?)
}

/// [`inside`] for I/O helpers.
fn inside_io(dir: &std::path::Path, rel: &str) -> std::io::Result<PathBuf> {
    inside(dir, rel).map_err(|e| std::io::Error::other(e.message))
}

/// Reads the package file at `path` (a real path from [`inside`]): a
/// regular file only, no link planted since at its name, never waiting on
/// a FIFO, at most [`MAX_READ_BYTES`] (`od_content::nofollow::read_file`).
/// `NotFound` when it is missing or no regular file.
fn read_bytes(path: impl AsRef<std::path::Path>) -> std::io::Result<Vec<u8>> {
    use od_content::nofollow::TreeError;
    match od_content::nofollow::read_file(path.as_ref(), MAX_READ_BYTES) {
        Ok(Some(file)) => Ok(file.bytes),
        Ok(None) => Err(std::io::ErrorKind::NotFound.into()),
        Err(TreeError::TooLarge) => Err(std::io::Error::other("file too large")),
        Err(TreeError::Io(e)) => Err(e),
    }
}

/// [`read_bytes`] as UTF-8 text.
fn read_text(path: impl AsRef<std::path::Path>) -> std::io::Result<String> {
    String::from_utf8(read_bytes(path)?)
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))
}

fn read(dir: &std::path::Path, name: &str) -> String {
    inside_io(dir, name).and_then(read_text).unwrap_or_default()
}

fn mime_of(name: &str) -> &'static str {
    match name
        .rsplit_once('.')
        .map(|(_, e)| e.to_ascii_lowercase())
        .unwrap_or_default()
        .as_str()
    {
        "html" | "htm" => "text/html; charset=utf-8",
        "css" => "text/css; charset=utf-8",
        "md" | "txt" => "text/plain; charset=utf-8",
        "json" => "application/json",
        "svg" => "image/svg+xml",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "woff2" => "font/woff2",
        "woff" => "font/woff",
        "ttf" => "font/ttf",
        "otf" => "font/otf",
        _ => "application/octet-stream",
    }
}

fn page(html: Vec<u8>, mime: &'static str) -> Response {
    (
        [
            (header::CONTENT_TYPE, mime),
            (header::CONTENT_SECURITY_POLICY, PAGE_CSP),
            (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
            (header::CACHE_CONTROL, "no-cache"),
        ],
        html,
    )
        .into_response()
}

// -------------------------------------------------------------------- brands

/// Well-known brands to start a design system from: picking one adds its
/// website as a source the agent studies.
const BRANDS: [(&str, &str, &str); 36] = [
    ("Stripe", "stripe.com", "software"),
    ("Linear", "linear.app", "software"),
    ("Notion", "notion.so", "software"),
    ("Figma", "figma.com", "software"),
    ("Vercel", "vercel.com", "software"),
    ("GitHub", "github.com", "software"),
    ("Slack", "slack.com", "software"),
    ("Shopify", "shopify.com", "software"),
    ("Airbnb", "airbnb.com", "travel"),
    ("Booking.com", "booking.com", "travel"),
    ("Apple", "apple.com", "electronics"),
    ("Samsung", "samsung.com", "electronics"),
    ("Sony", "sony.com", "electronics"),
    ("Tesla", "tesla.com", "automotive"),
    ("BMW", "bmw.com", "automotive"),
    ("Porsche", "porsche.com", "automotive"),
    ("Nike", "nike.com", "activewear"),
    ("Adidas", "adidas.com", "activewear"),
    ("Patagonia", "patagonia.com", "fashion"),
    ("Zara", "zara.com", "fashion"),
    ("Glossier", "glossier.com", "beauty"),
    ("Aesop", "aesop.com", "beauty"),
    ("Headspace", "headspace.com", "wellness"),
    ("Calm", "calm.com", "wellness"),
    ("Sweetgreen", "sweetgreen.com", "food"),
    ("Starbucks", "starbucks.com", "beverage"),
    ("Coca-Cola", "coca-cola.com", "beverage"),
    ("The Economist", "economist.com", "media"),
    ("The New York Times", "nytimes.com", "media"),
    ("Spotify", "spotify.com", "media"),
    ("Duolingo", "duolingo.com", "education"),
    ("Khan Academy", "khanacademy.org", "education"),
    ("Wise", "wise.com", "finance"),
    ("Revolut", "revolut.com", "finance"),
    ("Monzo", "monzo.com", "finance"),
    ("One Medical", "onemedical.com", "healthcare"),
];

pub async fn brands() -> Json<Value> {
    let list: Vec<Value> = BRANDS
        .iter()
        .map(|(name, domain, category)| json!({ "name": name, "domain": domain, "category": category }))
        .collect();
    Json(json!({ "brands": list }))
}

pub async fn reload(State(state): State<AppState>) -> ApiResult<Json<Value>> {
    write_and_reload(&state, || Ok(())).await?;
    Ok(Json(json!({ "ok": true })))
}

// -------------------------------------------------------------------- import

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportBody {
    name: String,
    #[serde(default)]
    category: Option<String>,
    #[serde(default)]
    design_md: Option<String>,
    #[serde(default)]
    css: Option<String>,
    /// A W3C Design Tokens file: the JSON, or its text.
    #[serde(default)]
    dtcg: Option<Value>,
    /// A Figma variables file (REST payload or local variables): the JSON,
    /// or its text.
    #[serde(default)]
    figma_variables: Option<Value>,
}

/// The largest token file an import takes.
const MAX_TOKEN_FILE_MB: usize = 1;

/// A refused token file in the words the UI shows (`ErrorCode` and
/// `params`, #441); `message` stays English.
fn token_refusal(e: &design_kit::ImportError) -> ApiErr {
    use design_kit::ImportError as E;
    use od_contracts::ErrorCode as C;
    let err = |code| ApiErr::new(StatusCode::BAD_REQUEST, code, e.to_string());
    match e {
        E::NotTokens => err(C::TokensUnreadable),
        E::TooMany { max } => err(C::TooManyTokens).with("max", max),
        E::BadName { name } | E::BadValue { name } => err(C::TokensUnreadable).with("name", name),
    }
}

fn missing_colours() -> ApiErr {
    ApiErr::new(
        StatusCode::BAD_REQUEST,
        od_contracts::ErrorCode::TokensMissingColours,
        "the tokens define no background, foreground and primary colours",
    )
}

/// The JSON of an imported token file sent as JSON or as its text, at
/// most [`MAX_TOKEN_FILE_MB`].
fn token_file(v: &Value) -> ApiResult<Value> {
    let max = MAX_TOKEN_FILE_MB * 1024 * 1024;
    let too_large = || {
        ApiErr::new(
            StatusCode::PAYLOAD_TOO_LARGE,
            od_contracts::ErrorCode::FileTooLarge,
            format!("the token file is larger than {MAX_TOKEN_FILE_MB} MB"),
        )
        .with("maxMb", MAX_TOKEN_FILE_MB)
    };
    match v {
        Value::String(text) => {
            if text.len() > max {
                return Err(too_large());
            }
            // The parser's own words stay out of the answer (#441).
            serde_json::from_str(text)
                .map_err(|_| token_refusal(&design_kit::ImportError::NotTokens))
        }
        other => {
            if serde_json::to_vec(other).map_or(usize::MAX, |b| b.len()) > max {
                return Err(too_large());
            }
            Ok(other.clone())
        }
    }
}

pub async fn import(
    State(state): State<AppState>,
    ApiJson(body): ApiJson<ImportBody>,
) -> ApiResult<Json<Value>> {
    let design = body
        .design_md
        .as_deref()
        .map(str::trim)
        .filter(|d| !d.is_empty());
    let css = body.css.as_deref().map(str::trim).filter(|c| !c.is_empty());
    let given = |v: &Option<Value>| {
        v.clone()
            .filter(|v| !v.is_null() && v.as_str().is_none_or(|s| !s.trim().is_empty()))
    };
    let (dtcg, figma) = (given(&body.dtcg), given(&body.figma_variables));
    if design.is_none() && css.is_none() && dtcg.is_none() && figma.is_none() {
        return Err(ApiErr::bad_request(
            "paste a DESIGN.md, CSS variables or a token file",
        ));
    }
    let from_tokens = |modes: Result<design_kit::Modes, design_kit::ImportError>| {
        modes
            .map_err(|e| token_refusal(&e))
            .and_then(|m| design_kit::tokens_from_modes(&m).ok_or_else(missing_colours))
    };
    let (tokens, from) = match (css, dtcg, figma) {
        (Some(c), _, _) => (
            design_kit::tokens_from_css_vars(c).ok_or_else(|| {
                ApiErr::bad_request("the CSS defines no background, foreground and primary colours")
            })?,
            Some("CSS variables"),
        ),
        (None, Some(j), _) => (
            from_tokens(design_kit::import_dtcg(&token_file(&j)?))?,
            Some("DTCG tokens"),
        ),
        (None, None, Some(j)) => (
            from_tokens(design_kit::import_figma_variables(&token_file(&j)?))?,
            Some("Figma variables"),
        ),
        (None, None, None) => (
            design
                .map(design_kit::palette_from_markdown)
                .and_then(|p| design_kit::tokens_from_palette(&p))
                .ok_or_else(|| ApiErr::bad_request("the DESIGN.md names fewer than two colours"))?,
            None,
        ),
    };
    let imported = from.map(|f| format!("Imported from {f}."));
    let req = GenerateRequest::new(
        &body.name,
        design.or(imported.as_deref()).unwrap_or_default(),
        body.category.as_deref(),
    )?;
    let design = match (design, from) {
        (Some(d), _) => d.to_owned(),
        (None, from) => design_kit::design_md_imported(
            &req.name,
            &design_kit::parse_tokens(&tokens),
            from.unwrap_or("CSS variables"),
        ),
    };
    let origin = match from {
        Some(f) => format!("imported from {f}"),
        None => "imported from a pasted DESIGN.md".to_owned(),
    };
    let root = user_root(&state);
    let installed = write_and_reload(&state, move || {
        let staging = tempfile::tempdir().map_err(ApiErr::io)?;
        std::fs::write(staging.path().join("DESIGN.md"), design)
            .and_then(|()| std::fs::write(staging.path().join("tokens.css"), tokens))
            .map_err(ApiErr::io)?;
        Ok(design_system_gen::install_imported(
            staging.path(),
            &root,
            &req,
            &origin,
        )?)
    })
    .await?;
    Ok(Json(json!({ "id": installed.id })))
}

// -------------------------------------------------------------------- tokens

#[derive(Debug, Deserialize)]
pub struct TokensQuery {
    #[serde(default)]
    format: Option<String>,
}

/// The tokens of the package in `dir` as `format`; `None` when its
/// `tokens.css` (read through `nofollow`, bounded) binds no token.
pub(crate) fn tokens_export(
    dir: &std::path::Path,
    format: design_kit::Format,
    title: &str,
) -> Option<String> {
    let modes = design_kit::parse_modes(&read(dir, "tokens.css"));
    (!modes.light.is_empty() || modes.has_dark()).then(|| design_kit::export(&modes, format, title))
}

/// The DTCG `tokens.json` of design system `id` and its title, for a
/// project's hand-off; `None` when it is gone or has no tokens.
pub(crate) fn tokens_json_of(state: &AppState, id: &str) -> Option<(String, String)> {
    let e = entry(state, id).ok()?;
    let json = tokens_export(&e.dir, design_kit::Format::Dtcg, &e.summary.title)?;
    Some((e.summary.title, json))
}

/// `GET /api/design-systems/{id}/tokens?format=dtcg|tailwind-v4|tailwind-v3|figma-variables`
/// (DTCG when left out): the package's tokens as a file to save.
pub async fn tokens(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Query(q): Query<TokensQuery>,
) -> ApiResult<Response> {
    let key = q.format.as_deref().map(str::trim).unwrap_or_default();
    let format = if key.is_empty() {
        design_kit::Format::Dtcg
    } else {
        design_kit::Format::from_key(key).ok_or_else(|| {
            ApiErr::bad_request(
                "unknown token format; use dtcg, tailwind-v4, tailwind-v3 or figma-variables",
            )
        })?
    };
    let e = entry(&state, &id)?;
    let title = e.summary.title.clone();
    let text = crate::spawn::spawn_blocking_in_span(move || tokens_export(&e.dir, format, &title))
        .await
        .map_err(|err| ApiErr::internal(err.to_string()))?
        .ok_or_else(|| {
            ApiErr::new(
                StatusCode::NOT_FOUND,
                od_contracts::ErrorCode::NoTokens,
                "the design system has no tokens.css with tokens",
            )
        })?;
    Ok((
        [
            (header::CONTENT_TYPE, format.mime().to_owned()),
            (
                header::CONTENT_DISPOSITION,
                od_export::archive::content_disposition(format.file_name()),
            ),
        ],
        text,
    )
        .into_response())
}

// ----------------------------------------------------------------------- kit

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Revision {
    pub id: String,
    /// `agent` (Needs work) or `token-rebuild`.
    pub kind: String,
    /// running, pending, accepted, rejected or failed.
    pub status: String,
    #[serde(default)]
    pub feedback: Option<String>,
    #[serde(default)]
    pub section: Option<String>,
    #[serde(default)]
    pub run_id: Option<String>,
    #[serde(default)]
    pub error: Option<String>,
    /// Proposed files, by name, with their text (filled on read).
    #[serde(default)]
    pub files: Vec<RevisionFile>,
    pub created_at: i64,
    pub updated_at: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RevisionFile {
    pub name: String,
    #[serde(default)]
    pub content: String,
}

fn revisions_of(dir: &std::path::Path) -> Vec<Revision> {
    let Ok(read_dir) = inside_io(dir, REVISIONS_DIR).and_then(std::fs::read_dir) else {
        return Vec::new();
    };
    let mut out: Vec<Revision> = read_dir
        .filter_map(Result::ok)
        .filter_map(|e| {
            let rdir = format!("{REVISIONS_DIR}/{}", e.file_name().to_string_lossy());
            let file = |n: &str| inside_io(dir, &format!("{rdir}/{n}"));
            let mut r: Revision =
                serde_json::from_str(&file(REVISION_FILE).and_then(read_text).ok()?).ok()?;
            r.files = REVISABLE
                .iter()
                .filter_map(|n| {
                    file(n)
                        .and_then(read_text)
                        .ok()
                        .map(|content| RevisionFile {
                            name: (*n).to_owned(),
                            content,
                        })
                })
                .collect();
            Some(r)
        })
        .collect();
    out.sort_by(|a, b| b.created_at.cmp(&a.created_at).then(a.id.cmp(&b.id)));
    out
}

/// Writes revision `r` of package `dir` (`revisions/<id>/`: its
/// `revision.json` and proposed files) through `one`, the lock of
/// [`design_root`] held: each file whole, no link below the package
/// followed.
fn write_revision(one: &Guard<'_>, dir: &std::path::Path, r: &Revision) -> std::io::Result<()> {
    let revisions = package_rel(dir).join(REVISIONS_DIR);
    let rdir = revisions.join(&r.id);
    for d in [&revisions, &rdir] {
        match one.make_dir(d) {
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
            made => made?,
        }
    }
    // The proposed files first, `revision.json` last: a read meanwhile
    // (the kit, the list) never finds a pending revision without them.
    for f in &r.files {
        one.write(&rdir.join(&f.name), f.content.as_bytes(), Expect::Any)
            .map_err(write_io)?;
    }
    let meta = Revision {
        files: Vec::new(),
        ..r.clone()
    };
    let json = serde_json::to_vec_pretty(&meta).map_err(std::io::Error::other)?;
    one.write(&rdir.join(REVISION_FILE), &json, Expect::Any)
        .map_err(write_io)?;
    Ok(())
}

/// [`write_revision`] under the lock, off the async runtime.
async fn save_revision(dir: PathBuf, r: Revision) -> std::io::Result<()> {
    crate::spawn::spawn_blocking_in_span(move || {
        write_revision(&design_root(&dir).lock(), &dir, &r)
    })
    .await
    .map_err(std::io::Error::other)?
}

/// A [`Guard::write`] error as an I/O one (`Any` is never stale).
fn write_io(e: user_store::WriteError) -> std::io::Error {
    match e {
        user_store::WriteError::Io(e) => e,
        user_store::WriteError::Stale => std::io::Error::other("changed since it was read"),
    }
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Asset {
    pub name: String,
    /// logo, font or image.
    pub kind: &'static str,
    pub size: u64,
}

fn asset_kind(name: &str) -> &'static str {
    let lower = name.to_ascii_lowercase();
    if [".woff2", ".woff", ".ttf", ".otf"]
        .iter()
        .any(|e| lower.ends_with(e))
    {
        "font"
    } else if lower.contains("logo") || lower.ends_with(".svg") {
        "logo"
    } else {
        "image"
    }
}

fn assets_of(dir: &std::path::Path) -> Vec<Asset> {
    let Ok(read_dir) = inside_io(dir, ASSETS_DIR).and_then(std::fs::read_dir) else {
        return Vec::new();
    };
    let mut out: Vec<Asset> = read_dir
        .filter_map(Result::ok)
        .filter(|e| e.file_type().is_ok_and(|t| t.is_file()))
        .filter_map(|e| {
            let name = e.file_name().to_string_lossy().into_owned();
            (!name.starts_with('.')).then(|| Asset {
                kind: asset_kind(&name),
                size: e.metadata().map_or(0, |m| m.len()),
                name,
            })
        })
        .collect();
    out.sort_by(|a, b| a.name.cmp(&b.name));
    out
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Kit {
    pub summary: od_contracts::DesignSystemSummary,
    pub body: String,
    pub tokens: Vec<Token>,
    pub palette: Vec<Swatch>,
    pub score: TokenScore,
    pub has_components: bool,
    pub assets: Vec<Asset>,
    /// Preview pages under `preview/`.
    pub previews: Vec<String>,
    pub revisions: Vec<Revision>,
    /// The company or product a brand-named system is inspired by
    /// (`manifest.json` `brand`), for the trademark note on its page.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub brand: Option<String>,
}

/// The DESIGN.md of package `e` as the kit shows it: the file, or the
/// body indexed when it cannot be read, from one read under the root's
/// lock (`one`), with what that read found (a Save writes only over it).
/// Its tag is the kit's `ETag`, the one a Save of the editor sends back
/// (`crate::cas`).
fn shown_design_md(e: &DesignSystemEntry, one: &Guard<'_>) -> (String, Found) {
    let found = one.read(&package_rel(&e.dir).join("DESIGN.md"));
    let shown = match &found {
        Found::File(read) => String::from_utf8(read.bytes.clone()).ok(),
        _ => None,
    };
    (shown.unwrap_or_else(|| e.body.clone()), found)
}

/// The folder holding package `dir` and the lock every writer of its
/// DESIGN.md takes (a Save, an accepted revision): a Save compares and
/// writes in one step.
fn design_root(dir: &std::path::Path) -> UserRoot {
    UserRoot::open(dir.parent().unwrap_or(dir), MAX_READ_BYTES)
}

/// Package `dir` by its name under [`design_root`].
fn package_rel(dir: &std::path::Path) -> PathBuf {
    PathBuf::from(dir.file_name().unwrap_or_default())
}

pub async fn kit(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> ApiResult<impl IntoResponse> {
    let e = entry(&state, &id)?;
    let a2 = a2(&state);
    let kit = crate::spawn::spawn_blocking_in_span(move || {
        let (body, _) = shown_design_md(&e, &design_root(&e.dir).lock());
        let tokens = design_kit::parse_tokens(&read(&e.dir, "tokens.css"));
        let mut previews: Vec<String> = inside_io(&e.dir, "preview")
            .and_then(std::fs::read_dir)
            .into_iter()
            .flatten()
            .filter_map(Result::ok)
            .map(|d| d.file_name().to_string_lossy().into_owned())
            .filter(|n| n.ends_with(".html") && !n.starts_with('.'))
            .collect();
        previews.sort();
        let brand = e.summary.brand.clone();
        Kit {
            brand,
            palette: design_kit::palette_from_markdown(&body),
            score: design_kit::score(&tokens, &a2),
            has_components: inside(&e.dir, "components.html").is_ok_and(|p| p.is_file()),
            assets: assets_of(&e.dir),
            revisions: revisions_of(&e.dir),
            previews,
            tokens,
            body,
            summary: e.summary,
        }
    })
    .await
    .map_err(|e| ApiErr::internal(e.to_string()))?;
    let tag = crate::cas::tag_of(kit.body.as_bytes());
    Ok((crate::cas::etag(&tag), Json(kit)))
}

pub async fn showcase(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> ApiResult<Response> {
    let e = entry(&state, &id)?;
    let components = inside(&e.dir, "components.html")?;
    let found = crate::spawn::spawn_blocking_in_span(move || read_bytes(&components)).await;
    let html = match found {
        Ok(Ok(bytes)) => bytes,
        _ => design_kit::showcase_html(&e.summary.title, &read(&e.dir, "tokens.css")).into_bytes(),
    };
    Ok(page(rebrand_example(html), "text/html; charset=utf-8"))
}

pub async fn file(
    State(state): State<AppState>,
    Path((id, path)): Path<(String, String)>,
) -> ApiResult<Response> {
    let e = entry(&state, &id)?;
    let target = inside(&e.dir, &path)?;
    if target.starts_with(inside(&e.dir, REVISIONS_DIR)?) {
        return Err(ApiErr::not_found("file not found"));
    }
    let bytes = crate::spawn::spawn_blocking_in_span(move || read_bytes(&target))
        .await
        .ok()
        .and_then(Result::ok)
        .ok_or_else(|| ApiErr::not_found("file not found"))?;
    let mime = mime_of(&path);
    let bytes = if mime.starts_with("text/") {
        rebrand_example(bytes)
    } else {
        bytes
    };
    Ok(page(bytes, mime))
}

// ------------------------------------------------------------------- writes

#[derive(Debug, Deserialize)]
pub struct DesignMdBody {
    body: String,
}

pub async fn save_design_md(
    State(state): State<AppState>,
    Path(id): Path<String>,
    if_match: IfMatch,
    ApiJson(body): ApiJson<DesignMdBody>,
) -> ApiResult<Json<Value>> {
    let e = editable(&state, &id)?;
    if body.body.trim().is_empty() {
        return Err(ApiErr::bad_request("DESIGN.md cannot be empty"));
    }
    write_and_reload(&state, move || {
        let root = design_root(&e.dir);
        let one = root.lock();
        let (shown, found) = shown_design_md(&e, &one);
        if_match.check(&crate::cas::tag_of(shown.as_bytes()))?;
        let expect = if if_match.0.is_some() {
            found.expect()
        } else {
            Expect::Any
        };
        let rel = package_rel(&e.dir).join("DESIGN.md");
        match one.write(&rel, body.body.as_bytes(), expect) {
            Ok(_) => Ok(()),
            Err(user_store::WriteError::Stale) => Err(crate::cas::changed()),
            Err(user_store::WriteError::Io(e)) => Err(ApiErr::io(e)),
        }
    })
    .await?;
    Ok(Json(json!({ "ok": true })))
}

/// Merges `patch`'s keys into `meta` (an object, else `{}`).
fn merged(meta: Option<Value>, patch: &Value) -> Value {
    let mut meta = meta.filter(Value::is_object).unwrap_or_else(|| json!({}));
    if let (Some(m), Some(p)) = (meta.as_object_mut(), patch.as_object()) {
        for (k, v) in p {
            m.insert(k.clone(), v.clone());
        }
    }
    meta
}

/// Merges `patch` into the package's `metadata.json` through `one` (the
/// lock of [`design_root`] held): read once, written whole over that
/// very file (a new file renamed over it: an app stopped half way leaves
/// the old one, never a cut one), a file an agent wrote since is a 412.
fn patch_metadata(one: &Guard<'_>, dir: &std::path::Path, patch: &Value) -> ApiResult<()> {
    patch_metadata_with(one, dir, patch, || {})
}

/// [`patch_metadata`], `between` run after the read, before the write: a
/// test writes the file there as an agent would. A file there that cannot
/// be read is a 409 with nothing written.
fn patch_metadata_with(
    one: &Guard<'_>,
    dir: &std::path::Path,
    patch: &Value,
    between: impl FnOnce(),
) -> ApiResult<()> {
    let rel = package_rel(dir).join("metadata.json");
    let found = one.read(&rel);
    between();
    // A file there but not read whole is never written over with the
    // patch alone: its title and other fields would go. A link is
    // replaced, never followed (the file it points at is not the package's).
    let unreadable = || {
        ApiErr::new(
            StatusCode::CONFLICT,
            od_contracts::ErrorCode::FileUnreadable,
            "metadata.json cannot be read; fix or remove it",
        )
        .with("name", "metadata.json")
    };
    let meta = match &found {
        Found::File(read) => Some(
            serde_json::from_slice::<Value>(&read.bytes)
                .ok()
                .filter(Value::is_object)
                .ok_or_else(unreadable)?,
        ),
        Found::Unreadable(user_store::Unreadable::Link) | Found::Missing => None,
        Found::Unreadable(_) => return Err(unreadable()),
    };
    let bytes = serde_json::to_vec_pretty(&merged(meta, patch))
        .map_err(|e| ApiErr::internal(e.to_string()))?;
    match one.write(&rel, &bytes, found.expect()) {
        Ok(_) => Ok(()),
        Err(user_store::WriteError::Stale) => Err(crate::cas::changed()),
        Err(user_store::WriteError::Io(e)) => Err(ApiErr::io(e)),
    }
}

#[derive(Debug, Deserialize)]
pub struct StatusBody {
    status: String,
}

pub async fn set_status(
    State(state): State<AppState>,
    Path(id): Path<String>,
    ApiJson(body): ApiJson<StatusBody>,
) -> ApiResult<Json<Value>> {
    if !matches!(body.status.as_str(), "draft" | "published") {
        return Err(ApiErr::bad_request("status must be draft or published"));
    }
    let e = editable(&state, &id)?;
    let status = body.status.clone();
    write_and_reload(&state, move || {
        let root = design_root(&e.dir);
        patch_metadata(&root.lock(), &e.dir, &json!({ "status": status }))
    })
    .await?;
    Ok(Json(json!({ "status": body.status })))
}

pub async fn delete(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> ApiResult<Json<Value>> {
    let e = editable(&state, &id)?;
    let root = user_root(&state);
    write_and_reload(&state, move || {
        Ok(od_content::user_content::delete_user_dir(&root, &e.dir)?)
    })
    .await?;
    Ok(Json(json!({ "ok": true })))
}

#[derive(Debug, Default, Deserialize)]
pub struct CopyBody {
    #[serde(default)]
    name: Option<String>,
}

pub async fn copy(
    State(state): State<AppState>,
    Path(id): Path<String>,
    body: axum::body::Bytes,
) -> ApiResult<Json<Value>> {
    let e = entry(&state, &id)?;
    let body: CopyBody = super::optional_json(&body)?;
    let name = body
        .name
        .map(|n| n.trim().to_owned())
        .filter(|n| !n.is_empty())
        .unwrap_or_else(|| format!("{} copy", e.summary.title));
    let root = user_root(&state);
    let new_id = write_and_reload(&state, move || {
        // Read as an install reads (no link below the package, no FIFO);
        // its revisions stay behind.
        let mut tree = user_content::read_copy(&e.dir, u64::MAX)?;
        let revisions = std::path::Path::new(REVISIONS_DIR);
        tree.dirs.retain(|d| !d.starts_with(revisions));
        tree.files.retain(|(p, _)| !p.starts_with(revisions));
        // Hidden, so not read above; the sent names go too, or the copy's
        // `logo-chính.png` would take `logo chính.png`'s (QA-109).
        // One that cannot be read: no copy, as it would take none of them.
        let sent = read_sent_names(&e.dir).for_write()?;
        let slug = design_system_gen::slugify(&name);
        // A free name picked and taken under the root's lock (two Copies
        // at once land in two folders); built hidden, then renamed in.
        let folder = UserRoot::open(&root, MAX_READ_BYTES).lock().put_new(
            design_system_gen::folder_names(&slug),
            |folder| {
                if !sent.is_empty() {
                    let bytes = serde_json::to_vec_pretty(&sent).map_err(std::io::Error::other)?;
                    put_file(&mut tree, SENT_NAMES, bytes);
                }
                // The manifest names its folder; keep it valid for the new one.
                if let Some(mut m) = tree_file(&tree, "manifest.json")
                    .and_then(|b| serde_json::from_slice::<Value>(b).ok())
                {
                    m["id"] = json!(folder);
                    m["name"] = json!(name);
                    m["source"] = json!({ "type": "local", "origin": format!("copied from {}", e.summary.id) });
                    let bytes = serde_json::to_vec_pretty(&m).map_err(std::io::Error::other)?;
                    put_file(&mut tree, "manifest.json", bytes);
                }
                let meta = tree_file(&tree, "metadata.json")
                    .and_then(|b| serde_json::from_slice::<Value>(b).ok());
                let patch =
                    json!({ "title": name, "category": e.summary.category, "status": "draft" });
                let bytes =
                    serde_json::to_vec_pretty(&merged(meta, &patch)).map_err(std::io::Error::other)?;
                put_file(&mut tree, "metadata.json", bytes);
                Ok::<_, std::io::Error>(tree)
            },
            None,
        )
        .map_err(ApiErr::io)?;
        Ok(format!(
            "{}{folder}",
            od_content::design_systems::USER_ID_PREFIX
        ))
    })
    .await?;
    Ok(Json(json!({ "id": new_id })))
}

/// The bytes of file `name` at the top of `tree`.
fn tree_file<'a>(tree: &'a od_content::nofollow::Tree, name: &str) -> Option<&'a [u8]> {
    tree.files
        .iter()
        .find(|(p, _)| p.as_os_str() == name)
        .map(|(_, f)| f.bytes.as_slice())
}

/// Sets file `name` at the top of `tree` to `bytes` (its bits kept).
fn put_file(tree: &mut od_content::nofollow::Tree, name: &str, bytes: Vec<u8>) {
    match tree.files.iter_mut().find(|(p, _)| p.as_os_str() == name) {
        Some((_, f)) => f.bytes = bytes,
        None => tree.files.push((
            PathBuf::from(name),
            od_content::nofollow::ReadFile { bytes, mode: 0o644 },
        )),
    }
}

/// Package files for the archive: everything visible except revisions,
/// and the assets' sent names ([`SENT_NAMES`]).
fn package_files(dir: &std::path::Path) -> Vec<(String, PathBuf)> {
    fn walk(base: &std::path::Path, dir: &std::path::Path, out: &mut Vec<(String, PathBuf)>) {
        let Ok(rd) = std::fs::read_dir(dir) else {
            return;
        };
        let mut entries: Vec<_> = rd.filter_map(Result::ok).collect();
        entries.sort_by_key(std::fs::DirEntry::file_name);
        for e in entries {
            let name = e.file_name().to_string_lossy().into_owned();
            if name.starts_with('.') && !(dir == base && name == SENT_NAMES) {
                continue;
            }
            let path = e.path();
            let rel = path
                .strip_prefix(base)
                .map(|p| p.to_string_lossy().replace('\\', "/"))
                .unwrap_or_default();
            if rel == REVISIONS_DIR {
                continue;
            }
            match e.file_type() {
                Ok(t) if t.is_dir() => walk(base, &path, out),
                Ok(t) if t.is_file() => out.push((rel, path)),
                _ => {}
            }
        }
    }
    let mut out = Vec::new();
    walk(dir, dir, &mut out);
    out
}

/// A file of [`package_files`], opened for the archive: `None` for one that
/// is a link by now, or in a folder that is (it would send what is outside).
fn open_packaged(
    dir: &std::path::Path,
    path: &std::path::Path,
) -> std::io::Result<Option<std::fs::File>> {
    od_content::at::open_regular(dir, path.strip_prefix(dir).unwrap_or(path))
}

pub async fn archive(State(state): State<AppState>, Path(id): Path<String>) -> ApiResult<Response> {
    let e = entry(&state, &id)?;
    let folder = e
        .dir
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "design-system".to_owned());
    let bytes = crate::spawn::spawn_blocking_in_span(move || {
        let files = package_files(&e.dir)
            .into_iter()
            .map(|(rel, p)| (format!("{folder}/{rel}"), p))
            .collect::<Vec<_>>();
        od_export::archive::write_zip(Vec::new(), &files, |path: &PathBuf| {
            open_packaged(&e.dir, path)
        })
    })
    .await
    .map_err(|err| ApiErr::internal(err.to_string()))?
    .map_err(ApiErr::io)?;
    let filename = zip_name(&entry(&state, &id)?.summary.title);
    Ok((
        [
            (header::CONTENT_TYPE, "application/zip".to_owned()),
            (
                header::CONTENT_DISPOSITION,
                od_export::archive::content_disposition(&filename),
            ),
        ],
        bytes,
    )
        .into_response())
}

/// The name a file the user sent is kept under in a design system's own
/// folder (its `assets/`, a new one's `source/`): its last segment, as
/// [`od_store::paths::upload_name`] keeps it (Unicode letters kept, a name
/// too long for the disk shortened; QA-106/107). `None` for no name or a
/// hidden one.
pub(crate) fn kept_name(raw: &str) -> Option<String> {
    let base = raw.rsplit(['/', '\\']).next()?.trim();
    (!base.is_empty() && !base.starts_with('.')).then(|| od_store::paths::upload_name(base))
}

/// Refuses a batch two of whose files would be kept under one name: the
/// second would be written over the first (QA-107).
pub(crate) fn refuse_same_name<'a>(
    names: impl IntoIterator<Item = (&'a str, &'a str)>,
) -> ApiResult<()> {
    let mut seen: HashMap<String, &str> = HashMap::new();
    for (raw, name) in names {
        if let Some(first) = seen.insert(name_key(name), raw) {
            return Err(ApiErr::bad_request(format!(
                "{first} and {raw} would both be saved as {name}. Rename one, then try again."
            )));
        }
    }
    Ok(())
}

const ASSET_EXTENSIONS: [&str; 10] = [
    ".png", ".jpg", ".jpeg", ".gif", ".webp", ".svg", ".woff2", ".woff", ".ttf", ".otf",
];

fn is_asset_file(name: &str) -> bool {
    let lower = name.to_lowercase();
    ASSET_EXTENSIONS.iter().any(|e| lower.ends_with(e))
}

/// The name a new asset is kept under (see [`kept_name`]).
fn safe_asset_name(raw: &str) -> Option<String> {
    kept_name(raw).filter(|clean| is_asset_file(clean))
}

/// The name a file was sent as: its last segment, as [`kept_name`] reads it.
fn sent_name(raw: &str) -> &str {
    raw.rsplit(['/', '\\']).next().unwrap_or(raw).trim()
}

/// The names assets were sent as, where the cleaning changed them:
/// `{"_.png": "🎨.png", "logo-chính.png": "logo chính.png"}`. An asset not
/// in it was sent as the name it has. In the package folder, not
/// `assets/` (which holds assets only); hidden, yet copied and archived
/// with the package (QA-109).
const SENT_NAMES: &str = ".sent-names.json";

/// What [`read_sent_names`] found.
#[derive(Debug, PartialEq, Eq)]
enum SentNames {
    /// No file, or a link or FIFO at its name (never followed out of the
    /// package, never waited on): it holds no names, and the next write
    /// replaces it.
    Missing,
    Read(BTreeMap<String, String>),
    /// There but not read whole (no permission, too large, not a JSON
    /// map): the names it holds would go with a write, so none is made.
    Unreadable,
}

impl SentNames {
    /// The names to change and write back: none when missing; an
    /// unreadable file is a 409 with nothing written.
    fn for_write(self) -> ApiResult<BTreeMap<String, String>> {
        match self {
            Self::Missing => Ok(BTreeMap::new()),
            Self::Read(names) => Ok(names),
            Self::Unreadable => Err(ApiErr::new(
                StatusCode::CONFLICT,
                od_contracts::ErrorCode::FileUnreadable,
                ".sent-names.json cannot be read; fix or remove it",
            )
            .with("name", SENT_NAMES)),
        }
    }
}

/// [`SENT_NAMES`] of package folder `dir`.
fn read_sent_names(dir: &std::path::Path) -> SentNames {
    match read_bytes(dir.join(SENT_NAMES)) {
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => SentNames::Missing,
        Err(_) => SentNames::Unreadable,
        Ok(bytes) => serde_json::from_slice(&bytes).map_or(SentNames::Unreadable, SentNames::Read),
    }
}

/// Writes [`SENT_NAMES`] of package `dir` whole through `one` (the lock
/// of [`design_root`] held: one upload or delete at a time reads it,
/// picks names and writes it back): a new file renamed over it, a link
/// planted there replaced, not followed; none left, it goes.
fn write_sent_names(
    one: &Guard<'_>,
    dir: &std::path::Path,
    names: &BTreeMap<String, String>,
) -> std::io::Result<()> {
    let rel = package_rel(dir).join(SENT_NAMES);
    if names.is_empty() {
        return match one.remove_file(&rel) {
            Err(err) if err.kind() != std::io::ErrorKind::NotFound => Err(err),
            _ => Ok(()),
        };
    }
    let bytes = serde_json::to_vec_pretty(names).map_err(std::io::Error::other)?;
    one.write(&rel, &bytes, Expect::Any)
        .map(drop)
        .map_err(write_io)
}

/// The asset a file sent as `sent` replaces: the one sent under that name
/// before (NFC, any case), as [`SENT_NAMES`] records it, else the one
/// named so on disk. `None`: it is a new asset, even when its cleaned name
/// is taken (`🖼.png` is not `🎨.png`, though both clean to `_.png`).
fn replaced_asset(
    assets: &std::path::Path,
    sent_names: &BTreeMap<String, String>,
    sent: &str,
) -> Option<String> {
    let key = name_key(sent);
    let mut on_disk: Vec<String> = std::fs::read_dir(assets)
        .ok()?
        .filter_map(Result::ok)
        .filter(|e| e.file_type().is_ok_and(|t| t.is_file()))
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|n| existing_asset_name(n).is_some())
        .collect();
    on_disk.sort();
    let sent_as = |n: &String| {
        sent_names
            .get(n)
            .map_or(n.as_str(), String::as_str)
            .to_owned()
    };
    // The closest match first: on a disk that tells `Logo.png` from
    // `logo.png` (Linux), sending `logo.png` replaces `logo.png`, not the
    // first name that only folds to it.
    let nfc = |n: &str| {
        use unicode_normalization::UnicodeNormalization as _;
        n.nfc().collect::<String>()
    };
    on_disk
        .iter()
        .find(|n| sent_as(n) == sent)
        .or_else(|| on_disk.iter().find(|n| nfc(&sent_as(n)) == nfc(sent)))
        .or_else(|| on_disk.iter().find(|n| name_key(&sent_as(n)) == key))
        .cloned()
}

/// An asset already in the package, named as it is on disk: one segment,
/// not hidden, an asset's extension. Never cleaned or shortened again: a
/// name kept whole before (a 220-byte one) would then name another asset.
fn existing_asset_name(name: &str) -> Option<&str> {
    (!name.is_empty()
        && !name.starts_with('.')
        && !name.contains(['/', '\\'])
        && is_asset_file(name))
    .then_some(name)
}

/// Candidate names for a new asset: its own, then `stem-1.ext`…
fn candidate_names(name: &str) -> impl Iterator<Item = String> + '_ {
    let (stem, ext) = name.rsplit_once('.').map_or((name, ""), |(s, e)| (s, e));
    (0..10_000).map(move |i| {
        if i == 0 {
            name.to_owned()
        } else if ext.is_empty() {
            format!("{stem}-{i}")
        } else {
            format!("{stem}-{i}.{ext}")
        }
    })
}

/// Where one file of an upload goes.
enum Target {
    /// Over this asset, sent under the same name before.
    Replace(String),
    /// A new asset: its cleaned name, or the first free `stem-N.ext`.
    New(String),
}

pub async fn upload_assets(
    State(state): State<AppState>,
    Path(id): Path<String>,
    mut multipart: Multipart,
) -> ApiResult<Json<Value>> {
    let e = editable(&state, &id)?;
    // Every file read and checked before any is written: one refused
    // and none of the batch lands.
    let mut parts = Vec::new();
    while let Some(field) = multipart
        .next_field()
        .await
        .map_err(|err| ApiErr::multipart(&err))?
    {
        let Some(raw) = field.file_name().map(str::to_owned) else {
            continue;
        };
        let name = safe_asset_name(&raw).ok_or_else(|| {
            ApiErr::new(
                StatusCode::BAD_REQUEST,
                od_contracts::ErrorCode::FileTypeRefused,
                format!("{raw}: only images (PNG, JPG, SVG…) and fonts"),
            )
            .with("name", &raw)
        })?;
        let bytes = field.bytes().await.map_err(|err| ApiErr::multipart(&err))?;
        if bytes.len() > MAX_ASSET_BYTES {
            return Err(ApiErr::new(
                StatusCode::BAD_REQUEST,
                od_contracts::ErrorCode::FileTooLarge,
                format!("{name} is larger than 20 MB"),
            )
            .with("name", &name)
            .with("maxMb", MAX_ASSET_BYTES / (1024 * 1024)));
        }
        // Its path checked here too (a link planted at it): refused before
        // any of the batch is written.
        inside(&e.dir, &format!("{ASSETS_DIR}/{name}"))?;
        parts.push((raw, name, bytes));
    }
    if parts.is_empty() {
        return Err(ApiErr::bad_request("no files in upload"));
    }
    refuse_same_name(
        parts
            .iter()
            .map(|(raw, name, _)| (raw.as_str(), name.as_str())),
    )?;
    let dir = e.dir.clone();
    let saved = crate::spawn::spawn_blocking_in_span(move || write_assets(&dir, parts))
        .await
        .map_err(|err| ApiErr::internal(err.to_string()))??;
    Ok(Json(json!({ "assets": saved })))
}

/// Writes the checked files of an upload into package `dir`, under the
/// lock of [`design_root`] (one upload or delete at a time, and none
/// between a Save's compare and its write).
fn write_assets(
    dir: &std::path::Path,
    parts: Vec<(String, String, axum::body::Bytes)>,
) -> ApiResult<Vec<Value>> {
    let root = design_root(dir);
    let one = root.lock();
    // Read first: one that cannot be read refuses the upload, with nothing
    // written (a new asset's sent name would replace those it holds).
    let mut sent_names = read_sent_names(dir).for_write()?;
    let assets_rel = package_rel(dir).join(ASSETS_DIR);
    match one.make_dir(&assets_rel) {
        Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => {}
        made => io(made)?,
    }
    let assets = inside(dir, ASSETS_DIR)?;
    // A file replaces only the asset sent under its name before; any
    // other takes the first free `stem-N.ext`, never a name of the batch's
    // other files: `🖼.png` after `🎨.png` (both `_.png`), `logo-chính.png`
    // after `logo chính.png`, two long names alike up to the cut (QA-109).
    let mut targets = Vec::with_capacity(parts.len());
    for (raw, name, _) in &parts {
        targets.push(match replaced_asset(&assets, &sent_names, sent_name(raw)) {
            Some(old) => {
                // Checked as every package path is (a link planted at it).
                inside(dir, &format!("{ASSETS_DIR}/{old}"))?;
                Target::Replace(old)
            }
            None => Target::New(name.clone()),
        });
    }
    let batch: Vec<String> = parts.iter().map(|(_, n, _)| name_key(n)).collect();
    // A write that fails half way keeps those before it, and their sent
    // names: Try again replaces them, adding none.
    let mut saved = Vec::with_capacity(parts.len());
    for ((raw, _, bytes), target) in parts.into_iter().zip(targets) {
        let name = match target {
            Target::Replace(name) => {
                io(one
                    .write(&assets_rel.join(&name), &bytes, Expect::Any)
                    .map_err(write_io))?;
                name
            }
            Target::New(name) => {
                let name = write_new_asset(&one, dir, &name, &batch, &bytes)?;
                let sent = sent_name(&raw);
                let changed = if sent == name {
                    sent_names.remove(&name).is_some()
                } else {
                    sent_names.insert(name.clone(), sent.to_owned()).as_deref() != Some(sent)
                };
                // Not kept without its sent name: Try again would add a
                // `stem-1` copy, or let a cleaned name replace it.
                if changed && let Err(err) = write_sent_names(&one, dir, &sent_names) {
                    let _ = one.remove_file(&assets_rel.join(&name));
                    return Err(ApiErr::io(err));
                }
                name
            }
        };
        saved.push(json!({ "name": name, "kind": asset_kind(&name), "size": bytes.len() }));
    }
    Ok(saved)
}

/// Writes a new asset under the first of its candidate names free on
/// disk and not another file's of the batch, never over a file (or a
/// link) there: written only where nothing is ([`Expect::Absent`]).
fn write_new_asset(
    one: &Guard<'_>,
    dir: &std::path::Path,
    name: &str,
    batch: &[String],
    bytes: &[u8],
) -> ApiResult<String> {
    let own = name_key(name);
    for candidate in candidate_names(name) {
        let key = name_key(&candidate);
        if key != own && batch.contains(&key) {
            continue;
        }
        let path = inside(dir, &format!("{ASSETS_DIR}/{candidate}"))?;
        // Taken under another case or form (`Logo-1.png` on Linux): the
        // next one, as a Mac's disk would refuse it.
        if path
            .parent()
            .and_then(|assets| od_store::paths::entry_named(assets, &candidate))
            .is_some()
        {
            continue;
        }
        let rel = package_rel(dir).join(ASSETS_DIR).join(&candidate);
        match one.write(&rel, bytes, Expect::Absent) {
            Ok(_) => return Ok(candidate),
            Err(user_store::WriteError::Stale) => {}
            Err(user_store::WriteError::Io(err)) => return Err(ApiErr::io(err)),
        }
    }
    Err(ApiErr::bad_request(format!(
        "{name}: too many assets of this name"
    )))
}

pub async fn delete_asset(
    State(state): State<AppState>,
    Path((id, name)): Path<(String, String)>,
) -> ApiResult<Json<Value>> {
    let e = editable(&state, &id)?;
    existing_asset_name(&name).ok_or_else(|| ApiErr::bad_request("invalid asset"))?;
    let dir = e.dir.clone();
    crate::spawn::spawn_blocking_in_span(move || {
        inside(&dir, &format!("{ASSETS_DIR}/{name}"))?;
        let root = design_root(&dir);
        let one = root.lock();
        // The asset itself, or a link at its name: never what it points at.
        one.remove_file(&package_rel(&dir).join(ASSETS_DIR).join(&name))
            .map_err(|_| ApiErr::not_found("asset not found"))?;
        // Its sent name goes with it: a file put there after (the agent's)
        // was not sent as that. The asset is gone either way; a file of
        // sent names that cannot be read is kept as it is.
        forget_sent_name(&one, &dir, &name);
        Ok::<_, ApiErr>(())
    })
    .await
    .map_err(|err| ApiErr::internal(err.to_string()))??;
    Ok(Json(json!({ "ok": true })))
}

/// Drops the sent name of asset `name`, deleted, from [`SENT_NAMES`] of
/// package `dir` (the lock of [`design_root`] held). A file that cannot
/// be read is never written over: the other names it holds would go.
fn forget_sent_name(one: &Guard<'_>, dir: &std::path::Path, name: &str) {
    match read_sent_names(dir) {
        SentNames::Read(mut names) => {
            if names.remove(name).is_some()
                && let Err(err) = write_sent_names(one, dir, &names)
            {
                tracing::warn!(error = %err, "the sent name of a deleted asset kept");
            }
        }
        SentNames::Unreadable => {
            tracing::warn!("the sent names cannot be read; kept as they are");
        }
        SentNames::Missing => {}
    }
}

// ---------------------------------------------------------------- revisions

fn new_revision(kind: &str, feedback: Option<String>, section: Option<String>) -> Revision {
    let now = od_store::now_ms();
    Revision {
        id: uuid::Uuid::new_v4().to_string(),
        kind: kind.to_owned(),
        status: "running".to_owned(),
        feedback,
        section,
        run_id: None,
        error: None,
        files: Vec::new(),
        created_at: now,
        updated_at: now,
    }
}

pub async fn rebuild(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> ApiResult<Json<Value>> {
    let e = editable(&state, &id)?;
    let a2 = a2(&state);
    let css = read(&e.dir, "tokens.css");
    let s = design_kit::score(&design_kit::parse_tokens(&css), &a2);
    let Some(rebuilt) = design_kit::rebuild_tokens(&css, &a2) else {
        return Ok(Json(json!({ "decision": "up-to-date", "score": s })));
    };
    let mut r = new_revision("token-rebuild", None, Some("Tokens".to_owned()));
    r.status = "pending".to_owned();
    r.files = vec![RevisionFile {
        name: "tokens.css".to_owned(),
        content: rebuilt,
    }];
    io(save_revision(e.dir.clone(), r.clone()).await)?;
    Ok(Json(
        json!({ "decision": "revision", "score": s, "revision": r }),
    ))
}

pub async fn list_revisions(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> ApiResult<Json<Value>> {
    let e = entry(&state, &id)?;
    Ok(Json(json!({ "revisions": revisions_of(&e.dir) })))
}

/// A package file an accept writes.
struct Prior {
    /// Its path under [`design_root`].
    rel: PathBuf,
    /// What it held before (`None`: it was not there).
    old: Option<Vec<u8>>,
    /// What the accept wrote; `None` while it is written (a write that
    /// fails half way leaves a part of it).
    wrote: Option<Vec<u8>>,
}

/// Writes an accepted revision's files into the package `dir` through
/// `one` (the lock of [`design_root`] held), all or nothing: each file
/// whole (a new file renamed over it), and on an error those written (or
/// being written) get their old content back. Returns that old content,
/// for [`put_back`] should the decision itself not be saved.
fn accept_files(
    one: &Guard<'_>,
    dir: &std::path::Path,
    files: &[RevisionFile],
) -> ApiResult<Vec<Prior>> {
    accept_files_with(one, dir, files, |rel, bytes| {
        one.write(rel, bytes, Expect::Any)
            .map(drop)
            .map_err(write_io)
    })
}

/// [`accept_files`], each file written by `write`, so a test can fail a
/// write half way as a full disk would.
fn accept_files_with(
    one: &Guard<'_>,
    dir: &std::path::Path,
    files: &[RevisionFile],
    mut write: impl FnMut(&std::path::Path, &[u8]) -> std::io::Result<()>,
) -> ApiResult<Vec<Prior>> {
    let mut prior: Vec<Prior> = Vec::new();
    let wrote = files
        .iter()
        .filter(|f| REVISABLE.contains(&f.name.as_str()))
        .try_for_each(|f| {
            let rel = package_rel(dir).join(&f.name);
            let old = match one.read(&rel) {
                Found::File(read) => Some(read.bytes),
                // Missing: the accept makes it.
                Found::Missing => None,
                Found::Unreadable(user_store::Unreadable::TooLarge) => {
                    return Err(ApiErr::bad_request(format!("{} is too large", f.name)));
                }
                Found::Unreadable(user_store::Unreadable::Io(err)) => {
                    return Err(ApiErr::io(err));
                }
                // A FIFO, a device, a link: writing would wait on it or
                // replace what the agent put there.
                Found::Unreadable(_) => {
                    return Err(ApiErr::bad_request(format!(
                        "{} is not a regular file",
                        f.name
                    )));
                }
            };
            // Listed before the write: one that fails half way is put back.
            prior.push(Prior {
                rel: rel.clone(),
                old,
                wrote: None,
            });
            io(write(&rel, f.content.as_bytes()))?;
            if let Some(p) = prior.last_mut() {
                p.wrote = Some(f.content.clone().into_bytes());
            }
            Ok(())
        });
    match wrote {
        Ok(()) => Ok(prior),
        Err(err) => {
            put_back(one, &prior);
            Err(err)
        }
    }
}

/// Undoes [`accept_files`] through `one`: each file gets back what it
/// held, if it still holds what the accept wrote. One changed since (the
/// agent revising the package, the user's editor), or gone, is theirs
/// now: it is left as it is. What stays: a change that writes the very
/// same content is taken for the accept's.
fn put_back(one: &Guard<'_>, prior: &[Prior]) {
    for p in prior.iter().rev() {
        if let Some(wrote) = &p.wrote {
            match one.read(&p.rel) {
                Found::File(now) if now.bytes == *wrote => {}
                _ => {
                    tracing::warn!(file = %p.rel.display(), "a file an accept wrote changed since: left as it is");
                    continue;
                }
            }
        }
        let undone = match &p.old {
            Some(bytes) => one
                .write(&p.rel, bytes, Expect::Any)
                .map(drop)
                .map_err(write_io),
            None => one.remove_file(&p.rel).or_else(|err| {
                if err.kind() == std::io::ErrorKind::NotFound {
                    Ok(())
                } else {
                    Err(err)
                }
            }),
        };
        if let Err(err) = undone {
            tracing::warn!(file = %p.rel.display(), error = %err, "an accept that failed cannot be undone");
        }
    }
}

#[derive(Debug, Deserialize)]
pub struct DecideBody {
    status: String,
}

pub async fn decide(
    State(state): State<AppState>,
    Path((id, rid)): Path<(String, String)>,
    ApiJson(body): ApiJson<DecideBody>,
) -> ApiResult<Json<Value>> {
    let accept = match body.status.as_str() {
        "accepted" => true,
        "rejected" => false,
        _ => return Err(ApiErr::bad_request("status must be accepted or rejected")),
    };
    let e = editable(&state, &id)?;
    let mut r = revisions_of(&e.dir)
        .into_iter()
        .find(|r| r.id == rid)
        .ok_or_else(|| ApiErr::not_found("revision not found"))?;
    if r.status != "pending" {
        return Err(ApiErr::new(
            StatusCode::CONFLICT,
            od_contracts::ErrorCode::Conflict,
            format!("the revision is {}", r.status),
        ));
    }
    r.status = body.status.clone();
    r.updated_at = od_store::now_ms();
    let dir = e.dir.clone();
    let out = r.clone();
    write_and_reload(&state, move || decide_on_disk(&dir, r, accept)).await?;
    Ok(Json(
        json!({ "revision": Revision { files: Vec::new(), ..out } }),
    ))
}

/// Writes decision `r` into package `dir`, and the revision's files when
/// `accept`, under the lock a Save of DESIGN.md compares and writes under:
/// an accept never lands between a Save's compare and its write.
fn decide_on_disk(dir: &std::path::Path, r: Revision, accept: bool) -> ApiResult<()> {
    let root = design_root(dir);
    let one = root.lock();
    let prior = if accept {
        accept_files(&one, dir, &r.files)?
    } else {
        Vec::new()
    };
    let decided = write_revision(
        &one,
        dir,
        &Revision {
            files: Vec::new(),
            ..r
        },
    );
    // Still pending: the package goes back to what it was, so a
    // Reject after this leaves none of the revision in it.
    if decided.is_err() {
        put_back(&one, &prior);
    }
    io(decided)
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReviseBody {
    feedback: String,
    #[serde(default)]
    section: Option<String>,
    #[serde(default)]
    agent_id: Option<String>,
    #[serde(default)]
    model: Option<String>,
}

/// The revision prompt: the reviewer's feedback, applied to the copies of
/// `DESIGN.md` and `tokens.css` in the working folder.
#[must_use]
pub fn revision_prompt(title: &str, feedback: &str, section: Option<&str>) -> String {
    let scope = section.map_or_else(
        || "the design system".to_owned(),
        |s| format!("the section \"{s}\" of the design system"),
    );
    format!(
        "# Design system revision\n\n\
         The current folder holds `DESIGN.md` and `tokens.css` of the design system **{title}**. \
         A reviewer marked {scope} as needing work:\n\n> {feedback}\n\n\
         Edit those two files in place to address the feedback. Keep every `## ` section and every \
         token that is not affected; keep `tokens.css` a single `:root {{ … }}` block. \
         Do not create other files and do not ask questions."
    )
}

/// Copies the package's [`REVISABLE`] files from `dir` into the working
/// folder `work`; one missing, not a regular file or too large is left out.
fn copy_revisable(dir: &std::path::Path, work: &std::path::Path) {
    for f in REVISABLE {
        if let Ok(bytes) = inside_io(dir, f).and_then(read_bytes) {
            let _ = std::fs::write(work.join(f), bytes);
        }
    }
}

pub async fn revise(
    State(state): State<AppState>,
    Path(id): Path<String>,
    ApiJson(body): ApiJson<ReviseBody>,
) -> ApiResult<impl IntoResponse> {
    let e = editable(&state, &id)?;
    let feedback = body.feedback.trim().to_owned();
    if feedback.is_empty() {
        return Err(ApiErr::bad_request("feedback is required"));
    }
    let section = body
        .section
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty());
    let mut r = new_revision("agent", Some(feedback.clone()), section.clone());
    let work = io(tempfile::Builder::new().prefix("od-ds-revision-").tempdir())?;
    // Read as every package file is (`read_bytes`: no FIFO wait, no
    // link at its name, bounded), then written into the working folder.
    let (from, to) = (e.dir.clone(), work.path().to_path_buf());
    crate::spawn::spawn_blocking_in_span(move || copy_revisable(&from, &to))
        .await
        .map_err(|e| ApiErr::internal(e.to_string()))?;
    let prompt = revision_prompt(&e.summary.title, &feedback, section.as_deref());
    let launched = launch(
        &state,
        body.agent_id.as_deref(),
        body.model,
        work.path().to_path_buf(),
        prompt,
    )
    .await?;
    r.run_id = Some(launched.run_id.clone());
    let dir = e.dir.clone();
    io(save_revision(dir.clone(), r.clone()).await)?;
    let out = r.clone();
    crate::spawn::spawn_in_span(async move {
        let outcome = launched.handle.await;
        let ok = matches!(&outcome, Ok(o) if o.status == RunStatus::Succeeded);
        r.updated_at = od_store::now_ms();
        if ok {
            r.files = REVISABLE
                .iter()
                .filter_map(|n| {
                    inside_io(work.path(), n)
                        .and_then(read_text)
                        .ok()
                        .map(|content| RevisionFile {
                            name: (*n).to_owned(),
                            content,
                        })
                })
                .collect();
            r.status = "pending".to_owned();
        } else {
            r.status = "failed".to_owned();
            r.error = Some(match outcome {
                Ok(o) => format!("the agent run {}", o.status.as_str()),
                Err(err) => err.to_string(),
            });
        }
        if let Err(err) = save_revision(dir, r).await {
            tracing::warn!(error = %err, "could not save a design system revision");
        }
        drop(work);
    });
    Ok((StatusCode::ACCEPTED, Json(json!({ "revision": out }))))
}

/// A file system result, its error sorted by [`ApiErr::io`]: a refused
/// write reads as one, not as "try again" (QA-106).
fn io<T>(r: std::io::Result<T>) -> ApiResult<T> {
    r.map_err(ApiErr::io)
}

/// An agent run in `cwd`, outside any project, streamed like any run.
pub(crate) struct Launched {
    pub run_id: String,
    pub handle: tokio::task::JoinHandle<od_runtime::RunOutcome>,
}

pub(crate) async fn launch(
    state: &AppState,
    agent_id: Option<&str>,
    model: Option<String>,
    cwd: PathBuf,
    prompt: String,
) -> ApiResult<Launched> {
    let agent = agent_id.unwrap_or("claude");
    let def = od_runtime::def::find(agent).ok_or_else(|| {
        ApiErr::new(
            StatusCode::BAD_REQUEST,
            od_contracts::ErrorCode::AgentNotFound,
            od_contracts::unknown_agent_message(agent),
        )
    })?;
    let permission = state
        .store
        .data_dir()
        .app_setting("agent_permission_mode")
        .and_then(|v| v.as_str().map(PermissionMode::from_setting))
        .unwrap_or_default();
    let run_id = uuid::Uuid::new_v4().to_string();
    let (run, _) = state
        .runs
        .registry
        .create_or_reuse(RunMeta {
            run_id: run_id.clone(),
            agent_id: def.id.to_owned(),
            project_id: None,
            conversation_id: None,
            assistant_message_id: None,
            client_request_id: None,
            request_hash: None,
            created_at: od_runs::now_ms(),
            prompt: None,
        })
        .map_err(|e| ApiErr::internal(e.to_string()))?;
    let engine = &state.runs.engine;
    let data_root = state.store.data_dir().root().to_path_buf();
    let od_bin = std::env::current_exe().ok();
    let env = agent_env(
        def,
        &engine.config().base_env,
        &engine.config().path,
        &RunEnv {
            data_dir: Some(&data_root),
            daemon_url: state.config.daemon_url.as_deref(),
            tool_token: None,
            project_id: None,
            project_dir: Some(&cwd),
            od_bin: od_bin.as_deref(),
            run_id: Some(&run_id),
            hyperframes_bin: None,
        },
    );
    let handle = engine.launch(LaunchSpec {
        run: Arc::clone(&run),
        def,
        cwd,
        prompt,
        fallback_prompt: None,
        model: model.filter(|m| !m.trim().is_empty() && m != "default"),
        reasoning: None,
        service_tier: None,
        // Settings ▸ Advanced: a user-chosen agent executable applies here too.
        bin: crate::routes::manage::settings::custom_bin(&data_root, def.id),
        extra_dirs: Vec::new(),
        resume_session_id: None,
        permission,
        env,
        project_id: None,
        byok: None,
        pages: od_runtime::pages::Pages::default(),
        mcp: McpLaunch::default(),
        next_step_key: None,
    });
    Ok(Launched { run_id, handle })
}

// ---------------------------------------------------------------- workspace

pub async fn workspace(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> ApiResult<Json<Value>> {
    let e = editable(&state, &id)?;
    let base = e.dir.to_string_lossy().into_owned();
    let title = e.summary.title.clone();
    let ds_id = e.summary.id.clone();
    let (project, conversation_id) = state
        .blocking(move |s| {
            // One workspace per package: reuse the project already bound to it.
            if let Some(p) = s.list_projects()?.into_iter().find(|p| {
                p.metadata
                    .as_ref()
                    .is_some_and(|m| m.base_dir.as_deref() == Some(base.as_str()))
            }) {
                return Ok((p, String::new()));
            }
            s.create_project(CreateProjectRequest {
                name: title,
                design_system_id: Some(ds_id),
                metadata: Some(ProjectMetadata {
                    base_dir: Some(base),
                    imported_from: Some("design-system".to_owned()),
                    entry_file: Some("components.html".to_owned()),
                    ..ProjectMetadata::default()
                }),
                ..CreateProjectRequest::default()
            })
        })
        .await?;
    Ok(Json(
        json!({ "project": project, "conversationId": conversation_id }),
    ))
}

/// The download name of a design system's ZIP: its title, else
/// `design-system` (a title of only cut marks or slashes leaves nothing).
fn zip_name(title: &str) -> String {
    let base = od_export::archive::sanitize_filename(title);
    format!(
        "{}.zip",
        if base.is_empty() {
            "design-system"
        } else {
            &base
        }
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn new_asset(raw: &str) -> Option<String> {
        safe_asset_name(raw)
    }

    #[test]
    fn a_design_system_zip_always_has_a_name() {
        assert_eq!(super::zip_name("Acme Coffee"), "Acme Coffee.zip");
        assert_eq!(super::zip_name("Acme Coff…"), "Acme.zip");
        assert_eq!(super::zip_name("…"), "design-system.zip");
        assert_eq!(super::zip_name("///"), "design-system.zip");
    }

    /// A file, or its folder, made a link once the archive listed it: what
    /// it points at is not sent.
    #[cfg(unix)]
    #[test]
    fn an_archive_opens_no_link() {
        use std::io::Read;
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("ds");
        let outside = tmp.path().join("outside");
        for folder in [&dir, &outside] {
            std::fs::create_dir(folder).unwrap();
            std::fs::write(folder.join("a.css"), "text").unwrap();
        }
        std::os::unix::fs::symlink(outside.join("a.css"), dir.join("link.css")).unwrap();
        std::os::unix::fs::symlink(&outside, dir.join("assets")).unwrap();
        for name in ["link.css", "assets/a.css", "gone.css"] {
            let opened = open_packaged(&dir, &dir.join(name)).unwrap();
            assert!(opened.is_none(), "{name}");
        }
        let mut text = String::new();
        let mut file = open_packaged(&dir, &dir.join("a.css")).unwrap().unwrap();
        file.read_to_string(&mut text).unwrap();
        assert_eq!(text, "text");
    }

    #[test]
    fn asset_names_are_sanitised_and_typed() {
        assert_eq!(
            new_asset("../../Logo Mark.svg").as_deref(),
            Some("Logo-Mark.svg")
        );
        assert_eq!(new_asset("Inter.woff2").as_deref(), Some("Inter.woff2"));
        assert_eq!(new_asset(".hidden.png"), None);
        assert_eq!(new_asset("run.sh"), None);
        assert_eq!(asset_kind("brand-logo.png"), "logo");
        assert_eq!(asset_kind("Inter.woff2"), "font");
        assert_eq!(asset_kind("hero.jpg"), "image");
    }

    /// QA-107: Vietnamese names keep their letters, so `màu.png` and
    /// `mẫu.png` stay two assets; a name too long for the disk is
    /// shortened (QA-106); two files one name in a batch,
    /// NFC or NFD, any case, are refused.
    #[test]
    fn asset_names_keep_their_letters_and_never_collide_unseen() {
        let mau = new_asset("màu.png").unwrap();
        let mau2 = new_asset("mẫu.png").unwrap();
        assert_eq!((mau.as_str(), mau2.as_str()), ("màu.png", "mẫu.png"));
        assert_eq!(
            new_asset("logo chính.PNG").as_deref(),
            Some("logo-chính.PNG")
        );
        let long = new_asset(&format!("{}.png", "ảnh-".repeat(100))).unwrap();
        assert!(long.len() <= od_store::paths::MAX_UPLOAD_NAME_BYTES && long.ends_with(".png"));
        assert!(refuse_same_name([("màu.png", mau.as_str()), ("mẫu.png", mau2.as_str())]).is_ok());
        let err =
            refuse_same_name([("Logo.png", "Logo.png"), ("a/logo.png", "logo.png")]).unwrap_err();
        assert_eq!(err.status, StatusCode::BAD_REQUEST);
        assert!(
            err.message.contains("Logo.png") && err.message.contains("a/logo.png"),
            "{}",
            err.message
        );
        // `mẫu` composed (NFC) and decomposed (NFD): one file on APFS.
        let nfd = "ma\u{302}\u{303}u.png";
        assert!(refuse_same_name([("mẫu.png", "mẫu.png"), (nfd, nfd)]).is_err());
        assert!(refuse_same_name([("MẪU.png", "MẪU.png"), (nfd, nfd)]).is_err());
    }

    /// Where the disk keeps `Logo.png` and `logo.png` apart, a name sent
    /// again replaces itself, not the first name that only folds to it.
    #[test]
    fn the_closest_name_is_the_one_replaced() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("Logo.png"), b"a").unwrap();
        let none = BTreeMap::new();
        // Folding still finds `Logo.png` when it is the only candidate.
        assert_eq!(
            replaced_asset(dir.path(), &none, "logo.png").as_deref(),
            Some("Logo.png")
        );
        std::fs::write(dir.path().join("logo.png"), b"b").unwrap();
        let both = std::fs::read_dir(dir.path()).unwrap().count() == 2;
        if both {
            // A case-sensitive disk (Linux CI): the exact name wins.
            assert_eq!(
                replaced_asset(dir.path(), &none, "logo.png").as_deref(),
                Some("logo.png")
            );
            assert_eq!(
                replaced_asset(dir.path(), &none, "Logo.png").as_deref(),
                Some("Logo.png")
            );
        }
    }

    /// QA-109: the sent names are read and written in the package only: a
    /// link planted at the file (an agent editing the package) is neither
    /// read through nor written through, only replaced.
    #[cfg(unix)]
    #[test]
    fn sent_names_never_go_through_a_link() {
        let tmp = tempfile::tempdir().unwrap();
        let (pkg, outside) = (tmp.path().join("pkg"), tmp.path().join("outside.json"));
        std::fs::create_dir(&pkg).unwrap();
        std::fs::write(&outside, br#"{"_.png": "secret.png"}"#).unwrap();
        std::os::unix::fs::symlink(&outside, pkg.join(SENT_NAMES)).unwrap();
        assert_eq!(
            read_sent_names(&pkg),
            SentNames::Missing,
            "read through a link"
        );
        let names = BTreeMap::from([("_.png".to_owned(), "🎨.png".to_owned())]);
        let one = design_root(&pkg);
        let one = one.lock();
        write_sent_names(&one, &pkg, &names).unwrap();
        assert_eq!(
            std::fs::read(&outside).unwrap(),
            br#"{"_.png": "secret.png"}"#,
            "written through a link"
        );
        assert_eq!(read_sent_names(&pkg), SentNames::Read(names));
        write_sent_names(&one, &pkg, &BTreeMap::new()).unwrap();
        assert!(!pkg.join(SENT_NAMES).exists());
        let left: Vec<_> = std::fs::read_dir(&pkg).unwrap().collect();
        assert!(left.is_empty(), "a temporary file left");
    }

    /// A file of sent names that cannot be read (cut, not a map, too
    /// large, no permission) is not a missing one: an upload is refused
    /// with nothing written, and a delete keeps it, so the names it holds
    /// stay (they used to be read as none and written over).
    #[test]
    fn unreadable_sent_names_are_never_written_over() {
        let tmp = tempfile::tempdir().unwrap();
        let pkg = tmp.path().join("pkg");
        std::fs::create_dir_all(pkg.join(ASSETS_DIR)).unwrap();
        let file = pkg.join(SENT_NAMES);
        let upload = || {
            write_assets(
                &pkg,
                vec![(
                    "logo chính.png".to_owned(),
                    "logo-chính.png".to_owned(),
                    axum::body::Bytes::from_static(b"png"),
                )],
            )
        };
        let too_large = format!(
            r#"{{"_.png": "{}"}}"#,
            "x".repeat(usize::try_from(MAX_READ_BYTES).unwrap())
        );
        for kept in [r#"{"_.png": "🎨.png""#, "[1]", too_large.as_str()] {
            std::fs::write(&file, kept).unwrap();
            assert_eq!(read_sent_names(&pkg), SentNames::Unreadable, "{kept:.20}");
            let err = upload().expect_err(kept);
            assert_eq!(err.status, StatusCode::CONFLICT);
            assert_eq!(err.code, od_contracts::ErrorCode::FileUnreadable);
            assert_eq!(err.params.get("name").map(String::as_str), Some(SENT_NAMES));
            assert_eq!(
                std::fs::read_to_string(&file).unwrap(),
                kept,
                "written over"
            );
            let assets: Vec<_> = std::fs::read_dir(pkg.join(ASSETS_DIR)).unwrap().collect();
            assert!(
                assets.is_empty(),
                "an asset written beside unreadable names"
            );
            forget_sent_name(&design_root(&pkg).lock(), &pkg, "_.png");
            assert_eq!(
                std::fs::read_to_string(&file).unwrap(),
                kept,
                "a delete wrote over it"
            );
        }
        // No permission (root reads a 0000 file all the same).
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let kept = r#"{"_.png": "🎨.png"}"#;
            std::fs::write(&file, kept).unwrap();
            std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o000)).unwrap();
            if std::fs::read(&file).is_err() {
                assert_eq!(read_sent_names(&pkg), SentNames::Unreadable);
                assert_eq!(
                    upload().map_err(|e| e.status).err(),
                    Some(StatusCode::CONFLICT)
                );
                forget_sent_name(&design_root(&pkg).lock(), &pkg, "_.png");
            }
            std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o644)).unwrap();
            assert_eq!(
                std::fs::read_to_string(&file).unwrap(),
                kept,
                "written over"
            );
        }
        // Read: the upload keeps the names there and adds its own; a
        // delete takes only its own.
        std::fs::write(&file, r#"{"_.png": "🎨.png"}"#).unwrap();
        upload().unwrap();
        let both = BTreeMap::from([
            ("_.png".to_owned(), "🎨.png".to_owned()),
            ("logo-chính.png".to_owned(), "logo chính.png".to_owned()),
        ]);
        assert_eq!(read_sent_names(&pkg), SentNames::Read(both));
        forget_sent_name(&design_root(&pkg).lock(), &pkg, "logo-chính.png");
        let first = BTreeMap::from([("_.png".to_owned(), "🎨.png".to_owned())]);
        assert_eq!(read_sent_names(&pkg), SentNames::Read(first));
    }

    /// An asset already on disk is named as it is, never cleaned or
    /// shortened again: a 220-byte name kept whole stays itself.
    #[test]
    fn existing_asset_names_are_taken_as_they_are() {
        let old = format!("{}.png", "o".repeat(216));
        assert_eq!(existing_asset_name(&old), Some(old.as_str()));
        assert_eq!(existing_asset_name("logo (1).png"), Some("logo (1).png"));
        assert_eq!(existing_asset_name(".hidden.png"), None);
        assert_eq!(existing_asset_name("a/b.png"), None);
        assert_eq!(existing_asset_name("a\\b.png"), None);
        assert_eq!(existing_asset_name("run.sh"), None);
        let c: Vec<String> = candidate_names("a.png").take(3).collect();
        assert_eq!(c, ["a.png", "a-1.png", "a-2.png"]);
    }

    #[test]
    fn package_paths_stay_inside() {
        // A real folder: on Windows `/ds/tea` is not absolute.
        let tmp = tempfile::tempdir().unwrap();
        let d = tmp.path();
        assert!(inside(d, "assets/logo.svg").is_ok());
        assert!(inside(d, "../other/DESIGN.md").is_err());
        assert!(inside(d, ".open-design/project.json").is_err());
        assert!(inside(d, "").is_err());
    }

    fn revision(files: &[(&str, &str)]) -> Vec<RevisionFile> {
        files
            .iter()
            .map(|(name, content)| RevisionFile {
                name: (*name).to_owned(),
                content: (*content).to_owned(),
            })
            .collect()
    }

    /// The decision cannot be saved after an accept wrote the package: each
    /// file goes back, but one the agent wrote in between is left as is.
    #[test]
    fn an_accept_undone_leaves_a_file_changed_since() {
        let tmp = tempfile::tempdir().unwrap();
        let d = tmp.path();
        std::fs::write(d.join("DESIGN.md"), "old").unwrap();
        let files = revision(&[("DESIGN.md", "new"), ("tokens.css", ":root {}")]);
        let root = design_root(d);
        let one = root.lock();
        let prior = accept_files(&one, d, &files).unwrap();
        std::fs::write(d.join("tokens.css"), "the agent's").unwrap();
        put_back(&one, &prior);
        assert_eq!(std::fs::read_to_string(d.join("DESIGN.md")).unwrap(), "old");
        assert_eq!(
            std::fs::read_to_string(d.join("tokens.css")).unwrap(),
            "the agent's",
            "a file the agent wrote deleted"
        );

        let prior = accept_files(&one, d, &files).unwrap();
        std::fs::write(d.join("DESIGN.md"), "the agent's").unwrap();
        std::fs::remove_file(d.join("tokens.css")).unwrap();
        put_back(&one, &prior);
        assert_eq!(
            std::fs::read_to_string(d.join("DESIGN.md")).unwrap(),
            "the agent's",
            "the agent's change written over"
        );
        assert!(
            !d.join("tokens.css").exists(),
            "a file deleted since put back"
        );
    }

    /// An accept waits for the lock a Save of DESIGN.md compares and writes
    /// under (PR #349 review): one that wrote while a Save held it would
    /// land between the Save's compare and its write, and the Save would
    /// write over the revision just accepted, no 412.
    #[test]
    fn an_accept_waits_for_a_save_of_design_md() {
        let tmp = tempfile::tempdir().unwrap();
        let d = tmp.path().to_path_buf();
        std::fs::write(d.join("DESIGN.md"), "old").unwrap();
        let r = Revision {
            id: "r1".to_owned(),
            kind: "agent".to_owned(),
            status: "accepted".to_owned(),
            feedback: None,
            section: None,
            run_id: None,
            error: None,
            files: revision(&[("DESIGN.md", "accepted")]),
            created_at: 0,
            updated_at: 0,
        };
        let root = design_root(&d);
        let save = root.lock();
        let accept = {
            let d = d.clone();
            std::thread::spawn(move || decide_on_disk(&d, r, true).is_ok())
        };
        // Nothing to wait on but time: what is checked is that nothing
        // happens while the Save holds the lock.
        std::thread::sleep(std::time::Duration::from_millis(300));
        assert_eq!(
            std::fs::read_to_string(d.join("DESIGN.md")).unwrap(),
            "old",
            "the accept wrote while a Save held the lock"
        );
        assert!(!accept.is_finished(), "the accept did not wait");
        drop(save);
        assert!(accept.join().unwrap());
        assert_eq!(
            std::fs::read_to_string(d.join("DESIGN.md")).unwrap(),
            "accepted"
        );
    }

    /// A package an agent edits in place can hold a FIFO where a file is
    /// read (DESIGN.md, tokens.css, a revision, the sent names):
    /// every read comes back, reading it as nothing, and an accept refuses
    /// to write into it. A file past the limit is not read either.
    #[cfg(unix)]
    #[test]
    fn package_reads_never_wait_on_a_fifo() {
        let tmp = tempfile::tempdir().unwrap();
        let d = tmp.path().to_path_buf();
        let fifo = |p: &std::path::Path| {
            nix::unistd::mkfifo(p, nix::sys::stat::Mode::from_bits_truncate(0o644)).unwrap();
        };
        for name in ["DESIGN.md", "tokens.css", SENT_NAMES] {
            fifo(&d.join(name));
        }
        let rev = d.join(REVISIONS_DIR).join("r1");
        std::fs::create_dir_all(&rev).unwrap();
        fifo(&rev.join(REVISION_FILE));
        let big = "x".repeat(MAX_ASSET_BYTES + 1);
        std::fs::write(d.join("big.css"), &big).unwrap();
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let read_all = (
                read(&d, "tokens.css"),
                read(&d, "big.css"),
                revisions_of(&d).len(),
                read_sent_names(&d) == SentNames::Missing,
                inside_io(&d, "DESIGN.md").and_then(read_bytes).is_err(),
            );
            let root = design_root(&d);
            let accepted = accept_files(&root.lock(), &d, &revision(&[("DESIGN.md", "new")]));
            let _ = tx.send((read_all, accepted.is_err()));
        });
        let (read_all, accepted) = rx
            .recv_timeout(std::time::Duration::from_secs(10))
            .expect("a package read never came back (blocked on a FIFO?)");
        assert_eq!(read_all, (String::new(), String::new(), 0, true, true));
        assert!(accepted, "an accept wrote into a FIFO");
    }

    /// An accept failing on a file it cannot read (so not listed to put
    /// back) puts back those it wrote before.
    #[test]
    fn an_accept_failing_on_a_file_it_cannot_read_puts_back_those_before() {
        let tmp = tempfile::tempdir().unwrap();
        let d = tmp.path();
        std::fs::write(d.join("DESIGN.md"), "old").unwrap();
        // Not a file: it cannot be read nor written.
        std::fs::create_dir(d.join("tokens.css")).unwrap();
        let files = revision(&[("DESIGN.md", "new"), ("tokens.css", ":root {}")]);
        assert!(accept_files(&design_root(d).lock(), d, &files).is_err());
        assert_eq!(std::fs::read_to_string(d.join("DESIGN.md")).unwrap(), "old");
    }

    /// A write failing half way (a full disk) leaves a part of the file:
    /// it gets its old content back too, as do those written before.
    #[test]
    fn an_accept_failing_half_way_through_a_write_puts_that_file_back() {
        let tmp = tempfile::tempdir().unwrap();
        let d = tmp.path();
        std::fs::write(d.join("DESIGN.md"), "old").unwrap();
        std::fs::write(d.join("tokens.css"), ":root { --old: 1 }").unwrap();
        let files = revision(&[("DESIGN.md", "new"), ("tokens.css", ":root { --new: 2 }")]);
        let root = design_root(d);
        let one = root.lock();
        let res = accept_files_with(&one, d, &files, |rel, bytes| {
            let path = d.join(rel.file_name().unwrap());
            if path.ends_with("tokens.css") {
                std::fs::write(path, &bytes[..bytes.len() / 2])?;
                return Err(std::io::Error::other("no space left on device"));
            }
            std::fs::write(path, bytes)
        });
        assert!(res.is_err());
        assert_eq!(std::fs::read_to_string(d.join("DESIGN.md")).unwrap(), "old");
        assert_eq!(
            std::fs::read_to_string(d.join("tokens.css")).unwrap(),
            ":root { --old: 1 }",
            "the half written file left in the package"
        );
    }

    /// A revision's files land before its `revision.json`: one that
    /// cannot be written leaves the revision as it was listed (running),
    /// never pending without its files (seen on Linux CI, PR #365).
    #[test]
    fn a_revision_is_listed_pending_only_with_its_files() {
        let tmp = tempfile::tempdir().unwrap();
        let d = tmp.path().join("pkg");
        std::fs::create_dir(&d).unwrap();
        let mut r = new_revision("agent", None, None);
        let root = design_root(&d);
        write_revision(&root.lock(), &d, &r).unwrap();
        // `tokens.css` cannot be written: a folder took its name.
        let rdir = d.join(REVISIONS_DIR).join(&r.id);
        std::fs::create_dir_all(rdir.join("tokens.css/held")).unwrap();
        r.status = "pending".to_owned();
        r.files = revision(&[("DESIGN.md", "new"), ("tokens.css", ":root {}")]);
        assert!(write_revision(&root.lock(), &d, &r).is_err());
        let listed = revisions_of(&d);
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].status, "running", "pending without its files");
    }

    /// Any revision written over a running one, any of its files failing
    /// (a folder took its name): listed pending only with every file it
    /// proposes, as proposed; written, it is listed pending (1e2f2250).
    #[test]
    fn a_revision_cut_at_any_file_is_never_pending_without_it() {
        use proptest::prelude::*;
        let file = (prop::sample::select(REVISABLE.to_vec()), "[a-z :{}]{0,24}");
        let case = (
            prop::collection::btree_map(file.0, file.1, 1..=REVISABLE.len()),
            any::<bool>(),
            any::<prop::sample::Index>(),
        );
        let mut runner = proptest::test_runner::TestRunner::new(od_testkit::config_cases(64));
        let result = runner.run(&case, |(files, fails, which)| {
            let tmp = tempfile::tempdir().unwrap();
            let d = tmp.path().join("pkg");
            std::fs::create_dir(&d).unwrap();
            let root = design_root(&d);
            let mut r = new_revision("agent", None, None);
            write_revision(&root.lock(), &d, &r).unwrap();
            let names: Vec<&str> = files.keys().copied().collect();
            let held = fails.then(|| names[which.index(names.len())]);
            if let Some(name) = held {
                let rdir = d.join(REVISIONS_DIR).join(&r.id);
                std::fs::create_dir_all(rdir.join(name).join("held")).unwrap();
            }
            r.status = "pending".to_owned();
            let proposed: Vec<(&str, &str)> = files.iter().map(|(n, c)| (*n, c.as_str())).collect();
            r.files = revision(&proposed);
            let written = write_revision(&root.lock(), &d, &r);
            prop_assert_eq!(written.is_ok(), held.is_none(), "{:?}", written);
            let listed = revisions_of(&d);
            prop_assert_eq!(listed.len(), 1);
            if listed[0].status == "pending" {
                for (name, content) in &files {
                    let found = listed[0].files.iter().find(|f| f.name == *name);
                    prop_assert_eq!(
                        found.map(|f| f.content.as_str()),
                        Some(content.as_str()),
                        "listed pending without {} as proposed",
                        name
                    );
                }
            } else {
                prop_assert!(held.is_some(), "written, yet listed {}", listed[0].status);
            }
            Ok(())
        });
        if let Err(e) = result {
            panic!("{e}");
        }
    }

    /// A status set is written whole, beside, then renamed over
    /// `metadata.json`: a read meanwhile (the index), like an app stopped
    /// half way through, finds the old file or the new one, never a cut
    /// one (before, it was written in place: empty, then part of it).
    #[test]
    fn metadata_is_never_found_cut() {
        use std::sync::atomic::{AtomicBool, Ordering};
        let tmp = tempfile::tempdir().unwrap();
        let d = tmp.path().join("pkg");
        std::fs::create_dir(&d).unwrap();
        let meta = d.join("metadata.json");
        let notes = "x".repeat(512 * 1024);
        std::fs::write(
            &meta,
            serde_json::to_vec(&json!({ "title": "Tea", "notes": notes })).unwrap(),
        )
        .unwrap();
        let stop = Arc::new(AtomicBool::new(false));
        let reader = {
            let (stop, meta) = (Arc::clone(&stop), meta.clone());
            std::thread::spawn(move || {
                let mut cut = 0;
                while !stop.load(Ordering::Relaxed) {
                    if let Ok(bytes) = std::fs::read(&meta)
                        && serde_json::from_slice::<Value>(&bytes).is_err()
                    {
                        cut += 1;
                    }
                }
                cut
            })
        };
        let root = design_root(&d);
        for i in 0..100 {
            let status = if i % 2 == 0 { "draft" } else { "published" };
            patch_metadata(&root.lock(), &d, &json!({ "status": status })).unwrap();
        }
        stop.store(true, Ordering::Relaxed);
        assert_eq!(reader.join().unwrap(), 0, "metadata.json read cut");
        let now: Value = serde_json::from_slice(&std::fs::read(&meta).unwrap()).unwrap();
        assert_eq!(now["status"], "published");
        assert_eq!(now["title"], "Tea");
        assert_eq!(now["notes"].as_str().map(str::len), Some(notes.len()));
    }

    /// An agent writing `metadata.json` between the read and the write
    /// is not written over: the patch is a 412, the agent's file kept.
    #[test]
    fn a_status_over_metadata_changed_since_is_refused() {
        let tmp = tempfile::tempdir().unwrap();
        let d = tmp.path().join("pkg");
        std::fs::create_dir(&d).unwrap();
        std::fs::write(d.join("metadata.json"), r#"{"title":"Tea"}"#).unwrap();
        let root = design_root(&d);
        let res = patch_metadata_with(&root.lock(), &d, &json!({ "status": "draft" }), || {
            std::fs::write(d.join("metadata.json"), r#"{"title":"Agent"}"#).unwrap();
        });
        assert_eq!(
            res.map_err(|e| e.status),
            Err(StatusCode::PRECONDITION_FAILED)
        );
        assert_eq!(
            std::fs::read_to_string(d.join("metadata.json")).unwrap(),
            r#"{"title":"Agent"}"#
        );
    }

    /// A `metadata.json` there that cannot be read (not a JSON object, too
    /// large, a FIFO) is never written over with the status alone: the
    /// title and every other field would go (#521 review). A link there is
    /// replaced, never followed: the file it points at is not the
    /// package's, and stays as it was.
    #[test]
    fn a_status_never_writes_over_metadata_it_cannot_read() {
        let tmp = tempfile::tempdir().unwrap();
        let d = tmp.path().join("pkg");
        std::fs::create_dir(&d).unwrap();
        let meta = d.join("metadata.json");
        let root = design_root(&d);
        let set = || patch_metadata(&root.lock(), &d, &json!({ "status": "draft" }));
        let too_large = format!(
            r#"{{"title":"Tea","notes":"{}"}}"#,
            "x".repeat(usize::try_from(MAX_READ_BYTES).unwrap())
        );
        for kept in [r#"{"title":"Tea""#, "[1]", "not json", too_large.as_str()] {
            std::fs::write(&meta, kept).unwrap();
            let err = set().expect_err(kept);
            assert_eq!(err.status, StatusCode::CONFLICT, "{kept}");
            assert_eq!(err.code, od_contracts::ErrorCode::FileUnreadable);
            assert_eq!(
                err.params.get("name").map(String::as_str),
                Some("metadata.json")
            );
            assert_eq!(std::fs::read_to_string(&meta).unwrap(), kept);
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::FileTypeExt;
            std::fs::remove_file(&meta).unwrap();
            nix::unistd::mkfifo(&meta, nix::sys::stat::Mode::S_IRWXU).unwrap();
            assert_eq!(set().map_err(|e| e.status), Err(StatusCode::CONFLICT));
            assert!(
                std::fs::symlink_metadata(&meta)
                    .unwrap()
                    .file_type()
                    .is_fifo()
            );
            std::fs::remove_file(&meta).unwrap();
            let outside = tmp.path().join("outside.json");
            std::fs::write(&outside, r#"{"title":"Elsewhere"}"#).unwrap();
            std::os::unix::fs::symlink(&outside, &meta).unwrap();
            set().unwrap();
            assert_eq!(
                std::fs::read_to_string(&outside).unwrap(),
                r#"{"title":"Elsewhere"}"#
            );
            let now: Value = serde_json::from_slice(&std::fs::read(&meta).unwrap()).unwrap();
            assert_eq!(now, json!({ "status": "draft" }));
        }
        // None there: made with the status.
        let _ = std::fs::remove_file(&meta);
        set().unwrap();
        assert_eq!(
            serde_json::from_slice::<Value>(&std::fs::read(&meta).unwrap()).unwrap(),
            json!({ "status": "draft" })
        );
    }

    #[test]
    fn revision_prompt_quotes_the_feedback_and_scope() {
        let p = revision_prompt("Tea", "Warmer greens", Some("Color"));
        assert!(p.contains("**Tea**"));
        assert!(p.contains("> Warmer greens"));
        assert!(p.contains("the section \"Color\""));
    }
}
