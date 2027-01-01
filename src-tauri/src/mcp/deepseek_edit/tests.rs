use super::*;
use crate::mcp::deepseek_harness::Entry;

const HOST: Identity<'static> = Identity::Desktop("desktop-a", "0.3.0-rc.4");
const TOOL: &str = "mcp__lookup__find";
const BASE: &[Entry<'static>] = &[
    Entry {
        name: "shared",
        origin: Origin::Inherited,
        digest: "project",
    },
    Entry {
        name: "off",
        origin: Origin::Disabled,
        digest: "kept",
    },
];

fn snapshot<'a>(entries: &'a [Entry<'a>]) -> Snapshot<'a> {
    Snapshot {
        identity: HOST,
        profile: "desktop",
        patch: Patch::Clean("before"),
        entries,
    }
}

fn add(digest: &str) -> Target<'_> {
    Target {
        reviewed_host: HOST,
        expected_tool: TOOL,
        expected_answer: "clause-03",
        op: Op::Apply,
        server: "lookup",
        digest,
        before_rev: "before",
    }
}

#[test]
fn dsh_edit_one_row_only_and_withdraw_after_verified_readback() {
    let spec = json!({"command":"lookup", "args":["--read","two words"],"enabled":true});
    let digest = server_digest("lookup", &spec).unwrap();
    let target = add(&digest);
    let old = snapshot(BASE);
    assert_eq!(
        plan_add_server(target, old, old, &spec).unwrap(),
        json!({
            "id":"mcp-server-lookup","name":"@deepseek-ai/dsh-mcp-manager/server",
            "config":{"serverName":"lookup","transport":"stdio","command":"lookup","args":["--read","two words"]}
        })
    );
    let active = Entry {
        name: "lookup",
        origin: Origin::UserRow,
        digest: &digest,
    };
    let entries = [BASE[0], BASE[1], active];
    let after = Snapshot {
        patch: Patch::Clean("after"),
        ..snapshot(&entries)
    };
    for probe in [
        Probe::NotReopened,
        Probe::Disconnected,
        Probe::QueryFailed,
        Probe::Receipt(TOOL, "wrong"),
    ] {
        assert!(verified_owner(target, old, after, probe).is_err());
    }
    let receipt = Probe::Requeried(TOOL, "clause-03");
    let owner = verified_owner(target, old, after, receipt).unwrap();
    let undo = Target {
        op: Op::Withdraw,
        before_rev: "after",
        ..target
    };
    assert_eq!(
        plan_remove_server(undo, after, after, &owner).unwrap(),
        "mcp-server-lookup"
    );
    // A real assignment claim is necessary in addition to the loader proof.
    use crate::scoped_assignment::{
        harness_tool::{
            apply_desktop, preview_desktop, verify_desktop, Desktop, RequestedEdit, RowEdit,
        },
        Authority, Status,
    };
    let db = crate::Database::memory().unwrap();
    db.ensure_route_incarnation().unwrap();
    let origin = Desktop {
        account: "desktop-user",
        root_identity: "root-a",
        authority: Authority {
            read: true,
            assign: true,
            withdraw: true,
        },
        snapshot: old,
        row_identity: None,
    };
    let loaded = Desktop {
        snapshot: after,
        row_identity: Some("row-1"),
        ..origin
    };
    let displaced = Desktop {
        row_identity: Some("row-2"),
        ..loaded
    };
    let plan = preview_desktop(&db, target, origin, RequestedEdit::Add(&spec)).unwrap();
    assert_eq!(plan.status(), Status::Ready);
    let (applied, proof) = apply_desktop(&db, plan, origin, |edit| {
        let RowEdit::Insert(value) = edit else {
            panic!()
        };
        assert_eq!(value["id"], "mcp-server-lookup");
        Ok((loaded, Probe::Disconnected))
    })
    .unwrap();
    assert_eq!(applied.status, Status::Pending);
    assert!(proof.is_none());
    assert!(verify_desktop(&db, target, old, displaced, receipt)
        .unwrap()
        .1
        .is_none());
    let (applied, proof) = verify_desktop(&db, target, old, loaded, receipt).unwrap();
    assert_eq!(applied.status, Status::Applied);
    let proof = proof.unwrap();
    let withdraw = || preview_desktop(&db, undo, loaded, RequestedEdit::Withdraw(&proof)).unwrap();
    assert_eq!(
        apply_desktop(&db, withdraw(), displaced, |_| panic!())
            .unwrap()
            .0
            .status,
        Status::Conflict
    );
    let removed = Desktop {
        snapshot: Snapshot {
            patch: Patch::Clean("removed"),
            ..old
        },
        ..origin
    };
    let (result, _) = apply_desktop(&db, withdraw(), loaded, |edit| {
        assert!(matches!(edit,RowEdit::Remove(id) if id=="mcp-server-lookup"));
        Ok((removed, Probe::AbsentAfterReopen))
    })
    .unwrap();
    assert_eq!(result.status, Status::Withdrawn);
    let other = Identity::Desktop("desktop-b", "0.3.0-rc.4");
    let switched = Snapshot {
        identity: other,
        ..after
    };
    assert!(plan_remove_server(
        Target {
            reviewed_host: other,
            ..undo
        },
        switched,
        switched,
        &owner
    )
    .is_err());
    let edited = Snapshot {
        patch: Patch::Clean("edited"),
        ..after
    };
    assert!(plan_remove_server(
        Target {
            before_rev: "edited",
            ..undo
        },
        edited,
        edited,
        &owner
    )
    .is_err());
    let missing_sibling = Snapshot {
        entries: &entries[1..],
        ..after
    };
    assert!(verified_owner(target, old, missing_sibling, receipt).is_err());
}

