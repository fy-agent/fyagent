#![cfg(test)]
use super::*;

#[test]
fn local_day_joint_filters_share_breakdown_and_normalize_cache() -> Result<(), AppError> {
    let db = Database::memory()?;
    let day = NaiveDate::from_ymd_opt(2025, 5, 4).unwrap();
    let start = local_day_start(day)?;
    {
        let conn = lock_conn!(db.conn);
        let rows = [
            ("a", "codex", "model", "s1", start),
            ("b", "codex", "model", "s2", start + 1),
            ("c", "codex", "other", "s3", start + 2),
            ("d", "claude", "model", "s1", start + 2),
            ("e", "codex", "model", "s2", start - 1),
            (
                "f",
                "codex",
                "model",
                "s3",
                local_day_start(day.succ_opt().unwrap())?,
            ),
        ];
        for (id, app, model, session, ts) in rows {
            conn.execute("INSERT INTO proxy_request_logs(request_id,app_type,provider_id,model,pricing_model,data_source,session_id,
                    created_at,latency_ms,status_code,input_tokens,output_tokens,cache_read_tokens,cache_creation_tokens,input_token_semantics,total_cost_usd)
                    VALUES (?1,?2,'p','alias',?3,CASE ?2 WHEN 'codex' THEN 'codex_session' ELSE 'session_log' END,?4,?5,0,200,100,20,25,5,1,'0.5')",
                    params![id,app,model,session,ts])?;
        }
    }
    let d = db.usage_day_breakdown(&day.to_string(), Some("codex"), Some("model"))?;
    assert_eq!(d.summary.total_tokens.value, Some(240));
    assert_eq!(d.summary.input_tokens.value, Some(140));
    assert_eq!(d.summary.cache_hit_rate.value, Some(0.25));
    assert_eq!(d.summary.estimated_cost_usd.value, Some(1.0));
    assert_eq!(d.by_app.len(), 1);
    assert_eq!(d.by_model[0].model, "model");
    assert_eq!(d.top_sessions[0].session_id, "s1");
    assert_eq!(d.top_sessions[1].metrics.total_tokens.value, Some(120));
    assert!(d.session_coverage_reason.is_none());
    Ok(())
}

#[test]
fn idle_missing_stale_and_empty_session_are_distinct() -> Result<(), AppError> {
    let db = Database::memory()?;
    let now = Utc::now().timestamp_millis();
    {
        let conn = lock_conn!(db.conn);
        conn.execute("INSERT INTO usage_source_sync (app_type,readable,last_success_at_ms,scan_status) VALUES ('codex',1,?1,'complete')", [now])?;
        conn.execute(
                "INSERT INTO usage_source_sync (app_type,readable,last_success_at_ms,scan_status) VALUES ('claude',1,?1,'complete')",
                [now - STALE_AFTER_MS - 1],
            )?;
    }
    for days in [1, 7, 30] {
        let d = db.usage_dashboard(days, Some("codex"), None)?;
        assert_eq!(d.trends.len(), days as usize);
        assert_eq!(d.summary.total_tokens.value, Some(0));
        assert_eq!(
            d.summary.cache_hit_rate.reason.unwrap().code,
            "no_cacheable_input"
        );
        assert_eq!(d.sources[0].last_sync_completed_at, Some(now));
    }
    let unsupported = db.usage_dashboard(1, Some("workbuddy"), None)?;
    assert_eq!(
        unsupported.summary.total_tokens.reason.unwrap().code,
        "no_log_source"
    );
    let stale = db.usage_dashboard(7, Some("claude"), None)?;
    assert_eq!(stale.sources[0].availability, "stale");
    assert_eq!(
        stale.summary.total_tokens.reason.unwrap().code,
        "stale_reading"
    );
    let session = db.session_usage_detail("codex", "missing")?;
    assert_eq!(
        session.metrics.total_tokens.reason.unwrap().code,
        "session_usage_unavailable"
    );
    assert_eq!(session.legacy.total_requests, 0);
    assert!(db.usage_dashboard(5, None, None).is_err());
    assert!(db.usage_day_breakdown("invalid", None, None).is_err());
    Ok(())
}

