use super::*;

const FILE: Target = Target::Agents;
const BEGIN: &str = "<!-- fyagent:managed:start -->";
const END: &str = "<!-- fyagent:managed:end -->";

fn document(body: &str) -> Vec<u8> {
    format!("手写甲\n{BEGIN}\n{body}\n{END}\n手写乙").into_bytes()
}

fn sync<'a>(base: &'a [u8], proposed: &'a [u8]) -> Request<'a> {
    Request::Sync {
        base: Some(base),
        proposed,
    }
}

#[test]
fn closed_target_names_never_accept_paths_or_near_matches() {
    for target in [Target::Agents, Target::Claude] {
        assert_eq!(Target::from_filename(target.filename()), Some(target));
    }
    for value in [
        "agents.md",
        "CLAUDE.MD",
        "AGENTS.md ",
        "rules/AGENTS.md",
        "../CLAUDE.md",
        "AGENTS.md\0",
        "README.md",
    ] {
        assert_eq!(Target::from_filename(value), None);
    }
}

#[test]
fn every_transition_requires_its_own_consent_and_exact_file_identity() {
    let file = document("old");
    for (input, request, required) in [
        (None, Request::Bind { proposed: b"new" }, Consent::Bind),
        (
            Some(file.as_slice()),
            Request::Bind { proposed: b"old" },
            Consent::Bind,
        ),
        (Some(file.as_slice()), sync(b"old", b"new"), Consent::Sync),
        (
            Some(file.as_slice()),
            Request::Withdraw { base: Some(b"old") },
            Consent::Withdraw,
        ),
    ] {
        for consent in [
            Consent::None,
            Consent::Bind,
            Consent::Sync,
            Consent::Withdraw,
        ] {
            if consent != required {
                let review = preview(FILE, input, request).unwrap();
                assert!(matches!(
                    review.apply(FILE, input, consent),
                    Err(BlockError::Unauthorized)
                ));
            }
        }
        let review = preview(FILE, input, request).unwrap();
        assert!(review.apply(Target::Claude, input, required).is_err());
        let review = preview(FILE, input, request).unwrap();
        assert!(review.apply(FILE, Some(b""), required).is_err());
        let mut changed = file.clone();
        changed.extend_from_slice(b"\nother");
        let review = preview(FILE, input, request).unwrap();
        assert!(review.apply(FILE, Some(&changed), required).is_err());
    }
}

#[test]
fn first_binding_roundtrips_every_handwritten_byte_including_bom_and_no_final_newline() {
    for target in [Target::Agents, Target::Claude] {
        for original in [
            "",
            "\u{feff}",
            "规则",
            "\u{feff}末行",
            "a\nb\n",
            "a\r\nb\r\n",
            "a\rb\r",
            "\u{feff}a\r\n \tb  ",
            "\r\n\n\r\n",
        ] {
            let current = Some(original.as_bytes());
            let plan = preview(
                target,
                current,
                Request::Bind {
                    proposed: b"first\nsecond",
                },
            )
            .unwrap();
            assert_eq!(plan.status(), Status::Bind);
            assert!(plan.managed().is_none());
            let applied = plan.apply(target, current, Consent::Bind).unwrap();
            let next = applied.next.as_deref().unwrap();
            assert_eq!(
                next.starts_with(&[0xef, 0xbb, 0xbf]),
                original.starts_with('\u{feff}')
            );
            let undo = preview(
                target,
                Some(next),
                Request::Withdraw {
                    base: applied.base.as_deref(),
                },
            )
            .unwrap();
            assert_eq!(undo.status(), Status::Withdraw);
            assert_eq!(undo.managed(), applied.base.as_deref());
            let removed = undo.apply(target, Some(next), Consent::Withdraw).unwrap();
            assert_eq!(removed.next.as_deref(), current);
            assert!(removed.base.is_none());
        }
    }
}

#[test]
fn a_divergent_preexisting_block_cannot_be_taken_over_by_rebinding() {
    let file = document("team");
    let current = Some(file.as_slice());
    let plan = preview(FILE, current, Request::Bind { proposed: b"mine" }).unwrap();
    assert_eq!(plan.status(), Status::Import);
    assert_eq!(plan.managed(), Some(b"team".as_slice()));
    assert!(plan.apply(FILE, current, Consent::Bind).is_err());
    let plan = preview(FILE, current, Request::Bind { proposed: b"team" }).unwrap();
    assert_eq!(plan.status(), Status::Adopt);
    let adopted = plan.apply(FILE, current, Consent::Bind).unwrap();
    assert_eq!(adopted.base.as_deref(), Some(b"team".as_slice()));
    assert!(adopted.next.is_none());
}

