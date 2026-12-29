//! In-place migration of `CustomHeaderSecret` entries from Local Encrypted Vault
//! back to the native keychain. Only short standalone SQLite reads/writes touch
//! `headers.sqlite3`; no SQLite lock is ever held across secret-store I/O.
use super::{
    local_vault::{MigrationPosition, MigrationTarget, PendingMigration, VaultBinding, VaultError},
    SecretHandle, SecretPurpose,
};
use crate::{
    database::Database,
    services::change_snapshot::{check_private_file, private_lease, PrivateLease},
};
use rusqlite::{params, Connection, OpenFlags, OptionalExtension};
use serde::{Deserialize, Serialize};
use std::{
    collections::HashSet,
    path::{Path, PathBuf},
};

/// Mirrors `services::provider::headers::material::Binding` JSON layout so
/// header credentials can migrate in place without modifying header rules.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "backend", rename_all = "camelCase", deny_unknown_fields)]
pub(crate) enum HeaderBinding {
    Native {
        handle: SecretHandle,
    },
    LocalVault {
        binding: VaultBinding,
    },
    #[cfg(any(test, target_os = "macos"))]
    Wrapped {
        binding: super::wrap::WrappedBinding,
    },
}

pub(crate) fn default_ledger_path() -> PathBuf {
    crate::config::get_app_config_dir()
        .join("credentials-headers")
        .join("headers.sqlite3")
}

fn check_dir(dir: &Path) -> Result<(), VaultError> {
    for file in [
        "headers.sqlite3",
        "headers.sqlite3-wal",
        "headers.sqlite3-shm",
        "headers.sqlite3-journal",
    ] {
        check_private_file(&dir.join(file)).map_err(|_| VaultError::Storage)?;
    }
    Ok(())
}

fn open_ledger(path: &Path, write: bool) -> Result<Option<(Connection, PrivateLease)>, VaultError> {
    crate::config::validate_user_file_path(path).map_err(|_| VaultError::Storage)?;
    if !path.try_exists().map_err(|_| VaultError::Storage)? {
        return Ok(None);
    }
    let dir = path.parent().ok_or(VaultError::Storage)?;
    let lease = private_lease(dir).map_err(|e| match e {
        crate::error::AppError::Io { source, .. }
            if source.kind() == std::io::ErrorKind::WouldBlock
                || source.raw_os_error() == Some(32) =>
        {
            VaultError::Busy
        }
        _ => VaultError::Storage,
    })?;
    check_dir(dir)?;
    let flags = if write {
        OpenFlags::SQLITE_OPEN_READ_WRITE
    } else {
        OpenFlags::SQLITE_OPEN_READ_ONLY
    };
    let conn = Connection::open_with_flags(path, flags | OpenFlags::SQLITE_OPEN_NOFOLLOW)
        .map_err(|_| VaultError::Storage)?;
    conn.execute_batch(
        "PRAGMA trusted_schema=OFF;PRAGMA foreign_keys=ON;PRAGMA temp_store=MEMORY;",
    )
    .map_err(|_| VaultError::Storage)?;
    let version: i32 = conn
        .query_row("PRAGMA user_version", [], |r| r.get(0))
        .map_err(|_| VaultError::Storage)?;
    if version != 2 {
        return Err(VaultError::Integrity);
    }
    if write {
        conn.execute_batch("PRAGMA synchronous=FULL;PRAGMA secure_delete=ON;")
            .map_err(|_| VaultError::Storage)?;
    }
    check_dir(dir)?;
    Ok(Some((conn, lease)))
}

pub(crate) fn local_providers(
    path: &Path,
    bindings: &[VaultBinding],
) -> Result<HashSet<String>, VaultError> {
    let Some((conn, _lease)) = open_ledger(path, false)? else {
        return Ok(HashSet::new());
    };
    let mut stmt = conn
        .prepare(
            "SELECT provider_id, binding FROM header_credentials
             WHERE app_id='codex' AND status='ready'",
        )
        .map_err(|_| VaultError::Storage)?;
    let mut providers = HashSet::new();
    let rows = stmt
        .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))
        .map_err(|_| VaultError::Storage)?;
    for row in rows {
        let (provider_id, raw) = row.map_err(|_| VaultError::Storage)?;
        if let Ok(HeaderBinding::LocalVault { binding }) = serde_json::from_str(&raw) {
            if binding.purpose() == SecretPurpose::CustomHeaderSecret && bindings.contains(&binding)
            {
                providers.insert(provider_id);
            }
        }
    }
    Ok(providers)
}

pub(crate) fn find_pending(
    path: &Path,
    pending: &PendingMigration,
) -> Result<Option<(String, String)>, VaultError> {
    let Some((conn, _lease)) = open_ledger(path, false)? else {
        return Ok(None);
    };
    let mut stmt = conn
        .prepare(
            "SELECT ref_id, provider_id, binding FROM header_credentials
             WHERE app_id='codex' AND status='ready'",
        )
        .map_err(|_| VaultError::Storage)?;
    let rows = stmt
        .query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
            ))
        })
        .map_err(|_| VaultError::Storage)?;
    for row in rows {
        let (ref_id, provider_id, raw) = row.map_err(|_| VaultError::Storage)?;
        let matched = match serde_json::from_str::<HeaderBinding>(&raw) {
            Ok(HeaderBinding::LocalVault { binding }) => binding == pending.binding,
            Ok(HeaderBinding::Native { handle }) => handle == pending.target,
            _ => false,
        };
        if matched {
            return Ok(Some((provider_id, ref_id)));
        }
    }
    Ok(None)
}

