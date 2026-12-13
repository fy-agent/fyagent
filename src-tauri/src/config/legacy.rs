//! Identity and content pin for the one-time JSON import. Never replace an
//! existing archive or move a later edit as though it was the imported file.
use super::*;
use zeroize::Zeroizing;

pub(crate) struct LegacySource {
    parent: Parent,
    path: PathBuf,
    original: Identity,
    bytes: Zeroizing<Vec<u8>>,
}

impl LegacySource {
    pub(crate) fn capture(path: &Path) -> Result<Self, AppError> {
        validate_user_file_path(path)?;
        let parent = Parent::open(path.parent().ok_or_else(invalid_path)?, false)?;
        let original = parent.identity(path)?.ok_or_else(invalid_path)?;
        let bytes = Zeroizing::new(
            recovery::read_at(&parent, path, 100 * 1024 * 1024)?.ok_or_else(invalid_path)?,
        );
        let source = Self {
            parent,
            path: path.into(),
            original,
            bytes,
        };
        source.verify()?;
        Ok(source)
    }

    pub(crate) fn text(&self) -> Result<&str, AppError> {
        std::str::from_utf8(&self.bytes).map_err(|_| invalid_path())
    }

    pub(crate) fn verify(&self) -> Result<(), AppError> {
        self.parent
            .verify(self.path.parent().ok_or_else(invalid_path)?)?;
        if self.parent.identity(&self.path)? != Some(self.original)
            || pinned_digest(&self.parent, &self.path)? != recovery::digest(Some(&self.bytes))
        {
            return Err(AppError::Conflict("config_external_change".into()));
        }
        Ok(())
    }

    pub(crate) fn archive(self) -> Result<(), AppError> {
        self.verify()?;
        publish_new(
            &self.path,
            &self.path.with_extension("json.migrated"),
            &self.parent,
        )?;
        #[cfg(target_os = "macos")]
        self.parent
            .handle
            .sync_all()
            .map_err(|e| AppError::io(&self.path, e))?;
        Ok(())
    }
}
