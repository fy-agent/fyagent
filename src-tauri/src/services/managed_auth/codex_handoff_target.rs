//! Device-local identity for a prepared Codex config/auth pair.
use super::{codex, fs, Reason, STALE, UNKNOWN};
use sha2::{Digest, Sha256};
use std::path::Path;

pub(super) fn identity(home: &Path) -> Result<String, Reason> {
    let real = home.canonicalize().map_err(|_| UNKNOWN)?;
    let mut hash = Sha256::new();
    hash.update(b"fyagent/codex-home/v1\0");
    hash.update(real.as_os_str().as_encoded_bytes());
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let metadata = real.metadata().map_err(|_| UNKNOWN)?;
        if !metadata.is_dir() {
            return Err(STALE);
        }
        hash.update(metadata.dev().to_le_bytes());
        hash.update(metadata.ino().to_le_bytes());
    }
    #[cfg(windows)]
    {
        use std::os::windows::{fs::OpenOptionsExt, io::AsRawHandle};
        use windows::Win32::{
            Foundation::HANDLE,
            Storage::FileSystem::{
                GetFileInformationByHandle, BY_HANDLE_FILE_INFORMATION, FILE_FLAG_BACKUP_SEMANTICS,
            },
        };
        let file = fs::OpenOptions::new()
            .read(true)
            .custom_flags(FILE_FLAG_BACKUP_SEMANTICS.0)
            .open(real)
            .map_err(|_| UNKNOWN)?;
        let mut info = BY_HANDLE_FILE_INFORMATION::default();
        // SAFETY: file remains open throughout this synchronous query.
        unsafe { GetFileInformationByHandle(HANDLE(file.as_raw_handle()), &mut info) }
            .map_err(|_| UNKNOWN)?;
        hash.update(info.dwVolumeSerialNumber.to_le_bytes());
        hash.update(info.nFileIndexHigh.to_le_bytes());
        hash.update(info.nFileIndexLow.to_le_bytes());
    }
    Ok(format!("{:x}", hash.finalize()))
}

pub(super) fn planned_config(home: &Path, before: &str) -> Result<String, Reason> {
    let text = match fs::read_to_string(home.join("config.toml")) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(_) => return Err(UNKNOWN),
    };
    if codex::revision_for_bytes(text.as_bytes()) != before {
        return Err(STALE);
    }
    Ok(crate::codex_config::comment_top_level_model_provider(&text)
        .map(|s| codex::revision_for_bytes(s.as_bytes()))
        .unwrap_or_else(|| before.to_owned()))
}

/// Only compensate the selector, using a matching backup and current hash.
/// Auth files may contain a single-use grant and are never replayed.
pub(super) fn restore_selector(home: &Path, before: &str, after: &str) -> Result<(), Reason> {
    let path = home.join("config.toml");
    let verified = crate::config::verified_file_recovery(&path)
        .map_err(|_| STALE)?
        .ok_or(STALE)?;
    let original = verified.preimage.as_deref().ok_or(STALE)?;
    let current = fs::read(&path).map_err(|_| UNKNOWN)?;
    let expected = format!("{:x}", Sha256::digest(&current));
    if verified.postimage_sha256.as_deref() != Some(&expected)
        || codex::revision_for_bytes(original) != before
        || codex::revision_for_bytes(&current) != after
        || crate::codex_config::comment_top_level_model_provider(
            std::str::from_utf8(original).map_err(|_| STALE)?,
        )
        .as_deref()
        .map(str::as_bytes)
            != Some(current.as_slice())
    {
        return Err(STALE);
    }
    crate::config::restore_file_preimage_if_owned(&path, Some(original), Some(&expected))
        .map_err(|_| STALE)
}
