//! Bind recovery confirmation to the actual multi-file write set. This
//! observation is read-only and never accepts renderer-supplied paths.
use super::{AppType, QuickSetupWriteTarget};
use crate::config::{self, Identity, Parent};
use hmac::{Hmac, Mac};
use sha2::Sha256;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

fn files(app: &AppType) -> Option<Vec<PathBuf>> {
    Some(match app {
        AppType::Claude => vec![
            config::get_claude_settings_path(),
            config::get_claude_mcp_path(),
        ],
        AppType::Codex => vec![
            crate::codex_config::get_codex_config_path(),
            crate::codex_config::get_codex_auth_path(),
            crate::codex_config::get_codex_model_catalog_path(),
        ],
        AppType::GrokBuild => vec![crate::grok_config::get_grok_config_path()],
        _ => return None,
    })
}

// Include the resolved location even for an absent leaf. Never create
// directories for a read, or send resolved paths or identities to the UI.
fn fingerprint(mac: &mut Hmac<Sha256>, path: &Path) -> Option<bool> {
    let directory = path.parent()?;
    let resolved = config::resolved_parent(directory).ok()?;
    let parent = match Parent::open(directory, false) {
        Ok(parent) if parent.resolved == resolved => Some(parent),
        Err(crate::error::AppError::Io { source, .. })
            if source.kind() == std::io::ErrorKind::NotFound =>
        {
            None
        }
        _ => return None,
    };
    let location = match &parent {
        Some(dir) => Some((Identity::of(&dir.handle).ok()?, dir.identity(path).ok()?)),
        None => None,
    };
    let contents = zeroize::Zeroizing::new(config::read_user_file(path).ok()?);
    if let Some(dir) = parent {
        dir.verify(directory).ok()?;
        if dir.identity(path).ok()? != location?.1 {
            return None;
        }
    } else if config::resolved_parent(directory).ok()? != resolved || directory.try_exists().ok()? {
        return None;
    }
    if location.and_then(|(_, file)| file).is_some() != contents.is_some() {
        return None;
    }
    let length = contents.as_ref().map(Vec::len);
    let meta = serde_json::to_vec(&(path, resolved, location, length)).ok()?;
    mac.update(&(meta.len() as u64).to_be_bytes());
    mac.update(&meta);
    if let Some(bytes) = &*contents {
        mac.update(bytes);
    }
    Some(length.is_some())
}

pub(super) fn capture(
    app: &AppType,
    primary: &QuickSetupWriteTarget,
) -> Option<(String, Vec<String>)> {
    static KEY: OnceLock<[u8; 32]> = OnceLock::new();
    let key = KEY.get_or_init(|| {
        let mut bytes = [0; 32];
        for chunk in bytes.chunks_exact_mut(16) {
            chunk.copy_from_slice(uuid::Uuid::new_v4().as_bytes());
        }
        bytes
    });
    let mut mac = Hmac::<Sha256>::new_from_slice(key).ok()?;
    mac.update(app.as_str().as_bytes());
    let mut paths = vec![];
    for file in files(app)? {
        let exists = fingerprint(&mut mac, &file)?;
        let display = config::display_user_path(&file);
        if paths.is_empty() && (display != primary.path || exists != primary.exists)
            || paths.contains(&display)
        {
            return None;
        }
        paths.push(display);
    }
    Some((format!("{:x}", mac.finalize().into_bytes()), paths))
}
