//! Bind a GUI approval to the reviewed TOML without storing file contents,
//! credentials or reusable file fingerprints in SQLite or in the renderer.
//! Losing the local reference makes an unconsumed plan stale. Admitted jobs
//! use the durable receipt instead and never need the original reference.
use super::{merge, ChangePlanErrorCode as Error, CHANGE_PLAN_TTL_SECONDS};
use crate::provider::Provider;
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
use ring::{hmac, rand::SystemRandom};
use serde_json::Value;
use std::{
    collections::HashMap,
    path::PathBuf,
    sync::{Arc, LazyLock, Mutex, OnceLock},
    time::{Duration, Instant},
};
use zeroize::{Zeroize, Zeroizing};

struct Ticket {
    created: Instant,
    evidence: Arc<Review>,
    // Eviction, expiry and claim drop this material together with its approval.
    draft: Option<Provider>,
}
fn tickets() -> &'static Mutex<HashMap<String, Ticket>> {
    static TICKETS: OnceLock<Mutex<HashMap<String, Ticket>>> = OnceLock::new();
    TICKETS.get_or_init(Default::default)
}

pub(super) struct Review {
    path: PathBuf,
    exact: Option<String>,
    before: Value,
    proposed: Value,
}
impl std::fmt::Debug for Review {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Review(<private>)")
    }
}

fn protect(doc: &str) -> Result<Value, Error> {
    static KEY: OnceLock<Option<hmac::Key>> = OnceLock::new();
    let key = KEY
        .get_or_init(|| hmac::Key::generate(hmac::HMAC_SHA256, &SystemRandom::new()).ok())
        .as_ref()
        .ok_or(Error::Internal)?;
    fn token(key: &hmac::Key, s: &str) -> String {
        URL_SAFE_NO_PAD.encode(hmac::sign(key, s.as_bytes()).as_ref())
    }
    fn seal(key: &hmac::Key, v: toml::Value, depth: usize) -> Result<Value, Error> {
        if depth > 64 {
            return Err(Error::InvalidConfiguration);
        }
        match v {
            toml::Value::Table(table) => {
                let mut out = serde_json::Map::new();
                for (mut name, value) in table {
                    let opaque = token(key, &name);
                    name.zeroize();
                    out.insert(opaque, seal(key, value, depth + 1)?);
                }
                Ok(Value::Object(out))
            }
            toml::Value::Array(items) => items
                .into_iter()
                .map(|v| seal(key, v, depth + 1))
                .collect::<Result<Vec<_>, _>>()
                .map(Value::Array),
            toml::Value::String(mut s) => {
                let opaque = token(key, &s);
                s.zeroize();
                Ok(Value::String(format!("s{opaque}")))
            }
            atom => Ok(Value::String(format!("v{}", token(key, &atom.to_string())))),
        }
    }
    let parsed = doc
        .parse::<toml::Table>()
        .map_err(|_| Error::InvalidConfiguration)?;
    seal(key, toml::Value::Table(parsed), 0)
}
impl Review {
    pub(super) fn capture(current: &Value, projected: &Value) -> Result<Arc<Self>, Error> {
        let path = crate::codex_config::get_codex_config_path();
        let bytes = Zeroizing::new(crate::config::read_user_file(&path).map_err(|_| Error::Stale)?);
        let text = current
            .get("config")
            .and_then(Value::as_str)
            .unwrap_or_default();
        if bytes.as_deref().unwrap_or_default() != text.as_bytes() {
            return Err(Error::Stale);
        }
        let desired = projected
            .get("config")
            .and_then(Value::as_str)
            .ok_or(Error::InvalidConfiguration)?;
        Ok(Arc::new(Self {
            path,
            exact: crate::live::engine::digest(bytes.as_deref()),
            before: protect(text)?,
            proposed: protect(desired)?,
        }))
    }
    /// Assign a random version to the whole reviewed input. Never use a
    /// value-derived hash as the public or durable approval discriminator.
    pub(super) fn revision(&self) -> Result<uuid::Uuid, Error> {
        static REVISIONS: LazyLock<Mutex<HashMap<Option<String>, uuid::Uuid>>> =
            LazyLock::new(Default::default);
        let mut versions = REVISIONS.lock().map_err(|_| Error::Internal)?;
        if versions.len() >= 256 && !versions.contains_key(&self.exact) {
            versions.clear();
        }
        Ok(*versions
            .entry(self.exact.clone())
            .or_insert_with(uuid::Uuid::new_v4))
    }

