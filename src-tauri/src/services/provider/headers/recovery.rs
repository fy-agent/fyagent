//! A process crash can leave device-local credentials registered before the
//! provider transaction runs. Only an explicit startup/recovery call writes
//! here. Preview, fetch, probe and forwarding never mutate this journal.
use super::{material::Credentials, store::Store, *};
use crate::{
    config,
    database::dao::provider_headers::{Admission, Ledger, Row},
    store::AppState,
};

/// Only the destination, provider identity and validated *public* projection
/// participate. No raw live config, secrets or their digests go in this file.
pub(super) fn proof(definition: &str, rows: &[Row]) -> Result<String, HeaderError> {
    let path = crate::codex_config::get_codex_config_path();
    let mut parts = vec![definition, path.to_str().ok_or(HeaderCode::Storage)?];
    for row in rows {
        store::source(row)?;
        parts.extend([
            row.id.as_str(),
            row.name.as_str(),
            row.source.as_str(),
            row.argument.as_str(),
            if row.sensitive { "sensitive" } else { "public" },
        ]);
    }
    Ok(store::fingerprint(&parts))
}

fn verify_live(
    ledger: &Ledger,
    credentials: &Credentials<'_>,
    a: &Admission<'_>,
    rows: &[Row],
    live: &str,
) -> Result<(), HeaderError> {
    let prior = ledger.get(a.provider)?;
    if prior.as_ref().map_or(0, |set| set.version) != a.expected
        || prior.as_ref().is_some_and(|set| set.owner != a.owner)
    {
        return Err(HeaderCode::Stale.into());
    }
    let draft = HeaderDraft {
        target: "codex".into(),
        provider_id: a.provider.to_owned(),
        expected_version: a.expected,
        credential_store: HeaderStoreKind::Native,
        authorized_for_origin: vec![],
        rules: rows
            .iter()
            .map(|row| {
                Ok(HeaderRuleInput {
                    id: row.id.clone(),
                    name: row.name.clone(),
                    user_marked_sensitive: row.sensitive,
                    source: store::source(row)?,
                })
            })
            .collect::<Result<_, HeaderError>>()?,
    };
    let resolved = draft.resolve(a.origin, None, true, |id, name, reference| {
        credentials.resolve_staged(ledger, a, id, name, reference)
    })?;
    codex::verify(
        live,
        &resolved,
        prior
            .iter()
            .flat_map(|s| s.rows.iter().map(|row| row.name.as_str())),
    )
}