#[test]
fn proxy_request_without_usage_preserves_count_only_and_free_multiplier_is_measured(
) -> Result<(), AppError> {
    let db = Database::memory()?;
    let now = Local::now();
    for (model, status, input_reported, output_reported, multiplier) in [
        ("success", 200, 0, 0, "1.0"),
        ("failure", 500, 0, 0, "1.0"),
        ("free", 200, 1, 1, "0.000"),
    ] {
        lock_conn!(db.conn).execute(
            "INSERT INTO proxy_request_logs(request_id,provider_id,app_type,model,
                created_at,latency_ms,status_code,input_reported,output_reported,cost_multiplier)
                VALUES (?1,'p','codex',?1,?2,1,?3,?4,?5,?6)",
            params![
                model,
                now.timestamp(),
                status,
                input_reported,
                output_reported,
                multiplier
            ],
        )?;
        let metrics = db.usage_dashboard(1, Some("codex"), Some(model))?.summary;
        assert_eq!(metrics.requests.value, Some(1));
        if model == "free" {
            assert_eq!(metrics.total_tokens.value, Some(0));
            assert_eq!(metrics.estimated_cost_usd.value, Some(0.0));
        } else {
            assert_eq!(
                metrics.total_tokens.reason.unwrap().code,
                "token_field_absent"
            );
            assert_eq!(metrics.input_tokens.value, None);
            assert_eq!(metrics.output_tokens.value, None);
            assert_eq!(metrics.estimated_cost_usd.value, None);
        }
    }
    assert!(db
        .usage_day_breakdown(&(now.date_naive() + Days::new(1)).to_string(), None, None)
        .is_err());
    Ok(())
}

#[test]
fn incomplete_fresh_input_denominator_and_idle_source_attribution() -> Result<(), AppError> {
    let db = Database::memory()?;
    let now = Utc::now();
    {
        let conn = lock_conn!(db.conn);
        conn.execute(
                "INSERT INTO usage_source_sync (app_type,readable,last_success_at_ms,scan_status) VALUES ('claude',1,?1,'complete')",
                [now.timestamp_millis()],
            )?;
        conn.execute("INSERT INTO proxy_request_logs(request_id,provider_id,app_type,model,data_source,input_tokens,output_tokens,
                cache_read_tokens,latency_ms,status_code,created_at) VALUES ('a','p','claude','m','session_log',100,3,20,0,200,?1)",[now.timestamp()])?;
    }
    let m = db.usage_dashboard(1, Some("claude-code"), None)?.summary;
    assert_eq!(m.cache_hit_rate.reason.unwrap().code, "cache_field_absent");
    let empty = db.usage_dashboard(1, None, Some("missing-model"))?.summary;
    assert_eq!(empty.requests.value, Some(0));
    assert_eq!(empty.source_ids, vec!["claude:session_log"]);
    Ok(())
}

#[test]
fn sessions_without_comparable_totals_follow_measured_sessions() -> Result<(), AppError> {
    let db = Database::memory()?;
    let now = Local::now();
    let conn = lock_conn!(db.conn);
    for (id, input, has_cache) in [("partial", 10000, false), ("measured", 1, true)] {
        conn.execute("INSERT INTO proxy_request_logs (request_id,provider_id,app_type,model,session_id,data_source,input_tokens,output_tokens,
                cache_read_reported,cache_creation_reported,latency_ms,status_code,created_at) VALUES (?1,'p','claude','m',?1,'session_log',?2,2,?3,?3,0,200,?4)",params![id,input,has_cache,now.timestamp()])?;
    }
    drop(conn);
    let day = db.usage_day_breakdown(&now.date_naive().to_string(), Some("claude"), None)?;
    assert_eq!(day.top_sessions[0].session_id, "measured");
    assert_eq!(day.top_sessions[1].metrics.total_tokens.value, None);
    assert_eq!(
        day.session_coverage_reason.unwrap().code,
        "session_ranking_incomplete"
    );
    Ok(())
}

