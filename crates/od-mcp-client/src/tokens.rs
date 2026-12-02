//! `<data>/mcp-tokens.json` (0600): OAuth tokens per server and the client
//! ids dynamic registration handed out per authorization server.
//!
//! Tokens never leave the daemon except to the agent it spawns: the API
//! reports only whether a server is connected, and `Debug` output (and so
//! any log line) shows them redacted.

use crate::McpError;
use crate::config::{save_private, tighten};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};

/// A token is refreshed this long before it expires.
pub const REFRESH_MARGIN_MS: i64 = 60_000;

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StoredToken {
    pub access_token: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub refresh_token: Option<String>,
    /// Epoch milliseconds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expires_at: Option<i64>,
    pub token_endpoint: String,
    pub client_id: String,
    /// The MCP server URL the token is bound to (RFC 8707).
    pub resource: String,
}

impl std::fmt::Debug for StoredToken {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("StoredToken")
            .field("access_token", &"<redacted>")
            .field(
                "refresh_token",
                &self.refresh_token.as_ref().map(|_| "<redacted>"),
            )
            .field("expires_at", &self.expires_at)
            .field("token_endpoint", &self.token_endpoint)
            .field("client_id", &self.client_id)
            .finish()
    }
}

impl StoredToken {
    /// Whether it expires within the refresh margin of `now_ms`.
    #[must_use]
    pub fn is_stale(&self, now_ms: i64) -> bool {
        self.expires_at
            .is_some_and(|t| t <= now_ms.saturating_add(REFRESH_MARGIN_MS))
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct TokenFile {
    #[serde(default)]
    servers: BTreeMap<String, StoredToken>,
    /// Authorization server issuer → registered client id.
    #[serde(default)]
    clients: BTreeMap<String, String>,
}

/// What the API may say about a server's OAuth state.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OAuthStatus {
    pub connected: bool,
    pub expires_at: Option<i64>,
}

/// The most of the token file that is read (a few tokens).
const MAX_TOKEN_FILE_BYTES: u64 = 4 * 1024 * 1024;

/// The token file as read: missing is not unreadable.
enum Stored {
    Missing,
    Read(TokenFile),
    /// There, but a link, a FIFO, too large, not readable or not a token
    /// file: it holds the user's sign-ins, so it is never written over
    /// (#437).
    Unreadable(String),
}

/// The token file, read and rewritten whole under one lock.
#[derive(Debug)]
pub struct TokenStore {
    path: PathBuf,
    lock: Mutex<()>,
}

impl TokenStore {
    #[must_use]
    pub fn new(path: impl Into<PathBuf>) -> Self {
        Self {
            path: path.into(),
            lock: Mutex::new(()),
        }
    }

    #[must_use]
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Reads the file without following a link at it, waiting on a FIFO
    /// or reading past [`MAX_TOKEN_FILE_BYTES`] (`od_fs::nofollow`).
    fn read_stored(&self) -> Stored {
        match std::fs::symlink_metadata(&self.path) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Stored::Missing,
            Err(e) => return Stored::Unreadable(e.to_string()),
            Ok(_) => {}
        }
        match od_fs::nofollow::read_file(&self.path, MAX_TOKEN_FILE_BYTES) {
            Ok(Some(file)) => {
                tighten(&self.path);
                match serde_json::from_slice(&file.bytes) {
                    Ok(tokens) => Stored::Read(tokens),
                    Err(e) => Stored::Unreadable(format!("not a token file: {e}")),
                }
            }
            Ok(None) => Stored::Unreadable("a link, a FIFO or no regular file".to_owned()),
            Err(od_fs::nofollow::TreeError::TooLarge) => {
                Stored::Unreadable(format!("larger than {MAX_TOKEN_FILE_BYTES} bytes"))
            }
            Err(od_fs::nofollow::TreeError::Io(e)) => Stored::Unreadable(e.to_string()),
        }
    }

    /// The tokens for a read: none when the file is missing or unreadable.
    fn read(&self) -> TokenFile {
        match self.read_stored() {
            Stored::Missing => TokenFile::default(),
            Stored::Read(file) => file,
            Stored::Unreadable(why) => {
                tracing::warn!(reason = %why, "the MCP token file cannot be read");
                TokenFile::default()
            }
        }
    }

