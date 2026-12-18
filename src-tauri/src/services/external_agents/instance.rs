//! Native identities stay on this side of the bridge. Boundaries are explicit
//! so even adjacent user-controlled identifiers cannot collide by concatenation.
use super::assignment::{Entry, Kind, Observation, Product};
use crate::database::dao::scoped_assignment::Fingerprint;
use sha2::{Digest, Sha256};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Located {
    Absent,
    Personal {
        digest: Fingerprint,
        file: Fingerprint,
        effective: bool,
    },
    Shared,
    Conflict,
    Unknown,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct Evidence {
    pub(super) target: Fingerprint,
    pub(super) source: Fingerprint,
    pub(super) revision: Fingerprint,
    pub(super) entry: Located,
}

fn fingerprint(parts: &[&str]) -> Option<Fingerprint> {
    let mut hash = Sha256::new();
    for part in parts {
        if part.trim().is_empty() || part.chars().any(char::is_control) {
            return None;
        }
        hash.update((part.len() as u64).to_be_bytes());
        hash.update(part.as_bytes());
    }
    Some(hash.finalize().into())
}

impl Evidence {
    pub(super) fn read(input: &Observation<'_>) -> Option<Self> {
        if !input.authority.read || !input.product.reviewed(input.version) {
            return None;
        }
        let product = match input.product {
            Product::Omp if crate::omp_config::profile::is_valid_profile(input.environment) => {
                "omp"
            }
            Product::Omp => return None,
            Product::DeepSeekDesktop => "deepseek-harness-desktop",
        };
        let kind = match input.kind {
            Kind::Skill => "skill",
            Kind::Mcp => "mcp",
        };
        let target = fingerprint(&[
            product,
            input.version,
            input.installation,
            input.account,
            input.environment,
            input.root_identity,
            kind,
            input.resource_id,
        ])?;
        let entry = match input.entry {
            Entry::Absent => Located::Absent,
            Entry::Personal {
                digest,
                identity,
                effective,
            } => Located::Personal {
                digest: fingerprint(&[digest])?,
                file: fingerprint(&[identity])?,
                effective,
            },
            Entry::Shared => Located::Shared,
            Entry::Conflict => Located::Conflict,
            Entry::Unknown => Located::Unknown,
        };
        Some(Self {
            target,
            source: fingerprint(&[input.source_digest])?,
            revision: fingerprint(&[input.revision])?,
            entry,
        })
    }
}