#[test]
fn scan_outcomes_explain_why_an_empty_day_has_no_measured_zero() -> Result<(), AppError> {
    let db = Database::memory()?;
    let previous = Utc::now().timestamp_millis() - 60 * 60 * 1000;
    for (status, code) in [
        ("no_source", "no_log_source"),
        ("unmetered", "meter_not_reported"),
        ("scan_failed", "source_unreadable"),
        ("deferred", "scan_deferred"),
    ] {
        lock_conn!(db.conn).execute("INSERT OR REPLACE INTO usage_source_sync (app_type,readable,last_success_at_ms,scan_status) VALUES ('codex',0,?1,?2)",params![previous,status])?;
        let data = db.usage_dashboard(1, Some("codex"), None)?;
        assert_eq!(data.sources[0].availability, "unavailable");
        assert_eq!(data.sources[0].last_sync_completed_at, Some(previous));
        assert_eq!(data.summary.total_tokens.reason.unwrap().code, code);
    }
    Ok(())
}

#[test]
fn compaction_preserves_measured_cost_hit_rate_and_independent_token_evidence(
) -> Result<(), AppError> {
    let db = Database::memory()?;
    let day = Local::now().date_naive() - Days::new(65);
    let ts = local_day_start(day)? + 3600;
    {
        let conn = lock_conn!(db.conn);
        for (id, app, model, cache_read, reported_read, cost) in [
            ("c1", "codex", "complete", 25, 1, "0.4"),
            ("c2", "codex", "complete", 15, 1, "0.6"),
            ("c3", "codex", "inclusive", 0, 0, "0.1"),
            ("a1", "claude", "fresh", 0, 0, "0.1"),
        ] {
            conn.execute("INSERT INTO proxy_request_logs (request_id,provider_id,app_type,model,input_tokens,output_tokens,
                    input_token_semantics,cache_read_tokens,cache_read_reported,cache_creation_reported,total_cost_usd,
                    latency_ms,status_code,created_at) VALUES (?1,'p',?2,?3,100,10,1,?4,?5,0,?6,0,200,?7)",params![id,app,model,cache_read,reported_read,cost,ts])?;
        }
    }
    for retained in [false, true] {
        if retained {
            assert_eq!(db.rollup_and_prune(30)?, 4);
        }
        let read = |app, model| {
            db.usage_day_breakdown(&day.to_string(), Some(app), Some(model))
                .map(|d| d.summary)
        };
        let complete = read("codex", "complete")?;
        assert_eq!(complete.total_tokens.value, Some(220));
        assert_eq!(complete.cache_hit_rate.value, Some(0.2));
        assert_eq!(complete.estimated_cost_usd.value, Some(1.0));
        let inclusive = read("codex", "inclusive")?;
        assert_eq!(inclusive.total_tokens.value, Some(110));
        assert_eq!(inclusive.input_tokens.value, None);
        assert_eq!(inclusive.output_tokens.value, Some(10));
        let fresh = read("claude", "fresh")?;
        assert_eq!(fresh.input_tokens.value, Some(100));
        assert_eq!(fresh.output_tokens.value, Some(10));
        assert_eq!(fresh.total_tokens.value, None);
    }
    Ok(())
}

#[test]
fn v27_single_request_fresh_input_survives_read_and_incremental_rollup() -> Result<(), AppError> {
    let db = Database::memory()?;
    let day = Local::now().date_naive() - Days::new(2);
    let date = day.to_string();
    let ts = local_day_start(day)? + 3600;
    {
        let conn = lock_conn!(db.conn);
        for (app, model, requests, input) in [
            ("claude", "single", 1, 40),
            ("claude", "multiple", 2, 40),
            ("claude", "unknown-zero", 1, 0),
            ("codex", "unknown-cache", 1, 40),
        ] {
            // v27 archived normalized input but had no coverage columns.
            conn.execute("INSERT INTO usage_daily_rollups (date, app_type, provider_id, model,
                    request_count, input_tokens, input_token_semantics) VALUES (?1,?2,'p',?3,?4,?5,2)",
                    params![date, app, model, requests, input])?;
        }
    }
    let read = |app, model| {
        Ok::<_, AppError>(
            db.usage_day_breakdown(&date, Some(app), Some(model))?
                .summary
                .input_tokens
                .value,
        )
    };
    assert_eq!(read("claude", "single")?, Some(40));
    assert_eq!(
        db.usage_dashboard(7, Some("claude"), Some("single"))?
            .summary
            .input_tokens
            .value,
        Some(40)
    );
    assert_eq!(read("claude", "multiple")?, None);
    assert_eq!(read("claude", "unknown-zero")?, None);
    assert_eq!(read("codex", "unknown-cache")?, None);

    lock_conn!(db.conn).execute("INSERT INTO proxy_request_logs (request_id, app_type, provider_id, model,
            input_tokens, latency_ms, status_code, created_at) VALUES ('later','claude','p','single',7,0,200,?1)", [ts])?;
    assert_eq!(db.rollup_and_prune(1)?, 1);
    let merged = db
        .usage_day_breakdown(&date, Some("claude"), Some("single"))?
        .summary;
    assert_eq!(merged.requests.value, Some(2));
    assert_eq!(merged.input_tokens.value, Some(47));
    Ok(())
}