    /// The tokens a write starts from; [`McpError::Unreadable`] when the
    /// file is there but cannot be read.
    fn read_for_write(&self) -> Result<TokenFile, McpError> {
        match self.read_stored() {
            Stored::Missing => Ok(TokenFile::default()),
            Stored::Read(file) => Ok(file),
            Stored::Unreadable(why) => {
                tracing::warn!(reason = %why, "the MCP token file cannot be read; not written over");
                Err(McpError::Unreadable(format!(
                    "{} cannot be read ({why}); nothing was saved. Fix or remove that file, then try again.",
                    self.path.display()
                )))
            }
        }
    }

    /// `Ok` when a write could go ahead: the file is missing or readable.
    /// Checked before work that ends in a write (an OAuth sign-in) or
    /// that the write keeps safe (a server's URL changed).
    ///
    /// # Errors
    /// [`McpError::Unreadable`].
    pub fn check_writable(&self) -> Result<(), McpError> {
        let _guard = self.lock.lock().unwrap_or_else(PoisonError::into_inner);
        self.read_for_write().map(drop)
    }

    fn update<T>(&self, f: impl FnOnce(&mut TokenFile) -> T) -> Result<T, McpError> {
        let _guard = self.lock.lock().unwrap_or_else(PoisonError::into_inner);
        let mut file = self.read_for_write()?;
        let out = f(&mut file);
        let bytes =
            serde_json::to_vec_pretty(&file).map_err(|e| McpError::Invalid(e.to_string()))?;
        save_private(&self.path, &bytes)?;
        Ok(out)
    }

    #[must_use]
    pub fn get(&self, server_id: &str) -> Option<StoredToken> {
        let _guard = self.lock.lock().unwrap_or_else(PoisonError::into_inner);
        self.read().servers.remove(server_id)
    }

    #[must_use]
    pub fn status(&self, server_id: &str) -> OAuthStatus {
        self.get(server_id)
            .map_or_else(OAuthStatus::default, |t| OAuthStatus {
                connected: true,
                expires_at: t.expires_at,
            })
    }

    /// # Errors
    /// I/O errors; [`McpError::Unreadable`].
    pub fn put(&self, server_id: &str, token: StoredToken) -> Result<(), McpError> {
        self.update(|f| {
            f.servers.insert(server_id.to_owned(), token);
        })
    }

    /// Forgets a server's token. Returns whether there was one.
    ///
    /// # Errors
    /// I/O errors; [`McpError::Unreadable`].
    pub fn remove(&self, server_id: &str) -> Result<bool, McpError> {
        self.update(|f| f.servers.remove(server_id).is_some())
    }

    /// Drops tokens of servers no longer configured.
    ///
    /// # Errors
    /// I/O errors; [`McpError::Unreadable`].
    pub fn retain(&self, keep: impl Fn(&str) -> bool) -> Result<(), McpError> {
        self.update(|f| f.servers.retain(|k, _| keep(k)))
    }

    #[must_use]
    pub fn client_id(&self, issuer: &str) -> Option<String> {
        let _guard = self.lock.lock().unwrap_or_else(PoisonError::into_inner);
        self.read().clients.remove(issuer)
    }

