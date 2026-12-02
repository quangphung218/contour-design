//! Routes the UI needs beyond the core API (spec 1.1, 1.5):
//!
//! - `GET/PUT /api/app-config`: app settings (agent, model,
//!   `agentPermissionMode`, theme, onboarding, `byok`), a JSON object in
//!   `<data>/app-config.json`, written with mode `0600` because it holds
//!   the BYOK API key. Responses never carry the key: `byok.apiKey` is
//!   replaced by `hasApiKey` and `apiKeyHint` (last four characters). A
//!   `PUT` is a JSON Merge Patch (RFC 7396): nested objects merge, `null`
//!   removes, arrays replace. A `byok` patch without `apiKey` keeps the
//!   stored one while the protocol and base URL stay the same; the stored
//!   `model` likewise, unless `byok.savedRoute` (the route the window read)
//!   is still the stored one. A provider
//!   on a public host saved with no key (sent or kept) is refused with 400.
//!   Keys another route owns (project locations) are left out of a `PUT`:
//!   only that route writes them.
//! - `POST /api/app-config/recent-dirs {path}`: puts a working folder first
//!   in `recentLinkedDirs` under the config lock, so two windows adding one
//!   each keep both (QA-108). Answers the config like `PUT`.
//! - `POST /api/import/folder`: a project pointing at an existing folder.
//! - Everything else that is not `/api/*`: the static `od-ui` bundle, with
//!   `index.html` as the SPA fallback.

use crate::error::{ApiErr, ApiJson, ApiResult};
use crate::state::AppState;
use axum::Router;
use axum::body::Body;
use axum::extract::{Request, State};
use axum::http::{HeaderValue, Method, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use od_contracts::{CreateProjectRequest, CreateProjectResponse, Project, ProjectMetadata};
use od_store::{Store, StoreError};
use serde::Deserialize;
use serde_json::{Map, Value};
use std::path::{Component, Path, PathBuf};
use std::sync::{Arc, Mutex};

/// Overrides where the built UI bundle (`trunk build` output) is served from.
pub const UI_DIST_ENV: &str = "OD_UI_DIST";

const APP_CONFIG_FILE: &str = "app-config.json";

/// Known settings and their allowed values. Unknown keys are stored as-is so
/// newer UIs can add settings without a daemon change.
const ENUM_KEYS: [(&str, &[&str]); 2] = [
    ("agentPermissionMode", &["auto", "ask"]),
    ("theme", &["system", "light", "dark"]),
];

/// Serialises read-modify-write of `app-config.json` within this process.
static CONFIG_LOCK: Mutex<()> = Mutex::new(());

/// UI routes, serving the bundle found by [`resolve_ui_dist`] for the
/// bundled content at `resource_root`.
pub fn routes(resource_root: &Path) -> Router<AppState> {
    routes_with_dist(resolve_ui_dist(resource_root))
}

/// UI routes serving the bundle in `dist`.
pub fn routes_with_dist(dist: PathBuf) -> Router<AppState> {
    let dist = Arc::new(dist);
    Router::new()
        .route("/api/app-config", get(get_config).put(put_config))
        .route("/api/app-config/recent-dirs", post(add_recent_dir_route))
        .route("/api/import/folder", post(import_folder_route))
        .fallback(move |req: Request| serve_static(Arc::clone(&dist), req))
}

/// `OD_UI_DIST`, then `ui/` next to the executable (or one level up, or in
/// `../Resources`), then `ui/` next to the bundled content (the Linux
/// packages: `/usr/lib/Contour/{content,ui}`, the binary in `/usr/bin`),
/// then `crates/od-ui/dist` in the source tree.
#[must_use]
pub fn resolve_ui_dist(resource_root: &Path) -> PathBuf {
    let exe_dir = std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(Path::to_path_buf));
    ui_dist_in(
        std::env::var_os(UI_DIST_ENV),
        exe_dir.as_deref(),
        resource_root,
    )
}

/// [`resolve_ui_dist`] with the environment passed in.
fn ui_dist_in(
    env: Option<std::ffi::OsString>,
    exe_dir: Option<&Path>,
    resource_root: &Path,
) -> PathBuf {
    if let Some(dir) = env.filter(|v| !v.is_empty()) {
        return PathBuf::from(dir);
    }
    let source_tree = Path::new(env!("CARGO_MANIFEST_DIR")).join("../od-ui/dist");
    exe_dir
        .into_iter()
        .flat_map(|exe| {
            [
                exe.join("ui"),
                exe.join("../ui"),
                exe.join("../Resources/ui"),
            ]
        })
        .chain(resource_root.parent().map(|r| r.join("ui")))
        .find(|c| c.join("index.html").is_file())
        .unwrap_or(source_tree)
}

// ---------------------------------------------------------------- app config

fn config_path(store: &Store) -> PathBuf {
    store.data_dir().root().join(APP_CONFIG_FILE)
}

/// What `GET /api/app-config` answers, alone, when the file is there but
/// cannot be read ([`StoredConfig::Unreadable`]): the UI then shows that,
/// not first-run onboarding. Never stored: every patch drops it.
pub const CONFIG_UNREADABLE: &str = "configUnreadable";