#[test]
fn missing_cache_and_incomplete_price_are_not_reported_as_zero() -> Result<(), AppError> {
    let db = Database::memory()?;
    let now = Local::now();
    {
        let conn = lock_conn!(db.conn);
        conn.execute("INSERT INTO proxy_request_logs(request_id,provider_id,app_type,model,data_source,session_id,input_tokens,
                created_at,latency_ms,status_code,cache_read_reported,output_reported,total_cost_usd) VALUES ('a','p','codex','m','codex_session','s1',10,?1,1,200,1,1,'0.2')",[now.timestamp()])?;
        conn.execute("INSERT INTO proxy_request_logs(request_id,provider_id,app_type,model,data_source,session_id,input_tokens,
                created_at,latency_ms,status_code,output_reported) VALUES ('b','p','codex','m','codex_session','s2',5,?1,1,200,1)",[now.timestamp()])?;
        conn.execute("INSERT INTO usage_daily_rollups (date,app_type,model,provider_id,input_tokens,request_count,total_cost_usd,input_reported,output_reported,total_reported)
                VALUES (?1,'codex','m','p',12,2,'0.5',2,2,2)",[now.date_naive().to_string()])?;
    }
    let s = db.session_usage_detail("codex", "s1")?;
    assert_eq!(s.metrics.cache_hit_rate.value, Some(0.0));
    assert_eq!(
        s.metrics.cache_creation_tokens.reason.unwrap().code,
        "cache_field_absent"
    );
    let d = db.usage_day_breakdown(&now.date_naive().to_string(), Some("codex"), Some("m"))?;
    assert_eq!(d.summary.total_tokens.value, Some(27));
    assert_eq!(
        d.summary.cache_hit_rate.reason.unwrap().code,
        "cache_field_absent"
    );
    assert_eq!(
        d.summary.estimated_cost_usd.reason.unwrap().code,
        "pricing_unavailable"
    );
    assert_eq!(d.top_sessions.len(), 2);
    assert_eq!(
        d.session_coverage_reason.unwrap().code,
        "session_id_unavailable"
    );
    assert_eq!(
        db.usage_dashboard(1, Some("codex"), Some("m"))?.trends[0]
            .metrics
            .total_tokens
            .value,
        Some(27)
    );
    Ok(())
}

#[test]
fn cache_inclusive_protocols_without_cache_creation_report_fresh_input() -> Result<(), AppError> {
    let db = Database::memory()?;
    let now = Local::now();
    {
        let conn = lock_conn!(db.conn);
        for (id, app, source, model, input, output, cache_read) in [
            ("g1", "grokbuild", "grok_session", "grok-4", 1000, 120, 400),
            ("m1", "gemini", "proxy", "gemini-2.5-pro", 800, 90, 300),
            ("c1", "codex", "proxy", "gpt-5.4", 600, 80, 200),
        ] {
            conn.execute(
                    "INSERT INTO proxy_request_logs(
                        request_id, provider_id, app_type, model, data_source,
                        input_tokens, output_tokens, cache_read_tokens, cache_creation_tokens,
                        input_token_semantics, input_reported, output_reported,
                        cache_read_reported, cache_creation_reported,
                        total_cost_usd, cost_complete, latency_ms, status_code, created_at
                     ) VALUES (?1, 'p', ?2, ?3, ?4, ?5, ?6, ?7, 0, 1, 1, 1, 1, 0, '0.25', 1, 10, 200, ?8)",
                    params![id, app, model, source, input, output, cache_read, now.timestamp()],
                )?;
        }
    }

    let grok = db.usage_dashboard(1, Some("grokbuild"), None)?.summary;
    assert_eq!(grok.input_tokens.value, Some(600));
    assert_eq!(grok.total_tokens.value, Some(1120));
    assert_eq!(grok.cache_hit_rate.value, Some(0.4));

    let gemini = db.usage_dashboard(1, Some("gemini"), None)?.summary;
    assert_eq!(gemini.input_tokens.value, Some(500));
    assert_eq!(gemini.total_tokens.value, Some(890));

    let codex = db.usage_dashboard(1, Some("codex"), None)?.summary;
    assert_eq!(codex.input_tokens.value, Some(400));
    assert_eq!(codex.total_tokens.value, Some(680));

    let all = db.usage_dashboard(1, None, None)?.summary;
    assert_eq!(all.input_tokens.value, Some(600 + 500 + 400));
    assert_eq!(all.output_tokens.value, Some(120 + 90 + 80));
    assert_eq!(all.total_tokens.value, Some(1120 + 890 + 680));
    assert_eq!(all.estimated_cost_usd.value, Some(0.75));
    Ok(())
}

