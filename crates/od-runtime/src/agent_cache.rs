//! What `GET /api/agents` answers without probing every CLI each time
//! (27 agents, 3–4 s with a real `PATH`). Kept in memory only: nothing
//! reaches the disk (spec 2.3).
//!
//! Each agent's result is kept under a key: the `PATH` it was found on and
//! the binary it resolved to (its path, the file a link leads to, its
//! modification time and size), and for DeepSeek Harness its `open-design`
//! profile. A request reads the keys again (a `stat` per folder of `PATH`,
//! no process); an agent whose key changed (installed, upgraded, removed,
//! another `PATH`, its profile set up or removed) is probed again then.
//! What a key cannot see (a shim that now starts another binary) is caught
//! by [`AgentCache::refresh_if_idle`], which the daemon runs after
//! answering from the cache.

use crate::def::{ALL, DSH, RuntimeDef, StreamFormat};
use crate::detect::{detect_in, resolve_bin};
use od_contracts::AgentInfo;
use std::collections::HashMap;
use std::ffi::{OsStr, OsString};
use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Instant, SystemTime};

/// A file a detection read, as on disk now.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Stamp {
    at: PathBuf,
    /// Where links lead (npm puts a link to `cli.js` on `PATH`).
    real: Option<PathBuf>,
    modified: Option<SystemTime>,
    len: u64,
}