/// Said beside the settings `GET /api/app-config` and every write of them
/// answer when `media-config.json` is there but cannot be read: the UI
/// reads the config on every page, so it says so on every page (#476).
/// Never stored: every patch drops it.
pub const MEDIA_CONFIG_UNREADABLE: &str = "mediaConfigUnreadable";

/// `config` as answered: the stored settings (keys redacted) and the
/// flags of the files beside it that cannot be read.
fn answered(store: &Store, config: Map<String, Value>) -> Value {
    let mut out = redacted(config);
    if od_media::ConfigFile::in_dir(store.data_dir().root()).unreadable() {
        out[MEDIA_CONFIG_UNREADABLE] = Value::Bool(true);
    }
    out
}

/// The most of `app-config.json` that is read (it holds a few settings).
const MAX_CONFIG_BYTES: u64 = 4 * 1024 * 1024;

/// `app-config.json` as read: missing is not unreadable.
enum StoredConfig {
    /// No file: the settings are all defaults (first run).
    Missing,
    Read(Map<String, Value>),
    /// There, but a link, a FIFO, too large, not readable or not a JSON
    /// object: it may hold a BYOK key and the project locations, so it is
    /// never written over (fail closed, like the memory config).
    Unreadable(String),
}

/// Reads `app-config.json` without following a link at it, waiting on a
/// FIFO or reading past [`MAX_CONFIG_BYTES`] (`od_fs::nofollow`).
fn read_stored(path: &Path) -> StoredConfig {
    match std::fs::symlink_metadata(path) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return StoredConfig::Missing,
        Err(e) => return StoredConfig::Unreadable(e.to_string()),
        Ok(_) => {}
    }
    match od_content::nofollow::read_file(path, MAX_CONFIG_BYTES) {
        Ok(Some(file)) => match serde_json::from_slice::<Map<String, Value>>(&file.bytes) {
            Ok(config) => StoredConfig::Read(config),
            Err(e) => StoredConfig::Unreadable(format!("not a JSON object: {e}")),
        },
        Ok(None) => StoredConfig::Unreadable("a link, a FIFO or no regular file".to_owned()),
        Err(e) => StoredConfig::Unreadable(format!("{e:?}")),
    }
}

/// The stored config for a read-modify-write: `{}` when there is none, an
/// error ([`StoreError::Conflict`], nothing written) when it is there but
/// cannot be read.
fn read_config(path: &Path) -> Result<Map<String, Value>, StoreError> {
    match read_stored(path) {
        StoredConfig::Missing => Ok(Map::new()),
        StoredConfig::Read(config) => Ok(config),
        StoredConfig::Unreadable(why) => {
            tracing::warn!(reason = %why, "app-config.json cannot be read; not written over");
            Err(StoreError::Conflict(format!(
                "{} cannot be read ({why}); nothing was saved. Fix or remove that file, then try again.",
                path.display()
            )))
        }
    }
}

/// Checks enum-valued settings. `null` is always allowed (it clears).
fn validate_patch(patch: &Map<String, Value>) -> Result<(), String> {
    for (key, allowed) in ENUM_KEYS {
        match patch.get(key) {
            None | Some(Value::Null) => {}
            Some(Value::String(v)) if allowed.contains(&v.as_str()) => {}
            Some(other) => {
                return Err(format!(
                    "{key} must be one of {}, got {other}",
                    allowed.join(", ")
                ));
            }
        }
    }
    match patch.get(BYOK_KEY) {
        None | Some(Value::Null) => {}
        Some(Value::Object(byok)) => {
            if let Some(p) = byok.get("protocol")
                && p.as_str()
                    .and_then(od_runtime::byok::ByokProtocol::parse)
                    .is_none()
            {
                return Err(format!(
                    "byok.protocol must be anthropic, openai or azure, got {p}"
                ));
            }
            if byok.get(SAVED_ROUTE).is_some_and(|v| !v.is_object()) {
                return Err(format!("byok.{SAVED_ROUTE} must be an object"));
            }
            for key in [API_KEY, "baseUrl", MODEL, "apiVersion"] {
                if byok
                    .get(key)
                    .is_some_and(|v| !v.is_string() && !v.is_null())
                {
                    return Err(format!("byok.{key} must be a string"));
                }
            }
            // A key belongs to a route: sent alone, it would be merged
            // into whatever route another window stored since (QA-108).
            let sends_key = byok.get(API_KEY).is_some_and(Value::is_string);
            if sends_key && !byok.contains_key("protocol") {
                return Err("byok.apiKey needs byok.protocol".to_owned());
            }
        }
        Some(other) => return Err(format!("byok must be an object, got {other}")),
    }
    Ok(())
}

