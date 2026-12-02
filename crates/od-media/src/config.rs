//! `<data>/media-config.json` (spec 3.1): per-provider API key, base URL
//! and model override, set from Settings through `PUT /api/media/config`.
//! Environment variables win over stored keys. Reads mask keys: only the
//! last four characters of a stored key are ever echoed.

use crate::provider::Provider;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

pub const CONFIG_FILE: &str = "media-config.json";

/// One provider's stored settings.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProviderEntry {
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub api_key: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub base_url: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
}

/// The file: `{ "providers": { "openai": {…}, … } }`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct StoredConfig {
    #[serde(default)]
    pub providers: BTreeMap<String, ProviderEntry>,
}

/// Where a key came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum KeySource {
    Env,
    Stored,
    Unset,
}

/// What a provider call uses.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Credentials {
    pub api_key: Option<String>,
    pub base_url: Option<String>,
    pub model: Option<String>,
    pub source: KeySource,
}

/// Looks up an environment variable (tests pass a fixed map).
pub type EnvLookup = dyn Fn(&str) -> Option<String> + Send + Sync;

/// The process environment.
#[must_use]
pub fn process_env(name: &str) -> Option<String> {
    std::env::var(name).ok()
}

#[derive(Debug, thiserror::Error)]
pub enum ConfigError {
    #[error("{0}")]
    Invalid(String),
    /// The file is there but cannot be read ([`Stored::Unreadable`]):
    /// nothing was written over it.
    #[error("{0}")]
    Unreadable(String),
    #[error("media-config.json: {0}")]
    Io(#[from] std::io::Error),
}

/// The most of `media-config.json` that is read (it holds a few keys).
pub const MAX_CONFIG_BYTES: u64 = 4 * 1024 * 1024;

/// `media-config.json` as read: missing is not unreadable.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Stored {
    /// No file: no provider is set up.
    Missing,
    Read(StoredConfig),
    /// There, but a link, a FIFO, too large, not readable or not a config:
    /// it holds the user's API keys, so it is never written over (#437).
    Unreadable(String),
}

/// `media-config.json` under a data folder.
#[derive(Debug, Clone)]
pub struct ConfigFile {
    path: PathBuf,
}

impl ConfigFile {
    #[must_use]
    pub fn in_dir(data_root: &Path) -> Self {
        Self {
            path: data_root.join(CONFIG_FILE),
        }
    }

