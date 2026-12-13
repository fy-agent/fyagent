//! Read-only full-catalogue upper bounds. No admission or exception is granted here.
use super::capability_list::ProbeReport;
use serde::Serialize;
use std::collections::BTreeSet;

#[derive(Clone, Copy)]
pub(crate) struct Entry<'a> {
    pub project_id: &'a str,
    pub source_id: &'a str,
    /// Recomputed from the current native saved row, not copied from the report.
    pub source_digest: &'a str,
    pub report: Option<&'a ProbeReport>,
}

#[derive(Clone, Copy)]
pub(crate) struct Limits {
    pub project: u64,
    pub global: u64,
    pub max_age_ms: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Status {
    Unknown,
    Within,
    Warning,
    RequiresConfirmation,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct BudgetLine {
    pub estimated_tokens: Option<u64>,
    pub limit: u64,
    pub status: Status,
}

#[derive(Serialize)]
pub(crate) struct Budget {
    pub single: Option<u64>,
    pub project: BudgetLine,
    pub global: BudgetLine,
}

fn valid_id(s: &str) -> bool {
    !s.is_empty() && s.trim() == s && !s.chars().any(char::is_control)
}

impl Entry<'_> {
    fn cost(&self, now: i64, max_age_ms: i64) -> Option<u64> {
        let r = self.report?;
        if !valid_id(self.project_id)
            || !valid_id(self.source_id)
            || r.target_id != self.source_id
            || r.source_digest != self.source_digest
            || r.verified_at <= 0
            || !(0..max_age_ms).contains(&now.checked_sub(r.verified_at)?)
        {
            return None;
        }
        r.verified_cost()
    }

    // A proposal may replace an older observation, never hide concurrent drift.
    fn supersedes(&self, prior: &Self, now: i64, max_age_ms: i64) -> bool {
        if self.source_digest != prior.source_digest {
            return false;
        }
        match (self.report, prior.report) {
            (Some(next), Some(old)) if next.verified_at <= old.verified_at => {
                next.schema_digest == old.schema_digest
                    && next.tool_names_digest == old.tool_names_digest
                    && self.cost(now, max_age_ms) == prior.cost(now, max_age_ms)
            }
            _ => true,
        }
    }
}

pub(crate) fn line(estimated_tokens: Option<u64>, limit: u64) -> BudgetLine {
    let status = match estimated_tokens {
        None => Status::Unknown,
        _ if limit == 0 => Status::Unknown,
        Some(tokens) if tokens >= limit => Status::RequiresConfirmation,
        Some(tokens) if u128::from(tokens) * 5 >= u128::from(limit) * 4 => Status::Warning,
        _ => Status::Within,
    };
    BudgetLine {
        estimated_tokens,
        limit,
        status,
    }
}

/// Projected total after replacing one catalogue in this project. The host
/// supplies the complete active inventory. Unavailable is distinct from empty.
pub(crate) fn evaluate(
    candidate: Entry<'_>,
    active: Option<&[Entry<'_>]>,
    limits: Limits,
    now: i64,
) -> Budget {
    let mut single = candidate.cost(now, limits.max_age_ms);
    let mut project = active.and(single);
    let mut global = project;
    let mut seen = BTreeSet::new();
    for e in active.unwrap_or_default() {
        if !valid_id(e.project_id) {
            project = None;
            global = None;
            break;
        }
        let here = e.project_id == candidate.project_id;
        let cost = if !seen.insert((e.project_id, e.source_id)) {
            None
        } else if here && e.source_id == candidate.source_id {
            if candidate.supersedes(e, now, limits.max_age_ms) {
                continue;
            }
            single = None;
            None
        } else {
            e.cost(now, limits.max_age_ms)
        };
        if here {
            project = project.zip(cost).and_then(|(a, b)| a.checked_add(b));
        }
        global = global.zip(cost).and_then(|(a, b)| a.checked_add(b));
    }
    Budget {
        single,
        project: line(project, limits.project),
        global: line(global, limits.global),
    }
}

#[cfg(test)]
mod tests;