/// JSON Merge Patch (RFC 7396): an object merges into an object key by
/// key, `null` removes a key at any depth, anything else (arrays included)
/// replaces. A window then sends only the leaves it changed and keeps what
/// another window saved in the same object (QA-108). The stored BYOK key
/// stays while the merged `byok` keeps the protocol and base URL it was
/// saved with, unless the patch sends `apiKey` itself, so the UI can save
/// the other fields without ever having seen it.
/// A `byok` patch that names `protocol` sets the whole route: a base URL
/// or API version it leaves out is cleared. A `byok` patch without `model`
/// that moves the route clears the stored model too, unless its
/// `savedRoute` is the stored route: the window then moved the provider
/// itself and keeps the model, which another window may have saved for
/// that same provider (QA-108).
fn merge_patch(config: &mut Map<String, Value>, mut patch: Map<String, Value>) {
    let mut saved_route = None;
    if let Some(Value::Object(byok)) = patch.get_mut(BYOK_KEY) {
        saved_route = byok.remove(SAVED_ROUTE);
        // The route is one block: a patch that names the protocol replaces
        // the base URL and API version too, so it never lands on a host
        // another window stored.
        if byok.contains_key("protocol") {
            for key in BYOK_ROUTE {
                byok.entry(key).or_insert(Value::Null);
            }
        }
    }
    let byok_before = config.get(BYOK_KEY).cloned();
    let sent = |key: &str| {
        patch
            .get(BYOK_KEY)
            .and_then(Value::as_object)
            .is_some_and(|b| b.contains_key(key))
    };
    let (sends_key, sends_model) = (sent(API_KEY), sent(MODEL));
    // The stored model was picked for a route this window never saw: it
    // goes with that route. Without `savedRoute` any move counts.
    let model_is_foreign = saved_route
        .is_none_or(|seen| !same_route(&seen, byok_before.as_ref().unwrap_or(&Value::Null)));
    merge_object(config, patch);
    if byok_moved(byok_before.as_ref(), config.get(BYOK_KEY))
        && let Some(Value::Object(byok)) = config.get_mut(BYOK_KEY)
    {
        if !sends_key {
            byok.remove(API_KEY);
        }
        if !sends_model && model_is_foreign {
            byok.remove(MODEL);
        }
    }
}

/// RFC 7396 merge of `patch` into `target`.
fn merge_object(target: &mut Map<String, Value>, patch: Map<String, Value>) {
    for (key, value) in patch {
        match value {
            Value::Null => {
                target.remove(&key);
            }
            Value::Object(inner) => {
                let slot = target.entry(key).or_insert(Value::Null);
                if !slot.is_object() {
                    *slot = Value::Object(Map::new());
                }
                if let Value::Object(slot) = slot {
                    merge_object(slot, inner);
                }
            }
            other => {
                target.insert(key, other);
            }
        }
    }
}

/// `byok` after a merge sends a key to another place than before it (or
/// is new): a stored key must not follow it.
fn byok_moved(before: Option<&Value>, after: Option<&Value>) -> bool {
    after.is_some_and(|a| !before.is_some_and(|b| same_route(b, a)))
}

/// An Azure `byok` without the resource endpoint it must call.
fn azure_without_base(byok: &Value) -> bool {
    let azure = byok.get("protocol").and_then(Value::as_str)
        == Some(od_runtime::byok::ByokProtocol::Azure.name());
    let no_base = byok
        .get("baseUrl")
        .and_then(Value::as_str)
        .is_none_or(|b| b.trim().is_empty());
    azure && no_base
}

/// Whether two `byok` objects send a key to the same place.
fn same_route(a: &Value, b: &Value) -> bool {
    fn protocol(v: &Value) -> Option<&str> {
        match v.get("protocol").and_then(Value::as_str) {
            Some("openai-compatible") => Some("openai"),
            other => other,
        }
    }
    fn base(v: &Value) -> Option<&str> {
        v.get("baseUrl").and_then(Value::as_str)
    }
    protocol(a) == protocol(b) && crate::routes::manage::settings::same_base(base(a), base(b))
}

/// The provider a `byok` object without a key would call when that is a
/// cloud preset that needs one. Like the original, the daemon follows the
/// UI's presets and does not guess from the host: a custom or self-hosted
/// base URL (Ollama on `http://gpu-box:11434`) saves without a key.
fn key_missing(byok: &Value) -> Option<&'static str> {
    let has_key = byok
        .get(API_KEY)
        .and_then(Value::as_str)
        .is_some_and(|k| !k.trim().is_empty());
    if has_key {
        return None;
    }
    let protocol = match byok.get("protocol").and_then(Value::as_str) {
        Some("openai-compatible") | None => "openai",
        Some(p) => p,
    };
    let base = byok.get("baseUrl").and_then(Value::as_str);
    od_contracts::byok_presets::preset_for(protocol, base)
        .filter(|p| p.needs_key)
        .map(|p| p.label)
}

const BYOK_KEY: &str = od_runtime::byok::APP_CONFIG_KEY;
const API_KEY: &str = "apiKey";
const MODEL: &str = "model";
/// In a `byok` patch, the route (`protocol`, `baseUrl`, `apiVersion`) the
/// window read before its edit. Never stored.
const SAVED_ROUTE: &str = "savedRoute";
/// The `byok` fields that, with `protocol`, say where a key is sent.
const BYOK_ROUTE: [&str; 2] = ["baseUrl", "apiVersion"];