#[test]
fn failed_proxy_errors_do_not_poison_valid_usage_metrics() -> Result<(), AppError> {
    let db = Database::memory()?;
    let now = Local::now();
    {
        let conn = lock_conn!(db.conn);
        conn.execute(
                "INSERT INTO proxy_request_logs(
                    request_id, provider_id, app_type, model, session_id, data_source,
                    input_tokens, output_tokens, cache_read_tokens, cache_creation_tokens,
                    input_token_semantics, input_reported, output_reported,
                    cache_read_reported, cache_creation_reported,
                    total_cost_usd, cost_complete, latency_ms, status_code, created_at
                 ) VALUES
                    ('ok-1', 'p', 'claude', 'claude-sonnet-4-6', 'sess-1', 'session_log', 100, 50, 200, 50, 2, 1, 1, 1, 1, '0.40', 1, 10, 200, ?1),
                    ('err-429', 'p', 'claude', 'claude-sonnet-4-6', NULL, 'proxy', 0, 0, 0, 0, 2, 0, 0, 0, 0, '0', 0, 5, 429, ?1)",
                [now.timestamp()],
            )?;
    }

    for days in [1, 7, 30] {
        let summary = db.usage_dashboard(days, Some("claude"), None)?.summary;
        assert_eq!(summary.requests.value, Some(2));
        assert_eq!(summary.total_tokens.value, Some(400));
        assert_eq!(summary.input_tokens.value, Some(100));
        assert_eq!(summary.output_tokens.value, Some(50));
        assert_eq!(summary.cache_read_tokens.value, Some(200));
        assert_eq!(summary.cache_creation_tokens.value, Some(50));
        assert_eq!(summary.estimated_cost_usd.value, Some(0.4));
        assert!(summary.cache_hit_rate.value.is_some());
    }

    let breakdown = db.usage_day_breakdown(&now.date_naive().to_string(), Some("claude"), None)?;
    assert_eq!(breakdown.summary.total_tokens.value, Some(400));
    assert_eq!(breakdown.top_sessions.len(), 1);
    assert_eq!(breakdown.top_sessions[0].session_id, "sess-1");
    assert!(breakdown.session_coverage_reason.is_none());
    Ok(())
}

