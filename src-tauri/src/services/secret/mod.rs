mod backend;
mod error;
mod grant;
pub(crate) mod header_migration;
pub(crate) mod lifecycle;
pub(crate) use grant::MAX_GRANT_BYTES;
pub(crate) mod local_vault;
mod material;
mod memory;
mod platform;
pub(crate) mod session;
mod types;
#[cfg(any(test, target_os = "macos"))]
pub(crate) mod wrap;

#[cfg(test)]
#[allow(unused_imports)]
pub(crate) use backend::MaterialMatches;
pub(crate) use backend::{DecodeSecret, SecretMaterialCallback};
pub(crate) use backend::{SecretBackend, SecretService};
pub(crate) use error::{SecretErrorCode, SecretServiceError};
pub(crate) use material::SecretMaterial;
#[allow(unused_imports)]
pub(crate) use material::MAX_SECRET_BYTES;
#[cfg(test)]
#[allow(unused_imports)]
pub(crate) use memory::MemoryFailureMode;
pub(crate) use memory::MemorySecretBackend;
pub(crate) use platform::NativeSecretBackend;
#[cfg(any(test, not(any(target_os = "macos", target_os = "windows"))))]
pub(crate) use platform::UnavailableSecretBackend;
pub(crate) use types::{
    BackendProbe, SecretAvailability, SecretBackendKind, SecretDeleteReceiptDto, SecretHandle,
    SecretPresence, SecretPurpose, SecretRef, SecretSummaryDto, SecretVersion,
};

pub(crate) struct TrialAdmission(uuid::Uuid);

struct SessionRoute {
    operation_id: uuid::Uuid,
    endpoint: [u8; 32],
    handle: session::SessionHandle,
}

#[derive(Default)]
struct SessionState {
    // One-use opaque IDs for this process only. A cancellation arriving
    // before a delayed request must also retire its ID.
    retired: std::collections::HashSet<uuid::Uuid>,
    // The UI must have observed this process since its last global clear.
    revision: uuid::Uuid,
    pending: Option<uuid::Uuid>,
    active: Option<SessionRoute>,
}

#[cfg(any(test, target_os = "macos"))]
pub(crate) type SharedWrapStore = std::sync::Arc<wrap::WrapKeyStore<Box<dyn SecretBackend>>>;

/// These stores belong to the running installation, never the imported DB.
pub(crate) struct CredentialStores {
    #[cfg(any(test, target_os = "macos"))]
    pub(crate) wrapped: SharedWrapStore,
    session: session::SessionMemoryBackend,
    session_route: std::sync::Mutex<SessionState>,
    pub(crate) reset_scope: std::sync::Mutex<Option<Vec<(String, String)>>>,
    pub(crate) local: std::sync::Arc<local_vault::LocalEncryptedVaultBackend>,
    #[cfg(test)]
    _dir: tempfile::TempDir,
}

impl CredentialStores {
    pub(crate) fn lock_all(&self) {
        self.clear_session();
        self.lock_vaults();
    }
    pub(crate) fn lock_vaults(&self) {
        self.local.lock();
        #[cfg(any(test, target_os = "macos"))]
        self.wrapped.lock();
        self.reset_scope
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take();
    }
    pub(crate) fn trial_status(&self) -> Result<(bool, String), local_vault::VaultError> {
        let state = self
            .session_route
            .lock()
            .map_err(|_| local_vault::VaultError::Busy)?;
        Ok((state.active.is_some(), state.revision.to_string()))
    }

    #[cfg(test)]
    pub(crate) fn has_session(&self) -> bool {
        self.trial_status().is_ok_and(|(active, _)| active)
    }
    pub(crate) fn clear_session(&self) {
        self.clear_matching_session(None);
    }

    pub(crate) fn end_trial(&self, owner: &str) -> Result<(), local_vault::VaultError> {
        self.clear_matching_session(Some(local_vault::validate_operation(owner)?));
        Ok(())
    }

    fn clear_matching_session(&self, owner: Option<uuid::Uuid>) {
        let mut state = self.session_route.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(id) = owner {
            state.retired.insert(id);
        } else {
            state.revision = uuid::Uuid::new_v4();
        }
        if owner.is_none() || state.pending == owner {
            state.pending = None;
        }
        if owner.is_none() || state.active.as_ref().map(|r| r.operation_id) == owner {
            self.session.clear();
            state.active = None;
        }
    }

    pub(crate) fn admit_trial(
        &self,
        id: &str,
        expected_revision: &str,
    ) -> Result<TrialAdmission, local_vault::VaultError> {
        use local_vault::VaultError;
        let id = local_vault::validate_operation(id)?;
        let expected = local_vault::validate_operation(expected_revision)?;
        let mut state = self.session_route.lock().map_err(|_| VaultError::Busy)?;
        if state.revision != expected || !state.retired.insert(id) {
            return Err(VaultError::Stale);
        }
        state.pending = Some(id);
        Ok(TrialAdmission(id))
    }

