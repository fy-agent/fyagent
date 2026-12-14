use super::super::capability_list::{UnknownReason, ESTIMATOR_VERSION};
use super::*;

const NOW: i64 = 1_800_000_000_000;
const LIMITS: Limits = Limits {
    project: 1000,
    global: 2000,
    max_age_ms: 1000,
};

fn report(source_id: &str, cost: u32) -> ProbeReport {
    ProbeReport {
        target_id: source_id.into(),
        source_digest: "1".repeat(64),
        tool_count: Some(1),
        pagination_complete: true,
        schema_digest: Some("2".repeat(64)),
        tool_names_digest: Some("3".repeat(64)),
        estimated_tokens: Some(cost),
        schema_bytes: Some(cost),
        estimator_version: ESTIMATOR_VERSION.into(),
        verified_at: NOW - 1,
        unknown_reason: None,
    }
}

fn entry<'a>(project_id: &'a str, r: &'a ProbeReport) -> Entry<'a> {
    Entry {
        project_id,
        source_id: &r.target_id,
        source_digest: &r.source_digest,
        report: Some(r),
    }
}

#[test]
fn warning_and_explicit_exception_are_exact_in_both_budgets() {
    for (amount, status) in [
        (799, Status::Within),
        (800, Status::Warning),
        (999, Status::Warning),
        (1000, Status::RequiresConfirmation),
        (1001, Status::RequiresConfirmation),
    ] {
        let r = report("mcp", amount);
        let b = evaluate(
            entry("p", &r),
            Some(&[]),
            Limits {
                global: 1000,
                ..LIMITS
            },
            NOW,
        );
        assert_eq!(b.single, Some(u64::from(amount)));
        assert_eq!(b.project.status, status);
        assert_eq!(b.global.status, status);
    }
}

#[test]
fn project_total_replaces_current_source_once_and_global_keeps_other_projects() {
    let current = report("search", 400);
    let mut old = report("search", 500);
    old.verified_at = NOW - 10;
    let peer = report("calendar", 400);
    let other = report("search", 1200);
    let active = [entry("p", &old), entry("p", &peer), entry("other", &other)];
    let b = evaluate(entry("p", &current), Some(&active), LIMITS, NOW);
    assert_eq!(b.single, Some(400));
    assert_eq!(b.project.estimated_tokens, Some(800));
    assert_eq!(b.project.status, Status::Warning);
    assert_eq!(b.global.estimated_tokens, Some(2000));
    assert_eq!(b.global.status, Status::RequiresConfirmation);
}

#[test]
fn stale_incomplete_inconsistent_and_misbound_evidence_never_becomes_zero() {
    for change in [
        (|r: &mut ProbeReport| r.verified_at = NOW - 1000) as fn(&mut ProbeReport),
        |r| r.verified_at = NOW + 1,
        |r| r.verified_at = 0,
        |r| r.pagination_complete = false,
        |r| r.unknown_reason = Some(UnknownReason::Timeout),
        |r| r.schema_digest = None,
        |r| r.tool_names_digest = Some("invalid".into()),
        |r| r.estimated_tokens = Some(0),
        |r| r.schema_bytes = Some(2),
        |r| r.estimator_version = "old".into(),
        |r| r.tool_count = None,
        |r| r.tool_count = Some(513),
        |r| r.source_digest.clear(),
    ] {
        let mut r = report("x", 120);
        change(&mut r);
        let b = evaluate(entry("p", &r), Some(&[]), LIMITS, NOW);
        assert_eq!(b.single, None);
        assert_eq!(b.project.status, Status::Unknown);
        assert_eq!(b.global.estimated_tokens, None);
    }
    let r = report("x", 120);
    let changed = "a".repeat(64);
    for invalid in [
        Entry {
            source_id: "y",
            ..entry("p", &r)
        },
        Entry {
            source_digest: &changed,
            ..entry("p", &r)
        },
        Entry {
            report: None,
            ..entry("p", &r)
        },
    ] {
        assert_eq!(evaluate(invalid, Some(&[]), LIMITS, NOW).single, None);
    }
}

