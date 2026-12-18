use super::*;

fn database() -> Database {
    let db = Database::memory().unwrap();
    db.ensure_route_incarnation().unwrap();
    db
}

fn empty() -> Observation<'static> {
    Observation {
        product: Product::Omp,
        kind: Kind::Skill,
        version: "19.8.0",
        installation: "native-install",
        account: "local-user",
        environment: "work",
        root_identity: "root-1",
        resource_id: "minutes-private-fixture",
        source_digest: "content-v1",
        revision: "absent",
        entry: Entry::Absent,
        authority: Authority {
            read: true,
            assign: true,
            withdraw: true,
        },
    }
}

fn written(input: Observation<'static>, effective: bool) -> Observation<'static> {
    Observation {
        revision: "stored",
        entry: Entry::Personal {
            digest: input.source_digest,
            identity: "file-1",
            effective,
        },
        ..input
    }
}

fn assign(db: &Database, input: &Observation<'_>, after: &Observation<'_>) -> Receipt {
    let plan = preview(db, input, Intent::Assign).unwrap();
    assert_eq!(plan.status, Status::Ready);
    apply(db, &plan, input, || Ok(WriteOutcome::observed(after))).unwrap()
}

#[test]
fn scoped_assignment_requires_the_same_version_user_environment_source_and_preimage() {
    let db = database();
    let input = empty();
    let plan = preview(&db, &input, Intent::Assign).unwrap();
    assert_eq!(plan.version, 0);
    for changed in [
        Observation {
            environment: "other",
            ..input
        },
        Observation {
            root_identity: "root-2",
            ..input
        },
        Observation {
            installation: "other",
            ..input
        },
        Observation {
            account: "other",
            ..input
        },
        Observation {
            resource_id: "other",
            ..input
        },
        Observation {
            source_digest: "content-v2",
            ..input
        },
        Observation {
            revision: "edited",
            ..input
        },
        Observation {
            kind: Kind::Mcp,
            ..input
        },
        Observation {
            version: "19.8.1",
            ..input
        },
        Observation {
            environment: "../bad",
            ..input
        },
        Observation {
            authority: Authority::default(),
            ..input
        },
        Observation {
            entry: Entry::Shared,
            ..input
        },
        Observation {
            entry: Entry::Conflict,
            ..input
        },
        Observation {
            entry: Entry::Unknown,
            ..input
        },
    ] {
        assert_eq!(
            apply(&db, &plan, &changed, || panic!("stale write"))
                .unwrap()
                .status,
            Status::Conflict
        );
    }
    assert_eq!(preview(&db, &input, Intent::Assign).unwrap().version, 0);
    assert_eq!(
        preview(
            &db,
            &Observation {
                entry: Entry::Shared,
                ..input
            },
            Intent::Assign
        )
        .unwrap()
        .status,
        Status::Shared
    );
}

#[test]
fn scoped_assignment_reopens_without_adopting_an_equal_replacement_or_replaying_a_revoke() {
    let db = database();
    let input = empty();
    let before = preview(&db, &input, Intent::Assign).unwrap();
    let pending = written(input, false);
    let first = assign(&db, &input, &pending);
    assert_eq!(first.status, Status::Pending);
    assert_eq!(reconcile(&db, &pending).unwrap(), first);
    let loaded = written(input, true);
    let applied = reconcile(&db, &loaded).unwrap();
    assert_eq!(applied.status, Status::Applied);
    assert_eq!(reconcile(&db, &loaded).unwrap(), applied);
    assert!(applied.version > first.version);
    let replacement = Observation {
        entry: Entry::Personal {
            digest: input.source_digest,
            identity: "file-2",
            effective: true,
        },
        ..loaded
    };
    let undo = preview(&db, &loaded, Intent::Withdraw).unwrap();
    assert_eq!(undo.status, Status::Ready);
    assert_eq!(
        apply(&db, &undo, &replacement, || panic!("replaced file"))
            .unwrap()
            .status,
        Status::Conflict
    );
    assert_eq!(
        preview(&db, &replacement, Intent::Withdraw).unwrap().status,
        Status::Conflict
    );
    let done = apply(&db, &undo, &loaded, || Ok(WriteOutcome::observed(&input))).unwrap();
    assert_eq!(done.status, Status::Withdrawn);
    assert_eq!(
        apply(&db, &before, &input, || panic!("old preview"))
            .unwrap()
            .status,
        Status::Conflict
    );
    assert_eq!(
        apply(&db, &undo, &loaded, || panic!("old undo"))
            .unwrap()
            .status,
        Status::Conflict
    );
    assert_eq!(
        preview(&db, &input, Intent::Assign).unwrap().version,
        done.version
    );
}

#[test]
fn scoped_assignment_only_retries_a_clean_failure_in_either_order() {
    let omp = empty();
    let desktop = Observation {
        product: Product::DeepSeekDesktop,
        version: "0.3.0-rc.4",
        environment: "desktop",
        ..omp
    };
    for (success, failure) in [(omp, desktop), (desktop, omp)] {
        let db = database();
        let ready = preview(&db, &failure, Intent::Assign).unwrap();
        let done = assign(&db, &success, &written(success, true));
        assert_eq!(done.status, Status::Applied);
        let failed = apply(&db, &ready, &failure, || Ok(WriteOutcome::not_written())).unwrap();
        assert_eq!(failed.status, Status::NotWritten);
        assert_eq!(reconcile(&db, &written(success, true)).unwrap(), done);
        assert_eq!(
            assign(&db, &failure, &written(failure, true)).status,
            Status::Applied
        );
        let undo = preview(&db, &written(failure, true), Intent::Withdraw).unwrap();
        assert_eq!(
            apply(&db, &undo, &written(failure, true), || Ok(
                WriteOutcome::observed(&failure)
            ))
            .unwrap()
            .status,
            Status::Withdrawn
        );
        assert_eq!(reconcile(&db, &written(success, true)).unwrap(), done);
    }
}

#[test]
fn scoped_assignment_lost_acknowledgement_or_wrong_environment_never_grants_ownership() {
    for lost in [true, false] {
        let db = database();
        let input = Observation {
            kind: Kind::Mcp,
            ..empty()
        };
        let plan = preview(&db, &input, Intent::Assign).unwrap();
        let result = apply(&db, &plan, &input, || {
            // No connection lock crosses the call. A competing plan is fenced.
            assert_eq!(
                preview(&db, &input, Intent::Assign)?.status,
                Status::Pending
            );
            if lost {
                return Err(AppError::Config("lost".into()));
            }
            Ok(WriteOutcome::observed(&written(
                Observation {
                    environment: "other",
                    ..input
                },
                true,
            )))
        })
        .unwrap();
        assert_eq!(result.status, Status::Pending);
        assert_eq!(
            reconcile(&db, &written(input, true)).unwrap().status,
            Status::Pending
        );
        assert_eq!(
            preview(&db, &written(input, true), Intent::Withdraw)
                .unwrap()
                .status,
            Status::Pending
        );
    }
}

#[test]
#[serial_test::serial]
fn scoped_assignment_restored_database_cannot_authorize_an_old_undo() {
    let home = tempfile::tempdir().unwrap();
    let _guard = crate::config::TestHomeGuard::set(home.path());
    let db = database();
    let input = empty();
    let current = written(input, true);
    assign(&db, &input, &current);
    let undo = preview(&db, &current, Intent::Withdraw).unwrap();
    let sql = db.export_sql_string().unwrap();
    assert!(!sql.contains(input.resource_id));
    assert!(!sql.contains(input.source_digest));
    db.import_sql_string(&sql).unwrap();
    assert_eq!(
        apply(&db, &undo, &current, || panic!("restored undo"))
            .unwrap()
            .status,
        Status::Conflict
    );
    assert_eq!(
        preview(&db, &current, Intent::Withdraw).unwrap().status,
        Status::Blocked
    );
}
