#![cfg(test)]
use super::*;

#[test]
fn test_codex_cost_complete_requires_cache_read_when_cache_price_differs() -> Result<(), AppError> {
    let db = Database::memory()?;
    let conn = lock_conn!(db.conn);
    conn.execute(
        "INSERT INTO model_pricing (
                model_id, display_name, input_cost_per_million, output_cost_per_million,
                cache_read_cost_per_million, cache_creation_cost_per_million
             ) VALUES
                ('codex-tiered', 'codex-tiered', '2.0', '8.0', '0.5', '0'),
                ('codex-flat', 'codex-flat', '2.0', '8.0', '2.0', '0')",
        [],
    )?;
    let mut cache = HashMap::new();
    let mut suspected = 0;
    let unreported_cache = DeltaTokens {
        input_reported: true,
        output_reported: true,
        cache_read_reported: false,
        input: 1000,
        cached_input: 0,
        output: 100,
    };
    let reported_cache = DeltaTokens {
        input_reported: true,
        output_reported: true,
        cache_read_reported: true,
        input: 1000,
        cached_input: 0,
        output: 100,
    };

    assert!(insert_codex_session_entry_on_conn(
        &conn,
        "codex:tiered-unreported",
        &unreported_cache,
        "codex-tiered",
        Some("s1"),
        Some("2026-10-02T03:00:00Z"),
        None,
        &mut suspected,
        &mut cache,
    )?);
    assert!(insert_codex_session_entry_on_conn(
        &conn,
        "codex:tiered-reported",
        &reported_cache,
        "codex-tiered",
        Some("s1"),
        Some("2026-10-02T03:00:01Z"),
        None,
        &mut suspected,
        &mut cache,
    )?);
    assert!(insert_codex_session_entry_on_conn(
        &conn,
        "codex:flat-unreported",
        &unreported_cache,
        "codex-flat",
        Some("s1"),
        Some("2026-10-02T03:00:02Z"),
        None,
        &mut suspected,
        &mut cache,
    )?);

    let complete = |id: &str| -> bool {
        conn.query_row(
            "SELECT cost_complete FROM proxy_request_logs WHERE request_id = ?1",
            [id],
            |r| r.get(0),
        )
        .unwrap()
    };
    assert!(!complete("codex:tiered-unreported"));
    assert!(complete("codex:tiered-reported"));
    assert!(complete("codex:flat-unreported"));
    Ok(())
}

#[test]
fn codex_replay_caches_enforce_bounded_capacity() {
    let mut caches = CodexReplayCaches::default();
    let timeline = test_timeline_with_events(0);
    let stamp = test_parent_file_stamp(1, 1);
    for i in 0..(MAX_CACHED_PARENT_TIMELINES + 32) {
        caches.insert_parent_timeline(
            PathBuf::from(format!("parent-{i}.jsonl")),
            stamp,
            Arc::clone(&timeline),
        );
    }
    assert_eq!(caches.parent_timelines.len(), MAX_CACHED_PARENT_TIMELINES);

    // 带非空事件的时间线必须受总字节预算约束，超预算时自动淘汰最旧条目
    let mut weighted_caches = CodexReplayCaches::default();
    for i in 0..40 {
        weighted_caches.insert_parent_timeline(
            PathBuf::from(format!("heavy-parent-{i}.jsonl")),
            stamp,
            test_timeline_with_events(4_000),
        );
        assert!(
            weighted_caches.cached_parent_timeline_bytes <= MAX_CACHED_PARENT_TIMELINE_BYTES,
            "cached bytes {} exceeded budget {}",
            weighted_caches.cached_parent_timeline_bytes,
            MAX_CACHED_PARENT_TIMELINE_BYTES
        );
    }
    assert!(weighted_caches.parent_timelines.len() < 40);

    // 超过单文件事件上限的时间线直接拒绝入缓存，且不破坏既有缓存
    let before_len = weighted_caches.parent_timelines.len();
    weighted_caches.insert_parent_timeline(
        PathBuf::from("oversized-parent.jsonl"),
        stamp,
        test_timeline_with_events(MAX_PARENT_TIMELINE_EVENTS + 1),
    );
    assert_eq!(weighted_caches.parent_timelines.len(), before_len);
    assert!(!weighted_caches
        .parent_timelines
        .contains_key(&PathBuf::from("oversized-parent.jsonl")));

    for i in 0..(MAX_CACHED_REPLAY_PREFIXES + 32) {
        caches.insert_replay_prefix(PathBuf::from(format!("child-{i}.jsonl")), 1, 1, 0);
    }
    assert_eq!(caches.replay_prefixes.len(), MAX_CACHED_REPLAY_PREFIXES);

    let wm = FileWatermark {
        modified_nanos: 1,
        size: 1,
    };
    for i in 0..(MAX_PENDING_ENTRIES + 32) {
        caches.insert_pending(
            PathBuf::from(format!("pending-{i}.jsonl")),
            PendingEntry {
                child: wm,
                parent: None,
                reason: PendingReason::MissingParent,
                parent_id: None,
                consecutive_unchanged: 1,
                last_used: 0,
            },
        );
    }
    assert_eq!(caches.pending.len(), MAX_PENDING_ENTRIES);

    for i in 0..(MAX_EMITTED_FINGERPRINTS + 32) {
        caches.record_emitted_fingerprint(format!("fp-{i}"));
    }
    assert_eq!(caches.emitted_fingerprints.len(), MAX_EMITTED_FINGERPRINTS);
    assert_eq!(
        caches.emitted_fingerprint_order.len(),
        MAX_EMITTED_FINGERPRINTS
    );
}

#[test]
fn parent_signatures_before_rejects_oversized_cutoff_working_set_explicitly() {
    use std::io::Write;
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("huge-parent.jsonl");
    let mut file = fs::File::create(&path).expect("create huge parent");
    let cutoff = DateTime::from_timestamp(1_700_050_000, 0).unwrap();
    let ts = "2023-11-14T22:13:20Z"; // 1_700_000_000 <= cutoff
    for i in 0..=(MAX_PARENT_TIMELINE_EVENTS + 4) {
        writeln!(
                file,
                r#"{{"timestamp":"{ts}","type":"event_msg","payload":{{"type":"token_count","info":{{"total_token_usage":{{"input_tokens":{i},"cached_input_tokens":0,"output_tokens":1,"total_tokens":{}}}}}}}}}"#,
                i + 1
            )
            .unwrap();
    }
    drop(file);

    let err = parent_signatures_before(&path, cutoff).expect_err(
        "oversized parent working set must fail explicitly rather than grow unboundedly",
    );
    assert_eq!(err, ParentLookupError::InvariantViolation);
}