#[test]
fn unknown_or_duplicate_inventory_cannot_understate_relevant_scope() {
    let r = report("x", 660);
    let peer = report("y", 330);
    let b = evaluate(entry("p", &r), None, LIMITS, NOW);
    assert_eq!(b.single, Some(660));
    assert_eq!(b.project.estimated_tokens, None);
    assert_eq!(b.global.status, Status::Unknown);
    let other = Entry {
        report: None,
        ..entry("other", &peer)
    };
    let b = evaluate(entry("p", &r), Some(&[other]), LIMITS, NOW);
    assert_eq!(b.project.estimated_tokens, Some(660));
    assert_eq!(b.global.estimated_tokens, None);
    for source in [&peer, &r] {
        let duplicate = [entry("p", source), entry("p", source)];
        let b = evaluate(entry("p", &r), Some(&duplicate), LIMITS, NOW);
        assert_eq!(b.project.status, Status::Unknown);
        assert_eq!(b.global.status, Status::Unknown);
    }
}

#[test]
fn thresholds_do_not_wrap_or_autoconfirm_at_integer_boundaries() {
    let max = u64::MAX;
    let exact = max / 5 * 4;
    assert_eq!(line(Some(exact - 1), max).status, Status::Within);
    assert_eq!(line(Some(exact), max).status, Status::Warning);
    assert_eq!(line(Some(max), max).status, Status::RequiresConfirmation);
    assert_eq!(line(Some(0), 0).status, Status::Unknown);
    assert_eq!(line(None, max).status, Status::Unknown);
}

#[test]
fn an_older_candidate_cannot_mask_a_newer_observed_catalogue() {
    let mut old = report("mcp", 99);
    old.verified_at = NOW - 20;
    let mut newer = report("mcp", 2010);
    newer.schema_digest = Some("4".repeat(64));
    let b = evaluate(entry("p", &old), Some(&[entry("p", &newer)]), LIMITS, NOW);
    assert_eq!(b.single, None);
    assert_eq!(b.project.status, Status::Unknown);
    assert_eq!(b.global.status, Status::Unknown);
    let b = evaluate(entry("p", &newer), Some(&[entry("p", &old)]), LIMITS, NOW);
    assert_eq!(b.single, Some(2010));
    assert_eq!(b.global.estimated_tokens, Some(2010));
    assert_eq!(b.global.status, Status::RequiresConfirmation);
}

#[test]
fn conflicting_source_digests_and_unknown_window_cannot_pass_a_budget_gate() {
    let r = report("mcp", 90);
    let stale = "4".repeat(64);
    let old = Entry {
        source_digest: &stale,
        ..entry("p", &r)
    };
    let b = evaluate(entry("p", &r), Some(&[old]), LIMITS, NOW);
    assert_eq!(b.project.status, Status::Unknown);
    assert_eq!(b.global.status, Status::Unknown);
    for (now, age) in [(i64::MIN, 1000), (NOW, 0), (NOW, -1)] {
        let b = evaluate(
            entry("p", &r),
            Some(&[]),
            Limits {
                max_age_ms: age,
                ..LIMITS
            },
            now,
        );
        assert_eq!(b.single, None);
        assert_eq!(b.global.status, Status::Unknown);
    }
}

#[test]
fn simultaneous_disagreement_is_unknown_but_same_evidence_does_not_double_charge() {
    let r = report("pinned", 850);
    let unchanged = evaluate(entry("p", &r), Some(&[entry("p", &r)]), LIMITS, NOW);
    assert_eq!(unchanged.project.estimated_tokens, Some(850));
    assert_eq!(unchanged.project.status, Status::Warning);
    let mut drift = r.clone();
    drift.tool_names_digest = Some("6".repeat(64));
    let changed = evaluate(entry("p", &r), Some(&[entry("p", &drift)]), LIMITS, NOW);
    assert_eq!(changed.single, None);
    assert_eq!(changed.global.status, Status::Unknown);
    let mut failed = r.clone();
    failed.unknown_reason = Some(UnknownReason::Unavailable);
    failed.verified_at = NOW;
    let changed = evaluate(entry("p", &r), Some(&[entry("p", &failed)]), LIMITS, NOW);
    assert_eq!(changed.single, None);
    assert_eq!(changed.global.status, Status::Unknown);
}
