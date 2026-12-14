use super::*;
use crate::database::dao::provider_headers::{Admission, Row};
use serde_json::json;

const ENDPOINT: &str = "https://gateway.invalid/v1";
const ID: &str = "fyagent-v2-quick-setup-codex";
const LIVE:&str="model_provider='custom'\n[model_providers.custom]\nbase_url='https://gateway.invalid/v1'\nwire_api='responses'\n";

fn fixture(f: impl FnOnce(&Database, &Provider)) {
    let home = tempfile::tempdir().unwrap();
    let path = home.path().canonicalize().unwrap();
    let _home = crate::config::TestHomeGuard::set(&path);
    let dir = crate::config::get_app_config_dir();
    assert!(dir.starts_with(&path));
    assert!(crate::codex_config::get_codex_config_path().starts_with(&path));
    assert!(crate::opencode_config::get_opencode_dir().starts_with(&path));
    assert!(crate::config::get_claude_settings_path().starts_with(&path));
    std::fs::create_dir_all(dir).unwrap();
    let db = Database::memory().unwrap();
    db.ensure_route_incarnation().unwrap();
    let provider = Provider::with_id(
        ID.into(),
        "fixture-name".into(),
        json!({"config":LIVE}),
        None,
    );
    db.save_provider_record("codex", &provider).unwrap();
    db.set_current_provider("codex", ID).unwrap();
    f(&db, &provider);
}

fn register(db: &Database, provider: &Provider, row: Row) {
    let mut store = Store::open(true).unwrap().unwrap();
    let owner = HeaderContext::for_database(db)
        .owner(db, &provider.id)
        .unwrap();
    let origin = origin(ENDPOINT).unwrap();
    let a = Admission {
        operation: "test-op",
        stamp: "test-stamp",
        preview: "test-preview",
        provider: &provider.id,
        owner: &owner,
        origin: &origin,
        expected: 0,
    };
    let definition = store::definition(provider).unwrap();
    store.ledger.admit(&a).unwrap();
    store.ledger.publishing(&a, &[row]).unwrap();
    store.ledger.verified(&a, "proof").unwrap();
    store.ledger.finish(&a, &definition, "proof").unwrap();
}

fn tenant() -> Row {
    Row {
        id: "private-row-1".into(),
        name: "X-Tenant-Id".into(),
        source: "literal".into(),
        argument: "company01".into(),
        sensitive: false,
    }
}

#[test]
#[serial_test::serial]
fn inspection_never_creates_a_missing_lock() {
    fixture(|db, source| {
        let root = store::root();
        assert!(Store::observe().unwrap().is_none());
        assert!(!root.exists());
        register(db, source, tenant());
        let lock = root.join("writer.lock");
        let ledger = root.join("headers.sqlite3");
        let before = std::fs::read(&ledger).unwrap();
        assert_eq!(&before[18..20], &[1, 1]);
        assert!(Store::observe().unwrap().is_some());
        assert_eq!(std::fs::read(&ledger).unwrap(), before);
        std::fs::remove_file(&lock).unwrap();
        assert!(Store::observe().is_err());
        assert!(!lock.exists());
        assert_eq!(std::fs::read(&ledger).unwrap(), before);
    });
}

#[test]
#[serial_test::serial]
fn required_source_headers_cannot_be_silently_omitted() {
    fixture(|db, source| {
        let target = BatchSetupTargetId::Opencode;
        let check = || {
            inspect(
                db,
                Some((BatchSetupTargetId::Codex, source)),
                target,
                "dest",
                ENDPOINT,
            )
        };
        let absent = check();
        assert!(absent.can_write_direct());
        register(db, source, tenant());
        let headers = check();
        assert!(!headers.can_write_direct());
        assert!(headers.summary.has_custom_headers);
        assert_eq!(headers.summary.blocker, Some(HeaderCode::UnsupportedClient));
        assert_eq!(headers.summary.rows[0].action, HeaderAction::Unsupported);
        assert_ne!(absent.source_fingerprint, headers.source_fingerprint);
        assert_eq!(absent.target_fingerprint, headers.target_fingerprint);
        let wire = serde_json::to_string(&headers.summary).unwrap();
        for private in [
            "company01",
            "private-row",
            "fixture-name",
            "gateway.invalid",
            &headers.source_fingerprint,
        ] {
            assert!(!wire.contains(private));
        }
    });
}

