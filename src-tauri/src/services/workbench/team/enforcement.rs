//! Reconstruct policy from the verified publication for each operation. A
//! stale or missing publication must not silently remove its restrictions.
use super::*;
use sha2::{Digest, Sha256};

#[derive(Default)]
pub(in crate::services::workbench) struct Policy {
    pub stamp: Option<Uuid>,
    pub generation: u64,
    org: String,
    expires: u64,
    rules: Vec<policy::MemoryItem>,
    bans: Vec<Ban>,
}

impl Workspace {
    pub(in crate::services::workbench) fn team_policy(&self) -> Result<Policy> {
        let auth = self.authority()?;
        let mut plan = Policy {
            stamp: auth.stamp,
            generation: 1,
            ..Policy::default()
        };
        if let Some(head) = auth.value {
            plan.generation = head.generation;
            match head.state {
                State::Pending | State::Expired => return Err(Expired),
                // No managed publication or grant remains. Only independent
                // personal use is possible, under a different approval stamp.
                State::Revoked => return Ok(plan),
                State::Active => {}
            }
            let at = now();
            if at >= head.expires {
                // Expiry must also become durable when first observed in an
                // execution path, even if the team page was never opened.
                let mut expired = head;
                expired.expired = true;
                self.disable(auth.stamp, expired, None, None)?;
                return Err(Expired);
            }
            let p = self.verified_team(&head, at)?;
            plan.org = p.organization_id.to_string();
            plan.expires = p.expires_at_ms;
            plan.bans = p.bans;
            plan.rules = p
                .rules
                .into_iter()
                .map(|r| policy::MemoryItem {
                    id: Self::scope_id(p.organization_id, Some(r.id)).to_string(),
                    revision: p.generation,
                    text: r.text,
                    rule_key: Some(r.key),
                    paused: false,
                    expiry: policy::Expiry::Until((p.expires_at_ms / 1000) as i64),
                    source: policy::Provenance {
                        origin: policy::Origin::TeamPublication,
                        locator: plan.org.clone(),
                        captured_at: (p.issued_at_ms / 1000) as i64,
                    },
                    scope: policy::Scope::TeamReadOnly {
                        team_id: plan.org.clone(),
                        required: r.required,
                    },
                    confidence: policy::Confidence::UserConfirmed,
                })
                .collect();
        }
        Ok(plan)
    }
}
impl Policy {
    pub fn lease(&self) -> Option<policy::TeamLease<'_>> {
        (!self.org.is_empty()).then_some(policy::TeamLease {
            team_id: &self.org,
            expires_at: (self.expires / 1000) as i64,
            rules: &self.rules,
        })
    }
    pub fn revision(&self, raw: &str) -> String {
        match self.stamp {
            None => raw.to_owned(),
            Some(stamp) => format!(
                "{:x}",
                Sha256::digest([stamp.as_bytes().as_slice(), raw.as_bytes()].concat())
            ),
        }
    }
    pub fn authorize(&self, app: &str, source: &str, origin: &str, rewrite: bool) -> Result<()> {
        if self.expires != 0 && now() >= self.expires {
            return Err(Expired);
        }
        // Selection rewrite has no rule review. Do not skip required rules.
        if rewrite
            && self
                .rules
                .iter()
                .any(|r| matches!(r.scope, policy::Scope::TeamReadOnly { required: true, .. }))
        {
            return Err(Unavailable);
        }
        if self.bans.iter().any(|b| match b.kind {
            Kind::All => true,
            Kind::App => b
                .target
                .as_deref()
                .is_some_and(|id| id == app || id == "fyagent"),
            Kind::Source => b.target.as_deref() == Some(source),
            Kind::External => b.target.as_deref().is_none_or(|id| id == origin),
            Kind::Tool => false,
        }) {
            return Err(Unavailable);
        }
        Ok(())
    }
    pub fn catalog_bans(&self, origin: &str) -> Vec<caps::Ban<'_>> {
        self.bans
            .iter()
            .filter_map(|b| {
                let target = b.target.as_deref();
                Some(match b.kind {
                    Kind::All => caps::Ban::All,
                    Kind::External if target.is_none_or(|v| v == origin) => caps::Ban::All,
                    Kind::App => caps::Ban::App(target?),
                    Kind::Source => caps::Ban::Source(target?),
                    Kind::Tool => caps::Ban::Tool {
                        source_id: target?,
                        tool_id: b.tool.as_deref()?,
                    },
                    Kind::External => return None,
                })
            })
            .collect()
    }
}
