//! The store revision invalidates a preview. It never proves ownership.
//! Only a native fence may retain or supply a slot fingerprint across restarts.
use super::*;

#[derive(Clone, PartialEq, Eq)]
pub(super) struct SlotProof {
    pub(super) anchor: String,
    fingerprint: String,
}

impl std::fmt::Debug for SlotProof {
    fn fmt(&self, out: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        out.write_str("SlotProof(..)")
    }
}

impl SlotProof {
    pub(super) fn new(anchor: String, value_hash: &str, modified: &str) -> Self {
        let fingerprint = stable_revision(&["opencode-owned-v1", &anchor, value_hash, modified]);
        Self {
            anchor,
            fingerprint,
        }
    }

    pub(super) fn legacy(path: &Path, key: &str, value: &Value) -> Result<Self, OpencodeAuthError> {
        let anchor = stable_revision(&[
            "opencode-file-slot-v1",
            &sha256_hex(path.as_os_str().as_encoded_bytes()),
            key,
        ]);
        let mut canonical = Zeroizing::new(AuthJsonValue(value.clone()));
        canonical.0.sort_all_objects();
        let bytes = Zeroizing::new(
            serde_json::to_vec(&canonical.0).map_err(|_| OpencodeAuthError::Invalid)?,
        );
        Ok(Self::new(anchor, &sha256_hex(&bytes), ""))
    }
}

// A UI revision is only valid in this process. Never expose an offline
// verifier for a short user-supplied key or the native ownership evidence.
pub(super) fn live_revision(parts: &[&str]) -> String {
    static NONCE: OnceLock<String> = OnceLock::new();
    let nonce = NONCE.get_or_init(|| uuid::Uuid::new_v4().to_string());
    stable_revision(&[nonce, &stable_revision(parts)])
}

impl OpencodeAuthObservation {
    pub(crate) fn slot_empty(&self, provider: ManagedAuthProvider) -> bool {
        self.readable && self.closed_kind(provider).is_none()
    }

    fn proof(&self, provider: ManagedAuthProvider) -> Option<&SlotProof> {
        if !self.readable {
            return None;
        }
        let row = self
            .providers
            .iter()
            .find(|p| p.managed_provider == Some(provider))?;
        matches!(row.kind, ObservedEntryKind::Oauth | ObservedEntryKind::Api)
            .then_some(row.proof.as_ref())?
    }

    pub(crate) fn slot_fingerprint(&self, provider: ManagedAuthProvider) -> Option<&str> {
        self.proof(provider).map(|proof| proof.fingerprint.as_str())
    }

    fn require_slot(
        &self,
        provider: ManagedAuthProvider,
        expected_revision: &str,
        owned: Option<&str>,
    ) -> Result<(), OpencodeAuthError> {
        if let Some(error) = self.storage_error {
            return Err(error);
        }
        let matches = match owned {
            Some(proof) => self.slot_fingerprint(provider) == Some(proof),
            None => self.slot_empty(provider),
        };
        if self.revision != expected_revision || !matches {
            return Err(OpencodeAuthError::Stale);
        }
        Ok(())
    }
}

/// Non-cloneable. The same staged row identity is used for the durable
/// transfer intent, the write and the independent readback.
pub(crate) struct PreparedProjection<'a> {
    path: &'a Path,
    provider: ManagedAuthProvider,
    entry: &'a ProjectionEntry,
    expected_revision: &'a str,
    sqlite: Option<sqlite::WritePlan>,
    pub(crate) fingerprint: String,
}

pub(crate) fn prepare_projection<'a>(
    path: &'a Path,
    provider: ManagedAuthProvider,
    entry: &'a ProjectionEntry,
    expected_revision: &'a str,
    owned: Option<&str>,
) -> Result<PreparedProjection<'a>, OpencodeAuthError> {
    let _guard = auth_json_lock().lock().unwrap_or_else(|p| p.into_inner());
    let target = auth_write_target(path)?;
    let current = observe_auth_store_locked(path);
    current.require_slot(provider, expected_revision, owned)?;
    let key = file_key_for(provider);
    let (sqlite, proof) = if target == path {
        let value = Zeroizing::new(AuthJsonValue(projection_value(entry)?));
        if !matches!(
            parse_entry_kind(&value.0),
            ObservedEntryKind::Oauth | ObservedEntryKind::Api
        ) {
            return Err(OpencodeAuthError::Invalid);
        }
        (None, SlotProof::legacy(path, key, &value.0)?)
    } else {
        let plan = sqlite::plan(&target, key, entry, current.proof(provider))?;
        let proof = plan.proof.clone();
        (Some(plan), proof)
    };
    Ok(PreparedProjection {
        path,
        provider,
        entry,
        expected_revision,
        sqlite,
        fingerprint: proof.fingerprint,
    })
}

impl PreparedProjection<'_> {
    pub(crate) fn publish(self) -> Result<AuthJsonWriteReceipt, OpencodeAuthError> {
        let _guard = auth_json_lock().lock().unwrap_or_else(|p| p.into_inner());
        let key = file_key_for(self.provider);
        let target = auth_write_target(self.path)?;
        let expected = Some(self.expected_revision);
        let receipt = match self.sqlite {
            Some(plan) if target != self.path => {
                sqlite::write(&target, key, Some(&plan), expected)?
            }
            None if target == self.path => write_file(self.path, key, Some(self.entry), expected)?,
            _ => return Err(OpencodeAuthError::Stale),
        };
        observe_auth_store_locked(self.path).require_slot(
            self.provider,
            &receipt.revision,
            Some(&self.fingerprint),
        )?;
        Ok(receipt)
    }
}

pub(crate) fn remove_projection(
    path: &Path,
    provider: ManagedAuthProvider,
    expected_revision: &str,
    owned: &str,
) -> Result<AuthJsonWriteReceipt, OpencodeAuthError> {
    let _guard = auth_json_lock().lock().unwrap_or_else(|p| p.into_inner());
    observe_auth_store_locked(path).require_slot(provider, expected_revision, Some(owned))?;
    let receipt = remove_locked(path, file_key_for(provider), Some(expected_revision))?;
    observe_auth_store_locked(path).require_slot(provider, &receipt.revision, None)?;
    Ok(receipt)
}