    /// Reads the file without following a link at it, waiting on a FIFO
    /// or reading past [`MAX_CONFIG_BYTES`] (`od_fs::nofollow`).
    #[must_use]
    pub fn read_stored(&self) -> Stored {
        match std::fs::symlink_metadata(&self.path) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Stored::Missing,
            Err(e) => return Stored::Unreadable(e.to_string()),
            Ok(_) => {}
        }
        match od_fs::nofollow::read_file(&self.path, MAX_CONFIG_BYTES) {
            Ok(Some(file)) => match serde_json::from_slice::<StoredConfig>(&file.bytes) {
                Ok(config) => Stored::Read(config),
                Err(e) => Stored::Unreadable(format!("not a media config: {e}")),
            },
            Ok(None) => Stored::Unreadable("a link, a FIFO or no regular file".to_owned()),
            Err(od_fs::nofollow::TreeError::TooLarge) => {
                Stored::Unreadable(format!("larger than {MAX_CONFIG_BYTES} bytes"))
            }
            Err(od_fs::nofollow::TreeError::Io(e)) => Stored::Unreadable(e.to_string()),
        }
    }

    /// The stored config for a read (a provider call, the masked view):
    /// empty when missing or unreadable. A write never starts from this
    /// ([`Self::write`] reads [`Self::read_stored`]).
    #[must_use]
    pub fn read(&self) -> StoredConfig {
        match self.read_stored() {
            Stored::Missing => StoredConfig::default(),
            Stored::Read(config) => config,
            Stored::Unreadable(why) => {
                tracing::warn!(reason = %why, "media-config.json cannot be read");
                StoredConfig::default()
            }
        }
    }

    /// The stored config a write starts from: empty when missing,
    /// [`ConfigError::Unreadable`] (nothing written) when it is there but
    /// cannot be read.
    ///
    /// # Errors
    /// [`ConfigError::Unreadable`].
    pub fn read_for_write(&self) -> Result<StoredConfig, ConfigError> {
        match self.read_stored() {
            Stored::Missing => Ok(StoredConfig::default()),
            Stored::Read(config) => Ok(config),
            Stored::Unreadable(why) => {
                tracing::warn!(reason = %why, "media-config.json cannot be read; not written over");
                Err(ConfigError::Unreadable(format!(
                    "{} cannot be read ({why}); nothing was saved. Fix or remove that file, then try again.",
                    self.path.display()
                )))
            }
        }
    }

    /// Whether the file is there but cannot be read.
    #[must_use]
    pub fn unreadable(&self) -> bool {
        matches!(self.read_stored(), Stored::Unreadable(_))
    }

    /// Credentials for `provider`: env key first, then the stored key.
    #[must_use]
    pub fn credentials(&self, provider: Provider, env: &EnvLookup) -> Credentials {
        let stored = self
            .read()
            .providers
            .remove(provider.id())
            .unwrap_or_default();
        credentials_of(stored, provider, env)
    }

    /// A stored entry of the retired Custom Image API (beta.83) set to take
    /// over the OpenAI image model `id` (or its wire name `wire`): its URL
    /// and model, as the user typed them.
    #[must_use]
    pub fn retired_custom_image_for(&self, id: &str, wire: &str) -> Option<String> {
        let entry = self.read().providers.remove("custom-image")?;
        let model = entry.model.as_deref().map(str::trim).unwrap_or_default();
        (!entry.base_url.trim().is_empty() && !model.is_empty() && (model == id || model == wire))
            .then(|| entry.base_url.trim().to_owned())
    }

    /// `GET /api/media/config`: every provider, keys masked.
    #[must_use]
    pub fn masked(&self, env: &EnvLookup) -> Value {
        // One read: a file that cannot be read is said so once, and every
        // provider is shown from the same bytes.
        let (stored, unreadable) = match self.read_stored() {
            Stored::Missing => (StoredConfig::default(), false),
            Stored::Read(config) => (config, false),
            Stored::Unreadable(why) => {
                tracing::warn!(reason = %why, "media-config.json cannot be read");
                (StoredConfig::default(), true)
            }
        };
        let mut providers = Map::new();
        for p in Provider::ALL {
            let entry = stored.providers.get(p.id()).cloned().unwrap_or_default();
            let creds = credentials_of(entry.clone(), p, env);
            let tail: String = if creds.source == KeySource::Stored {
                let chars: Vec<char> = entry.api_key.chars().collect();
                chars[chars.len().saturating_sub(4)..].iter().collect()
            } else {
                String::new()
            };
            let mut v = json!({
                "configured": creds.api_key.is_some(),
                "source": creds.source,
                "apiKeyTail": tail,
                "baseUrl": entry.base_url,
            });
            if let Some(m) = entry.model {
                v["model"] = json!(m);
            }
            providers.insert(p.id().to_owned(), v);
        }
        let mut out = json!({ "providers": providers });
        if unreadable {
            out["configUnreadable"] = Value::Bool(true);
        }
        out
    }

    /// `PUT /api/media/config`: `{providers: {id: {apiKey, preserveApiKey,
    /// baseUrl, model}}}` replaces the stored map of this build's providers.
    /// An entry of a provider this build no longer calls
    /// ([`crate::provider::RETIRED_PROVIDERS`]) is kept as stored, and one
    /// sent for it is ignored: the user's key stays theirs. An empty `apiKey` with
    /// `preserveApiKey: true` keeps the stored key (the UI only has the
    /// masked tail) while `baseUrl` stays the same. Written with owner-only
    /// permissions.
    ///
    /// A file there that cannot be read is never written over
    /// ([`ConfigError::Unreadable`]).
    ///
    /// # Errors
    /// Unknown providers, non-http(s) base URLs, an unreadable file, I/O.
    pub fn write(&self, body: &Value) -> Result<(), ConfigError> {
        self.write_with(body, || {})
    }

    /// [`Self::write`] with a hook between reading the stored config and
    /// writing the new one, where a racing PUT would slip in.
    fn write_with(&self, body: &Value, after_read: impl FnOnce()) -> Result<(), ConfigError> {
        // Read-modify-write of one file: concurrent PUTs take turns.
        static WRITE_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
        let _guard = WRITE_LOCK
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let incoming = body
            .get("providers")
            .and_then(Value::as_object)
            .cloned()
            .unwrap_or_default();
        let prior = self.read_for_write()?;
        after_read();
        let mut next = StoredConfig::default();
        for (id, entry) in &prior.providers {
            if Provider::parse(id).is_none() {
                next.providers.insert(id.clone(), entry.clone());
            }
        }
        for (id, entry) in incoming {
            if crate::provider::RETIRED_PROVIDERS.contains(&id.as_str()) {
                continue;
            }
            let provider = Provider::parse(&id)
                .ok_or_else(|| ConfigError::Invalid(format!("unknown media provider {id:?}")))?;
            let text = |k: &str| {
                entry
                    .get(k)
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .unwrap_or_default()
                    .to_owned()
            };
            let base_url = text("baseUrl");
            let mut api_key = text("apiKey");
            if api_key.is_empty() && entry.get("preserveApiKey") == Some(&Value::Bool(true)) {
                // Only for the base URL it was saved with.
                let same = |p: &&ProviderEntry| {
                    p.base_url.trim_end_matches('/') == base_url.trim_end_matches('/')
                };
                api_key = prior
                    .providers
                    .get(provider.id())
                    .filter(same)
                    .map(|p| p.api_key.clone())
                    .unwrap_or_default();
            }
            if !(base_url.is_empty()
                || base_url.starts_with("https://")
                || base_url.starts_with("http://"))
            {
                return Err(ConfigError::Invalid(format!(
                    "{id}.baseUrl must be an http(s) URL"
                )));
            }
            let model = Some(text("model")).filter(|m| !m.is_empty());
            if api_key.is_empty() && base_url.is_empty() && model.is_none() {
                continue;
            }
            next.providers.insert(
                provider.id().to_owned(),
                ProviderEntry {
                    api_key,
                    base_url,
                    model,
                },
            );
        }
        if let Some(dir) = self.path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let mut bytes = serde_json::to_vec_pretty(&next).map_err(|e| ConfigError::Io(e.into()))?;
        bytes.push(b'\n');
        od_fs::nofollow::replace_private_file(&self.path, &bytes)?;
        Ok(())
    }
}