    pub(crate) fn owns_trial(&self, id: &str) -> bool {
        let Ok(id) = local_vault::validate_operation(id) else {
            return false;
        };
        self.session_route.lock().is_ok_and(|state| {
            state
                .active
                .as_ref()
                .is_some_and(|active| active.operation_id == id)
        })
    }

    pub(crate) fn start_session(
        &self,
        admission: TrialAdmission,
        url: &str,
        mut key: zeroize::Zeroizing<String>,
        authorize: impl FnOnce() -> Result<(), local_vault::VaultError>,
    ) -> Result<(), local_vault::VaultError> {
        use local_vault::VaultError;
        use sha2::Digest;
        let TrialAdmission(operation_id) = admission;
        let parsed = url::Url::parse(url).map_err(|_| VaultError::InvalidInput)?;
        if !matches!(parsed.scheme(), "https" | "http")
            || !parsed.has_host()
            || parsed.fragment().is_some()
            || !parsed.username().is_empty()
            || parsed.password().is_some()
            || key.trim().is_empty()
            || key.chars().any(char::is_control)
        {
            return Err(VaultError::InvalidInput);
        }
        let material = SecretMaterial::from_native_input(
            std::mem::take(&mut *key).into_bytes(),
            SecretPurpose::CodexApiKey,
        )?;
        if self
            .session_route
            .lock()
            .map_err(|_| VaultError::Busy)?
            .pending
            != Some(operation_id)
        {
            return Err(VaultError::Stale);
        }
        // Native probes may block. A lock, cancellation, or later trial must
        // invalidate this admission without waiting for the probe to return.
        let allowed = authorize();
        let mut state = self.session_route.lock().map_err(|_| VaultError::Busy)?;
        if state.pending.as_ref() != Some(&operation_id) {
            return Err(VaultError::Stale);
        }
        state.pending = None;
        allowed?;
        self.session.clear();
        state.active = None;
        state.active = Some(SessionRoute {
            operation_id,
            endpoint: sha2::Sha256::digest(url.as_bytes()).into(),
            handle: self.session.save(material, false)?,
        });
        Ok(())
    }
    pub(crate) fn session_key(&self, url: &str) -> Result<zeroize::Zeroizing<String>, String> {
        use sha2::Digest;
        let unavailable = || "provider_secret_unavailable".to_owned();
        let route = self.session_route.lock().map_err(|_| unavailable())?;
        let active = route.active.as_ref().ok_or_else(unavailable)?;
        if sha2::Sha256::digest(url.as_bytes()).as_slice() != active.endpoint {
            return Err(unavailable());
        }
        self.session
            .with_material(
                &active.handle,
                SecretPurpose::CodexApiKey,
                DecodeSecret::new(|bytes: &[u8]| {
                    std::str::from_utf8(bytes)
                        .ok()
                        .map(|s| zeroize::Zeroizing::new(s.to_owned()))
                }),
            )
            .map_err(|_| unavailable())?
            .ok_or_else(unavailable)
    }

    pub(crate) fn new() -> Result<Self, crate::error::AppError> {
        #[cfg(test)]
        let dir = tempfile::tempdir()
            .map_err(|_| crate::error::AppError::Database("isolated_vault_unavailable".into()))?;
        #[cfg(test)]
        let root = dir.path().to_path_buf();
        #[cfg(not(test))]
        let root = crate::config::get_app_config_dir();
        #[cfg(test)]
        let native: Box<dyn SecretBackend> = Box::new(MemorySecretBackend::new());
        #[cfg(all(target_os = "macos", not(test)))]
        let native: Box<dyn SecretBackend> = Box::new(NativeSecretBackend::new());
        let local = local_vault::LocalEncryptedVaultBackend::new(root.join("credential-vault"));
        #[cfg(any(test, target_os = "macos"))]
        let (local, wrapped) = {
            let mut local = local;
            let wrapped = std::sync::Arc::new(wrap::WrapKeyStore::new(
                root.join("credential-wrap"),
                native,
            ));
            // HeaderContext carries the local store. Share the installation's
            // single wrap cache so lock/suspend also expires header access.
            local.wrapped = Some(wrapped.clone());
            (local, wrapped)
        };
        Ok(Self {
            #[cfg(any(test, target_os = "macos"))]
            wrapped,
            session: Default::default(),
            session_route: std::sync::Mutex::new(SessionState {
                revision: uuid::Uuid::new_v4(),
                ..Default::default()
            }),
            reset_scope: Default::default(),
            local: std::sync::Arc::new(local),
            #[cfg(test)]
            _dir: dir,
        })
    }
}