#[test]
fn idle_readable_day_reports_zero_cost_and_cache_counts_but_no_hit_rate() -> Result<(), AppError> {
    let db = Database::memory()?;
    let now = Utc::now().timestamp_millis();
    lock_conn!(db.conn).execute(
        "INSERT INTO usage_source_sync (app_type, readable, last_success_at_ms, scan_status)
             VALUES ('claude', 1, ?1, 'complete')",
        [now],
    )?;
    let dash = db.usage_dashboard(7, Some("claude"), None)?;
    assert_eq!(dash.summary.requests.value, Some(0));
    assert_eq!(dash.summary.total_tokens.value, Some(0));
    assert_eq!(dash.summary.cache_creation_tokens.value, Some(0));
    assert_eq!(dash.summary.cache_read_tokens.value, Some(0));
    assert_eq!(dash.summary.estimated_cost_usd.value, Some(0.0));
    assert_eq!(
        dash.summary.cache_hit_rate.reason.unwrap().code,
        "no_cacheable_input"
    );
    for trend in dash.trends {
        assert_eq!(trend.metrics.estimated_cost_usd.value, Some(0.0));
        assert_eq!(trend.metrics.cache_read_tokens.value, Some(0));
        assert_eq!(trend.metrics.cache_creation_tokens.value, Some(0));
    }
    Ok(())
}

#[test]
fn proxy_takeover_sessions_appear_in_session_detail_and_top_sessions() -> Result<(), AppError> {
    let db = Database::memory()?;
    let now = Local::now();
    {
        let conn = lock_conn!(db.conn);
        conn.execute(
                "INSERT INTO proxy_request_logs(
                    request_id, provider_id, app_type, model, session_id, data_source,
                    input_tokens, output_tokens, cache_read_tokens, cache_creation_tokens,
                    input_token_semantics, input_reported, output_reported,
                    cache_read_reported, cache_creation_reported,
                    total_cost_usd, cost_complete, latency_ms, status_code, created_at
                 ) VALUES
                    ('session:msg_1', 'p', 'claude', 'claude-sonnet-4-6', 'claude-sess-1', 'proxy', 100, 40, 200, 20, 2, 1, 1, 1, 1, '0.30', 1, 10, 200, ?1),
                    ('proxy-codex-1', 'p', 'codex', 'gpt-5.4', 'codex_thread-abc', 'proxy', 500, 50, 200, 0, 1, 1, 1, 1, 0, '0.20', 1, 10, 200, ?1),
                    ('proxy-codex-synth', 'p', 'codex', 'gpt-5.4', 'random-uuid-not-prefixed', 'proxy', 100, 10, 0, 0, 1, 1, 1, 1, 0, '0.05', 1, 10, 200, ?1)",
                [now.timestamp()],
            )?;
    }

    let claude_detail = db.session_usage_detail("claude", "claude-sess-1")?;
    assert_eq!(claude_detail.metrics.requests.value, Some(1));
    assert_eq!(claude_detail.metrics.total_tokens.value, Some(360));
    assert_eq!(claude_detail.legacy.total_requests, 1);

    let codex_detail = db.session_usage_detail("codex", "thread-abc")?;
    assert_eq!(codex_detail.metrics.requests.value, Some(1));
    assert_eq!(codex_detail.metrics.input_tokens.value, Some(300));
    assert_eq!(codex_detail.metrics.total_tokens.value, Some(550));
    assert_eq!(codex_detail.legacy.total_requests, 1);

    let breakdown = db.usage_day_breakdown(&now.date_naive().to_string(), None, None)?;
    let session_ids: Vec<(String, String)> = breakdown
        .top_sessions
        .iter()
        .map(|s| (s.app_type.clone(), s.session_id.clone()))
        .collect();
    assert_eq!(
        session_ids,
        vec![
            ("codex".to_string(), "thread-abc".to_string()),
            ("claude".to_string(), "claude-sess-1".to_string()),
        ]
    );
    assert_eq!(
        breakdown.session_coverage_reason.unwrap().code,
        "session_id_unavailable"
    );
    Ok(())
}

#[test]
fn unsupported_and_unreadable_sources_report_source_reason_before_missing_session(
) -> Result<(), AppError> {
    let db = Database::memory()?;
    for app in ["hermes", "openclaw"] {
        let detail = db.session_usage_detail(app, "any-session")?;
        assert_eq!(
            detail.metrics.total_tokens.reason.unwrap().code,
            "no_log_source"
        );
    }
    lock_conn!(db.conn).execute(
        "INSERT INTO usage_source_sync (app_type, readable, last_success_at_ms, scan_status)
             VALUES ('claude', 0, NULL, 'scan_failed')",
        [],
    )?;
    let failed = db.session_usage_detail("claude", "any-session")?;
    assert_eq!(
        failed.metrics.total_tokens.reason.unwrap().code,
        "source_unreadable"
    );
    Ok(())
}