#[test]
fn three_way_cases_preserve_the_latest_handwriting_and_never_overwrite_conflict_or_import() {
    for (current_body, proposed, status) in [
        ("base", "base", Status::Unchanged),
        ("base", "mine", Status::Update),
        ("theirs", "base", Status::Import),
        ("same", "same", Status::Unchanged),
        ("theirs", "mine", Status::Conflict),
    ] {
        let file = document(current_body);
        let current = Some(file.as_slice());
        let plan = preview(FILE, current, sync(b"base", proposed.as_bytes())).unwrap();
        assert_eq!(plan.status(), status);
        assert_eq!(plan.managed(), Some(current_body.as_bytes()));
        let applied = plan.apply(FILE, current, Consent::Sync);
        match status {
            Status::Conflict | Status::Import => assert!(applied.is_err()),
            Status::Update => assert_eq!(applied.unwrap().next, Some(document("mine"))),
            _ => {
                let result = applied.unwrap();
                assert!(result.next.is_none());
                assert_eq!(result.base.as_deref(), Some(current_body.as_bytes()));
            }
        }
    }
}

#[test]
fn no_baseline_or_missing_block_stops_sync_and_withdrawal() {
    let existing = document("base");
    for request in [
        Request::Sync {
            base: None,
            proposed: b"mine",
        },
        Request::Withdraw { base: None },
    ] {
        assert!(matches!(
            preview(FILE, Some(&existing), request),
            Err(BlockError::MissingBase)
        ));
    }
    for request in [
        sync(b"base", b"mine"),
        Request::Withdraw {
            base: Some(b"base"),
        },
    ] {
        for current in [None, Some(b"manual".as_slice())] {
            assert!(matches!(
                preview(FILE, current, request),
                Err(BlockError::MissingBlock)
            ));
        }
    }
    let review = preview(
        FILE,
        Some(&existing),
        Request::Withdraw {
            base: Some(b"gone"),
        },
    )
    .unwrap();
    assert_eq!(review.status(), Status::Conflict);
    assert!(review
        .apply(FILE, Some(&existing), Consent::Withdraw)
        .is_err());
}

#[test]
fn preserve_marker_terminators_and_unmanaged_mixed_newlines() {
    let prefix = format!("\u{feff}前缀 \t\n{BEGIN}\r\n");
    let suffix = format!("{END}\r\n\r\n末尾 \t\n");
    let file = format!("{prefix}old\r\n{suffix}");
    let current = Some(file.as_bytes());
    let applied = preview(FILE, current, sync(b"old", b"first\nsecond"))
        .unwrap()
        .apply(FILE, current, Consent::Sync)
        .unwrap();
    assert_eq!(
        applied.next,
        Some(format!("{prefix}first\r\nsecond\r\n{suffix}").into_bytes())
    );
    assert_eq!(applied.base.as_deref(), Some(b"first\r\nsecond".as_slice()));
}

#[test]
fn nested_duplicate_reversed_inline_damaged_and_embedded_markers_are_not_ownership() {
    let pair = format!("{BEGIN}\nkeep\n{END}");
    for text in [
        BEGIN.into(),
        END.into(),
        format!("{END}\n{BEGIN}"),
        format!("{pair}\n{pair}"),
        format!("{BEGIN}\n{pair}\n{END}"),
        format!("> {pair}"),
        format!(" {pair}"),
        format!("{pair} "),
        format!("<!-- FYAGENT:MANAGED:START -->\n{pair}"),
        format!("<!-- fyagent:mana\u{200b}ged:end -->\n{pair}"),
        format!("<!--fyagent:managed:start-->\n{pair}"),
        format!("~~~example\n{pair}\n~~~"),
        format!("<!-- other\n{pair}\n-->"),
        format!("<PRE class='a'>\n{pair}\n</PRE>"),
    ] {
        for request in [
            Request::Bind { proposed: b"rules" },
            sync(b"keep", b"mine"),
            Request::Withdraw {
                base: Some(b"keep"),
            },
        ] {
            assert!(
                preview(FILE, Some(text.as_bytes()), request).is_err(),
                "accepted {text:?}"
            );
        }
    }
}