/// The config as the UI may see it: the BYOK key replaced by a hint.
fn redacted(mut config: Map<String, Value>) -> Value {
    if let Some(Value::Object(byok)) = config.get_mut(BYOK_KEY) {
        let key = byok.remove(API_KEY);
        let key = key.as_ref().and_then(Value::as_str).unwrap_or_default();
        byok.insert("hasApiKey".to_owned(), Value::Bool(!key.is_empty()));
        if key.chars().count() >= 8 {
            let tail: String = key
                .chars()
                .rev()
                .take(4)
                .collect::<Vec<_>>()
                .into_iter()
                .rev()
                .collect();
            byok.insert("apiKeyHint".to_owned(), Value::String(format!("…{tail}")));
        }
    }
    Value::Object(config)
}

async fn get_config(State(state): State<AppState>) -> ApiResult<ApiJson<Value>> {
    let config = state
        .blocking(|s| {
            let _guard = CONFIG_LOCK.lock().unwrap_or_else(|p| p.into_inner());
            Ok(match read_stored(&config_path(s)) {
                StoredConfig::Missing => Map::new(),
                StoredConfig::Read(config) => config,
                StoredConfig::Unreadable(why) => {
                    tracing::warn!(reason = %why, "app-config.json cannot be read");
                    Map::from_iter([(CONFIG_UNREADABLE.to_owned(), Value::Bool(true))])
                }
            })
        })
        .await?;
    Ok(ApiJson(answered(&state.store, config)))
}

/// Merges `patch` (an object, see [`merge_patch`]) into the stored config
/// from server code, under the same lock as `PUT /api/app-config`.
///
/// # Errors
/// I/O errors; [`StoreError::BadRequest`] when `patch` is not an object.
pub(crate) fn patch_config(store: &Store, patch: Value) -> Result<(), StoreError> {
    let Value::Object(patch) = patch else {
        return Err(StoreError::BadRequest("patch must be an object".to_owned()));
    };
    let _guard = CONFIG_LOCK.lock().unwrap_or_else(|p| p.into_inner());
    let path = config_path(store);
    let mut config = read_config(&path)?;
    merge_patch(&mut config, patch);
    let bytes = serde_json::to_vec_pretty(&config)?;
    od_content::nofollow::replace_private_file(&path, &bytes)?;
    Ok(())
}

async fn put_config(
    State(state): State<AppState>,
    ApiJson(mut patch): ApiJson<Map<String, Value>>,
) -> ApiResult<ApiJson<Value>> {
    validate_patch(&patch).map_err(ApiErr::bad_request)?;
    for key in crate::routes::manage::locations::CONFIG_KEYS {
        patch.remove(key);
    }
    patch.remove(CONFIG_UNREADABLE);
    patch.remove(MEDIA_CONFIG_UNREADABLE);
    let config = state
        .blocking(move |s| {
            let _guard = CONFIG_LOCK.lock().unwrap_or_else(|p| p.into_inner());
            let path = config_path(s);
            let mut config = read_config(&path)?;
            // Only a patch that moves BYOK to another route is checked: a
            // provider stored before this rule must not block saving the
            // theme or the provider's model (QA-018). And only while BYOK is the agent picked: a stale
            // provider sent along with a local agent is never called, but
            // picking BYOK later is checked too.
            let is_byok = |c: &Map<String, Value>| {
                c.get("agentId").and_then(Value::as_str) == Some(od_runtime::def::BYOK.id)
            };
            let becomes_picked = !is_byok(&config);
            let done =
                |c: &Map<String, Value>| c.get("onboardingCompleted") == Some(&Value::Bool(true));
            let was_done = done(&config);
            let design_system_before = config.get("designSystemId").cloned();
            let byok_before = config.get(BYOK_KEY).cloned();
            let touches_byok = patch.get(BYOK_KEY).is_some_and(Value::is_object);
            merge_patch(&mut config, patch);
            // After the merge: a patch may send only some fields, and one
            // without `apiKey` may keep the stored key.
            let moves_byok = touches_byok && byok_moved(byok_before.as_ref(), config.get(BYOK_KEY));
            if touches_byok && config.get(BYOK_KEY).is_some_and(azure_without_base) {
                return Err(StoreError::BadRequest(
                    od_runtime::byok::AZURE_NEEDS_BASE.to_owned(),
                ));
            }
            let picked = is_byok(&config);
            if let Some(provider) = config
                .get(BYOK_KEY)
                .filter(|_| (moves_byok || becomes_picked) && picked)
                .and_then(key_missing)
            {
                return Err(StoreError::BadRequest(format!(
                    "byok.apiKey required: {provider} needs an API key"
                )));
            }
            let bytes = serde_json::to_vec_pretty(&config)?;
            od_content::nofollow::replace_private_file(&path, &bytes)?;
            if !was_done && done(&config) {
                let agent = config
                    .get("agentId")
                    .and_then(Value::as_str)
                    .unwrap_or_default();
                let mode = match agent {
                    "" => "skip",
                    a if a == od_runtime::def::BYOK.id => "byok",
                    _ => "agent",
                };
                // The brand step stores the extracted system as the default.
                let brand_extracted = config
                    .get("designSystemId")
                    .is_some_and(|v| !v.is_null() && Some(v) != design_system_before.as_ref());
                tracing::info!(mode, agent, brand_extracted, "onboarding finished");
            }
            Ok(config)
        })
        .await?;
    Ok(ApiJson(answered(&state.store, config)))
}