/// Credentials for `provider` from its stored entry: env key first.
fn credentials_of(stored: ProviderEntry, provider: Provider, env: &EnvLookup) -> Credentials {
    let env_key = provider
        .env_keys()
        .iter()
        .find_map(|k| env(k).filter(|v| !v.trim().is_empty()));
    let (api_key, source) = match env_key {
        Some(k) => (Some(k.trim().to_owned()), KeySource::Env),
        None if !stored.api_key.is_empty() => (Some(stored.api_key), KeySource::Stored),
        None => (None, KeySource::Unset),
    };
    Credentials {
        api_key,
        base_url: Some(stored.base_url).filter(|u| !u.is_empty()),
        model: stored.model.filter(|m| !m.is_empty()),
        source,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn no_env(_: &str) -> Option<String> {
        None
    }

    /// The config holds the provider keys: written owner only, over a
    /// file of wider bits too. (Its new file is `0600` from its open:
    /// `od_fs::nofollow::a_private_files_new_file_is_owner_only_from_its_open`.)
    #[cfg(unix)]
    #[test]
    fn the_config_is_written_owner_only() {
        use std::os::unix::fs::PermissionsExt;
        let tmp = tempfile::tempdir().unwrap();
        let file = ConfigFile::in_dir(tmp.path());
        let path = tmp.path().join(CONFIG_FILE);
        std::fs::write(&path, "{}").unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).unwrap();
        file.write(&json!({ "providers": { "openai": { "apiKey": "sk-secret-1234" } } }))
            .unwrap();
        let mode = std::fs::metadata(&path).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
    }

    /// Puts something unreadable at `media-config.json`.
    type Make = Box<dyn Fn(&Path)>;

    /// A `media-config.json` there but unreadable holds the user's API
    /// keys: no save replaces it (#437), and the masked view says so
    /// rather than showing every provider as not set up.
    #[test]
    fn an_unreadable_config_is_never_written_over() {
        let too_large = format!(
            "{{\"providers\": {{\"openai\": {{\"apiKey\": \"sk-{}\"}}}}}}",
            "x".repeat(5 * 1024 * 1024)
        );
        let cases: Vec<(&str, Make)> = vec![
            (
                "a trailing comma",
                Box::new(|p: &Path| {
                    std::fs::write(p, br#"{"providers": {"openai": {"apiKey": "sk-1111"},}}"#)
                        .unwrap();
                }),
            ),
            (
                "an array",
                Box::new(|p: &Path| std::fs::write(p, b"[1]").unwrap()),
            ),
            (
                "providers not a map",
                Box::new(|p: &Path| std::fs::write(p, br#"{"providers": 5}"#).unwrap()),
            ),
            (
                "too large",
                Box::new(move |p: &Path| std::fs::write(p, &too_large).unwrap()),
            ),
            #[cfg(unix)]
            (
                "a link",
                Box::new(|p: &Path| {
                    let target = p.with_file_name("elsewhere.json");
                    std::fs::write(&target, br#"{"providers": {}}"#).unwrap();
                    std::os::unix::fs::symlink(&target, p).unwrap();
                }),
            ),
            #[cfg(unix)]
            ("a fifo", Box::new(|p: &Path| od_testkit::tree::fifo(p))),
        ];
        for (what, make) in cases {
            let tmp = tempfile::tempdir().unwrap();
            let file = ConfigFile::in_dir(tmp.path());
            let path = tmp.path().join(CONFIG_FILE);
            make(&path);
            let before = std::fs::symlink_metadata(&path).unwrap();
            let held = before
                .file_type()
                .is_file()
                .then(|| std::fs::read(&path).unwrap());
            assert!(file.unreadable(), "{what}");
            assert_eq!(file.masked(&no_env)["configUnreadable"], true, "{what}");
            let saves = [
                json!({ "providers": { "tavily": { "apiKey": "tvly-new" } } }),
                json!({ "providers": { "openai": { "apiKey": "", "preserveApiKey": true } } }),
                json!({ "providers": {} }),
            ];
            for body in saves {
                let res = file.write(&body);
                assert!(
                    matches!(res, Err(ConfigError::Unreadable(_))),
                    "{what}: {body} gave {res:?}"
                );
            }
            let after = std::fs::symlink_metadata(&path).unwrap();
            assert_eq!(after.file_type(), before.file_type(), "{what}: replaced");
            if let Some(held) = held {
                assert_eq!(std::fs::read(&path).unwrap(), held, "{what}: written over");
            }
        }
    }

    /// A missing file is no setting, not an unreadable one.
    #[test]
    fn a_missing_config_is_written() {
        let tmp = tempfile::tempdir().unwrap();
        let file = ConfigFile::in_dir(tmp.path());
        assert_eq!(file.read_stored(), Stored::Missing);
        assert!(file.masked(&no_env).get("configUnreadable").is_none());
        file.write(&json!({ "providers": { "fal": { "apiKey": "fal-2222" } } }))
            .unwrap();
        assert_eq!(file.read().providers["fal"].api_key, "fal-2222");
    }

    #[test]
    fn concurrent_writes_never_fail_or_mix() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().to_path_buf();
        let workers: Vec<_> = (0..6)
            .map(|w| {
                let dir = dir.clone();
                std::thread::spawn(move || {
                    let file = ConfigFile::in_dir(&dir);
                    for i in 0..40 {
                        let key = format!("sk-{w}-{i}-{}", "x".repeat(200 * w));
                        file.write(&json!({ "providers": { "openai": { "apiKey": key } } }))
                            .unwrap();
                    }
                })
            })
            .collect();
        for w in workers {
            w.join().unwrap();
        }
        let text = std::fs::read_to_string(dir.join(CONFIG_FILE)).unwrap();
        let v: Value = serde_json::from_str(&text).unwrap();
        let key = v["providers"]["openai"]["apiKey"].as_str().unwrap();
        assert!(key.starts_with("sk-") && key.contains("-39"), "{key}");
    }

    /// Two PUTs race: A (keep the key, change the model) has read the old
    /// key when B (new key) arrives. Without the lock B lands while A is
    /// paused and A then writes the old key back: B's update is lost.
    #[test]
    fn a_racing_put_is_not_lost() {
        use std::sync::mpsc;
        use std::time::Duration;
        let tmp = tempfile::tempdir().unwrap();
        let file = ConfigFile::in_dir(tmp.path());
        file.write(&json!({ "providers": { "openai": { "apiKey": "sk-old-1111" } } }))
            .unwrap();
        let (read_tx, read_rx) = mpsc::channel::<()>();
        let (b_done_tx, b_done_rx) = mpsc::channel::<()>();
        let a = {
            let file = file.clone();
            std::thread::spawn(move || {
                let body = json!({ "providers": { "openai": {
                    "apiKey": "", "preserveApiKey": true, "model": "gpt-image-1"
                } } });
                file.write_with(&body, || {
                    read_tx.send(()).unwrap();
                    // B either finishes now (no lock: the race) or is
                    // blocked behind A (lock held): wait a bounded time.
                    let _ = b_done_rx.recv_timeout(Duration::from_millis(300));
                })
            })
        };
        read_rx.recv().unwrap();
        let b = {
            let file = file.clone();
            std::thread::spawn(move || {
                let res =
                    file.write(&json!({ "providers": { "openai": { "apiKey": "sk-new-2222" } } }));
                let _ = b_done_tx.send(());
                res
            })
        };
        a.join().unwrap().unwrap();
        b.join().unwrap().unwrap();
        let creds = file.credentials(Provider::OpenAi, &no_env);
        assert_eq!(
            creds.api_key.as_deref(),
            Some("sk-new-2222"),
            "the later PUT's key survives"
        );
    }

    /// A saved key belongs to the base URL it was saved with: keeping it
    /// while the URL changes would send it to the new host.
    #[test]
    fn a_new_base_url_drops_the_preserved_key() {
        let tmp = tempfile::tempdir().unwrap();
        let file = ConfigFile::in_dir(tmp.path());
        let keep = |url: &str| {
            file.write(&json!({ "providers": { "openai": { "apiKey": "", "preserveApiKey": true, "baseUrl": url } } }))
                .unwrap();
            file.credentials(Provider::OpenAi, &no_env)
                .api_key
                .is_some()
        };
        for (saved, next) in [
            ("http://127.0.0.1:9/a", "http://127.0.0.1:9/b"),
            ("http://127.0.0.1:9/a", ""),
            ("", "http://127.0.0.1:9/a"),
        ] {
            file.write(&json!({ "providers": { "openai": { "apiKey": "sk-secret-1234", "baseUrl": saved } } }))
                .unwrap();
            assert!(keep(saved), "{saved:?}");
            assert!(!keep(next), "{saved:?} -> {next:?}");
        }
        let text = std::fs::read_to_string(tmp.path().join(CONFIG_FILE)).unwrap();
        assert!(!text.contains("sk-"), "{text}");
    }

    #[test]
    fn keys_are_masked_preserved_and_overridden_by_env() {
        let tmp = tempfile::tempdir().unwrap();
        let file = ConfigFile::in_dir(tmp.path());
        file.write(&json!({ "providers": {
            "openai": { "apiKey": "sk-secret-1234", "baseUrl": "http://127.0.0.1:9/v1" },
            "fal": { "apiKey": "" }
        } }))
        .unwrap();
        let masked = file.masked(&no_env);
        assert_eq!(masked["providers"]["openai"]["apiKeyTail"], "1234");
        assert_eq!(masked["providers"]["openai"]["source"], "stored");
        assert_eq!(masked["providers"]["fal"]["configured"], false);
        assert!(!masked.to_string().contains("sk-secret"));

        // The UI sends back the masked form: the key survives.
        file.write(&json!({ "providers": { "openai": { "apiKey": "", "preserveApiKey": true, "baseUrl": "http://127.0.0.1:9/v1/", "model": "gpt-image-1" } } }))
            .unwrap();
        let creds = file.credentials(Provider::OpenAi, &no_env);
        assert_eq!(creds.api_key.as_deref(), Some("sk-secret-1234"));
        assert_eq!(creds.base_url.as_deref(), Some("http://127.0.0.1:9/v1/"));
        assert_eq!(creds.model.as_deref(), Some("gpt-image-1"));

        let env = |k: &str| (k == "OPENAI_API_KEY").then(|| "sk-env".to_owned());
        let creds = file.credentials(Provider::OpenAi, &env);
        assert_eq!(
            (creds.api_key.as_deref(), creds.source),
            (Some("sk-env"), KeySource::Env)
        );
        assert_eq!(file.masked(&env)["providers"]["openai"]["apiKeyTail"], "");

        assert!(file.write(&json!({ "providers": { "nope": {} } })).is_err());
        assert!(
            file.write(&json!({ "providers": { "fal": { "baseUrl": "file:///etc" } } }))
                .is_err()
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(tmp.path().join(CONFIG_FILE))
                .unwrap()
                .permissions()
                .mode();
            assert_eq!(mode & 0o777, 0o600);
        }
    }

    /// A key saved for a provider this build no longer calls (beta.83's
    /// Tavily, Volcengine…) is not shown and not used, but a save of the
    /// other providers keeps it as it was, and a save naming it changes
    /// nothing of it.
    #[test]
    fn a_save_keeps_the_entries_of_retired_providers() {
        let tmp = tempfile::tempdir().unwrap();
        let file = ConfigFile::in_dir(tmp.path());
        std::fs::write(
            tmp.path().join(CONFIG_FILE),
            r#"{"providers":{"openai":{"apiKey":"sk-old-1111"},"tavily":{"apiKey":"tvly-9999","baseUrl":"https://api.tavily.com"},"volcengine":{"apiKey":"ark-8888","model":"m"}}}"#,
        )
        .unwrap();
        let masked = file.masked(&no_env);
        let shown: Vec<&String> = masked["providers"].as_object().unwrap().keys().collect();
        assert_eq!(shown, ["openai", "fal", "elevenlabs", "minimax"]);
        file.write(&json!({ "providers": {
            "openai": { "apiKey": "sk-new-2222" },
            "tavily": { "apiKey": "tvly-new" }
        } }))
        .unwrap();
        let stored = file.read().providers;
        assert_eq!(stored["openai"].api_key, "sk-new-2222");
        assert_eq!(stored["tavily"].api_key, "tvly-9999");
        assert_eq!(stored["tavily"].base_url, "https://api.tavily.com");
        assert_eq!(stored["volcengine"].api_key, "ark-8888");
        assert_eq!(stored["volcengine"].model.as_deref(), Some("m"));
        assert!(file.write(&json!({ "providers": { "nope": {} } })).is_err());
    }
}