    pub(super) fn register(
        self: &Arc<Self>,
        id: &str,
        draft: Option<Provider>,
    ) -> Result<(), Error> {
        let mut map = tickets().lock().map_err(|_| Error::Internal)?;
        map.retain(|_, t| {
            t.created.elapsed() < Duration::from_secs(CHANGE_PLAN_TTL_SECONDS as u64)
        });
        if map.len() >= 32 {
            if let Some(id) = map
                .iter()
                .min_by_key(|(_, e)| e.created)
                .map(|(id, _)| id.clone())
            {
                map.remove(&id);
            }
        }
        map.insert(
            id.to_owned(),
            Ticket {
                created: Instant::now(),
                evidence: Arc::clone(self),
                draft,
            },
        );
        Ok(())
    }
    // Header authorization runs before the regular apply precheck. Retire the
    // ticket on file drift even when authorization fails early. Invalid form
    // input alone is correctable while the exact original file is still live.
    pub(super) fn check_header_input(id: &str) -> Result<(), Error> {
        let evidence = tickets()
            .lock()
            .map_err(|_| Error::Internal)?
            .get(id)
            .map(|ticket| Arc::clone(&ticket.evidence));
        let Some(evidence) = evidence else {
            return Ok(());
        };
        let input = crate::config::read_user_file(&evidence.path).map(Zeroizing::new);
        if input.is_ok_and(|bytes| crate::live::engine::digest(bytes.as_deref()) == evidence.exact)
        {
            return Ok(());
        }
        tickets().lock().map_err(|_| Error::Internal)?.remove(id);
        Err(Error::Stale)
    }

    // Header review validates the private draft before consuming the ticket.
    pub(super) fn clone_draft(id: &str) -> Result<Option<Provider>, Error> {
        let mut map = tickets().lock().map_err(|_| Error::Internal)?;
        if map.get(id).is_some_and(|ticket| {
            ticket.created.elapsed() >= Duration::from_secs(CHANGE_PLAN_TTL_SECONDS as u64)
        }) {
            map.remove(id);
            return Ok(None);
        }
        Ok(map.get(id).and_then(|t| t.draft.clone()))
    }

    pub(super) fn claim(id: &str) -> Result<(Arc<Self>, Option<Provider>), Error> {
        let old = tickets()
            .lock()
            .map_err(|_| Error::Internal)?
            .remove(id)
            .ok_or(Error::Stale)?;
        if old.created.elapsed() >= Duration::from_secs(CHANGE_PLAN_TTL_SECONDS as u64) {
            return Err(Error::Expired);
        }
        Ok((old.evidence, old.draft))
    }

    pub(super) fn check(&self, old: &Self) -> Result<(), Error> {
        if old.path != self.path {
            return Err(Error::Stale);
        }
        if old.exact == self.exact {
            return if old.proposed == self.proposed {
                Ok(())
            } else {
                Err(Error::Stale)
            };
        }
        // Unknown TOML arrays have no stable row identity. Never match
        // independent changes by position. A safe merge is only a proposal:
        // the user must review a new plan based on C before any write.
        let merged = merge::merge(&old.before, &self.before, &old.proposed, |_| None)
            .map_err(|_| Error::Stale)?;
        if merged != self.proposed {
            return Err(Error::Stale);
        }
        Err(Error::RepreviewRequired)
    }
    pub(super) fn pin(&self) -> Result<crate::config::ReviewedFileScope, Error> {
        if self.path != crate::codex_config::get_codex_config_path() {
            return Err(Error::Stale);
        }
        crate::config::pin_reviewed_file(&self.path, self.exact.clone()).map_err(|_| Error::Stale)
    }
}

#[cfg(test)]
pub(super) fn forget(id: &str) {
    tickets().lock().unwrap().remove(id);
}