fn find_next_local(
    path: &Path,
    provider_id: &str,
    bindings: &[VaultBinding],
) -> Result<Option<(String, VaultBinding)>, VaultError> {
    let Some((conn, _lease)) = open_ledger(path, false)? else {
        return Ok(None);
    };
    let mut stmt = conn
        .prepare(
            "SELECT ref_id, binding FROM header_credentials
             WHERE app_id='codex' AND provider_id=?1 AND status='ready'
             ORDER BY ref_id",
        )
        .map_err(|_| VaultError::Storage)?;
    let rows = stmt
        .query_map([provider_id], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
        })
        .map_err(|_| VaultError::Storage)?;
    for row in rows {
        let (ref_id, raw) = row.map_err(|_| VaultError::Storage)?;
        if let Ok(HeaderBinding::LocalVault { binding }) = serde_json::from_str(&raw) {
            if binding.purpose() == SecretPurpose::CustomHeaderSecret && bindings.contains(&binding)
            {
                return Ok(Some((ref_id, binding)));
            }
        }
    }
    Ok(None)
}

struct Target<'a> {
    path: &'a Path,
    provider_id: &'a str,
    ref_id: &'a str,
}

impl MigrationTarget for Target<'_> {
    fn current(
        &self,
        source: &VaultBinding,
        target: &SecretHandle,
    ) -> Result<MigrationPosition, VaultError> {
        let Some((conn, _lease)) = open_ledger(self.path, false)? else {
            return Ok(MigrationPosition::Conflict);
        };
        let found: Option<(String, String)> = conn
            .query_row(
                "SELECT binding, status FROM header_credentials
                 WHERE app_id='codex' AND ref_id=?1 AND provider_id=?2",
                params![self.ref_id, self.provider_id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()
            .map_err(|_| VaultError::Storage)?;
        let Some((raw, status)) = found else {
            return Ok(MigrationPosition::Conflict);
        };
        if status != "ready" {
            return Ok(MigrationPosition::Conflict);
        }
        Ok(match serde_json::from_str::<HeaderBinding>(&raw) {
            Ok(HeaderBinding::LocalVault { binding }) if binding == *source => {
                MigrationPosition::Local
            }
            Ok(HeaderBinding::Native { handle }) if handle == *target => MigrationPosition::Native,
            _ => MigrationPosition::Conflict,
        })
    }

    fn switch(&self, source: &VaultBinding, target: &SecretHandle) -> Result<(), VaultError> {
        let Some((mut conn, _lease)) = open_ledger(self.path, true)? else {
            return Err(VaultError::Stale);
        };
        let tx = conn
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
            .map_err(|_| VaultError::Storage)?;
        let found: Option<(String, String)> = tx
            .query_row(
                "SELECT binding, status FROM header_credentials
                 WHERE app_id='codex' AND ref_id=?1 AND provider_id=?2",
                params![self.ref_id, self.provider_id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()
            .map_err(|_| VaultError::Storage)?;
        let Some((raw, status)) = found else {
            return Err(VaultError::Stale);
        };
        if status != "ready" {
            return Err(VaultError::Stale);
        }
        let current: HeaderBinding =
            serde_json::from_str(&raw).map_err(|_| VaultError::Integrity)?;
        if current
            != (HeaderBinding::LocalVault {
                binding: source.clone(),
            })
        {
            return Err(VaultError::Stale);
        }
        let next_binding = HeaderBinding::Native {
            handle: target.clone(),
        };
        let next_raw = serde_json::to_string(&next_binding).map_err(|_| VaultError::Storage)?;
        let changed = tx
            .execute(
                "UPDATE header_credentials SET binding=?1
                 WHERE app_id='codex' AND ref_id=?2 AND provider_id=?3
                   AND status='ready' AND binding=?4",
                params![next_raw, self.ref_id, self.provider_id, raw],
            )
            .map_err(|_| VaultError::Storage)?;
        if changed != 1 {
            return Err(VaultError::Stale);
        }
        let readback: String = tx
            .query_row(
                "SELECT binding FROM header_credentials
                 WHERE app_id='codex' AND ref_id=?1 AND provider_id=?2 AND status='ready'",
                params![self.ref_id, self.provider_id],
                |r| r.get(0),
            )
            .map_err(|_| VaultError::Storage)?;
        if serde_json::from_str::<HeaderBinding>(&readback).ok() != Some(next_binding) {
            return Err(VaultError::Integrity);
        }
        tx.commit().map_err(|_| VaultError::Storage)?;
        Ok(())
    }
}

pub(crate) fn migrate_to_native(
    path: &Path,
    db: &Database,
    provider_id: &str,
    operation_id: &str,
    revision: u64,
) -> Result<(), VaultError> {
    let _guard = db
        .provider_secret_guard
        .lock()
        .map_err(|_| VaultError::Busy)?;
    let vault = &db.credential_stores.local;
    let (ref_id, binding) = match vault.pending_migration()? {
        Some(pending)
            if pending.operation_id == operation_id && pending.expected_revision == revision =>
        {
            if pending.binding.purpose() != SecretPurpose::CustomHeaderSecret {
                return Err(VaultError::Stale);
            }
            let Some((found_provider, ref_id)) = find_pending(path, &pending)? else {
                return Err(VaultError::Stale);
            };
            if found_provider != provider_id {
                return Err(VaultError::Stale);
            }
            (ref_id, pending.binding)
        }
        Some(_) => return Err(VaultError::MigrationPending),
        None => {
            let (_, bindings) = vault.migration_inventory(revision)?;
            find_next_local(path, provider_id, &bindings)?.ok_or(VaultError::Stale)?
        }
    };
    let target = Target {
        path,
        provider_id,
        ref_id: &ref_id,
    };
    vault.migrate_to_native(
        operation_id,
        revision,
        &binding,
        db.provider_secrets.native_backend(),
        &target,
    )?;
    Ok(())
}
