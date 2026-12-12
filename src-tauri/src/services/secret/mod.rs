mod backend;
mod error;
mod grant;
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

/// These stores belong to the running installation, never the imported DB.
pub(crate) struct CredentialStores {
    #[cfg(any(test, target_os = "macos"))]
    pub(crate) wrapped: wrap::WrapKeyStore<Box<dyn SecretBackend>>,
    session: session::SessionMemoryBackend,
    session_route: std::sync::Mutex<Option<([u8; 32], session::SessionHandle)>>,
    pub(crate) reset_scope: std::sync::Mutex<Option<Vec<(String, String)>>>,
    pub(crate) local: std::sync::Arc<local_vault::LocalEncryptedVaultBackend>,
    #[cfg(test)]
    _dir: tempfile::TempDir,
}

impl CredentialStores {
    pub(crate) fn lock_all(&self) {
        self.clear_session();
        self.local.lock();
        #[cfg(any(test, target_os = "macos"))]
        self.wrapped.lock();
        self.reset_scope
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take();
    }
    pub(crate) fn has_session(&self) -> bool {
        self.session_route.lock().is_ok_and(|r| r.is_some())
    }
    pub(crate) fn clear_session(&self) {
        let mut route = self.session_route.lock().unwrap_or_else(|e| e.into_inner());
        self.session.clear();
        *route = None;
    }
    pub(crate) fn start_session(
        &self,
        url: &str,
        mut key: zeroize::Zeroizing<String>,
    ) -> Result<(), local_vault::VaultError> {
        use local_vault::VaultError;
        use sha2::Digest;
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
        let mut route = self.session_route.lock().map_err(|_| VaultError::Busy)?;
        self.session.clear();
        *route = None;
        *route = Some((
            sha2::Sha256::digest(url.as_bytes()).into(),
            self.session.save(material, false)?,
        ));
        Ok(())
    }

    pub(crate) fn session_key(&self, url: &str) -> Result<zeroize::Zeroizing<String>, String> {
        use sha2::Digest;
        let unavailable = || "provider_secret_unavailable".to_owned();
        let route = self.session_route.lock().map_err(|_| unavailable())?;
        let (expected, handle) = route.as_ref().ok_or_else(unavailable)?;
        if sha2::Sha256::digest(url.as_bytes()).as_slice() != expected {
            return Err(unavailable());
        }
        self.session
            .with_material(
                handle,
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
        Ok(Self {
            #[cfg(any(test, target_os = "macos"))]
            wrapped: wrap::WrapKeyStore::new(root.join("credential-wrap"), native),
            session: Default::default(),
            session_route: Default::default(),
            reset_scope: Default::default(),
            local: std::sync::Arc::new(local_vault::LocalEncryptedVaultBackend::new(
                root.join("credential-vault"),
            )),
            #[cfg(test)]
            _dir: dir,
        })
    }
}
