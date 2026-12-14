//! Field projection only. Installation, endpoint, origin, billing, and the
//! target's live revision must still be verified by the native caller.
use super::{ApiProtocol, BatchSetupTargetId};
use std::collections::HashSet;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum DistributionBlocker {
    InvalidModels,
    UnsupportedProtocol,
    UnsupportedHeaders,
}

pub(crate) struct DistributionTargetPlan {
    pub target: BatchSetupTargetId,
    pub protocol: ApiProtocol,
    /// Candidate for a separate, verified endpoint, never an implicit rewrite.
    pub conversion: Option<ApiProtocol>,
    pub model_ids: Vec<String>,
    pub dropped_model_ids: Vec<String>,
    pub requires_header_plan: bool,
    pub blockers: Vec<DistributionBlocker>,
}

impl DistributionTargetPlan {
    /// Can the legacy writer represent these fields without a separate plan
    /// or an explicit model selection? This says nothing about adoption.
    pub fn ready(&self) -> bool {
        self.blockers.is_empty() && self.dropped_model_ids.is_empty() && !self.requires_header_plan
    }
}

pub(super) fn default_protocol(target: BatchSetupTargetId) -> Option<ApiProtocol> {
    if target == BatchSetupTargetId::Omp {
        Some(ApiProtocol::Chat)
    } else {
        ApiProtocol::for_target(target.as_str(), None).ok()
    }
}

fn valid_model(target: BatchSetupTargetId, id: &str) -> bool {
    if id.is_empty() || id.chars().any(char::is_control) {
        return false;
    }
    // Same shape as omp_config::validate_model_id, before building a selector.
    target != BatchSetupTargetId::Omp
        || (id.len() <= 160 && !id.starts_with('/') && !id.ends_with('/') && !id.contains("//"))
}

/// Accept only model identifiers from the native source, never credential
/// material, a URL, or header values. The first model is the proposed default.
pub(crate) fn plan_distribution_target(
    target: BatchSetupTargetId,
    source_protocol: ApiProtocol,
    model_ids: &[String],
    has_custom_headers: bool,
) -> DistributionTargetPlan {
    use BatchSetupTargetId::{Claude, Codex, Grokbuild, Omp};
    let mut plan = DistributionTargetPlan {
        target,
        protocol: source_protocol,
        conversion: None,
        model_ids: Vec::new(),
        dropped_model_ids: Vec::new(),
        requires_header_plan: has_custom_headers && target == Codex,
        blockers: Vec::new(),
    };
    let supported = match plan.target {
        Omp => matches!(plan.protocol, ApiProtocol::Chat | ApiProtocol::Responses),
        _ => ApiProtocol::for_target(target.as_str(), Some(plan.protocol)).is_ok(),
    };
    if !supported {
        plan.blockers.push(DistributionBlocker::UnsupportedProtocol);
        // Only the Anthropic/OpenAI pairs have a native endpoint mapping.
        // The caller still has to check adapt_base_url_for_target for this host.
        if target == Claude || source_protocol == ApiProtocol::Anthropic {
            plan.conversion = default_protocol(target);
        }
    }
    if has_custom_headers && !plan.requires_header_plan {
        plan.blockers.push(DistributionBlocker::UnsupportedHeaders);
    }
    if model_ids.is_empty() || model_ids.iter().any(|id| !valid_model(target, id.trim())) {
        plan.blockers.push(DistributionBlocker::InvalidModels);
        return plan;
    }
    let mut seen = HashSet::new();
    for id in model_ids
        .iter()
        .map(|id| id.trim())
        .filter(|id| seen.insert(*id))
    {
        if !plan.model_ids.is_empty() && matches!(target, Claude | Codex | Grokbuild) {
            plan.dropped_model_ids.push(id.to_owned());
        } else {
            plan.model_ids.push(id.to_owned());
        }
    }
    plan
}
