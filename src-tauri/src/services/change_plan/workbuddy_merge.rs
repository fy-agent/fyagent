//! Native plan references own protected B and P. Loss of the reference (even
//! across restart) invalidates approval. No file contents enter SQLite or IPC.
use ring::{hmac, rand::SystemRandom};
use serde_json::{json, Value};
use zeroize::{Zeroize, Zeroizing};

use crate::services::workbuddy::{
    config::{current_paths, load_workbuddy_files, project_save_file},
    types::WorkBuddyConfigFormat,
    SaveWorkBuddyModelsRequest as Request,
};

use super::{
    merge, projection::workbuddy_file_digest, service::WorkBuddySaveInspection,
    ChangePlanErrorCode as Error,
};

pub(super) struct Draft {
    pub request: Request,
    pub expires_at: i64,
    // Process-local proof of the exact output. Never persist this fingerprint
    // or use the mere presence of a changed file as evidence of our write.
    pub expected_config: String,
    format: WorkBuddyConfigFormat,
    key: hmac::Key,
    before: Value,
    proposed: Value,
}

impl Drop for Draft {
    fn drop(&mut self) {
        self.request.api_key.zeroize();
    }
}

impl Draft {
    pub fn capture(
        request: Request,
        inspection: &WorkBuddySaveInspection,
        expires_at: i64,
        prior: Option<&Self>,
    ) -> Result<Self, Error> {
        let (loaded, backup) = load_workbuddy_files(&current_paths()).map_err(|_| Error::Stale)?;
        let config =
            workbuddy_file_digest(loaded.exists.then_some(loaded.original_bytes.as_slice()));
        let backup = workbuddy_file_digest(backup.as_deref());
        for (observed, latest) in [
            (&inspection.config_digest, config),
            (&inspection.backup_digest, backup),
        ] {
            merge::recheck(observed.as_bytes(), latest.as_bytes()).map_err(|_| Error::Stale)?;
        }
        let key = if let Some(old) = prior {
            let mut original = old.request.clone();
            original
                .expected_revision
                .clone_from(&request.expected_revision);
            let matches = original == request;
            original.api_key.zeroize();
            if !matches || old.format != inspection.format {
                return Err(Error::Stale);
            }
            old.key.clone()
        } else {
            hmac::Key::generate(hmac::HMAC_SHA256, &SystemRandom::new())
                .map_err(|_| Error::Internal)?
        };
        let before = protect(
            loaded
                .document
                .serialize()
                .map_err(|_| Error::InvalidConfiguration)?,
            &key,
        )?;
        let serialized =
            project_save_file(&loaded, &request).map_err(|_| Error::InvalidConfiguration)?;
        let expected_config = workbuddy_file_digest(Some(&serialized));
        let proposed = protect(serialized, &key)?;
        if let Some(old) = prior {
            let merged = merge::merge(&old.before, &before, &old.proposed, |path| {
                (path == ["models"]).then_some("id")
            })
            .map_err(|_| Error::Stale)?;
            // The only writer patches C. Never authorize a replay that would
            // silently undo an external change to a field unchanged by P.
            if merged != proposed {
                return Err(Error::Stale);
            }
        }
        if before == proposed {
            return Err(Error::TargetAlreadyCurrent);
        }
        Ok(Self {
            request,
            expires_at,
            expected_config,
            format: inspection.format,
            key,
            before,
            proposed,
        })
    }
}

fn protect(bytes: Vec<u8>, key: &hmac::Key) -> Result<Value, Error> {
    let mut value: Value =
        serde_json::from_slice(&Zeroizing::new(bytes)).map_err(|_| Error::InvalidConfiguration)?;
    if value.is_array() {
        value = json!({"models": value});
    }
    seal(&mut value, key, 0)?;
    Ok(value)
}

fn token(key: &hmac::Key, text: &str) -> String {
    use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
    URL_SAFE_NO_PAD.encode(hmac::sign(key, text.as_bytes()).as_ref())
}

fn seal(value: &mut Value, key: &hmac::Key, depth: usize) -> Result<(), Error> {
    if depth > 64 {
        return Err(Error::InvalidConfiguration);
    }
    match value {
        Value::Array(items) => {
            for item in items {
                seal(item, key, depth + 1)?;
            }
        }
        Value::Object(map) => {
            for (mut name, mut field) in std::mem::take(map) {
                if depth == 2 && name == "id" {
                    if let Value::String(id) = &mut field {
                        *id = id.trim().to_owned();
                    }
                }
                seal(&mut field, key, depth + 1)?;
                if name != "models" && name != "id" {
                    let protected = token(key, &name);
                    name.zeroize();
                    name = protected;
                }
                map.insert(name, field);
            }
        }
        Value::String(s) => {
            let protected = token(key, s);
            s.zeroize();
            *s = protected;
        }
        _ => {}
    }
    Ok(())
}