#[test]
#[serial_test::serial]
fn destination_managed_headers_cannot_be_replaced() {
    fixture(|db, source| {
        let check = || inspect(db, None, BatchSetupTargetId::Codex, ID, ENDPOINT);
        let absent = check();
        assert!(absent.can_write_direct());
        register(db, source, tenant());
        let headers = check();
        assert!(!headers.can_write_direct());
        assert!(headers.summary.has_managed_target_headers);
        assert_eq!(headers.summary.rows[0].side, HeaderSide::Target);
        assert_eq!(headers.summary.rows[0].action, HeaderAction::Conflict);
        assert_eq!(absent.source_fingerprint, headers.source_fingerprint);
        assert_ne!(absent.target_fingerprint, headers.target_fingerprint);
    });
}

fn put_live(path: &std::path::Path, contents: &str) {
    assert!(path.starts_with(crate::config::get_home_dir()));
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, contents).unwrap();
}

#[test]
#[serial_test::serial]
fn retain_is_explicitly_nonwritable_and_a_manual_edit_invalidates_it() {
    fixture(|db, source| {
        register(db, source, tenant());
        let path = crate::codex_config::get_codex_config_path();
        let text = format!("{LIVE}http_headers={{ 'x-tenant-ID'='company01' }}");
        put_live(&path, &text);
        let check = |url: &str| inspect(db, Some((Codex, source)), Codex, ID, url);
        let keep = check(ENDPOINT);
        assert_eq!(keep.summary.blocker, None);
        assert_eq!(keep.summary.rows.len(), 2);
        assert!(keep
            .summary
            .rows
            .iter()
            .all(|r| r.action == HeaderAction::Retain));
        assert!(!keep.can_write_direct());
        assert_eq!(
            check("https://other.invalid/v1").summary.blocker,
            Some(HeaderCode::CrossOrigin)
        );
        assert_eq!(
            check("http://gateway.invalid/v1").summary.blocker,
            Some(HeaderCode::DowngradeBlocked)
        );
        let changed = text.replace("company01", "manual");
        put_live(&path, &changed);
        let conflict = check(ENDPOINT);
        assert_eq!(conflict.summary.blocker, Some(HeaderCode::ExternalConflict));
        assert!(!conflict.can_write_direct());
        assert_ne!(conflict.target_fingerprint, keep.target_fingerprint);
        assert!(conflict
            .summary
            .rows
            .iter()
            .any(|r| r.code == Some(HeaderCode::ExternalConflict)));
        assert_eq!(std::fs::read_to_string(path).unwrap(), changed);
    });
}

#[test]
#[serial_test::serial]
fn missing_bindings_and_variables_are_reported_without_disclosing_references() {
    for (kind, arg, reason) in [
        (
            "credential",
            "hc_synthetic_canary",
            HeaderCode::CredentialMissing,
        ),
        (
            "env",
            "FYAGENT_512_EMPTY_TEST_E663372",
            HeaderCode::EnvironmentMissing,
        ),
    ] {
        fixture(|db, source| {
            register(
                db,
                source,
                Row {
                    source: kind.into(),
                    argument: arg.into(),
                    sensitive: true,
                    ..tenant()
                },
            );
            let result = inspect(
                db,
                Some((Codex, source)),
                BatchSetupTargetId::Claude,
                "target",
                ENDPOINT,
            );
            assert!(!result.can_write_direct());
            let summary = result.summary;
            assert_eq!(summary.blocker, Some(reason));
            assert_eq!(summary.rows[0].code, Some(reason));
            assert!(summary.rows[0].sensitive);
            assert!(!serde_json::to_string(&summary).unwrap().contains(arg));
        });
    }
}

#[test]
#[serial_test::serial]
fn mismatched_definitions_and_unresolved_ledger_writes_are_never_accepted() {
    omp_fixture(|db, source, _| {
        register(db, source, tenant());
        let mut different = source.clone();
        different.name.push_str("-different");
        let stale = inspect(
            db,
            Some((Codex, &different)),
            BatchSetupTargetId::Omp,
            "target",
            ENDPOINT,
        );
        assert_eq!(stale.summary.blocker, Some(HeaderCode::Stale));
        assert!(!stale.can_write_direct());
        let store = Store::open(true).unwrap().unwrap();
        let set = store.ledger.get(ID).unwrap().unwrap();
        store
            .ledger
            .admit(&Admission {
                operation: "second",
                stamp: "s",
                preview: "later",
                provider: ID,
                owner: &set.owner,
                origin: &set.origin,
                expected: set.version,
            })
            .unwrap();
        drop(store);
        let pending = inspect(db, None, Codex, ID, ENDPOINT);
        assert_eq!(pending.summary.blocker, Some(HeaderCode::Unknown));
        assert!(!pending.can_write_direct());
    });
}

