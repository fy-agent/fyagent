//! Recovery checks local credentials outside SQLite. Hold the same exclusive
//! OS publication lease as login, rotation and deletion through the DB swap.
//! Compare the exact live row again under the DB lock before publication.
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

type Verified = std::collections::HashSet<[u8; 32]>;

pub(super) struct Proof {
    _lease: Option<std::fs::File>,
    verified: Verified,
}

pub(super) fn prepare(db: &Database) -> Result<Proof, AppError> {
    #[cfg(not(test))]
    let (lease, backend) = {
        let lock = auth_fence::open_authority_lock(&crate::config::get_app_config_dir())
            .map_err(|_| AppError::Database("login_recovery_lock_failed".into()))?;
        // Never wait behind a login that may itself be waiting on a backup.
        lock.try_lock()
            .map_err(|_| AppError::Database("login_recovery_busy".into()))?;
        (
            Some(lock),
            crate::services::secret::NativeSecretBackend::new(),
        )
    };
    #[cfg(test)]
    let (lease, backend) = (None, crate::services::secret::MemorySecretBackend::new());
    let store = SecretService::new(backend);
    let verified = verify(db, &store, || auth_fence::current_in(&store).ok())?;
    Ok(Proof {
        _lease: lease,
        verified,
    })
}

fn verify<B: SecretBackend>(
    db: &Database,
    store: &SecretService<B>,
    start: impl FnOnce() -> Option<auth_fence::SecurityStamp>,
) -> Result<Verified, AppError> {
    let rows = {
        let live = crate::database::lock_conn!(db.conn);
        Database::managed_auth_overview_on_conn(&live).unwrap_or_default()
    };
    let mut verified = Verified::new();
    let mut ready = rows
        .iter()
        .map(|r| &r.credential)
        .filter(|c| c.status == CredentialStatus::Ready)
        .peekable();
    if ready.peek().is_none() {
        return Ok(verified);
    }
    let Some(stamp) = start() else {
        return Ok(verified);
    };
    for c in ready {
        if admitted(store, c) {
            verified.insert(auth_fence::binding(c));
        }
    }
    if auth_fence::current_in(store).ok() != Some(stamp) {
        verified.clear();
    }
    Ok(verified)
}

pub(super) fn retain_local(
    live: &Connection,
    candidate: &Connection,
    proof: &Proof,
) -> Result<bool, AppError> {
    for table in LOCAL {
        if !Database::table_exists(live, table)? || !Database::table_exists(candidate, table)? {
            return Err(AppError::Database("local_login_store_missing".into()));
        }
    }
    Database::restore_tables(live, candidate, LOCAL)?;
    let ready: i64 = live.query_row(
        "SELECT COUNT(*) FROM managed_auth_credentials WHERE status='ready'",
        [],
        |r| r.get(0),
    )?;
    if ready == 0 {
        return Ok(false);
    }
    let mut unverified = Vec::new();
    let mut count = 0;
    for row in Database::managed_auth_overview_on_conn(live).unwrap_or_default() {
        let c = row.credential;
        if c.status == CredentialStatus::Ready {
            count += 1;
            if !proof.verified.contains(&auth_fence::binding(&c)) {
                unverified.push(c.credential_id);
            }
        }
    }
    let complete = count == ready;
    if complete && unverified.is_empty() {
        return Ok(false);
    }
    let tx = candidate.unchecked_transaction()?;
    if complete {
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::database::dao::managed_auth::tests::new_credential;
    use crate::services::managed_auth::ManagedAuthSecretBundleParts;
    use crate::services::secret::{MemoryFailureMode, MemorySecretBackend};

    #[test]
    fn only_unchanged_local_evidence_preserves_usable_default() {
        let db = Database::memory().unwrap();
        let destination = Database::memory().unwrap();
        let input = new_credential(&db);
        let c = db.managed_auth_begin_provisioning(&input).unwrap();
        assert!(db
            .managed_auth_mark_ready(
                &c.credential_id,
                c.generation,
                c.secret_handle.version(),
                CredentialStatus::Ready,
                c.created_at + 1
            )
            .unwrap());
        assert!(db
            .managed_auth_set_default(
                c.provider,
                c.purpose,
                c.consumer,
                &c.credential_id,
                c.created_at + 2
            )
            .unwrap());
        let backend = MemorySecretBackend::new();
        let store = SecretService::new(backend.clone());
        let grant = ManagedAuthSecretBundle::new(ManagedAuthSecretBundleParts {
            credential_id: c.credential_id.clone(),
            generation: c.generation,
            provider: c.provider,
            access_token: Some("fixture".into()),
            refresh_token: None,
            id_token: None,
            token_type: None,
            granted_scopes: vec![],
            issued_at: None,
            expires_at: None,
        })
        .unwrap();
        store
            .create_reserved(
                &c.secret_handle,
                grant.encode().unwrap(),
                SecretPurpose::ManagedOAuthCredential,
            )
            .unwrap();
        auth_fence::advance(&store, &c, None, State::Active, false).unwrap();
        let check = |stamp: Option<auth_fence::SecurityStamp>| {
            let verified = verify(&db, &store, || {
                assert!(
                    db.conn.try_lock().is_ok(),
                    "OS access must run outside SQLite"
                );
                stamp.or_else(|| auth_fence::current_in(&store).ok())
            })
            .unwrap();
            let proof = Proof {
                _lease: None,
                verified,
            };
            let live = db.conn.lock().unwrap();
            let target = destination.conn.lock().unwrap();
            retain_local(&live, &target, &proof).unwrap()
        };

        let counts = || {
            destination.conn.lock().unwrap().query_row("SELECT (SELECT COUNT(*) FROM managed_auth_credentials WHERE status='ready'),(SELECT COUNT(*) FROM managed_auth_defaults)",[],|r|Ok((r.get::<_,i64>(0)?,r.get::<_,i64>(1)?))).unwrap()
        };
        assert!(!check(None));
        assert_eq!(counts(), (1, 1));
        let stamp = auth_fence::current_in(&store).unwrap();
        auth_fence::advance(&store, &c, Some((&c, State::Active)), State::Active, false).unwrap();
        assert!(check(Some(stamp)));
        assert_eq!(counts(), (0, 0));
        assert!(!check(None));
        assert_eq!(counts(), (1, 1));
        backend.set_mode(MemoryFailureMode::Locked);
        assert!(check(None));
        assert_eq!(counts(), (0, 0));
        backend.set_mode(MemoryFailureMode::Healthy);
        auth_fence::advance(&store, &c, Some((&c, State::Active)), State::Deleted, false).unwrap();
        assert!(check(None));
        assert_eq!(counts(), (0, 0));
    }
}