#[test]
fn dsh_edit_blocks_unconfirmed_desktops_conflicts_and_replaced_previews() {
    let spec = json!({"type":"http","url":"https://example.invalid/lookup"});
    let hash = server_digest("lookup", &spec).unwrap();
    let t = add(&hash);
    let base = snapshot(BASE);
    let row = plan_add_server(t, base, base, &spec).unwrap();
    assert_eq!(row["config"]["transport"], "streamable-http");
    for identity in [
        Identity::Unconfirmed,
        Identity::SourceOnly("0.3.0-rc.4"),
        Identity::Desktop("desktop-a", "0.3.0"),
    ] {
        let source = Snapshot { identity, ..base };
        assert!(plan_add_server(
            Target {
                reviewed_host: identity,
                ..t
            },
            source,
            source,
            &spec
        )
        .is_err());
    }
    for live in [
        Snapshot {
            profile: "cli",
            ..base
        },
        Snapshot {
            patch: Patch::WholeTable,
            ..base
        },
        Snapshot {
            patch: Patch::Clean("edited"),
            ..base
        },
        Snapshot {
            entries: &BASE[1..],
            ..base
        },
    ] {
        assert!(plan_add_server(t, base, live, &spec).is_err());
    }
    for origin in [
        Origin::Existing,
        Origin::Plugin,
        Origin::Inherited,
        Origin::Disabled,
        Origin::UserRow,
    ] {
        let entries = [Entry {
            name: "LookUp",
            origin,
            digest: "prior",
        }];
        let snapshot = snapshot(&entries);
        assert_eq!(
            plan_add_server(t, snapshot, snapshot, &spec),
            Err(DshMcpEditError::Protected(origin))
        );
    }
    assert!(plan_add_server(t, base, base, &json!({"command":"other"})).is_err());
}

#[test]
fn dsh_edit_never_enables_a_disabled_entry_or_transfers_private_options() {
    for spec in [
        json!({"command":"x","enabled":false}),
        json!({"command":"x","env":{"TOKEN":"private"}}),
        json!({"command":"x","autoApprove":["*"]}),
        json!({"command":"sh","args":["-c","echo data"]}),
        json!({"command":"x","url":"https://example.invalid"}),
        json!({"type":"http","url":"https://example.invalid","headers":{"Authorization":"private"}}),
        json!({"type":"sse","url":"https://example.invalid"}),
    ] {
        assert!(server_digest("lookup", &spec).is_err());
    }
}