pub(crate) fn reconcile(
    state: &AppState,
    context: &HeaderContext,
    provider_id: &str,
) -> Result<(), HeaderError> {
    let Some(mut store) = Store::open_existing_write()? else {
        return Ok(());
    };
    let owner = context.owner(&state.db, provider_id)?;
    let ledger = &mut store.ledger;
    let credentials = context.credentials(&state.db);
    settle(
        ledger,
        &credentials,
        &owner,
        provider_id,
        |ledger, a, rows| {
            if state
                .db
                .get_current_provider("codex")
                .map_err(|_| HeaderCode::Storage)?
                .as_deref()
                != Some(provider_id)
            {
                return Err(HeaderCode::Stale.into());
            }
            let provider = state
                .db
                .get_provider_by_id(provider_id, "codex")
                .map_err(|_| HeaderCode::Storage)?
                .ok_or(HeaderCode::Stale)?;
            let definition = store::definition(&provider)?;
            let path = crate::codex_config::get_codex_config_path();
            let live = Zeroizing::new(
                config::read_user_file(&path)
                    .map_err(|_| HeaderCode::Storage)?
                    .ok_or(HeaderCode::Unknown)?,
            );
            let text = std::str::from_utf8(&live).map_err(|_| HeaderCode::Unknown)?;
            if codex::endpoint(text)? != codex::endpoint(store::text(&provider)?)? {
                return Err(HeaderCode::Stale.into());
            }
            verify_live(ledger, &credentials, a, rows, text)?;
            if context.owner(&state.db, provider_id)? != owner
                || config::read_user_file(&path)
                    .map_err(|_| HeaderCode::Storage)?
                    .map(Zeroizing::new)
                    .as_deref()
                    != Some(&*live)
            {
                return Err(HeaderCode::Stale.into());
            }
            Ok(definition)
        },
    )
}
fn settle(
    ledger: &mut Ledger,
    credentials: &Credentials<'_>,
    owner: &str,
    provider_id: &str,
    readback: impl FnOnce(&Ledger, &Admission<'_>, &[Row]) -> Result<String, HeaderError>,
) -> Result<(), HeaderError> {
    let Some(op) = ledger.interrupted(provider_id)? else {
        return credentials.cleanup(ledger, owner);
    };
    if op.owner != owner {
        return Err(HeaderCode::Stale.into());
    }
    if op.status != "pending" {
        return Err(HeaderCode::Unknown.into());
    }
    let a = op.admission(provider_id);
    match op.phase.as_str() {
        "allocating" => {
            // Publication was never handed to a writer. The ledger transition
            // survives another interruption, cleanup can be retried independently.
            ledger.abort(a.operation, false)?;
        }
        "verified" => {
            // The writer had already verified both current provider and live
            // bytes. Re-establish that evidence before completing the last SQL
            // transaction, without rewriting a file or allocating credentials.
            let rows = ledger.staged(&a)?;
            let definition = readback(ledger, &a, &rows)?;
            let expected = proof(&definition, &rows)?;
            if op.proof.as_deref() != Some(expected.as_str()) {
                return Err(HeaderCode::Stale.into());
            }
            ledger.finish(&a, &definition, &expected)?;
        }
        // No proof of a successful readback. The live file may already refer
        // to these keys. Never delete them or unpause sending speculatively.
        _ => return Err(HeaderCode::Unknown.into()),
    }
    credentials.cleanup(ledger, owner)
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::services::secret::{MemorySecretBackend, SecretService};

    #[test]
    #[serial_test::serial]
    fn reopen_distinguishes_unpublished_interrupted_and_verified_writes() {
        // The proof includes the live Codex path. Keep the same test home across
        // journal reopen and readback, including when other tests change theirs.
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().canonicalize().unwrap();
        let _home = config::TestHomeGuard::set(&home);
        assert!(crate::codex_config::get_codex_config_path().starts_with(&home));
        let db = home.join("headers.sqlite3");
        std::fs::File::create(&db).unwrap();
        let mut ledger = Ledger::open(&db, true).unwrap();
        let native: material::Native = SecretService::new(Box::new(MemorySecretBackend::new()));
        let credentials = Credentials {
            native: &native,
            vault: None,
        };
        let a = Admission {
            operation: "op1",
            preview: "p1",
            stamp: "approval",
            provider: "provider-a",
            owner: "owner",
            origin: "https://gateway.invalid",
            expected: 0,
        };
        let row = ResolvedRow {
            id: "auth".into(),
            name: HeaderName::from_static("x-gateway-auth"),
            original_name: "X-Gateway-Auth".into(),
            sensitive: true,
            variable: None,
            value: Zeroizing::new("synthetic-only".into()),
        };
        ledger.admit(&a).unwrap();
        credentials
            .create(&ledger, &a, &row, HeaderStoreKind::Native)
            .unwrap();
        drop(ledger);
        ledger = Ledger::open(&db, true).unwrap();
        assert_eq!(
            settle(
                &mut ledger,
                &credentials,
                "foreign",
                a.provider,
                |_, _, _| unreachable!()
            )
            .unwrap_err()
            .code,
            HeaderCode::Stale
        );
        assert!(ledger.unsettled(a.provider).unwrap());
        for _ in 0..2 {
            settle(
                &mut ledger,
                &credentials,
                a.owner,
                a.provider,
                |_, _, _| unreachable!(),
            )
            .unwrap();
        }
        assert!(!ledger.unsettled(a.provider).unwrap());
        assert!(ledger.orphans(a.owner).unwrap().is_empty());
        let a = Admission {
            operation: "op2",
            preview: "p2",
            ..a
        };
        ledger.admit(&a).unwrap();
        let reference = credentials
            .create(&ledger, &a, &row, HeaderStoreKind::Native)
            .unwrap();
        let rows = [Row {
            id: row.id.clone(),
            name: row.original_name.clone(),
            source: "credential".into(),
            argument: reference.clone(),
            sensitive: true,
        }];
        ledger.publishing(&a, &rows).unwrap();
        drop(ledger);
        ledger = Ledger::open(&db, true).unwrap();
        assert_eq!(
            settle(
                &mut ledger,
                &credentials,
                a.owner,
                a.provider,
                |_, _, _| unreachable!()
            )
            .unwrap_err()
            .code,
            HeaderCode::Unknown
        );
        assert!(ledger.get(a.provider).unwrap().is_none());
        assert!(ledger.unsettled(a.provider).unwrap());
        assert!(ledger
            .admit(&Admission {
                operation: "op3",
                preview: "p3",
                ..a
            })
            .is_err());
        // Simulate the last authoritative readback of a verified publication.
        let verified = proof("bound-provider", &rows).unwrap();
        {
            let _other_home = config::TestHomeGuard::set(&home.join("other"));
            assert_ne!(verified, proof("bound-provider", &rows).unwrap());
        }
        ledger.verified(&a, &verified).unwrap();
        drop(ledger);
        ledger = Ledger::open(&db, true).unwrap();
        let live="model_provider='gw'\n[model_providers.gw]\nbase_url='https://gateway.invalid/v1'\n[model_providers.gw.http_headers]\nX-Gateway-Auth='synthetic-only'\n";
        let read = |ledger: &Ledger, a: &Admission<'_>, rows: &[Row], text: &str| {
            verify_live(ledger, &credentials, a, rows, text)?;
            Ok("bound-provider".into())
        };
        assert!(
            settle(&mut ledger, &credentials, a.owner, a.provider, |l, a, r| {
                read(l, a, r, &live.replace("synthetic-only", "modified"))
            })
            .is_err()
        );
        assert!(settle(
            &mut ledger,
            &credentials,
            a.owner,
            a.provider,
            |_, _, _| Ok("changed".into())
        )
        .is_err());
        assert!(ledger.get(a.provider).unwrap().is_none());
        settle(&mut ledger, &credentials, a.owner, a.provider, |l, a, r| {
            read(l, a, r, live)
        })
        .unwrap();
        settle(
            &mut ledger,
            &credentials,
            a.owner,
            a.provider,
            |_, _, _| unreachable!(),
        )
        .unwrap();
        assert!(ledger.applied(&a).unwrap());
        let set = ledger.get(a.provider).unwrap().unwrap();
        assert_eq!(set.version, 1);
        assert!(credentials
            .resolve(
                &ledger,
                a.provider,
                &set,
                &row.id,
                row.name.as_str(),
                &reference
            )
            .is_ok());
        assert!(!std::fs::read(&db)
            .unwrap()
            .windows(row.value.len())
            .any(|w| w == row.value.as_bytes()));
    }
}
