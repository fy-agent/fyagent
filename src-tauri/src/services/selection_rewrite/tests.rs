use super::*;

fn focus() -> Focus {
    Focus {
        window_id: "main".into(),
        epoch: 2,
        focused: true,
        safe_input: true,
    }
}

fn source() -> Source {
    Source {
        source_id: "local".into(),
        revision: "pinned-1".into(),
        model: "本地模型".into(),
        billing: "本机运行".into(),
    }
}

fn selection() -> SelectionRequest {
    SelectionRequest {
        text: "前🙂原文后".into(),
        document_revision: 0,
        start: 1,
        end: 5,
    }
}

fn confirmation(review: &Review) -> ConfirmRequest {
    ConfirmRequest {
        draft_id: review.draft_id.clone(),
        draft_version: review.draft_version,
        document_revision: review.document_revision,
        start: 1,
        end: 5,
    }
}

fn preview() -> (SelectionRewrite, ReplaceRequest) {
    let mut state = SelectionRewrite::default();
    let review = state.prepare(focus(), selection(), source()).unwrap();
    assert_eq!(review.original, "🙂原文");
    let delivery = state
        .begin(focus(), confirmation(&review), &source())
        .unwrap();
    assert_eq!(delivery.selection(), "🙂原文");
    let saved = state.finish(delivery, Ok("新版".into())).unwrap();
    assert_eq!(saved.text, "前🙂原文后");
    let request = ReplaceRequest {
        action_id: uuid::Uuid::new_v4().to_string(),
        draft_id: review.draft_id,
        draft_version: review.draft_version,
        document_revision: review.document_revision,
        start: 1,
        end: 5,
    };
    (state, request)
}

#[test]
fn protected_unfocused_partial_surrogate_and_empty_never_capture() {
    let mut state = SelectionRewrite::default();
    for denied in [
        Focus {
            safe_input: false,
            ..focus()
        },
        Focus {
            focused: false,
            ..focus()
        },
    ] {
        assert!(state.prepare(denied, selection(), source()).is_err());
    }
    for (start, end) in [(2, 5), (1, 2), (2, 2), (5, 1), (1, 12)] {
        assert!(state
            .prepare(
                focus(),
                SelectionRequest {
                    start,
                    end,
                    ..selection()
                },
                source()
            )
            .is_err());
    }
    assert!(state.snapshot().text.is_empty());
}

#[test]
fn no_auto_replace_and_duplicate_confirmation_does_not_write_twice() {
    let (mut state, request) = preview();
    let applied = state.replace(focus(), request.clone()).unwrap();
    assert_eq!(applied.text, "前新版后");
    let duplicate = state.replace(focus(), request.clone()).unwrap();
    assert_eq!(duplicate.document_revision, applied.document_revision);
    let undo = UndoRequest {
        action_id: uuid::Uuid::new_v4().to_string(),
        replace_action_id: request.action_id.clone(),
        document_revision: applied.document_revision,
    };
    let restored = state.undo(focus(), undo.clone()).unwrap();
    assert_eq!(restored.text, "前🙂原文后");
    assert_eq!(
        state.undo(focus(), undo).unwrap().document_revision,
        restored.document_revision
    );
    assert!(state.replace(focus(), request).is_err());
}

#[test]
fn refocused_window_and_changed_selection_are_copy_only() {
    let (mut state, request) = preview();
    assert!(state
        .replace(
            Focus {
                epoch: 4,
                ..focus()
            },
            request.clone()
        )
        .is_err());
    assert!(state.replace(focus(), request).is_err());
    let copy = state.snapshot();
    assert_eq!(copy.text, "前🙂原文后");
    assert_eq!(copy.draft.unwrap().proposed, "新版");
    let (mut state, mut request) = preview();
    request.start = 3;
    assert!(state.replace(focus(), request).is_err());
}

#[test]
fn restart_discards_consent_but_preserves_the_copy() {
    let (state, request) = preview();
    let bytes = serde_json::to_vec(&state.checkpoint()).unwrap();
    let mut restarted = SelectionRewrite::restore(serde_json::from_slice(&bytes).unwrap()).unwrap();
    assert_eq!(restarted.snapshot().draft.unwrap().proposed, "新版");
    assert!(restarted.replace(focus(), request).is_err());
}

#[test]
fn safety_failure_consumes_permission_even_if_focus_reporting_recovers() {
    let (mut state, request) = preview();
    assert!(matches!(
        state.replace(
            Focus {
                safe_input: false,
                ..focus()
            },
            request.clone()
        ),
        Err(RewriteError::UnsafeInput)
    ));
    assert!(state.replace(focus(), request).is_err());
    assert_eq!(state.snapshot().text, "前🙂原文后");
}

#[test]
fn changed_provider_revision_scope_and_expired_allowance_never_send() {
    let mut state = SelectionRewrite::default();
    let review = state.prepare(focus(), selection(), source()).unwrap();
    let changed = Source {
        revision: "pinned-2".into(),
        ..source()
    };
    assert!(matches!(
        state.begin(focus(), confirmation(&review), &changed),
        Err(RewriteError::SourceChanged)
    ));
    assert!(state
        .begin(focus(), confirmation(&review), &source())
        .is_err());
    let mut updated = selection();
    updated.document_revision = review.document_revision;
    let review = state.prepare(focus(), updated, source()).unwrap();
    state.grant.as_mut().unwrap().expires = Instant::now();
    assert!(matches!(
        state.begin(focus(), confirmation(&review), &source()),
        Err(RewriteError::Expired)
    ));
    assert!(state.snapshot().pending_id.is_none());
}

