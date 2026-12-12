//! A backup is never an authority for this installation's logins. Preserve
//! the live records while the connection lock excludes DAO mutations. The
//! OS-backed anchor can still advance outside SQLite, so read it on both
//! sides of staging and recheck each exact grant before publication.
use super::*;
use crate::services::auth_fence::{self, State};
use crate::services::managed_auth::{CredentialRecord, CredentialStatus, ManagedAuthSecretBundle};
use crate::services::secret::{DecodeSecret, SecretBackend, SecretPurpose, SecretService};

pub(super) const LOCAL: &[&str] = &[
    "managed_auth_identities",
    "managed_auth_credentials",
    "managed_auth_defaults",
    "managed_auth_connections",
    "managed_auth_migrations",
];

fn admitted<B: SecretBackend>(store: &SecretService<B>, c: &CredentialRecord) -> bool {
    if !matches!(
        auth_fence::read_state(store, c),
        Ok(State::Active | State::Cooling { .. })
    ) {
        return false;
    }
    store
        .with_material(
            &c.secret_handle,
            SecretPurpose::ManagedOAuthCredential,
            DecodeSecret::new(|bytes: &[u8]| {
                ManagedAuthSecretBundle::decode(bytes).is_ok_and(|grant| {
                    grant.credential_id() == c.credential_id
                        && grant.generation() == c.generation
                        && grant.provider() == c.provider
                })
            }),
        )
        .unwrap_or(false)
}

pub(super) fn retain_local(live: &Connection, candidate: &Connection) -> Result<bool, AppError> {
    #[cfg(not(test))]
    let backend = crate::services::secret::NativeSecretBackend::new();
    #[cfg(test)]
    let backend = crate::services::secret::MemorySecretBackend::new();
    retain_with(live, candidate, &SecretService::new(backend))
}

fn retain_with<B: SecretBackend>(
    live: &Connection,
    candidate: &Connection,
    store: &SecretService<B>,
) -> Result<bool, AppError> {
    for table in LOCAL {
        if !Database::table_exists(live, table)? || !Database::table_exists(candidate, table)? {
            return Err(AppError::Database("local_login_store_missing".into()));
        }
    }
    let ready: i64 = live.query_row(
        "SELECT COUNT(*) FROM managed_auth_credentials WHERE status='ready'",
        [],
        |r| r.get(0),
    )?;
    let stamp = if ready > 0 {
        auth_fence::current_in(store).ok()
    } else {
        None
    };
    Database::restore_tables(live, candidate, LOCAL)?;
    if ready == 0 {
        return Ok(false);
    }

    let mut unverified = Vec::new();
    // Parse only local rows. A foreign candidate must never choose which
    // credential handles the OS is asked to look up.
    let complete = match Database::managed_auth_overview_on_conn(live) {
        Ok(rows) => {
            let mut count = 0;
            for row in rows {
                let c = row.credential;
                if c.status != CredentialStatus::Ready {
                    continue;
                }
                count += 1;
                if stamp.is_none() || !admitted(store, &c) {
                    unverified.push(c.credential_id);
                }
            }
            count == ready
        }
        Err(_) => false,
    };
    let fresh = complete && stamp.is_some() && auth_fence::current_in(store).ok() == stamp;
    if fresh && unverified.is_empty() {
        return Ok(false);
    }
    let tx = candidate.unchecked_transaction()?;
    if fresh {
        for id in unverified {
            tx.execute("UPDATE managed_auth_credentials SET status='requires_reauth' WHERE credential_id=?1 AND status='ready'", [id])?;
        }
    } else {
        tx.execute(
            "UPDATE managed_auth_credentials SET status='requires_reauth' WHERE status='ready'",
            [],
        )?;
    }
    tx.execute_batch(
        "DELETE FROM managed_auth_defaults WHERE credential_id IN
             (SELECT credential_id FROM managed_auth_credentials WHERE status!='ready');
         UPDATE managed_auth_connections SET status='requires_reauth', request_mode='unknown',
             observed_revision=NULL, pending_restart=0 WHERE credential_id IN
             (SELECT credential_id FROM managed_auth_credentials WHERE status!='ready');",
    )?;
    tx.commit()?;
    Ok(true)
}
