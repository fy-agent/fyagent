mod backend;
mod error;
mod grant;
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
    pub(crate) session: session::SessionMemoryBackend,
    pub(crate) local: std::sync::Arc<local_vault::LocalEncryptedVaultBackend>,
    #[cfg(test)]
    _dir: tempfile::TempDir,
}

impl CredentialStores {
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
            local: std::sync::Arc::new(local_vault::LocalEncryptedVaultBackend::new(
                root.join("credential-vault"),
            )),
            #[cfg(test)]
            _dir: dir,
        })
    }
}