#[test]
fn a_send_with_lost_response_is_not_reissued_or_hidden_by_an_edit() {
    let mut state = SelectionRewrite::default();
    let review = state.prepare(focus(), selection(), source()).unwrap();
    let delivery = state
        .begin(focus(), confirmation(&review), &source())
        .unwrap();
    let interrupted = state.checkpoint();
    assert!(matches!(
        state.begin(focus(), confirmation(&review), &source()),
        Err(RewriteError::PendingVerification)
    ));
    assert!(matches!(
        state.finish(delivery, Err(RewriteError::PendingVerification)),
        Err(RewriteError::PendingVerification)
    ));
    for saved in [interrupted, state.checkpoint()] {
        let mut resumed = SelectionRewrite::restore(saved).unwrap();
        let local = resumed.snapshot();
        assert_eq!(local.pending_id.as_deref(), Some(review.draft_id.as_str()));
        assert!(matches!(
            resumed.prepare(focus(), selection(), source()),
            Err(RewriteError::PendingVerification)
        ));
        let acknowledgment = |text: String, acknowledge_pending_id: Option<String>| SaveRequest {
            text,
            document_revision: local.document_revision,
            acknowledge_pending_id,
        };
        assert!(resumed
            .save(focus(), acknowledgment(local.text.clone(), None))
            .is_err());
        assert!(resumed
            .save(
                focus(),
                acknowledgment("改写正文".into(), local.pending_id.clone())
            )
            .is_err());
        let result = resumed
            .save(focus(), acknowledgment(local.text, local.pending_id))
            .unwrap();
        assert!(result.pending_id.is_none());
        assert!(resumed
            .begin(focus(), confirmation(&review), &source())
            .is_err());
    }
}

#[test]
fn local_edits_invalidate_even_when_the_same_text_returns() {
    let (mut state, request) = preview();
    let save = |text: &str, document_revision| SaveRequest {
        text: text.into(),
        document_revision,
        acknowledge_pending_id: None,
    };
    let old = state.snapshot();
    let edited = state
        .save(focus(), save("临时正文", old.document_revision))
        .unwrap();
    assert!(matches!(
        state.save(focus(), save("过时输入", old.document_revision)),
        Err(RewriteError::Stale)
    ));
    state
        .save(focus(), save(&old.text, edited.document_revision))
        .unwrap();
    assert!(state.replace(focus(), request).is_err());
    assert_eq!(state.snapshot().text, old.text);
    assert_eq!(state.snapshot().draft.unwrap().proposed, "新版");
}

#[test]
fn host_errors_and_invalid_results_never_create_a_preview_or_retry_grant() {
    for reason in [
        RewriteError::Offline,
        RewriteError::NeedsAuth,
        RewriteError::Unavailable,
        RewriteError::Failed,
        RewriteError::InvalidResult,
    ] {
        let mut state = SelectionRewrite::default();
        let review = state.prepare(focus(), selection(), source()).unwrap();
        let delivery = state
            .begin(focus(), confirmation(&review), &source())
            .unwrap();
        let result = if reason == RewriteError::InvalidResult {
            Ok("  ".into())
        } else {
            Err(reason)
        };
        assert!(matches!(state.finish(delivery,result),Err(code) if code==reason));
        assert!(state.snapshot().draft.is_none());
        assert!(state.snapshot().pending_id.is_none());
        assert!(state
            .begin(focus(), confirmation(&review), &source())
            .is_err());
    }
}

#[test]
fn changed_version_window_digest_or_range_cannot_redirect_replacement() {
    for attempt in 0..5 {
        let (mut state, mut request) = preview();
        let mut host = focus();
        match attempt {
            0 => request.draft_version += 1,
            1 => request.document_revision += 1,
            2 => host.window_id = "other".into(),
            3 => state.preview.as_mut().unwrap().digest = [0; 32],
            _ => state.preview.as_mut().unwrap().expires = Instant::now(),
        }
        assert!(state.replace(host, request).is_err());
        assert_eq!(state.snapshot().text, "前🙂原文后");
        assert_eq!(state.snapshot().draft.unwrap().proposed, "新版");
    }
}

#[test]
fn wire_scope_rejects_injected_authority_and_bad_persistent_data() {
    let hostile =
        serde_json::json!({"text":"正文","documentRevision":0,"start":0,"end":2,"safeInput":true});
    assert!(serde_json::from_value::<SelectionRequest>(hostile).is_err());
    let (state, _) = preview();
    let mut persisted = serde_json::to_value(state.checkpoint()).unwrap();
    let encoded = persisted.to_string();
    for private in [
        "windowId",
        "safeInput",
        "focusEpoch",
        "selectionDigest",
        "pinned-1",
        "sourceId",
        "expires",
    ] {
        assert!(!encoded.contains(private));
    }
    persisted["snapshot"]["draft"]["proposed"] = " ".into();
    assert!(matches!(
        SelectionRewrite::restore(serde_json::from_value(persisted).unwrap()),
        Err(RewriteError::Storage)
    ));
}
