//! Keep authority publication and deletion mutually exclusive even when a
//! second process uses a different SQLite connection to this installation.
use super::*;
use std::fs::File;

impl<B: SecretBackend> ManagedAuthService<B> {
    pub(super) fn authority_lock(&self) -> Result<File, ManagedAuthCoreError> {
        std::fs::create_dir_all(&self.config_dir).map_err(|_| ManagedAuthCoreError::Io)?;
        let path = self.config_dir.join("authorization-v1.lock");
        if path.is_symlink() {
            return Err(ManagedAuthCoreError::Conflict);
        }
        let lock = File::options()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(path)
            .map_err(|_| ManagedAuthCoreError::Io)?;
        lock.lock().map_err(|_| ManagedAuthCoreError::Conflict)?;
        Ok(lock)
    }

    /// Opening an existing lock does not prove we can stage its successor.
    /// Check publication in the same directory without persisting a grant.
    pub(super) fn preflight_exchange(&self) -> Result<(), ManagedAuthCoreError> {
        use std::io::Write;
        let mut scratch =
            tempfile::tempfile_in(&self.config_dir).map_err(|_| ManagedAuthCoreError::Io)?;
        scratch
            .write_all(b"1")
            .and_then(|_| scratch.sync_all())
            .map_err(|_| ManagedAuthCoreError::Io)
    }

    pub(super) fn admitted_bundle(
        &self,
        c: &CredentialRecord,
    ) -> Result<ManagedAuthSecretBundle, ManagedAuthCoreError> {
        fence::require(&self.secrets, c, GrantState::Active)?;
        let grant = self.readback_bundle(&c.secret_handle)?;
        if !bundle_matches_credential(&grant, c) {
            return Err(ManagedAuthCoreError::SecretMissing);
        }
        Ok(grant)
    }

    pub(super) fn publish_grant_state(
        &self,
        c: &CredentialRecord,
        from: GrantState,
        to: GrantState,
    ) -> Result<(), ManagedAuthCoreError> {
        fence::advance(&self.secrets, c, Some((c, from)), to, false)
    }
}