#[test]
#[serial_test::serial]
fn a_dormant_codex_custom_table_and_opencode_overrides_are_not_silently_carried_to_a_new_route() {
    fixture(|db, _| {
        put_live(&crate::codex_config::get_codex_config_path(),"model_provider='other'\n[model_providers.custom]\nhttp_headers={ 'X-Route'='private-value' }");
        let result = inspect(db, None, Codex, ID, ENDPOINT);
        assert_eq!(result.summary.blocker, Some(HeaderCode::ExternalConflict));
        assert!(!result.can_write_direct());
        let path = crate::opencode_config::try_get_opencode_config_path().unwrap();
        for provider in [
            json!({"options":{"headers":{"X-Route":"private-value"}}}),
            json!({"models":{"m":{"variants":[{"headers":{"X-Route":"private-value"}}]}}}),
        ] {
            put_live(
                &path,
                &json!({"provider":{"fyagent-dest":provider}}).to_string(),
            );
            let result = inspect(
                db,
                None,
                BatchSetupTargetId::Opencode,
                "fyagent-dest",
                ENDPOINT,
            );
            assert_eq!(result.summary.blocker, Some(HeaderCode::ExternalConflict));
            assert!(!result.can_write_direct());
            assert!(!serde_json::to_string(&result.summary)
                .unwrap()
                .contains("private-value"));
            assert!(inspect(
                db,
                None,
                BatchSetupTargetId::Opencode,
                "unrelated",
                ENDPOINT
            )
            .can_write_direct());
        }
    });
}

#[test]
#[serial_test::serial]
fn unknown_fields_invalid_names_and_binding_metadata_do_not_escape_the_projection() {
    fixture(|db, source| {
        let mut provider = source.clone();
        provider.settings_config = json!({"options":{"headers":{"unsafe name":"private-value","hc_synthetic_canary":"private-value"}}});
        let result = inspect(
            db,
            Some((BatchSetupTargetId::Opencode, &provider)),
            Codex,
            "destination",
            ENDPOINT,
        );
        assert!(!result.can_write_direct());
        let wire = serde_json::to_string(&result.summary).unwrap();
        assert!(
            !wire.contains("private-value")
                && !wire.contains("unsafe name")
                && !wire.contains("hc_synthetic_canary")
        );
        assert!(result
            .summary
            .rows
            .iter()
            .all(|row| http::HeaderName::from_bytes(row.name.as_bytes()).is_ok()));
    });
}

#[test]
#[serial_test::serial]
fn a_wal_ledger_cannot_materialize_sidecars_during_observation() {
    fixture(|db, source| {
        register(db, source, tenant());
        let dir = store::root();
        let path = dir.join("headers.sqlite3");
        let connection = rusqlite::Connection::open(&path).unwrap();
        connection
            .pragma_update(None, "journal_mode", "WAL")
            .unwrap();
        drop(connection);
        let wal = dir.join("headers.sqlite3-wal");
        let shm = dir.join("headers.sqlite3-shm");
        assert!(!wal.exists() && !shm.exists());
        let result = Store::observe();
        assert!(!wal.exists() && !shm.exists());
        assert!(result.is_err());
    });
}

#[test]
#[serial_test::serial]
fn current_managed_slot_is_protected_even_if_the_requested_id_is_new() {
    fixture(|db, source| {
        register(db, source, tenant());
        let result = inspect(db, None, Codex, "different", ENDPOINT);
        assert!(result.summary.has_managed_target_headers);
        assert!(!result.can_write_direct());
        assert_eq!(result.summary.blocker, Some(HeaderCode::ExternalConflict));
    });
}

#[test]
#[serial_test::serial]
fn equal_public_rows_do_not_reuse_a_previous_registration_version() {
    fixture(|db, source| {
        register(db, source, tenant());
        let read = || {
            inspect(
                db,
                Some((Codex, source)),
                BatchSetupTargetId::Claude,
                "dest",
                ENDPOINT,
            )
        };
        let before = read();
        let mut store = Store::open(true).unwrap().unwrap();
        let set = store.ledger.get(ID).unwrap().unwrap();
        let admission = Admission {
            operation: "op2",
            preview: "preview2",
            stamp: "stamp",
            owner: &set.owner,
            origin: &set.origin,
            provider: ID,
            expected: set.version,
        };
        store.ledger.admit(&admission).unwrap();
        store.ledger.publishing(&admission, &set.rows).unwrap();
        store.ledger.verified(&admission, "proof2").unwrap();
        store
            .ledger
            .finish(&admission, &set.definition, "proof2")
            .unwrap();
        drop(store);
        let after = read();
        assert_eq!(before.summary, after.summary);
        assert_ne!(before.source_fingerprint, after.source_fingerprint);
        assert_eq!(before.target_fingerprint, after.target_fingerprint);
    });
}