/// Settings key of the recent working folders (the original's name).
const RECENT_DIRS_KEY: &str = "recentLinkedDirs";
/// How many recent working folders are kept.
const RECENT_DIRS: usize = 5;

/// Puts `dir` first in `list`, without duplicates, at most [`RECENT_DIRS`].
fn push_recent_dir(list: &mut Vec<Value>, dir: &str) {
    list.retain(|d| d.as_str() != Some(dir));
    list.insert(0, Value::String(dir.to_owned()));
    list.truncate(RECENT_DIRS);
}

/// Adds `dir` to the recent working folders in one read-modify-write under
/// [`CONFIG_LOCK`]; returns the stored config.
fn add_recent_dir(store: &Store, dir: &str) -> Result<Map<String, Value>, StoreError> {
    let _guard = CONFIG_LOCK.lock().unwrap_or_else(|p| p.into_inner());
    let path = config_path(store);
    let mut config = read_config(&path)?;
    let mut list = match config.remove(RECENT_DIRS_KEY) {
        Some(Value::Array(list)) => list,
        _ => Vec::new(),
    };
    push_recent_dir(&mut list, dir);
    config.insert(RECENT_DIRS_KEY.to_owned(), Value::Array(list));
    od_content::nofollow::replace_private_file(&path, &serde_json::to_vec_pretty(&config)?)?;
    Ok(config)
}

#[derive(Debug, Deserialize)]
struct RecentDirRequest {
    path: String,
}

async fn add_recent_dir_route(
    State(state): State<AppState>,
    ApiJson(req): ApiJson<RecentDirRequest>,
) -> ApiResult<ApiJson<Value>> {
    let dir = req.path.trim().to_owned();
    if dir.is_empty() {
        return Err(ApiErr::bad_request("path must not be empty"));
    }
    let config = state.blocking(move |s| add_recent_dir(s, &dir)).await?;
    Ok(ApiJson(answered(&state.store, config)))
}

// ------------------------------------------------------------- folder import

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ImportFolderRequest {
    base_dir: String,
    #[serde(default)]
    name: Option<String>,
}

/// A macOS bundle (`Foo.app`, or any folder with `Contents/Info.plist`):
/// `open` launches it instead of showing its files.
#[must_use]
pub fn is_bundle(dir: &Path) -> bool {
    dir.extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("app"))
        || dir.join("Contents").join("Info.plist").is_file()
}

/// `dir` (canonical) is the home folder or one of its parents: a project
/// base there would hand the agent `~/.ssh` and the like. The home folder is
/// `USERPROFILE` on Windows, which sets no `HOME`.
#[must_use]
pub fn is_home_or_parent(dir: &Path) -> bool {
    od_runtime::login_path::home_dir()
        .and_then(|h| h.canonicalize().ok())
        .is_some_and(|h| h.starts_with(dir))
}

/// Creates a project whose files live in `dir` (never copied, spec 1.1).
///
/// # Errors
/// [`StoreError::BadRequest`] when `dir` is not an absolute existing folder,
/// overlaps the data directory (which also rules out `/`), is the home
/// folder or one of its parents, (after resolving symlinks) has a hidden
/// segment such as `~/.ssh` (spec 3.2), or is an app bundle
/// ([`is_bundle`]).
pub fn import_folder(
    store: &Store,
    dir: &Path,
    name: Option<String>,
) -> Result<(Project, String), StoreError> {
    let bad = |m: &str| StoreError::BadRequest(m.to_owned());
    if !dir.is_absolute() {
        return Err(bad("baseDir must be an absolute path"));
    }
    let dir = dir
        .canonicalize()
        .map_err(|_| bad("baseDir does not exist"))?;
    if !dir.is_dir() {
        return Err(bad("baseDir is not a folder"));
    }
    if is_bundle(&dir) {
        return Err(bad("baseDir is an app bundle, not a folder"));
    }
    let data_root = store
        .data_dir()
        .root()
        .canonicalize()
        .unwrap_or_else(|_| store.data_dir().root().to_path_buf());
    if dir.starts_with(&data_root) || data_root.starts_with(&dir) {
        return Err(bad("baseDir overlaps the data directory"));
    }
    if dir
        .components()
        .any(|c| c.as_os_str().to_string_lossy().starts_with('.'))
    {
        return Err(bad("baseDir must not be inside a hidden folder"));
    }
    if is_home_or_parent(&dir) {
        return Err(bad(
            "baseDir must not be the home folder or one of its parents",
        ));
    }
    let name = name
        .filter(|n| !n.trim().is_empty())
        .or_else(|| dir.file_name().map(|n| n.to_string_lossy().into_owned()))
        .unwrap_or_else(|| "Imported folder".to_owned());
    store.create_project(CreateProjectRequest {
        name,
        metadata: Some(ProjectMetadata {
            base_dir: Some(dir.to_string_lossy().into_owned()),
            imported_from: Some("folder".to_owned()),
            ..ProjectMetadata::default()
        }),
        ..CreateProjectRequest::default()
    })
}

async fn import_folder_route(
    State(state): State<AppState>,
    ApiJson(req): ApiJson<ImportFolderRequest>,
) -> ApiResult<ApiJson<CreateProjectResponse>> {
    let (project, conversation_id) = state
        .blocking(move |s| import_folder(s, &super::library::typed_folder(&req.base_dir), req.name))
        .await?;
    Ok(ApiJson(CreateProjectResponse {
        project,
        conversation_id,
    }))
}

