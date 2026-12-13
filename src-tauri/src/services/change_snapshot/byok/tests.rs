use super::*;
use crate::live::engine::DeviceStore;
use crate::mode::state::{self, Mode, ModeState};
use crate::services::secret::{MemorySecretBackend, SecretService};
use serde_json::json;

pub(crate) fn pair(primary: &str, backup: &str) -> Database {
    let mut db = Database::memory().unwrap();
    db.provider_secrets = SecretService::new(Box::new(MemorySecretBackend::new()));
    db.ensure_route_incarnation().unwrap();
    for (id, base) in [("plain-primary", primary), ("plain-backup", backup)] {
        let provider = Provider::with_id(
            id.into(),
            id.into(),
            json!({
                "auth":{"OPENAI_API_KEY":format!("fixture-only-{id}")},
                "config":format!("model_provider = 'custom'\nmodel = 'text-model'\n[model_providers.custom]\nname = 'Test'\nbase_url = '{base}/v1'\nwire_api = 'responses'\n")
            }),
            None,
        );
        db.save_provider("codex", &provider).unwrap();
    }
    state::update(&DeviceStore::for_device(), |s| {
        s.apps
            .entry("codex".into())
            .or_default()
            .set_mode_state(ModeState {
                mode: Some(Mode::Proxy),
                attached: true,
                proxy_route: Some("plain-primary".into()),
                ..Default::default()
            });
    })
    .unwrap();
    db
}

pub(crate) fn setup(db: &Database) -> BackupPolicy {
    let view = read(db).unwrap();
    if view.policy.is_some() {
        update(
            db,
            Update {
                expected_version: view.version,
                policy: None,
            },
        )
        .unwrap();
    }
    let view = read(db).unwrap();
    assert!(!view.eligible);
    assert_eq!(view.active_id.as_deref(), Some("plain-primary"));
    assert_eq!(view.sources.len(), 2);
    let party = |id: &str, price: u64| {
        let source = view.sources.iter().find(|p| p.id == id).unwrap();
        json!({"id":id,"revision":source.revision,"billing":{"kind":"enterprise","orgId":"test-org","billingEntity":"unit","region":"cn","complianceDomain":"internal"},"fixedUsdMicros":price})
    };
    serde_json::from_value(json!({"scope":"codex_plain_text","confirmed":true,"primary":party("plain-primary",1),"backup":party("plain-backup",3),"capUsdMicros":3,"expiresAtMs":now()+60000})).unwrap()
}

pub(crate) fn change(db: &Database, policy: Option<BackupPolicy>) -> Result<Overview, AppError> {
    update(
        db,
        Update {
            expected_version: read(db)?.version,
            policy,
        },
    )
}

#[test]
#[serial_test::serial]
fn source512_scope_revocation_expiry_and_one_debit_survive_reopening() {
    let root = tempfile::tempdir().unwrap();
    let _home = crate::config::TestHomeGuard::set(root.path());
    let db = pair("https://one.invalid", "https://two.invalid");
    let policy = setup(&db);
    for key in [
        "kind",
        "orgId",
        "billingEntity",
        "region",
        "complianceDomain",
    ] {
        let mut input = serde_json::to_value(&policy).unwrap();
        input["backup"]["billing"][key] = json!(if key == "kind" { "personal" } else { "other" });
        assert!(change(&db, Some(serde_json::from_value(input).unwrap())).is_err());
    }
    let mut expired = policy.clone();
    expired.expires_at_ms = now() - 1;
    assert!(change(&db, Some(expired)).is_err());
    let mut unconfirmed = policy.clone();
    unconfirmed.confirmed = false;
    assert!(change(&db, Some(unconfirmed)).is_err());
    let mut zero = policy.clone();
    zero.backup.fixed_usd_micros = 0;
    assert!(change(&db, Some(zero)).is_err());
    let mut stale = policy.clone();
    stale.backup.revision = "old".into();
    assert!(change(&db, Some(stale)).is_err());
    let authorized = change(&db, Some(policy.clone())).unwrap();
    assert!(authorized.eligible);
    assert!(change(&db, Some(policy.clone())).is_err());
    let primary = source(&db, "plain-primary").unwrap().provider;
    let body = json!({"model":"text-model","input":"private-canary-body"});
    let stamp = ticket(&db, &primary, &body).unwrap();
    assert!(ticket(
        &db,
        &primary,
        &json!({"model":"text-model","input":"x","tools":[]})
    )
    .is_none());
    change(&db, None).unwrap();
    assert!(charge(&db, &primary, &stamp).is_none());
    assert!(update(
        &db,
        Update {
            expected_version: authorized.version,
            policy: Some(policy.clone())
        }
    )
    .is_err());
    change(&db, Some(policy)).unwrap();
    assert!(charge(&db, &primary, &stamp).is_none());
    let current = ticket(&db, &primary, &body).unwrap();
    let results = std::thread::scope(|s| {
        let one = s.spawn(|| charge(&db, &primary, &current));
        let two = s.spawn(|| charge(&db, &primary, &current));
        [one.join().unwrap(), two.join().unwrap()]
    });
    assert_eq!(results.iter().flatten().count(), 1);
    let grant = results.into_iter().flatten().next().unwrap();
    let view = read(&db).unwrap();
    assert!(!view.eligible);
    assert_eq!(view.used_usd_micros, 3);
    assert!(matches!(view.attempts[0].outcome, Outcome::Unknown));
    let audit = serde_json::to_string(&view).unwrap();
    assert!(
        !audit.contains("private-canary")
            && !audit.contains("fixture-only")
            && !audit.contains("credentialRef")
    );
    finish(&grant.id, Outcome::Received).unwrap();
    assert!(matches!(
        read(&db).unwrap().attempts[0].outcome,
        Outcome::Received
    ));
    assert!(charge(&db, &primary, &current).is_none());
    db.delete_provider("codex", "plain-backup").unwrap();
    assert!(change(&db, None).unwrap().policy.is_none());
}