fn stamp(at: PathBuf) -> Stamp {
    let meta = std::fs::metadata(&at).ok();
    Stamp {
        real: std::fs::canonicalize(&at).ok(),
        modified: meta.as_ref().and_then(|m| m.modified().ok()),
        len: meta.as_ref().map_or(0, std::fs::Metadata::len),
        at,
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Key {
    path: OsString,
    /// The binary a run would start.
    bin: Option<Stamp>,
    /// What else the detection reads: DeepSeek Harness's `open-design`
    /// profile (`dsh_companion::has_profile`), there or not.
    setup: Option<Option<Stamp>>,
}

fn key(def: &RuntimeDef, path: &OsStr, env: &[(OsString, OsString)]) -> Key {
    let setup = (def.id == DSH.id).then(|| {
        let file = crate::dsh_companion::profile_dir(env).join("package.json");
        file.is_file().then(|| stamp(file))
    });
    Key {
        path: path.to_owned(),
        bin: resolve_bin(def, path).map(stamp),
        setup,
    }
}

#[derive(Debug, Clone)]
struct Entry {
    key: Key,
    info: AgentInfo,
    /// When the probe began: an older probe never replaces a newer one.
    started: Instant,
}

/// Agents found by an earlier detection, per agent. Cheap to share
/// (`Arc`); every method takes `&self`.
#[derive(Debug, Default)]
pub struct AgentCache {
    entries: Mutex<HashMap<&'static str, Entry>>,
    /// One full detection at a time: a request that finds keys changed
    /// while one runs waits for it and reads what it found.
    gate: tokio::sync::Mutex<()>,
}

/// What [`AgentCache::detect_all`] answered.
#[derive(Debug)]
pub struct Detected {
    pub agents: Vec<AgentInfo>,
    /// Every agent came from the cache: nothing was probed.
    pub cached: bool,
}

impl AgentCache {
    fn lock(&self) -> MutexGuard<'_, HashMap<&'static str, Entry>> {
        self.entries
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    fn put(&self, id: &'static str, entry: Entry) {
        let mut entries = self.lock();
        if entries.get(id).is_some_and(|e| e.started > entry.started) {
            return;
        }
        entries.insert(id, entry);
    }

    /// The cached result of `def` while its key is `key`.
    fn hit(&self, def: &RuntimeDef, key: &Key) -> Option<AgentInfo> {
        self.lock()
            .get(def.id)
            .filter(|e| &e.key == key)
            .map(|e| e.info.clone())
    }

    /// Every agent (and BYOK, never cached: it starts nothing), in
    /// [`ALL`]'s order: from the cache where the key still holds, the
    /// others probed now.
    pub async fn detect_all(
        &self,
        path: &OsStr,
        env: &Arc<Vec<(OsString, OsString)>>,
        byok_configured: bool,
    ) -> Detected {
        if let Some(agents) = self.all_cached(path, env, byok_configured).await {
            return Detected {
                agents,
                cached: true,
            };
        }
        let _one = self.gate.lock().await;
        // A detection that held the gate found them meanwhile: just probed, so
        // not `cached` (else the caller refreshes again, a 2nd full probe at start).
        if let Some(agents) = self.all_cached(path, env, byok_configured).await {
            return Detected {
                agents,
                cached: false,
            };
        }
        let agents = self.probe(path, env, byok_configured, false).await;
        Detected {
            agents,
            cached: false,
        }
    }

    async fn all_cached(
        &self,
        path: &OsStr,
        env: &Arc<Vec<(OsString, OsString)>>,
        byok_configured: bool,
    ) -> Option<Vec<AgentInfo>> {
        let mut out = Vec::with_capacity(ALL.len());
        for def in ALL {
            if def.stream_format == StreamFormat::Byok {
                out.push(detect_in(def, path, env, byok_configured).await);
                continue;
            }
            out.push(self.hit(def, &key(def, path, env))?);
        }
        Some(out)
    }

    /// Probes the agents whose key changed (`all`: every agent) and keeps
    /// what they gave. Caller holds the gate.
    async fn probe(
        &self,
        path: &OsStr,
        env: &Arc<Vec<(OsString, OsString)>>,
        byok_configured: bool,
        all: bool,
    ) -> Vec<AgentInfo> {
        let tasks: Vec<_> = ALL
            .into_iter()
            .map(|def| {
                let path = path.to_owned();
                let env = Arc::clone(env);
                // Taken before the probe: a binary replaced during it
                // leaves a key that no longer holds.
                let key = key(def, &path, &env);
                let cached = if all || def.stream_format == StreamFormat::Byok {
                    None
                } else {
                    self.hit(def, &key)
                };
                let started = Instant::now();
                let task = cached.is_none().then(|| {
                    tokio::spawn(async move { detect_in(def, &path, &env, byok_configured).await })
                });
                (def, key, started, cached, task)
            })
            .collect();
        let mut out = Vec::with_capacity(tasks.len());
        for (def, key, started, cached, task) in tasks {
            let info = match (cached, task) {
                (Some(info), _) => info,
                (None, Some(task)) => match task.await {
                    Ok(info) => {
                        if def.stream_format != StreamFormat::Byok {
                            self.put(
                                def.id,
                                Entry {
                                    key,
                                    info: info.clone(),
                                    started,
                                },
                            );
                        }
                        info
                    }
                    Err(err) => {
                        crate::detect::unavailable(def, Some(format!("probe failed: {err}")))
                    }
                },
                (None, None) => unreachable!("an agent is either cached or probed"),
            };
            out.push(info);
        }
        out
    }

    /// Probes every agent again and keeps the results (Check again, and
    /// start-up's first detection).
    pub async fn refresh(
        &self,
        path: &OsStr,
        env: &Arc<Vec<(OsString, OsString)>>,
        byok_configured: bool,
    ) -> Vec<AgentInfo> {
        let _one = self.gate.lock().await;
        self.probe(path, env, byok_configured, true).await
    }

    /// [`Self::refresh`], unless a detection is running already; `None`
    /// then. After an answer from the cache, so the next one sees what no
    /// key can.
    pub async fn refresh_if_idle(
        &self,
        path: &OsStr,
        env: &Arc<Vec<(OsString, OsString)>>,
        byok_configured: bool,
    ) -> Option<Vec<AgentInfo>> {
        let _one = self.gate.try_lock().ok()?;
        Some(self.probe(path, env, byok_configured, true).await)
    }

    /// Probes one agent now (its setup dialog's Detect) and keeps the result.
    pub async fn detect_one(
        &self,
        def: &'static RuntimeDef,
        path: &OsStr,
        env: &[(OsString, OsString)],
        byok_configured: bool,
    ) -> AgentInfo {
        let key = key(def, path, env);
        let started = Instant::now();
        let info = detect_in(def, path, env, byok_configured).await;
        if def.stream_format != StreamFormat::Byok {
            self.put(
                def.id,
                Entry {
                    key,
                    info: info.clone(),
                    started,
                },
            );
        }
        info
    }
}

#[cfg(all(test, unix))]
#[path = "agent_cache_tests.rs"]
mod tests;