#[test]
#[serial_test::serial]
fn only_the_validated_image_extension_is_codex_local() {
    use crate::codex_config::{
        CODEX_IMAGE_EXTENSION_HEADER as IMAGE, CODEX_IMAGE_EXTENSION_VALUE as MARKER,
    };
    fixture(|db, _| {
        let path = crate::codex_config::get_codex_config_path();
        for (headers, expected) in [
            (format!("http_headers={{ '{IMAGE}'='{MARKER}' }}"), None),
            (
                format!("http_headers={{ '{IMAGE}'='other' }}"),
                Some(HeaderCode::ExtensionConflict),
            ),
            (
                format!("env_http_headers={{ '{IMAGE}'='{MARKER}' }}"),
                Some(HeaderCode::ExtensionConflict),
            ),
            (
                format!("http_headers={{ '{IMAGE}'='{MARKER}', 'X-Route'='other' }}"),
                Some(HeaderCode::ExternalConflict),
            ),
        ] {
            put_live(&path, &format!("model_provider='custom'\n[model_providers.custom]\nbase_url='{ENDPOINT}'\n{headers}"));
            let result = inspect(db, None, Codex, ID, ENDPOINT);
            assert_eq!(result.summary.blocker, expected);
            assert_eq!(result.can_write_direct(), expected.is_none());
        }
    });
}

fn omp_fixture(f: impl FnOnce(&Database, &Provider, &std::path::Path)) {
    fixture(|db, source| {
        let home = tempfile::tempdir_in(crate::config::get_home_dir()).unwrap();
        let path = home.path().join(".omp/profiles/team/agent/models.yaml");
        let _env = crate::omp_config::test_support::TestOmpEnv::with_input(
            home,
            None,
            Some("team"),
            None,
            None,
            None,
        );
        f(db, source, &path);
    });
}

fn omp_observation(db: &Database, side: HeaderSide, id: &str) -> HeaderProjection {
    use BatchSetupTargetId::{Claude, Omp};
    match side {
        HeaderSide::Source => inspect_origin(db, Some((Omp, id, None)), Claude, "dest", ENDPOINT),
        HeaderSide::Target => inspect(db, None, Omp, id, ENDPOINT),
    }
}

#[test]
#[serial_test::serial]
fn omp_source_headers_cannot_be_omitted() {
    check_omp_headers(HeaderSide::Source);
}

#[test]
#[serial_test::serial]
fn omp_existing_target_headers_cannot_follow_a_replacement_endpoint() {
    check_omp_headers(HeaderSide::Target);
}

fn check_omp_headers(side: HeaderSide) {
    omp_fixture(|db, _, path| {
        let observe = |id| omp_observation(db, side, id);
        let prefix = "providers:\n  demo: {models: [{id: plain}]}\n  fyagent-demo:\n    baseUrl: https://old.invalid/v1\n";
        put_live(path, &format!("{prefix}    models: [{{id: first}}]"));
        let before = observe("fyagent-demo");
        assert!(before.can_write_direct());
        for fields in [
            "headers: {X-Route: synthetic-private}\n    models: [{id: first}]",
            "models: [{id: first}, {id: second, headers: {X-Route: synthetic-private}}]",
        ] {
            let yaml = format!("{prefix}    {fields}");
            put_live(path, &yaml);
            let blocked = observe("fyagent-demo");
            assert!(!blocked.can_write_direct());
            assert_eq!(blocked.summary.blocker, Some(HeaderCode::ExternalConflict));
            assert_eq!(
                blocked.summary.has_custom_headers,
                side == HeaderSide::Source
            );
            assert_eq!(blocked.summary.rows.len(), 1);
            let row = &blocked.summary.rows[0];
            assert_eq!(row.side, side);
            assert_eq!(row.name, "x-route");
            assert_eq!(row.kind, HeaderKind::External);
            assert!(row.sensitive);
            assert_eq!(row.action, HeaderAction::Conflict);
            assert_eq!(
                before.source_fingerprint != blocked.source_fingerprint,
                side == HeaderSide::Source
            );
            assert_eq!(
                before.target_fingerprint != blocked.target_fingerprint,
                side == HeaderSide::Target
            );
            assert!(!serde_json::to_string(&blocked.summary)
                .unwrap()
                .contains("synthetic-private"));
            assert!(observe("demo").can_write_direct());
            assert_eq!(std::fs::read_to_string(path).unwrap(), yaml);
        }
        // models.yml takes priority over the stale models.yaml sibling.
        put_live(&path.with_extension("yml"), prefix);
        assert!(observe("fyagent-demo").can_write_direct());
    });
}