#[test]
fn proposed_input_must_not_smuggle_a_second_bootstrap_or_hide_an_end_marker() {
    let current = document("old");
    for value in [
        b"".as_slice(),
        b"  ",
        b"\0",
        b"\xff",
        BEGIN.as_bytes(),
        END.as_bytes(),
        b"raw <!--fyagent:managed:end-->",
        b"<!-- left open",
        b"~~~",
        b"<script>",
    ] {
        for request in [Request::Bind { proposed: value }, sync(b"old", value)] {
            let file = if matches!(request, Request::Bind { .. }) {
                None
            } else {
                Some(current.as_slice())
            };
            assert!(preview(FILE, file, request).is_err());
        }
    }
}

#[test]
fn text_examples_are_never_authoritative_boundaries() {
    for (opener, closer) in [
        ("\u{60}\u{60}\u{60}markdown", "\u{60}\u{60}\u{60}"),
        ("  ~~~~md", "~~~~"),
        ("<!-- example", "-->"),
        ("<code>", "</code>"),
        ("<textarea disabled>", "</textarea>"),
        ("<![CDATA[", "]]>"),
    ] {
        let current = format!("{opener}\n{BEGIN}\nrules\n{END}\n{closer}\n");
        assert!(
            matches!(
                preview(FILE, Some(current.as_bytes()), sync(b"rules", b"mine")),
                Err(BlockError::Malformed)
            ),
            "accepted {opener}"
        );
    }
    for input in [
        "<!-- fyagent:manaed:start -->",
        "<!-- fiagent:managed:end -->",
        "~~~~md\n",
        "<!-- broken\n",
    ] {
        assert!(
            preview(
                FILE,
                Some(input.as_bytes()),
                Request::Bind { proposed: b"new" }
            )
            .is_err(),
            "accepted {input}"
        );
    }
}

#[test]
fn ordinary_handwritten_prose_and_balanced_examples_stay_untouched() {
    let original = b"FyAgent managed the notes.\n<!-- unrelated -->\n~~~sh\necho done\n~~~\n";
    let plan = preview(
        FILE,
        Some(original),
        Request::Bind {
            proposed: b"~~~rs\nfn main() {}\n~~~",
        },
    )
    .unwrap();
    let result = plan.apply(FILE, Some(original), Consent::Bind).unwrap();
    assert!(result.next.unwrap().starts_with(original));
}

#[test]
fn update_and_withdraw_preserve_both_sides_and_all_structural_line_endings() {
    for first in ["\n", "\r\n", "\r"] {
        for last in ["\n", "\r\n", "\r"] {
            for ending in ["\n", "\r\n", "\r", ""] {
                let before = "\u{feff}页首🙂  \t\r\n\n";
                let after = if ending.is_empty() { "" } else { "末尾  \t" };
                let source = format!("{before}{BEGIN}{first}old{last}{END}{ending}{after}");
                let current = Some(source.as_bytes());
                let applied = preview(FILE, current, sync(b"old", b"A\nB"))
                    .unwrap()
                    .apply(FILE, current, Consent::Sync)
                    .unwrap();
                let expected = format!("{before}{BEGIN}{first}A{first}B{last}{END}{ending}{after}");
                assert_eq!(applied.next.as_deref(), Some(expected.as_bytes()));
                let current = applied.next.as_deref();
                let review = preview(
                    FILE,
                    current,
                    Request::Withdraw {
                        base: applied.base.as_deref(),
                    },
                )
                .unwrap();
                let removed = review.apply(FILE, current, Consent::Withdraw).unwrap();
                assert_eq!(removed.next, Some(format!("{before}{after}").into_bytes()));
            }
        }
    }
}

#[test]
fn absent_empty_and_unreadable_inputs_do_not_share_ownership() {
    let request = Request::Bind { proposed: b"rules" };
    let plan = preview(FILE, None, request).unwrap();
    assert!(matches!(
        plan.apply(FILE, Some(b""), Consent::Bind),
        Err(BlockError::Stale)
    ));
    let plan = preview(FILE, Some(b""), request).unwrap();
    assert!(matches!(
        plan.apply(FILE, None, Consent::Bind),
        Err(BlockError::Stale)
    ));
    for bad in [
        b"\xff\xfeX\0".as_slice(),
        b"\0",
        b"\x80",
        b"<!-- fyagent:\nmanaged:start -->",
    ] {
        assert!(matches!(
            preview(FILE, Some(bad), request),
            Err(BlockError::Malformed)
        ));
    }
}
