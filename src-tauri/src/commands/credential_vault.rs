//! Explicit credential management. Native handles and reset evidence stay here.
use crate::{
    database::{CredentialStorage, Database, ProviderCredentialRecord},
    services::{
        change_plan::{is_safe_opaque_id, sanitize_display_name},
        change_snapshot::{check_private_file, private_lease, PrivateLease},
        provider::ProviderCredentials,
        secret::{
            local_vault::{
                self, MigrationPosition, MigrationTarget, PendingMigration, VaultBinding,
                VaultError as E, VaultState, VaultStatus,
            },
            session::{NativeState, SecretRouter, StorageChoice},
            SecretHandle, SecretPurpose, TrialAdmission,
        },
    },
    store::AppState,
};
use serde::{Deserialize, Serialize};
use std::{
    collections::HashSet,
    path::{Path, PathBuf},
    sync::Arc,
};
use tauri::State;
use zeroize::Zeroizing;

mod header_migration {
    use super::*;
    use rusqlite::{params, Connection, OpenFlags, OptionalExtension};

    /// Mirrors `services::provider::headers::material::Binding` JSON layout so
    /// header credentials can migrate in place without modifying header rules.
    #[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
    #[serde(tag = "backend", rename_all = "camelCase", deny_unknown_fields)]
    pub(super) enum HeaderBinding {
        Native {
            handle: SecretHandle,
        },
        LocalVault {
            binding: VaultBinding,
        },
        #[cfg(any(test, target_os = "macos"))]
        Wrapped {
            binding: crate::services::secret::wrap::WrappedBinding,
        },
    }

    pub(super) fn default_ledger_path() -> PathBuf {
        crate::config::get_app_config_dir()
            .join("credentials-headers")
            .join("headers.sqlite3")
    }

    fn check_dir(dir: &Path) -> Result<(), E> {
        for file in [
            "headers.sqlite3",
            "headers.sqlite3-wal",
            "headers.sqlite3-shm",
            "headers.sqlite3-journal",
        ] {
            check_private_file(&dir.join(file)).map_err(|_| E::Storage)?;
        }
        Ok(())
    }

    fn open_ledger(path: &Path, write: bool) -> Result<Option<(Connection, PrivateLease)>, E> {
        crate::config::validate_user_file_path(path).map_err(|_| E::Storage)?;
        if !path.try_exists().map_err(|_| E::Storage)? {
            return Ok(None);
        }
        let dir = path.parent().ok_or(E::Storage)?;
        let lease = private_lease(dir).map_err(|e| match e {
            crate::error::AppError::Io { source, .. }
                if source.kind() == std::io::ErrorKind::WouldBlock
                    || source.raw_os_error() == Some(32) =>
            {
                E::Busy
            }
            _ => E::Storage,
        })?;
        check_dir(dir)?;
        let flags = if write {
            OpenFlags::SQLITE_OPEN_READ_WRITE
        } else {
            OpenFlags::SQLITE_OPEN_READ_ONLY
        };
        let conn = Connection::open_with_flags(path, flags | OpenFlags::SQLITE_OPEN_NOFOLLOW)
            .map_err(|_| E::Storage)?;
        conn.execute_batch(
            "PRAGMA trusted_schema=OFF;PRAGMA foreign_keys=ON;PRAGMA temp_store=MEMORY;",
        )
        .map_err(|_| E::Storage)?;
        let version: i32 = conn
            .query_row("PRAGMA user_version", [], |r| r.get(0))
            .map_err(|_| E::Storage)?;
        if version != 2 {
            return Err(E::Integrity);
        }
        if write {
            conn.execute_batch("PRAGMA synchronous=FULL;PRAGMA secure_delete=ON;")
                .map_err(|_| E::Storage)?;
        }
        check_dir(dir)?;
        Ok(Some((conn, lease)))
    }