#[test]
#[serial_test::serial]
fn omp_missing_source_or_ambiguous_yaml_does_not_grant_a_headerless_write() {
    omp_fixture(|db, _, path| {
        let observe = |side| omp_observation(db, side, "demo");
        assert!(observe(HeaderSide::Target).can_write_direct());
        assert!(!path.parent().unwrap().exists());
        assert!(!observe(HeaderSide::Source).can_write_direct());
        put_live(&path.with_extension("json"), "{}");
        assert!(!observe(HeaderSide::Target).can_write_direct());
        for yaml in [
            "providers: {demo: {headers: synthetic-private}}",
            "providers: {demo: {models: [{id: m, headers: [synthetic-private]}]}}",
            "providers: {demo: {models: {m: {headers: {X: synthetic-private}}}}}",
            "providers: {demo: {<<: {headers: {X: synthetic-private}}}}",
            "providers: {demo: {headers: {}, headers: {X: synthetic-private}}}",
            "providers: {demo: [synthetic-private]}",
            "providers: {demo: {}}\n---\nproviders: {demo: {headers: {X: synthetic-private}}}",
        ] {
            put_live(path, yaml);
            for side in [HeaderSide::Source, HeaderSide::Target] {
                let result = observe(side);
                assert!(!result.can_write_direct());
                assert!(!serde_json::to_string(&result.summary)
                    .unwrap()
                    .contains("synthetic-private"));
            }
        }
    });
}

#[test]
#[serial_test::serial]
fn claude_saved_and_active_custom_headers_are_not_silently_dropped_or_retained() {
    use BatchSetupTargetId::{Claude, Opencode};
    fixture(|db, _| {
        let headers = json!({"env":{"ANTHROPIC_CUSTOM_HEADERS":"X-Route: private-canary\nAuthorization: Bearer synthetic-canary"}});
        let source = Provider::with_id("saved".into(), "fixture".into(), headers.clone(), None);
        let preview =
            |provider: &Provider| inspect(db, Some((Claude, provider)), Opencode, "dest", ENDPOINT);
        let verify = |view: HeaderProjection, side| {
            assert!(!view.can_write_direct());
            assert_eq!(view.summary.blocker, Some(HeaderCode::ExternalConflict));
            assert_eq!(view.summary.rows.len(), 2);
            assert!(view
                .summary
                .rows
                .iter()
                .all(|row| row.side == side && row.sensitive));
            assert!(!serde_json::to_string(&view.summary)
                .unwrap()
                .contains("canary"));
        };
        verify(preview(&source), HeaderSide::Source);
        let mut current = source.clone();
        current.id = "current".into();
        current.settings_config = json!({"env":{"ANTHROPIC_MODEL":"test"}});
        db.save_provider_record("claude", &current).unwrap();
        db.set_current_provider("claude", &current.id).unwrap();
        let destination = || inspect(db, None, Claude, "new-id", ENDPOINT);
        assert!(destination().can_write_direct());
        assert!(preview(&current).can_write_direct());
        let path = crate::config::get_claude_settings_path();
        put_live(&path, &headers.to_string());
        verify(preview(&current), HeaderSide::Source);
        verify(destination(), HeaderSide::Target);
        current.id = "unrelated".into();
        assert!(preview(&current).can_write_direct());
        put_live(
            &path,
            r#"{"env":{"ANTHROPIC_CUSTOM_HEADERS":"X-A: private-canary"},"env":{}}"#,
        );
        assert!(!destination().can_write_direct());
        put_live(
            &path,
            r#"{"env":{"ANTHROPIC_CUSTOM_HEADERS":"   ","OTHER":"unrelated"}}"#,
        );
        assert!(destination().can_write_direct());
        for invalid in [json!("private-canary"), json!(["private-canary"])] {
            put_live(
                &path,
                &json!({"env":{"ANTHROPIC_CUSTOM_HEADERS":invalid}}).to_string(),
            );
            let blocked = destination();
            assert!(!blocked.can_write_direct());
            assert!(!serde_json::to_string(&blocked.summary)
                .unwrap()
                .contains("canary"));
        }
    });
}
