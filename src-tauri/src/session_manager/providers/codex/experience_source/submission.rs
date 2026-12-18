//! Exercise the public native adapter against the same fixture as the source
//! checks. No filesystem, workspace database or real account is consulted.
use super::{encode, proof, records, OWN, SCOPE};
use crate::codex_experience::{
    submit, Cursor, Incoming, MessageKey, Scope, Selection, Snapshot, Source, Submission,
};
use serde_json::{json, Value};

fn raw(scope: Scope<'_>) -> Vec<u8> {
    serde_json::to_vec(&json!({
        "session_id":scope.thread, "turn_id":scope.turn, "cwd":scope.directory,
        "hook_event_name":"UserPromptSubmit", "permission_mode":"default",
        "model":"synthetic", "prompt":OWN, "transcript_path":null
    }))
    .unwrap()
}

fn receipt<'a>() -> Submission<'a> {
    Submission {
        scope: SCOPE,
        current: SCOPE,
        tenant: "tenant-a",
        revision: "binding-revision",
        text_sha256: proof(OWN).text_sha256,
        incoming: None,
    }
}

const BOTH: Selection = Selection {
    lead: true,
    check: true,
};

#[test]
fn untrusted_or_drifted_scope_never_reaches_the_workspace() {
    let input = raw(SCOPE);
    let reject = |_: &Scope<'_>, _: &str| panic!("unexpected workspace read");
    assert_eq!(submit(&input, None, reject), json!({}));
    for invalid in [
        Submission {
            tenant: "",
            ..receipt()
        },
        Submission {
            revision: "*",
            ..receipt()
        },
        Submission {
            text_sha256: [0; 32],
            ..receipt()
        },
    ] {
        assert_eq!(submit(&input, Some(invalid), reject), json!({}));
    }
    for current in [
        Scope {
            desktop_user: "second",
            ..SCOPE
        },
        Scope {
            account: "second",
            ..SCOPE
        },
        Scope {
            project: "second",
            ..SCOPE
        },
        Scope {
            directory: "/other",
            ..SCOPE
        },
        Scope {
            task: "second",
            ..SCOPE
        },
        Scope {
            work_kind: "second",
            ..SCOPE
        },
        Scope {
            thread: "second",
            ..SCOPE
        },
        Scope {
            turn: "second",
            ..SCOPE
        },
        Scope {
            grant_epoch: 5,
            ..SCOPE
        },
    ] {
        assert_eq!(
            submit(
                &input,
                Some(Submission {
                    current,
                    ..receipt()
                }),
                reject
            ),
            json!({})
        );
    }
    for directory in [
        "/",
        "relative",
        "/a//b",
        "/a/../b",
        r"C:\x\..\y",
        r"A项目",
        r"\\?\A项目",
    ] {
        let scope = Scope { directory, ..SCOPE };
        assert_eq!(
            submit(
                &raw(scope),
                Some(Submission {
                    scope,
                    current: scope,
                    ..receipt()
                }),
                reject
            ),
            json!({})
        );
    }
    for changed in [
        Scope {
            directory: "/another",
            ..SCOPE
        },
        Scope {
            thread: "another",
            ..SCOPE
        },
        Scope {
            turn: "another",
            ..SCOPE
        },
    ] {
        assert_eq!(submit(&raw(changed), Some(receipt()), reject), json!({}));
    }
}

#[test]
fn local_application_requires_an_unchanged_second_lookup() {
    for expected in [None, Some(Selection::default()), Some(BOTH)] {
        let mut reads = 0;
        let result = submit(&raw(SCOPE), Some(receipt()), |scope, prompt| {
            assert!(*scope == SCOPE);
            assert_eq!(prompt, OWN);
            reads += 1;
            if reads == 1 {
                Some(BOTH)
            } else {
                expected
            }
        });
        assert_eq!(reads, 2);
        if expected == Some(BOTH) {
            assert_eq!(
                result,
                json!({"hookSpecificOutput":{
                    "hookEventName":"UserPromptSubmit",
                    "additionalContext":"开头先给出是否建议合作的判断。\n单列没有官方依据的优惠。"
                }})
            );
        } else {
            assert_eq!(result, json!({}));
        }
    }
}

fn append(
    cursor: &mut Cursor,
    [header, start, context, response]: &[Vec<u8>; 4],
    recorded: &dyn Fn(&MessageKey<'_>) -> Option<bool>,
    commit: &mut dyn FnMut(&Source<'_>, &Cursor) -> bool,
) -> Value {
    let evidence = proof(OWN);
    let incoming = Incoming {
        snapshot: Snapshot {
            file_identity: "file-a",
            generation: SCOPE.grant_epoch,
            snapshot_confirmed: true,
            file_len: 501 + response.len() as u64,
            chunk_offset: 501,
            bytes: response,
        },
        cursor,
        header,
        start,
        context,
        message: evidence.message,
        retained_revision: evidence.revision,
        response_ms: evidence.response_ms,
        recorded,
        commit,
    };
    submit(
        &raw(SCOPE),
        Some(Submission {
            incoming: Some(incoming),
            ..receipt()
        }),
        |_, _| Some(BOTH),
    )
}

#[test]
fn resume_an_incomplete_tail_then_advance_only_after_atomic_readback() {
    let initial = Cursor::bind("file-a", SCOPE.grant_epoch, 501, Some(4)).unwrap();
    let mut cursor = initial.clone();
    let mut rows = encode(records(OWN));
    assert_eq!(rows[3].pop(), Some(b'\n'));
    let no_read = |_: &MessageKey<'_>| panic!("incomplete record reached lookup");
    let mut no_write = |_: &Source<'_>, _: &Cursor| panic!("unexpected commit");
    assert_eq!(
        append(&mut cursor, &rows, &no_read, &mut no_write),
        json!({})
    );
    rows[3].push(b'\n');
    for seen in [None, Some(true)] {
        assert_eq!(
            append(&mut cursor, &rows, &|_| seen, &mut no_write),
            json!({})
        );
    }
    let unseen = |_: &MessageKey<'_>| Some(false);
    assert_eq!(
        append(&mut cursor, &rows, &unseen, &mut |_, _| false),
        json!({})
    );
    assert_eq!(cursor, initial);
    let mut saved = None;
    let result = append(&mut cursor, &rows, &unseen, &mut |source, next| {
        assert!(source.scope == SCOPE);
        assert_eq!(source.key.message, proof(OWN).message);
        assert_eq!(source.revision, proof(OWN).revision);
        assert_eq!(source.ordinal, 7);
        saved = Some(next.clone());
        true
    });
    assert_ne!(result, json!({}));
    assert_eq!(Some(&cursor), saved.as_ref());
    assert_eq!(cursor.offset, 501 + rows[3].len() as u64);
    assert_eq!(cursor.accepted_ordinal, Some(7));
    assert_eq!(
        append(&mut cursor, &rows, &no_read, &mut no_write),
        json!({})
    );
    for mut stale in [
        Cursor {
            accepted_ordinal: Some(7),
            ..initial.clone()
        },
        Cursor {
            generation: 5,
            ..initial.clone()
        },
        Cursor {
            file_identity: "rotated".to_owned(),
            ..initial.clone()
        },
    ] {
        let before = stale.clone();
        assert_eq!(append(&mut stale, &rows, &unseen, &mut no_write), json!({}));
        assert_eq!(stale, before);
    }
}