#[test]
fn model_filter_matches_case_insensitive_substring_and_escapes_wildcards() -> Result<(), AppError> {
    let db = Database::memory()?;
    let now = Local::now();
    {
        let conn = lock_conn!(db.conn);
        for (id, model) in [
            ("m1", "claude-sonnet-4-6"),
            ("m2", "gpt-5.4"),
            ("m3", "gpt_5%literal"),
        ] {
            conn.execute(
                    "INSERT INTO proxy_request_logs(
                        request_id, provider_id, app_type, model, data_source,
                        input_tokens, output_tokens, cache_read_tokens, cache_creation_tokens,
                        input_reported, output_reported, cache_read_reported, cache_creation_reported,
                        total_cost_usd, cost_complete, latency_ms, status_code, created_at
                     ) VALUES (?1, 'p', 'claude', ?2, 'session_log', 10, 5, 0, 0, 1, 1, 1, 1, '0.1', 1, 1, 200, ?3)",
                    params![id, model, now.timestamp()],
                )?;
        }
    }

    let sonnet = db.usage_dashboard(1, None, Some("SONNET"))?.summary;
    assert_eq!(sonnet.requests.value, Some(1));
    assert_eq!(sonnet.total_tokens.value, Some(15));

    let literal = db.usage_dashboard(1, None, Some("gpt_5%"))?.summary;
    assert_eq!(literal.requests.value, Some(1));
    assert_eq!(literal.total_tokens.value, Some(15));
    Ok(())
}

#[test]
fn rolled_up_429_does_not_poison_summary_and_generated_claude_ids_stay_out_of_top_sessions(
) -> Result<(), AppError> {
    let db = Database::memory()?;
    let now = Local::now();
    let old_ts = now.timestamp() - 5 * 86400;
    {
        let conn = lock_conn!(db.conn);
        // Rollup day containing 1 healthy request + 1 unmetered 429.
        conn.execute(
                "INSERT INTO proxy_request_logs(
                    request_id, provider_id, app_type, model, data_source, session_id,
                    input_tokens, output_tokens, cache_read_tokens, cache_creation_tokens,
                    input_reported, output_reported, cache_read_reported, cache_creation_reported,
                    total_cost_usd, cost_complete, latency_ms, status_code, created_at
                 ) VALUES
                   ('old-ok', 'p1', 'claude', 'claude-sonnet-4-6', 'proxy', 'claude-real-sess',
                    100, 40, 20, 10, 1, 1, 1, 1, '0.25', 1, 100, 200, ?1),
                   ('old-429', 'p1', 'claude', 'claude-sonnet-4-6', 'proxy', 'fygen_11111111-2222-3333-4444-555555555555',
                    0, 0, 0, 0, 0, 0, 0, 0, '0', 0, 50, 429, ?2),
                   ('recent-gen', 'p1', 'claude', 'claude-sonnet-4-6', 'proxy', 'fygen_aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee',
                    50, 20, 0, 0, 1, 1, 1, 1, '0.10', 1, 80, 200, ?3),
                   ('recent-client', 'p1', 'claude', 'claude-sonnet-4-6', 'proxy', 'client-sess-99',
                    50, 20, 0, 0, 1, 1, 1, 1, '0.10', 1, 80, 200, ?3)",
                params![old_ts, old_ts + 1, now.timestamp()],
            )?;
    }
    assert_eq!(db.rollup_and_prune(3)?, 2);

    let dash = db.usage_dashboard(7, Some("claude"), None)?;
    assert_eq!(dash.summary.requests.value, Some(4));
    assert_eq!(dash.summary.total_tokens.value, Some(310));
    assert_eq!(dash.summary.estimated_cost_usd.value, Some(0.45));

    let today = now.format("%Y-%m-%d").to_string();
    let breakdown = db.usage_day_breakdown(&today, Some("claude"), None)?;
    let session_ids: Vec<&str> = breakdown
        .top_sessions
        .iter()
        .map(|s| s.session_id.as_str())
        .collect();
    assert_eq!(session_ids, vec!["client-sess-99"]);
    Ok(())
}