    pub(super) fn local_providers(
        path: &Path,
        bindings: &[VaultBinding],
    ) -> Result<HashSet<String>, E> {
        let Some((conn, _lease)) = open_ledger(path, false)? else {
            return Ok(HashSet::new());
        };
        let mut stmt = conn
            .prepare(
                "SELECT provider_id, binding FROM header_credentials
                 WHERE app_id='codex' AND status='ready'",
            )
            .map_err(|_| E::Storage)?;
        let mut providers = HashSet::new();
        let rows = stmt
            .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))
            .map_err(|_| E::Storage)?;
        for row in rows {
            let (provider_id, raw) = row.map_err(|_| E::Storage)?;
            if let Ok(HeaderBinding::LocalVault { binding }) = serde_json::from_str(&raw) {
                if binding.purpose() == SecretPurpose::CustomHeaderSecret
                    && bindings.contains(&binding)
                {
                    providers.insert(provider_id);
                }
            }
        }
        Ok(providers)
    }

    pub(super) fn find_pending(
        path: &Path,
        pending: &PendingMigration,
    ) -> Result<Option<(String, String)>, E> {
        let Some((conn, _lease)) = open_ledger(path, false)? else {
            return Ok(None);
        };
        let mut stmt = conn
            .prepare(
                "SELECT ref_id, provider_id, binding FROM header_credentials
                 WHERE app_id='codex' AND status='ready'",
            )
            .map_err(|_| E::Storage)?;
        let rows = stmt
            .query_map([], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                ))
            })
            .map_err(|_| E::Storage)?;
        for row in rows {
            let (ref_id, provider_id, raw) = row.map_err(|_| E::Storage)?;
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
    ) -> Result<Option<(String, VaultBinding)>, E> {
        let Some((conn, _lease)) = open_ledger(path, false)? else {
            return Ok(None);
        };
        let mut stmt = conn
            .prepare(
                "SELECT ref_id, binding FROM header_credentials
                 WHERE app_id='codex' AND provider_id=?1 AND status='ready'
                 ORDER BY ref_id",
            )
            .map_err(|_| E::Storage)?;
        let rows = stmt
            .query_map([provider_id], |r| {
                Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
            })
            .map_err(|_| E::Storage)?;
        for row in rows {
            let (ref_id, raw) = row.map_err(|_| E::Storage)?;
            if let Ok(HeaderBinding::LocalVault { binding }) = serde_json::from_str(&raw) {
                if binding.purpose() == SecretPurpose::CustomHeaderSecret
                    && bindings.contains(&binding)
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
        ) -> Result<MigrationPosition, E> {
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
                .map_err(|_| E::Storage)?;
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
                Ok(HeaderBinding::Native { handle }) if handle == *target => {
                    MigrationPosition::Native
                }
                _ => MigrationPosition::Conflict,
            })
        }

        fn switch(&self, source: &VaultBinding, target: &SecretHandle) -> Result<(), E> {
            let Some((mut conn, _lease)) = open_ledger(self.path, true)? else {
                return Err(E::Stale);
            };
            let tx = conn
                .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
                .map_err(|_| E::Storage)?;
            let found: Option<(String, String)> = tx
                .query_row(
                    "SELECT binding, status FROM header_credentials
                     WHERE app_id='codex' AND ref_id=?1 AND provider_id=?2",
                    params![self.ref_id, self.provider_id],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .optional()
                .map_err(|_| E::Storage)?;
            let Some((raw, status)) = found else {
                return Err(E::Stale);
            };
            if status != "ready" {
                return Err(E::Stale);
            }
            let current: HeaderBinding = serde_json::from_str(&raw).map_err(|_| E::Integrity)?;
            if current
                != (HeaderBinding::LocalVault {
                    binding: source.clone(),
                })
            {
                return Err(E::Stale);
            }
            let next_binding = HeaderBinding::Native {
                handle: target.clone(),
            };
            let next_raw = serde_json::to_string(&next_binding).map_err(|_| E::Storage)?;
            let changed = tx
                .execute(
                    "UPDATE header_credentials SET binding=?1
                     WHERE app_id='codex' AND ref_id=?2 AND provider_id=?3
                       AND status='ready' AND binding=?4",
                    params![next_raw, self.ref_id, self.provider_id, raw],
                )
                .map_err(|_| E::Storage)?;
            if changed != 1 {
                return Err(E::Stale);
            }
            let readback: String = tx
                .query_row(
                    "SELECT binding FROM header_credentials
                     WHERE app_id='codex' AND ref_id=?1 AND provider_id=?2 AND status='ready'",
                    params![self.ref_id, self.provider_id],
                    |r| r.get(0),
                )
                .map_err(|_| E::Storage)?;
            if serde_json::from_str::<HeaderBinding>(&readback).ok() != Some(next_binding) {
                return Err(E::Integrity);
            }
            tx.commit().map_err(|_| E::Storage)?;
            Ok(())
        }
    }

    pub(super) fn migrate_to_native(
        path: &Path,
        db: &Database,
        provider_id: &str,
        operation_id: &str,
        revision: u64,
    ) -> Result<(), E> {
        let _guard = db.provider_secret_guard.lock().map_err(|_| E::Busy)?;
        let vault = &db.credential_stores.local;
        let (ref_id, binding) = match vault.pending_migration()? {
            Some(pending)
                if pending.operation_id == operation_id
                    && pending.expected_revision == revision =>
            {
                if pending.binding.purpose() != SecretPurpose::CustomHeaderSecret {
                    return Err(E::Stale);
                }
                let Some((found_provider, ref_id)) = find_pending(path, &pending)? else {
                    return Err(E::Stale);
                };
                if found_provider != provider_id {
                    return Err(E::Stale);
                }
                (ref_id, pending.binding)
            }
            Some(_) => return Err(E::MigrationPending),
            None => {
                let (_, bindings) = vault.migration_inventory(revision)?;
                find_next_local(path, provider_id, &bindings)?.ok_or(E::Stale)?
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
}

fn map_save_error(e: crate::error::AppError) -> E {
    match &e {
        crate::error::AppError::Message(code) => match code.as_str() {
            "provider_secret_stale" => E::Stale,
            "provider_secret_locked" => E::Locked,
            "provider_secret_denied" => E::NativeDenied,
            "provider_secret_missing" => E::Missing,
            #[cfg(any(target_os = "macos", test))]
            "provider_wrap_key_missing" => E::WrapKeyMissing,
            _ => E::Storage,
        },
        _ => E::Storage,
    }
}

// Absent means an explicit manual clear. Reject a present null instead
// of letting serde turn it into an unrestricted clear.
fn expected_trial<'de, D: serde::Deserializer<'de>>(input: D) -> Result<Option<String>, D::Error> {
    String::deserialize(input).map(Some)
}

#[derive(Deserialize)]
#[serde(
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    tag = "kind",
    deny_unknown_fields
)]
pub(crate) enum VaultAction {
    Create {
        operation_id: String,
        revision: u64,
        passphrase: String,
        risk_acknowledged: bool,
    },
    ChangePassphrase {
        operation_id: String,
        revision: u64,
        passphrase: String,
        risk_acknowledged: bool,
    },
    Unlock {
        passphrase: String,
    },
    Lock,
    ClearSession {
        #[serde(default, deserialize_with = "expected_trial")]
        expected_operation_id: Option<String>,
    },
    SetIdle {
        seconds: u64,
    },
    PrepareReset,
    Reset {
        operation_id: String,
        revision: u64,
        confirmation_id: String,
        acknowledged: bool,
    },
    Migrate {
        operation_id: String,
        revision: u64,
        provider_id: String,
    },
    SaveOnly {
        operation_id: String,
        revision: u64,
        request: super::provider::ProviderQuickSetupRequest,
    },
    SessionOnly {
        operation_id: String,
        expected_trial_revision: String,
        base_url: String,
        api_key: String,
    },
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Connection {
    provider_id: String,
    name: String,
    storage: &'static str,
    can_migrate: bool,
}
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Reset {
    confirmation_id: String,
    expected_revision: u64,
    provider_ids: Vec<String>,
    headers: usize,
    unmatched: usize,
}
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Pending {
    provider_id: String,
    revision: u64,
    operation_id: String,
}
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct VaultOverview {
    native: NativeState,
    vault: VaultStatus,
    wrapping_revision: Option<u64>,
    has_session: bool,
    trial_revision: String,
    connections: Vec<Connection>,
    reset: Option<Reset>,
    pending_migration: Option<Pending>,
}

fn native(db: &Database) -> Result<NativeState, E> {
    SecretRouter::probe(
        db.provider_secrets.native_backend(),
        None,
        SecretPurpose::CodexApiKey,
    )
}
fn connections(db: &Database) -> Result<Vec<(Connection, ProviderCredentialRecord)>, E> {
    let mut rows = vec![];
    for (id, p) in db.get_all_providers("codex").map_err(|_| E::Storage)? {
        let Some(key) = p
            .settings_config
            .get("credentialRef")
            .and_then(|v| v.as_str())
        else {
            continue;
        };
        if !is_safe_opaque_id(&id) {
            return Err(E::Integrity);
        }
        let record = db
            .provider_credential(key, &id)
            .map_err(|_| E::Integrity)?
            .ok_or(E::Missing)?;
        let storage = match &record.storage {
            None => "native",
            Some(CredentialStorage::Local(_)) => "localVault",
            #[cfg(any(test, target_os = "macos"))]
            Some(CredentialStorage::Wrapped(_)) => "wrapped",
        };
        rows.push((
            Connection {
                provider_id: id,
                name: sanitize_display_name(&p.name),
                storage,
                can_migrate: false,
            },
            record,
        ));
    }
    Ok(rows)
}

fn local_references(rows: &[(Connection, ProviderCredentialRecord)]) -> Vec<(String, String)> {
    let mut ids: Vec<_> = rows
        .iter()
        .filter(|(c, _)| c.storage == "localVault")
        .map(|(c, r)| (c.provider_id.clone(), r.id.clone()))
        .collect();
    ids.sort();
    ids
}

fn overview(db: &Database, reset: Option<Reset>) -> Result<VaultOverview, E> {
    overview_with_headers(db, reset, &header_migration::default_ledger_path())
}

fn overview_with_headers(
    db: &Database,
    reset: Option<Reset>,
    header_path: &Path,
) -> Result<VaultOverview, E> {
    let stores = &db.credential_stores;
    let vault = stores.local.status()?;
    let native = native(db)?;
    let mut rows = connections(db)?;
    let mut pending_migration = None;
    if vault.state == VaultState::Unlocked {
        let (pending, bindings) = stores.local.migration_inventory(vault.revision)?;
        if let Some(pending) = pending {
            let provider_id = if pending.binding.purpose() == SecretPurpose::CustomHeaderSecret {
                header_migration::find_pending(header_path, &pending)?
                    .ok_or(E::MigrationPending)?
                    .0
            } else {
                rows.iter()
                    .find(|(_, r)| {
                        r.handle == pending.target && r.storage.is_none()
                            || matches!(&r.storage, Some(CredentialStorage::Local(b)) if b == &pending.binding)
                    })
                    .ok_or(E::MigrationPending)?
                    .0
                    .provider_id
                    .clone()
            };
            pending_migration = Some(Pending {
                provider_id,
                revision: pending.expected_revision,
                operation_id: pending.operation_id,
            });
        }
        let local_headers = header_migration::local_providers(header_path, &bindings)?;
        for (c, r) in &mut rows {
            let api_can_migrate = r.status == "ready"
                && matches!(&r.storage, Some(CredentialStorage::Local(binding))
                    if binding.purpose() == SecretPurpose::CodexApiKey && bindings.contains(binding));
            let header_can_migrate = local_headers.contains(&c.provider_id);
            c.can_migrate = pending_migration.is_none()
                && native == NativeState::Ready
                && (api_can_migrate || header_can_migrate);
        }
    }
    #[cfg(any(test, target_os = "macos"))]
    let wrapping_revision = stores.wrapped.revision().ok();
    #[cfg(not(any(test, target_os = "macos")))]
    let wrapping_revision = None;
    let (has_session, trial_revision) = stores.trial_status()?;
    Ok(VaultOverview {
        native,
        vault,
        wrapping_revision,
        has_session,
        trial_revision,
        connections: rows.into_iter().map(|(c, _)| c).collect(),
        reset,
        pending_migration,
    })
}

// Reserve or cancel before dispatching any blocking native work. No
// database access, credential probe or key material goes into the receipt.
fn admit(db: &Database, request: &VaultAction) -> Result<Option<TrialAdmission>, E> {
    let stores = &db.credential_stores;
    match request {
        VaultAction::SessionOnly {
            operation_id,
            expected_trial_revision,
            ..
        } => {
            return stores
                .admit_trial(operation_id, expected_trial_revision)
                .map(Some)
        }
        VaultAction::ClearSession {
            expected_operation_id: Some(id),
        } => stores.end_trial(id)?,
        VaultAction::ClearSession {
            expected_operation_id: None,
        }
        | VaultAction::Lock => stores.clear_session(),
        _ => {}
    }
    Ok(None)
}

#[cfg(test)]
fn act(db: &Database, request: VaultAction) -> Result<VaultOverview, E> {
    act_with_headers(db, request, &header_migration::default_ledger_path())
}

#[cfg(test)]
fn act_with_headers(
    db: &Database,
    request: VaultAction,
    header_path: &Path,
) -> Result<VaultOverview, E> {
    let ticket = admit(db, &request)?;
    perform_with_headers(db, request, ticket, header_path)
}

fn perform(
    db: &Database,
    request: VaultAction,
    ticket: Option<TrialAdmission>,
) -> Result<VaultOverview, E> {
    perform_with_headers(
        db,
        request,
        ticket,
        &header_migration::default_ledger_path(),
    )
}

fn perform_with_headers(
    db: &Database,
    request: VaultAction,
    ticket: Option<TrialAdmission>,
    header_path: &Path,
) -> Result<VaultOverview, E> {
    let mut trial = None;
    let stores = &db.credential_stores;
    let local = &stores.local;
    let mut reset = None;
    match request {
        VaultAction::Create {
            operation_id,
            revision,
            passphrase,
            risk_acknowledged,
        } => {
            let pass = Zeroizing::new(passphrase);
            SecretRouter::choose(native(db)?, StorageChoice::LocalVault, false)?;
            local.create(&operation_id, revision, pass, risk_acknowledged)?;
        }
        VaultAction::Unlock { passphrase } => {
            local.unlock(Zeroizing::new(passphrase))?;
        }
        VaultAction::ChangePassphrase {
            operation_id,
            revision,
            passphrase,
            risk_acknowledged,
        } => {
            local.change_passphrase(
                &operation_id,
                revision,
                Zeroizing::new(passphrase),
                risk_acknowledged,
            )?;
        }
        VaultAction::SaveOnly {
            operation_id,
            revision,
            request,
        } => {
            let id = uuid::Uuid::parse_str(&operation_id).map_err(|_| E::InvalidInput)?;
            if id.get_version() != Some(uuid::Version::Random)
                || id.get_variant() != uuid::Variant::RFC4122
                || id.to_string() != operation_id
            {
                return Err(E::InvalidInput);
            }
            let provider = request
                .into_provider(&crate::app_config::AppType::Codex)
                .map_err(|_| E::InvalidInput)?;
            let _guard =
                crate::services::change_snapshot::transaction_lock().map_err(|_| E::Busy)?;
            ProviderCredentials::save_inactive_copy(db, provider, id, revision)
                .map_err(map_save_error)?;
        }
        VaultAction::SessionOnly {
            operation_id,
            base_url,
            expected_trial_revision: _,
            api_key,
        } => {
            let key = Zeroizing::new(api_key);
            crate::services::provider_api::ensure_generic_api_allowed(&base_url, &key)
                .map_err(|_| E::InvalidInput)?;
            stores.start_session(ticket.ok_or(E::Stale)?, &base_url, key, || {
                let rows = connections(db)?;
                SecretRouter::choose(
                    native(db)?,
                    StorageChoice::SessionOnly,
                    rows.iter()
                        .any(|(c, _)| c.provider_id == "fyagent-v2-quick-setup-codex"),
                )?;
                Ok(())
            })?;
            trial = Some(operation_id);
        }
        VaultAction::Lock => stores.lock_vaults(),
        VaultAction::ClearSession { .. } => {}
        VaultAction::SetIdle { seconds } => {
            if !(local_vault::MIN_IDLE_SECONDS..=local_vault::MAX_IDLE_SECONDS).contains(&seconds) {
                return Err(E::InvalidInput);
            }
            local.set_idle_seconds(seconds)?;
            local.user_activity();
        }
        VaultAction::Migrate {
            operation_id,
            revision,
            provider_id,
        } => {
            if !is_safe_opaque_id(&provider_id) {
                return Err(E::InvalidInput);
            }
            let pending = local.pending_migration()?;
            let is_header = match &pending {
                Some(p) => p.binding.purpose() == SecretPurpose::CustomHeaderSecret,
                None => !db
                    .get_provider_by_id(&provider_id, "codex")
                    .ok()
                    .flatten()
                    .and_then(|p| {
                        p.settings_config
                            .get("credentialRef")
                            .and_then(|v| v.as_str())
                            .map(|k| db.provider_credential(k, &provider_id))
                    })
                    .transpose()
                    .ok()
                    .flatten()
                    .flatten()
                    .is_some_and(|r| matches!(r.storage, Some(CredentialStorage::Local(_)))),
            };
            if is_header {
                header_migration::migrate_to_native(
                    header_path,
                    db,
                    &provider_id,
                    &operation_id,
                    revision,
                )?;
            } else {
                ProviderCredentials::migrate_to_native(db, &provider_id, &operation_id, revision)?;
            }
        }
        VaultAction::PrepareReset => {
            let _guard = db.provider_secret_guard.lock().map_err(|_| E::Busy)?;
            let rows = connections(db)?;
            let preview = local.prepare_reset()?;
            let mut provider_ids = vec![];
            let mut headers = 0;
            let mut unmatched = 0;
            for binding in preview.bindings {
                if binding.purpose() == SecretPurpose::CustomHeaderSecret {
                    headers += 1;
                    continue;
                }
                if let Some((c, _)) = rows.iter().find(
                    |(_, r)| matches!(&r.storage,Some(CredentialStorage::Local(b)) if b==&binding),
                ) {
                    provider_ids.push(c.provider_id.clone());
                } else {
                    unmatched += 1
                }
            }
            *stores.reset_scope.lock().map_err(|_| E::Busy)? = Some(local_references(&rows));
            reset = Some(Reset {
                confirmation_id: preview.confirmation_id,
                expected_revision: preview.expected_revision,
                provider_ids,
                headers,
                unmatched,
            });
        }
        VaultAction::Reset {
            operation_id,
            revision,
            confirmation_id,
            acknowledged,
        } => {
            let _guard = db.provider_secret_guard.lock().map_err(|_| E::Busy)?;
            let rows = connections(db)?;
            if stores.reset_scope.lock().map_err(|_| E::Busy)?.take()
                != Some(local_references(&rows))
            {
                return Err(E::Stale);
            }
            local.reset(&operation_id, revision, &confirmation_id, acknowledged)?;
            stores.clear_session();
        }
    }
    let snapshot = overview_with_headers(db, reset, header_path);
    if let Some(owner) = trial {
        if snapshot.is_err() {
            stores.end_trial(&owner)?;
        } else if !stores.owns_trial(&owner) {
            return Err(E::Stale);
        }
    }
    snapshot
}

fn dispatch(
    db: Arc<Database>,
    action: Option<VaultAction>,
) -> impl std::future::Future<Output = Result<VaultOverview, E>> {
    let prepared = action
        .map(|request| admit(&db, &request).map(|ticket| (request, ticket)))
        .transpose();
    async move {
        let action = prepared?;
        tauri::async_runtime::spawn_blocking(move || match action {
            None => overview(&db, None),
            Some((request, ticket)) => perform(&db, request, ticket),
        })
        .await
        .map_err(|_| E::Storage)?
    }
}
#[tauri::command]
pub(crate) async fn get_credential_vault_status(
    state: State<'_, AppState>,
) -> Result<VaultOverview, E> {
    dispatch(state.db.clone(), None).await
}
#[tauri::command]
pub(crate) async fn manage_credential_vault(
    state: State<'_, AppState>,
    request: VaultAction,
) -> Result<VaultOverview, E> {
    dispatch(state.db.clone(), Some(request)).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::services::secret::{MemoryFailureMode, MemorySecretBackend, SecretService};
    #[test]
    fn local_only_save_is_a_verified_inactive_copy_and_replay_does_not_rewrite() {
        let mut db = Database::memory().unwrap();
        let backend = MemorySecretBackend::new();
        db.provider_secrets = SecretService::new(Box::new(backend.clone()));
        backend.set_mode(MemoryFailureMode::Unavailable);
        let vault = &db.credential_stores.local;
        let pass = || Zeroizing::new("temporary test phrase 456".to_string());
        vault
            .create(&uuid::Uuid::new_v4().to_string(), 0, pass(), true)
            .unwrap();
        let rev = vault.unlock(pass()).unwrap().revision;
        let op = uuid::Uuid::new_v4().to_string();
        let request = |model: &str| {
            serde_json::from_value::<VaultAction>(serde_json::json!({
                "kind":"saveOnly","operationId":op,"revision":rev,
                "request":{"name":"Local copy","baseUrl":"https://example.invalid/v1",
                   "apiKey":"vault-only-secret-synthetic","modelId":model}
            }))
            .expect("inactive save action")
        };
        let before = db.get_current_provider("codex").unwrap();
        let status = act(&db, request("model-a")).unwrap();
        let id = format!("local-{op}");
        assert!(status
            .connections
            .iter()
            .any(|c| c.provider_id == id && c.storage == "localVault"));
        assert!(!serde_json::to_string(&status)
            .unwrap()
            .contains("vault-only-secret-synthetic"));
        let stored = db.get_provider_by_id(&id, "codex").unwrap().unwrap();
        assert!(!serde_json::to_string(&stored)
            .unwrap()
            .contains("vault-only-secret-synthetic"));
        assert_eq!(db.get_current_provider("codex").unwrap(), before);
        let after = vault.status().unwrap().revision;
        assert!(act(&db, request("model-a")).is_ok());
        assert!(act(&db, request("changed")).is_err());
        assert_eq!(after, vault.status().unwrap().revision);
        assert!(db
            .get_provider_by_id("fyagent-v2-quick-setup-codex", "codex")
            .unwrap()
            .is_none());
    }

    #[test]
    fn unavailable_only_session_is_exactly_scoped_and_forgets_on_lock() {
        let mut db = Database::memory().unwrap();
        let native = MemorySecretBackend::new();
        db.provider_secrets = SecretService::new(Box::new(native.clone()));
        let url = "https://example.invalid/v1";
        let action = || VaultAction::SessionOnly {
            expected_trial_revision: db.credential_stores.trial_status().unwrap().1,
            operation_id: uuid::Uuid::new_v4().to_string(),
            base_url: url.into(),
            api_key: "fixture-volatile".into(),
        };
        let writes = db
            .conn
            .lock()
            .unwrap()
            .query_row("SELECT total_changes()", [], |r| r.get::<_, i64>(0))
            .unwrap();
        assert!(act(&db, action()).is_err());
        native.set_mode(MemoryFailureMode::Unavailable);
        assert!(act(&db, action()).unwrap().has_session);
        assert!(db
            .credential_stores
            .session_key("https://example.invalid/other")
            .is_err());
        assert!(db
            .credential_stores
            .session_key("https://elsewhere.invalid/v1")
            .is_err());
        assert!(db.credential_stores.session_key(url).unwrap().as_str() == "fixture-volatile");
        let serialized = serde_json::to_string(&overview(&db, None).unwrap()).unwrap();
        assert!(!serialized.contains("fixture-volatile"));
        assert!(!act(&db, VaultAction::Lock).unwrap().has_session);
        assert!(db.credential_stores.session_key(url).is_err());
        assert_eq!(
            db.conn
                .lock()
                .unwrap()
                .query_row("SELECT total_changes()", [], |r| r.get::<_, i64>(0))
                .unwrap(),
            writes
        );
    }

    #[test]
    fn session506_lost_response_cleanup_must_not_remove_a_newer_trial() {
        let mut db = Database::memory().unwrap();
        let native = MemorySecretBackend::new();
        native.set_mode(MemoryFailureMode::Unavailable);
        db.provider_secrets = SecretService::new(Box::new(native));
        let url = "https://example.invalid/v1";
        let first = uuid::Uuid::new_v4().to_string();
        let second = uuid::Uuid::new_v4().to_string();
        let start = |id: &str| {
            serde_json::from_value::<VaultAction>(serde_json::json!({
                "kind":"sessionOnly","expectedTrialRevision":db.credential_stores.trial_status().unwrap().1,"operationId":id,"baseUrl":url,"apiKey":"fixture-only"
            }))
            .unwrap()
        };
        let clear = |id: &str| {
            serde_json::from_value::<VaultAction>(serde_json::json!({
                "kind":"clearSession","expectedOperationId":id
            }))
            .unwrap()
        };
        // Ignore the first reply as if the page lost contact after admission.
        act(&db, start(&first)).unwrap();
        assert!(!act(&db, clear(&first)).unwrap().has_session);
        act(&db, start(&second)).unwrap();
        let result = act(&db, clear(&first)).unwrap();
        assert!(result.has_session);
        assert!(db.credential_stores.session_key(url).is_ok());
        let public = serde_json::to_string(&result).unwrap();
        assert!(!public.contains(&second));
        assert!(!public.contains("fixture-only"));
        assert!(!act(&db, clear(&second)).unwrap().has_session);
        assert!(!act(&db, clear(&second)).unwrap().has_session);
    }

    #[test]
    fn session506_malformed_owner_never_becomes_an_unconditional_clear() {
        let mut db = Database::memory().unwrap();
        let native = MemorySecretBackend::new();
        native.set_mode(MemoryFailureMode::Unavailable);
        db.provider_secrets = SecretService::new(Box::new(native));
        let start = serde_json::from_value(serde_json::json!({
            "kind":"sessionOnly","expectedTrialRevision":db.credential_stores.trial_status().unwrap().1,"operationId":uuid::Uuid::new_v4().to_string(),
            "baseUrl":"https://example.invalid/v1","apiKey":"fixture-only"
        }))
        .unwrap();
        act(&db, start).unwrap();
        for bad in [
            serde_json::Value::Null,
            serde_json::json!(""),
            serde_json::json!("not-an-id"),
        ] {
            let invalid = serde_json::from_value(serde_json::json!({
                "kind":"clearSession", "expectedOperationId":bad
            }));
            if let Ok(action) = invalid {
                assert!(act(&db, action).is_err());
            }
            assert!(db.credential_stores.has_session());
        }
        let manual = serde_json::from_str(r#"{"kind":"clearSession"}"#).unwrap();
        assert!(!act(&db, manual).unwrap().has_session);
    }

    #[test]
    fn session506_cancel_lock_and_replacement_invalidate_a_pending_probe() {
        let db = Database::memory().unwrap();
        let stores = &db.credential_stores;
        let url = "https://example.invalid/v1";
        let key = || Zeroizing::new("fixture-only".to_string());
        let start = |id: &str| {
            stores.start_session(
                stores.admit_trial(id, &stores.trial_status()?.1)?,
                url,
                key(),
                || Ok(()),
            )
        };
        let first = uuid::Uuid::new_v4().to_string();
        let second = uuid::Uuid::new_v4().to_string();
        start(&first).unwrap();
        // Cancel a still-probing replacement. The prior trial remains active.
        let pending = stores.start_session(
            stores
                .admit_trial(&second, &stores.trial_status().unwrap().1)
                .unwrap(),
            url,
            key(),
            || stores.end_trial(&second),
        );
        assert!(matches!(pending, Err(E::Stale)));
        stores.end_trial(&first).unwrap();
        assert!(!stores.has_session());
        let pending = stores.start_session(
            stores
                .admit_trial(
                    &uuid::Uuid::new_v4().to_string(),
                    &stores.trial_status().unwrap().1,
                )
                .unwrap(),
            url,
            key(),
            || {
                stores.lock_all();
                Ok(())
            },
        );
        assert!(matches!(pending, Err(E::Stale)));
        assert!(!stores.has_session());
        let first = uuid::Uuid::new_v4().to_string();
        let second = uuid::Uuid::new_v4().to_string();
        let pending = stores.start_session(
            stores
                .admit_trial(&first, &stores.trial_status().unwrap().1)
                .unwrap(),
            url,
            key(),
            || start(&second),
        );
        assert!(matches!(pending, Err(E::Stale)));
        stores.end_trial(&first).unwrap();
        assert!(stores.has_session());
        stores.end_trial(&second).unwrap();
        assert!(!stores.has_session());
    }

    #[test]
    fn session506_queued_trial_cannot_outlive_a_clear_or_lock() {
        let mut db = Database::memory().unwrap();
        let native = MemorySecretBackend::new();
        native.set_mode(MemoryFailureMode::Unavailable);
        db.provider_secrets = SecretService::new(Box::new(native));
        let db = Arc::new(db);
        for lock in [false, true] {
            let id = uuid::Uuid::new_v4().to_string();
            let action = || VaultAction::SessionOnly {
                expected_trial_revision: db.credential_stores.trial_status().unwrap().1,
                operation_id: id.clone(),
                base_url: "https://example.invalid/v1".into(),
                api_key: "fixture-only".into(),
            };
            let queued = dispatch(db.clone(), Some(action()));
            if lock {
                db.credential_stores.lock_all();
            } else {
                db.credential_stores.end_trial(&id).unwrap();
            }
            assert!(matches!(
                tauri::async_runtime::block_on(queued),
                Err(E::Stale)
            ));
            assert!(!db.credential_stores.has_session());
            assert!(matches!(act(&db, action()), Err(E::Stale)));
        }
    }

    #[test]
    fn session506_retired_operation_cannot_claim_a_new_admission() {
        let db = Database::memory().unwrap();
        let stores = &db.credential_stores;
        let id = uuid::Uuid::new_v4().to_string();
        stores.end_trial(&id).unwrap();
        assert!(matches!(
            stores.admit_trial(&id, &stores.trial_status().unwrap().1),
            Err(E::Stale)
        ));
        assert!(!stores.has_session());
    }

    #[test]
    fn session506_lock_between_click_and_first_command_poll_rejects_old_request() {
        let mut db = Database::memory().unwrap();
        let native = MemorySecretBackend::new();
        native.set_mode(MemoryFailureMode::Unavailable);
        db.provider_secrets = SecretService::new(Box::new(native));
        let read = || serde_json::to_value(overview(&db, None).unwrap()).unwrap();
        let capture = |status: &serde_json::Value| {
            let payload = serde_json::json!({
                "expectedTrialRevision": status["trialRevision"],
                "kind":"sessionOnly","operationId":uuid::Uuid::new_v4().to_string(),
                "baseUrl":"https://example.invalid/v1","apiKey":"fixture-only"
            });
            serde_json::from_value(payload).unwrap()
        };
        for lock in [false, true] {
            let before = read();
            let queued = capture(&before);
            // No handler, including admit(), has executed yet.
            if lock {
                db.credential_stores.lock_all();
            } else {
                db.credential_stores.clear_session();
            }
            assert!(matches!(act(&db, queued), Err(E::Stale)));
            assert!(!db.credential_stores.has_session());
            let current = read();
            assert_ne!(before["trialRevision"], current["trialRevision"]);
            assert!(act(&db, capture(&current)).unwrap().has_session);
            assert_eq!(current["trialRevision"], read()["trialRevision"]);
        }
    }

    #[test]
    fn manager_rejects_untyped_or_ambiguous_destinations() {
        for bad in [
            r#"{"kind":"sessionOnly","apiKey":"fixture","baseUrl":"https://example.invalid","requiresDisk":true}"#,
            r#"{"kind":"unlock","passphrase":"fixture","binding":"not-a-handle"}"#,
            r#"{"kind":"reset","revision":4}"#,
        ] {
            assert!(serde_json::from_str::<VaultAction>(bad).is_err())
        }
    }

    #[test]
    fn wrap_key_missing_maps_to_explicit_error_code() {
        assert_eq!(
            map_save_error(crate::error::AppError::Message(
                "provider_wrap_key_missing".into()
            )),
            E::WrapKeyMissing
        );
        assert_eq!(
            map_save_error(crate::error::AppError::Message(
                "provider_secret_stale".into()
            )),
            E::Stale
        );
        assert_eq!(
            map_save_error(crate::error::AppError::Message(
                "unexpected_internal_error".into()
            )),
            E::Storage
        );
    }

    #[test]
    fn set_idle_persists_across_reopen_and_rejects_out_of_bounds() {
        let dir = tempfile::tempdir().unwrap();
        let vault_dir = dir.path().join("vault");
        let header_path = dir.path().join("missing-headers.sqlite3");
        let mut db = Database::memory().unwrap();
        let native = MemorySecretBackend::new();
        native.set_mode(MemoryFailureMode::Unavailable);
        db.provider_secrets = SecretService::new(Box::new(native));
        db.credential_stores.local = Arc::new(local_vault::LocalEncryptedVaultBackend::new(
            vault_dir.clone(),
        ));
        let pass = || "isolated idle test phrase".to_string();
        act_with_headers(
            &db,
            VaultAction::Create {
                operation_id: uuid::Uuid::new_v4().to_string(),
                revision: 0,
                passphrase: pass(),
                risk_acknowledged: true,
            },
            &header_path,
        )
        .unwrap();
        act_with_headers(
            &db,
            VaultAction::Unlock { passphrase: pass() },
            &header_path,
        )
        .unwrap();
        for bad in [0, 59, 3601] {
            assert_eq!(
                act_with_headers(&db, VaultAction::SetIdle { seconds: bad }, &header_path).err(),
                Some(E::InvalidInput)
            );
        }
        let updated =
            act_with_headers(&db, VaultAction::SetIdle { seconds: 300 }, &header_path).unwrap();
        assert_eq!(updated.vault.idle_seconds, 300);
        drop(db);

        let mut reopened = Database::memory().unwrap();
        reopened.credential_stores.local =
            Arc::new(local_vault::LocalEncryptedVaultBackend::new(vault_dir));
        let status = overview_with_headers(&reopened, None, &header_path).unwrap();
        assert_eq!(status.vault.idle_seconds, 300);
    }

    #[test]
    fn custom_header_secret_migrates_vault_to_native_and_preserves_old_entry_on_failure() {
        use crate::database::dao::provider_headers::{Admission, Ledger, Row};
        use crate::services::secret::SecretMaterial;
        let dir = tempfile::tempdir().unwrap();
        let headers_dir = dir
            .path()
            .canonicalize()
            .unwrap()
            .join("credentials-headers");
        let _header_lease = private_lease(&headers_dir).unwrap();
        let header_path = headers_dir.join("headers.sqlite3");
        crate::config::create_private_file(&header_path, &[]).unwrap();
        let mut ledger = Ledger::open(&header_path, true).unwrap();
        drop(_header_lease);

        let mut db = Database::memory().unwrap();
        let native = MemorySecretBackend::new();
        db.provider_secrets = SecretService::new(Box::new(native.clone()));
        db.credential_stores.local = Arc::new(local_vault::LocalEncryptedVaultBackend::new(
            dir.path().join("vault"),
        ));

        // Save a Codex provider whose API key is in native store, plus a
        // CustomHeaderSecret bound to LocalVault.
        let provider_id = "provider-hdr-1".to_string();
        let request: super::super::provider::ProviderQuickSetupRequest =
            serde_json::from_value(serde_json::json!({
                "name": "Header Migrate Provider",
                "baseUrl": "https://example.invalid/v1",
                "apiKey": "native-api-key-fixture",
                "modelId": "model-a"
            }))
            .unwrap();
        let mut provider = request
            .into_provider(&crate::app_config::AppType::Codex)
            .unwrap();
        provider.id = provider_id.clone();
        db.save_provider("codex", &provider).unwrap();

        // Create and unlock vault, then store a CustomHeaderSecret entry.
        let vault = &db.credential_stores.local;
        let pass = || Zeroizing::new("header migration test phrase".to_string());
        vault
            .create(&uuid::Uuid::new_v4().to_string(), 0, pass(), true)
            .unwrap();
        let rev = vault.unlock(pass()).unwrap().revision;
        let header_payload = b"fyh1:deadbeef:synthetic-header-secret";
        let header_material = SecretMaterial::from_native_input(
            header_payload.to_vec(),
            SecretPurpose::CustomHeaderSecret,
        )
        .unwrap();
        let header_ref = "hc_vault_migrate_1";
        let header_binding = vault
            .create_with_admission(
                &uuid::Uuid::new_v4().to_string(),
                rev,
                header_material,
                |b| {
                    let admission = Admission {
                        operation: "hdr-op-1",
                        stamp: "s1",
                        preview: "hdr-prev-1",
                        provider: &provider_id,
                        owner: "owner-1",
                        origin: "https://example.invalid",
                        expected: 0,
                    };
                    ledger.admit(&admission).map_err(|_| E::Storage)?;
                    let encoded =
                        serde_json::to_string(&header_migration::HeaderBinding::LocalVault {
                            binding: b.clone(),
                        })
                        .map_err(|_| E::Storage)?;
                    ledger
                        .reserve(&admission, "row-1", "x-custom-auth", header_ref, &encoded)
                        .map_err(|_| E::Storage)?;
                    ledger
                        .publishing(
                            &admission,
                            &[Row {
                                id: "row-1".into(),
                                name: "X-Custom-Auth".into(),
                                source: "credential".into(),
                                argument: header_ref.into(),
                                sensitive: true,
                            }],
                        )
                        .map_err(|_| E::Storage)?;
                    ledger
                        .verified(&admission, "proof")
                        .map_err(|_| E::Storage)?;
                    ledger
                        .finish(&admission, "def", "proof")
                        .map_err(|_| E::Storage)?;
                    Ok(())
                },
            )
            .unwrap();
        drop(ledger);

        let before = overview_with_headers(&db, None, &header_path).unwrap();
        assert_eq!(before.vault.entries, 1);
        assert!(before
            .connections
            .iter()
            .any(|c| c.provider_id == provider_id && c.can_migrate));

        // Failure before native copy must preserve the old LocalVault entry and binding.
        let migrate_op = uuid::Uuid::new_v4().to_string();
        let migrate_rev = before.vault.revision;
        native.set_mode(MemoryFailureMode::Denied);
        assert_eq!(
            act_with_headers(
                &db,
                VaultAction::Migrate {
                    operation_id: migrate_op.clone(),
                    revision: migrate_rev,
                    provider_id: provider_id.clone(),
                },
                &header_path,
            )
            .err(),
            Some(E::NativeDenied)
        );
        // Old entry is still readable from LocalVault and pendingMigration is reported.
        assert_eq!(
            vault.with_material(
                &header_binding,
                SecretPurpose::CustomHeaderSecret,
                crate::services::secret::MaterialMatches::new(header_payload),
            ),
            Ok(true)
        );
        let mid = overview_with_headers(&db, None, &header_path).unwrap();
        let pending = mid.pending_migration.expect("pending header migration");
        assert_eq!(pending.provider_id, provider_id);
        assert_eq!(pending.operation_id, migrate_op);
        assert_eq!(pending.revision, migrate_rev);

        // Resume with native healthy completes copy -> verify -> switch -> delete.
        native.set_mode(MemoryFailureMode::Healthy);
        let after = act_with_headers(
            &db,
            VaultAction::Migrate {
                operation_id: migrate_op,
                revision: migrate_rev,
                provider_id: provider_id.clone(),
            },
            &header_path,
        )
        .unwrap();
        assert!(after.pending_migration.is_none());
        assert_eq!(after.vault.entries, 0);
        assert!(!after
            .connections
            .iter()
            .any(|c| c.provider_id == provider_id && c.can_migrate));
        // Old LocalVault entry was deleted.
        assert_eq!(
            vault.with_material(
                &header_binding,
                SecretPurpose::CustomHeaderSecret,
                crate::services::secret::MaterialMatches::new(header_payload),
            ),
            Err(E::Missing)
        );
        // Ledger binding now points to Native with the exact migrated payload.
        let ledger = Ledger::open(&header_path, false).unwrap();
        let set = ledger.get(&provider_id).unwrap().unwrap();
        let raw_binding = ledger
            .binding(&provider_id, &set, "row-1", "x-custom-auth", header_ref)
            .unwrap()
            .unwrap();
        let header_migration::HeaderBinding::Native { handle } =
            serde_json::from_str(&raw_binding).unwrap()
        else {
            panic!("expected header binding switched to native");
        };
        assert_eq!(
            db.provider_secrets.with_material(
                &handle,
                SecretPurpose::CustomHeaderSecret,
                crate::services::secret::MaterialMatches::new(header_payload),
            ),
            Ok(true)
        );
    }
}

#[cfg(test)]
mod recovery_tests;