    /// # Errors
    /// I/O errors; [`McpError::Unreadable`].
    pub fn set_client_id(&self, issuer: &str, client_id: &str) -> Result<(), McpError> {
        self.update(|f| {
            f.clients.insert(issuer.to_owned(), client_id.to_owned());
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn token() -> StoredToken {
        StoredToken {
            access_token: "at-secret".into(),
            refresh_token: Some("rt-secret".into()),
            expires_at: Some(10_000),
            token_endpoint: "https://a/token".into(),
            client_id: "cid".into(),
            resource: "https://a/mcp".into(),
        }
    }

    #[test]
    fn debug_output_never_shows_tokens() {
        let shown = format!("{:?}", token());
        assert!(
            !shown.contains("at-secret") && !shown.contains("rt-secret"),
            "{shown}"
        );
    }

    #[test]
    fn store_roundtrip_is_private_and_stale_check() {
        let dir = tempfile::tempdir().unwrap();
        let store = TokenStore::new(dir.path().join("t.json"));
        assert!(!store.status("s").connected);
        store.put("s", token()).unwrap();
        assert_eq!(
            store.status("s"),
            OAuthStatus {
                connected: true,
                expires_at: Some(10_000)
            }
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(store.path())
                .unwrap()
                .permissions()
                .mode();
            assert_eq!(mode & 0o777, 0o600);
        }
        assert!(token().is_stale(10_000 - REFRESH_MARGIN_MS));
        assert!(!token().is_stale(10_000 - REFRESH_MARGIN_MS - 1));
        store.retain(|id| id != "s").unwrap();
        assert!(store.get("s").is_none());
    }

    /// Puts something unreadable at the token file.
    type Make = Box<dyn Fn(&Path)>;

    /// A token file there but unreadable holds the user's sign-ins: no
    /// write replaces it (#437), a read finds no token at once (a FIFO
    /// never holds it), and `check_writable` says so before any work.
    #[test]
    fn an_unreadable_token_file_is_never_written_over() {
        let too_large = format!(
            "{{\"servers\": {{}}, \"pad\": \"{}\"}}",
            "x".repeat(5 * 1024 * 1024)
        );
        let cases: Vec<(&str, Make)> = vec![
            (
                "a trailing comma",
                Box::new(|p: &Path| std::fs::write(p, br#"{"servers": {},}"#).unwrap()),
            ),
            (
                "an array",
                Box::new(|p: &Path| std::fs::write(p, b"[1]").unwrap()),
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
                    std::fs::write(&target, br#"{"servers": {}}"#).unwrap();
                    std::os::unix::fs::symlink(&target, p).unwrap();
                }),
            ),
            #[cfg(unix)]
            (
                "a fifo",
                Box::new(|p: &Path| {
                    nix::unistd::mkfifo(p, nix::sys::stat::Mode::from_bits_truncate(0o600))
                        .unwrap();
                }),
            ),
        ];
        for (what, make) in cases {
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join("t.json");
            make(&path);
            let store = std::sync::Arc::new(TokenStore::new(&path));
            let before = std::fs::symlink_metadata(&path).unwrap();
            let held = before
                .file_type()
                .is_file()
                .then(|| std::fs::read(&path).unwrap());
            let reader = std::sync::Arc::clone(&store);
            let (tx, rx) = std::sync::mpsc::channel();
            std::thread::spawn(move || {
                let _ = tx.send((reader.get("s").is_none(), reader.client_id("i").is_none()));
            });
            let read = rx.recv_timeout(std::time::Duration::from_secs(10));
            assert_eq!(
                read,
                Ok((true, true)),
                "{what}: a read held or found a token"
            );
            let unreadable = |r: Result<(), McpError>| matches!(r, Err(McpError::Unreadable(_)));
            assert!(unreadable(store.check_writable()), "{what}: check");
            assert!(unreadable(store.put("s", token())), "{what}: put");
            assert!(unreadable(store.remove("s").map(drop)), "{what}: remove");
            assert!(unreadable(store.retain(|_| false)), "{what}: retain");
            assert!(
                unreadable(store.set_client_id("i", "c")),
                "{what}: client id"
            );
            let after = std::fs::symlink_metadata(&path).unwrap();
            assert_eq!(after.file_type(), before.file_type(), "{what}: replaced");
            if let Some(held) = held {
                assert_eq!(std::fs::read(&path).unwrap(), held, "{what}: written over");
            }
        }
    }

    /// No file is no token, and writable.
    #[test]
    fn a_missing_token_file_is_writable() {
        let dir = tempfile::tempdir().unwrap();
        let store = TokenStore::new(dir.path().join("t.json"));
        store.check_writable().unwrap();
        store.set_client_id("i", "c").unwrap();
        assert_eq!(store.client_id("i").as_deref(), Some("c"));
    }
}