// -------------------------------------------------------------- static files

fn content_type(path: &Path) -> &'static str {
    match path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or_default()
    {
        "html" => "text/html; charset=utf-8",
        "js" | "mjs" => "text/javascript; charset=utf-8",
        "wasm" => "application/wasm",
        "css" => "text/css; charset=utf-8",
        "json" | "map" => "application/json",
        "svg" => "image/svg+xml",
        "png" => "image/png",
        "ico" => "image/x-icon",
        "woff2" => "font/woff2",
        "txt" => "text/plain; charset=utf-8",
        _ => "application/octet-stream",
    }
}

/// Maps a request path to a file under `dist`, refusing anything but plain
/// non-hidden segments.
fn dist_file(dist: &Path, uri_path: &str) -> Option<PathBuf> {
    let rel = Path::new(uri_path.trim_start_matches('/'));
    let mut out = dist.to_path_buf();
    for c in rel.components() {
        match c {
            Component::Normal(seg) if !seg.to_string_lossy().starts_with('.') => out.push(seg),
            _ => return None,
        }
    }
    Some(out)
}

async fn serve_static(dist: Arc<PathBuf>, req: Request) -> Response {
    let path = req.uri().path();
    if path == "/api" || path.starts_with("/api/") {
        return ApiErr::not_found("no such API route").into_response();
    }
    if !matches!(*req.method(), Method::GET | Method::HEAD) {
        return StatusCode::METHOD_NOT_ALLOWED.into_response();
    }
    let index = dist.join("index.html");
    let file = dist_file(&dist, path)
        .filter(|f| f.is_file())
        .unwrap_or_else(|| index.clone());
    // Language files (`locales/<tag>.txt`) keep their names across builds.
    let revalidate = file == index || path.starts_with("/locales/");
    match tokio::fs::read(&file).await {
        Ok(bytes) => {
            let mut res = Response::new(Body::from(bytes));
            let headers = res.headers_mut();
            headers.insert(
                header::CONTENT_TYPE,
                HeaderValue::from_static(content_type(&file)),
            );
            // trunk fingerprints assets, so only these may change.
            headers.insert(
                header::CACHE_CONTROL,
                HeaderValue::from_static(if revalidate {
                    "no-cache"
                } else {
                    "public, max-age=31536000, immutable"
                }),
            );
            res
        }
        Err(_) => (
            StatusCode::NOT_FOUND,
            [(header::CONTENT_TYPE, "text/plain; charset=utf-8")],
            format!(
                "UI bundle not found in {}. Build it with `trunk build` in crates/od-ui, or set {UI_DIST_ENV}.",
                dist.display()
            ),
        )
            .into_response(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// `app-config.json` holds the BYOK key: every write leaves it owner
    /// only, over a file of wider bits too.
    #[cfg(unix)]
    #[test]
    fn the_app_config_is_written_owner_only() {
        use std::os::unix::fs::PermissionsExt;
        let tmp = tempfile::tempdir().unwrap();
        let store = Store::open(od_store::DataDir::new(tmp.path())).unwrap();
        let path = config_path(&store);
        let mode = || std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
        patch_config(&store, json!({ "byok": { "apiKey": "sk-secret-1234" } })).unwrap();
        assert_eq!(mode(), 0o600);
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).unwrap();
        add_recent_dir(&store, "/tmp/a").unwrap();
        assert_eq!(mode(), 0o600);
    }

    #[test]
    fn the_home_folder_and_its_parents_are_refused() {
        let home = od_runtime::login_path::home_dir()
            .unwrap()
            .canonicalize()
            .unwrap();
        assert!(is_home_or_parent(&home));
        assert!(is_home_or_parent(home.parent().unwrap()));
        assert!(!is_home_or_parent(&home.join("Projects")));
    }

    fn obj(v: Value) -> Map<String, Value> {
        match v {
            Value::Object(m) => m,
            _ => Map::new(),
        }
    }

    #[test]
    fn patch_validation() {
        assert!(validate_patch(&obj(json!({"agentPermissionMode": "ask"}))).is_ok());
        assert!(validate_patch(&obj(json!({"agentPermissionMode": null}))).is_ok());
        assert!(validate_patch(&obj(json!({"agentPermissionMode": "yolo"}))).is_err());
        assert!(validate_patch(&obj(json!({"theme": 3}))).is_err());
        assert!(validate_patch(&obj(json!({"model": "anything"}))).is_ok());
    }

    #[test]
    fn byok_on_a_cloud_preset_needs_a_key() {
        let missing = |v: Value| key_missing(&v);
        assert_eq!(
            missing(json!({"protocol": "anthropic", "baseUrl": "https://api.anthropic.com"})),
            Some("Anthropic")
        );
        assert_eq!(
            missing(json!({"protocol": "openai", "apiKey": "  "})),
            Some("OpenAI")
        );
        assert_eq!(
            missing(
                json!({"protocol": "openai-compatible", "baseUrl": "https://api.deepseek.com/"})
            ),
            Some("DeepSeek")
        );
        assert_eq!(
            missing(json!({"protocol": "anthropic", "apiKey": "sk-ant-1"})),
            None
        );
        // Self-hosted presets and custom hosts are not guessed at (QA-018).
        for base in [
            "http://localhost:11434/v1",
            "http://127.0.0.1:8000/v1",
            "http://ollama:11434/v1",
            "http://gpu-box:11434/v1",
            "http://100.64.0.7:8000/v1",
            "https://my.proxy/v1",
        ] {
            assert_eq!(
                missing(json!({"protocol": "openai", "baseUrl": base})),
                None,
                "{base}"
            );
        }
    }

    #[test]
    fn merge_null_removes() {
        let mut c = obj(json!({"agentId": "claude", "model": "opus"}));
        merge_patch(&mut c, obj(json!({"model": null, "theme": "dark"})));
        assert_eq!(
            Value::Object(c),
            json!({"agentId": "claude", "theme": "dark"})
        );
    }

    /// A window that changed one agent's model keeps the entry another
    /// window saved for a second agent (QA-108).
    #[test]
    fn merge_is_recursive_for_objects() {
        let mut c = obj(json!({
            "agentModels": {
                "claude": {"model": "opus", "reasoning": "high"},
                "codex": {"model": "gpt-5.5"}
            },
            "notifications": {"soundEnabled": false, "failureSound": "buzz"},
            "theme": "dark"
        }));
        merge_patch(
            &mut c,
            obj(json!({
                "agentModels": {"claude": {"model": "sonnet", "reasoning": null}},
                "notifications": {"failureSound": "thud"}
            })),
        );
        assert_eq!(
            Value::Object(c),
            json!({
                "agentModels": {
                    "claude": {"model": "sonnet"},
                    "codex": {"model": "gpt-5.5"}
                },
                "notifications": {"soundEnabled": false, "failureSound": "thud"},
                "theme": "dark"
            })
        );
    }

    #[test]
    fn merge_replaces_arrays_and_non_objects() {
        let mut c = obj(json!({"recentDirs": ["/a", "/b"], "byok": "odd", "x": {"y": 1}}));
        merge_patch(
            &mut c,
            obj(json!({
                "recentDirs": ["/c"],
                "byok": {"protocol": "openai", "model": null},
                "x": 2,
                "new": {"a": {"b": null, "c": 1}}
            })),
        );
        assert_eq!(
            Value::Object(c),
            json!({
                "recentDirs": ["/c"],
                "byok": {"protocol": "openai"},
                "x": 2,
                "new": {"a": {"c": 1}}
            })
        );
    }

    /// The stored key stays on the route it was saved for: a model-only
    /// patch keeps it, a patch that moves the provider drops it, and a
    /// patch that sends a key (or `null`) decides itself.
    #[test]
    fn merge_keeps_the_byok_key_only_on_its_route() {
        let stored = json!({"byok": {
            "protocol": "openai", "baseUrl": "https://a.example/v1",
            "apiKey": "sk-1", "model": "m1", "apiVersion": "v"
        }});
        let merged = |patch: Value| {
            let mut c = obj(stored.clone());
            merge_patch(&mut c, obj(patch));
            Value::Object(c)
        };
        assert_eq!(
            merged(json!({"byok": {"model": "m2"}}))["byok"],
            json!({"protocol": "openai", "baseUrl": "https://a.example/v1",
                   "apiKey": "sk-1", "model": "m2", "apiVersion": "v"})
        );
        let moved = merged(json!({"byok": {"baseUrl": "https://b.example/v1"}}));
        assert_eq!(moved["byok"].get(API_KEY), None, "{moved}");
        assert_eq!(
            moved["byok"].get(MODEL),
            None,
            "the model goes with its route"
        );
        let moved = merged(json!({"byok": {"protocol": "anthropic", "apiKey": "sk-ant"}}));
        assert_eq!(moved["byok"][API_KEY], "sk-ant");
        let cleared = merged(json!({"byok": {"apiKey": null}}));
        assert_eq!(cleared["byok"].get(API_KEY), None);
    }

    /// A key sent without its protocol would join whatever route another
    /// window stored (QA-108); a protocol sent without a base URL means
    /// the provider's default host, not the stored one.
    #[test]
    fn the_byok_route_is_one_block() {
        let key_alone = obj(json!({"byok": {"apiKey": "sk-ant-NEW", "baseUrl": null}}));
        assert!(validate_patch(&key_alone).is_err());
        assert!(validate_patch(&obj(json!({"byok": {"apiKey": null}}))).is_ok());
        assert!(validate_patch(&obj(json!({"byok": {"model": "m"}}))).is_ok());
        let mut c = obj(json!({"byok": {
            "protocol": "openai", "baseUrl": "https://llm.corp.example/v1",
            "apiVersion": "v", "apiKey": "sk-corp", "model": "gpt-x"
        }}));
        merge_patch(
            &mut c,
            obj(json!({"byok": {"protocol": "anthropic", "apiKey": "sk-ant-NEW"}})),
        );
        assert_eq!(
            c["byok"],
            json!({"protocol": "anthropic", "apiKey": "sk-ant-NEW"})
        );
    }

    /// The stored model belongs to the stored route. A window that read
    /// that route and moves the host itself keeps the model (another
    /// window may have saved it for this provider, SET-24); a window that
    /// read another route, or says nothing, does not carry it over to its
    /// own route (SET-26). A model the patch sends always wins.
    #[test]
    fn the_byok_model_follows_its_route() {
        let stored = json!({"byok": {
            "protocol": "openai", "baseUrl": "http://localhost:11434/v1", "model": "qwen3"
        }});
        let merged = |patch: Value| {
            let mut c = obj(stored.clone());
            merge_patch(&mut c, obj(patch));
            c["byok"].clone()
        };
        let seen_here = json!({"protocol": "openai", "baseUrl": "http://localhost:11434/v1/"});
        let moved_here = merged(json!({"byok": {
            "protocol": "openai", "baseUrl": "http://gpu-box:11434/v1", "savedRoute": seen_here
        }}));
        assert_eq!(
            moved_here,
            json!({"protocol": "openai", "baseUrl": "http://gpu-box:11434/v1", "model": "qwen3"}),
            "savedRoute is never stored"
        );
        let seen_elsewhere = json!({"protocol": "anthropic", "baseUrl": null, "apiVersion": null});
        let stale = merged(json!({"byok": {
            "protocol": "anthropic", "apiKey": "sk-ant", "savedRoute": seen_elsewhere
        }}));
        assert_eq!(stale, json!({"protocol": "anthropic", "apiKey": "sk-ant"}));
        let picked = merged(json!({"byok": {
            "protocol": "anthropic", "model": "claude-x", "savedRoute": seen_elsewhere
        }}));
        assert_eq!(picked["model"], "claude-x");
        // A patch that keeps the stored route keeps the model either way.
        let same = merged(json!({"byok": {"apiVersion": "v", "savedRoute": seen_elsewhere}}));
        assert_eq!(same["model"], "qwen3");
        assert!(validate_patch(&obj(json!({"byok": {"savedRoute": "x"}}))).is_err());
        assert!(validate_patch(&obj(json!({"byok": {"savedRoute": seen_here}}))).is_ok());
    }

    #[test]
    fn a_recent_dir_goes_first_once() {
        let mut list = vec![
            json!("/a"),
            json!("/b"),
            json!("/c"),
            json!("/d"),
            json!("/e"),
        ];
        push_recent_dir(&mut list, "/c");
        assert_eq!(
            list,
            [
                json!("/c"),
                json!("/a"),
                json!("/b"),
                json!("/d"),
                json!("/e")
            ]
        );
        push_recent_dir(&mut list, "/new");
        assert_eq!(list.len(), RECENT_DIRS);
        assert_eq!(list[0], "/new");
        assert!(!list.contains(&json!("/e")));
    }

    #[test]
    fn an_azure_byok_needs_its_endpoint_after_the_merge() {
        let azure = json!({"protocol": "azure", "baseUrl": "https://r.openai.azure.com"});
        assert!(!azure_without_base(&azure));
        let mut c = obj(json!({"byok": azure}));
        merge_patch(&mut c, obj(json!({"byok": {"model": "design"}})));
        assert!(
            !azure_without_base(&c["byok"]),
            "a model-only patch keeps the endpoint"
        );
        merge_patch(&mut c, obj(json!({"byok": {"baseUrl": null}})));
        assert!(azure_without_base(&c["byok"]));
    }

    /// The Linux packages put the binary in `/usr/bin` and the bundle in
    /// `/usr/lib/Contour/ui`, next to the bundled content, not the binary.
    #[test]
    fn the_bundle_is_found_next_to_the_content_root() {
        let tmp = std::env::temp_dir().join(format!("od-ui-dist-{}", std::process::id()));
        let lib = tmp.join("usr/lib/Contour");
        let bin = tmp.join("usr/bin");
        for dir in [lib.join("ui"), lib.join("content/skills"), bin.clone()] {
            std::fs::create_dir_all(dir).unwrap();
        }
        std::fs::write(lib.join("ui/index.html"), "<html>").unwrap();
        let found = ui_dist_in(None, Some(&bin), &lib.join("content"));
        assert_eq!(
            found.canonicalize().unwrap(),
            lib.join("ui").canonicalize().unwrap()
        );
        // OD_UI_DIST still wins; nothing found falls back to the source tree.
        let custom = ui_dist_in(Some("/srv/ui".into()), Some(&bin), &lib.join("content"));
        assert_eq!(custom, PathBuf::from("/srv/ui"));
        let none = ui_dist_in(None, Some(&bin), &tmp.join("nowhere"));
        assert!(none.ends_with("od-ui/dist"), "{none:?}");
        std::fs::remove_dir_all(&tmp).unwrap();
    }

    #[test]
    fn dist_paths_stay_inside() {
        let d = Path::new("/srv/dist");
        assert_eq!(dist_file(d, "/app.js"), Some(d.join("app.js")));
        assert_eq!(dist_file(d, "/"), Some(d.to_path_buf()));
        assert_eq!(dist_file(d, "/../etc/passwd"), None);
        assert_eq!(dist_file(d, "/.git/config"), None);
    }
}

#[cfg(test)]
mod merge_props;
