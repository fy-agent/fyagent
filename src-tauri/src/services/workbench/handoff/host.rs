//! Only a local, recipient-bound draft is prepared here. A preview grants
//! neither execution nor native access to another application's session.
use super::super::{current, now, store, Focus, Host, Workspace};
use super::*;
use std::time::{Duration, Instant};

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub(crate) struct Request {
    target_agent: Agent,
    input: Input,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub(crate) struct Prepare {
    target_agent: Agent,
    input: Input,
    approval: Approval,
}
#[derive(Clone, Copy, Deserialize, Serialize)]
#[serde(rename_all = "kebab-case")]
enum Agent {
    ClaudeCode,
    Opencode,
    Codex,
    Omp,
}
impl Agent {
    fn name(self) -> &'static str {
        match self {
            Self::ClaudeCode => "claude-code",
            Self::Opencode => "opencode",
            Self::Codex => "codex",
            Self::Omp => "omp",
        }
    }
}

pub(in crate::services::workbench) struct Ticket {
    id: Uuid,
    issued: Instant,
    scope: Uuid,
    digest: String,
    epoch: u64,
}
#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct BoundDraft {
    seat: Uuid,
    agent: Agent,
    approval: Approval,
    input: Input,
}
type Checked<T> = Result<T, Gap>;
impl Workspace {
    fn handoff_plan<T>(
        &self,
        agent: Agent,
        nonce: Uuid,
        consume: impl FnOnce(&Live<'_>, Option<Uuid>, Option<HandoffPacket>) -> Checked<T>,
    ) -> Checked<T> {
        let scope = self.scope.ok_or(Stale)?;
        let (revision, available) = self.handoff_history().map_err(|_| Stale)?;
        let memory = self.load_memory().map_err(|_| RuleUnavailable)?;
        let team = self.team_policy().map_err(|_| RuleUnavailable)?;
        let name = agent.name();
        let mut h = Sha256::new();
        h.update(b"workbench-local-handoff-seat-v1");
        h.update(self.tenant.as_bytes());
        h.update(self.id.as_bytes());
        h.update(name.as_bytes());
        let mut bytes = [0; 16];
        bytes.copy_from_slice(&h.finalize()[..16]);
        bytes[6] = (bytes[6] & 0x0f) | 0x80;
        bytes[8] = (bytes[8] & 0x3f) | 0x80;
        let seat = Uuid::from_bytes(bytes);
        team.authorize(name, &seat.to_string(), "", false)
            .map_err(|_| RuleUnavailable)?;
        let prior = store::read::<Option<BoundDraft>>(&self.key(&format!("handoff/{seat}")))
            .map_err(|_| Stale)?;
        let source = team.revision(&format!("{revision}/{nonce}/{:?}", prior.stamp));
        let titles = available
            .iter()
            .map(|item| {
                let title = if item.rewrite {
                    "选区改写"
                } else {
                    "工作台任务"
                };
                chrono::DateTime::from_timestamp_millis(item.at as i64)
                    .map(|t| {
                        format!(
                            "{title} · {}",
                            t.with_timezone(&chrono::Local).format("%Y-%m-%d %H:%M")
                        )
                    })
                    .unwrap_or_else(|| title.to_string())
            })
            .collect::<Vec<_>>();
        let artifacts = available
            .iter()
            .zip(&titles)
            .map(|(item, title)| Artifact {
                id: item.id,
                stamp: item.stamp,
                title,
            })
            .collect::<Vec<_>>();
        let required = BTreeSet::new();
        let live = Live {
            project_id: self.id,
            scope,
            source_session_ref: None,
            target_seat_ref: seat,
            target_agent: name,
            source_revision: &source,
            billing: None,
            grant_generation: team.generation,
            memory_revision: memory.revision,
            items: &memory.library.items,
            floors: &memory.library.floors,
            team: team.lease(),
            required_rule_ids: &required,
            artifacts: &artifacts,
            native: None,
        };
        // Only restore the user's own fields. Authorization, selected rules,
        // rendered text and references have to be checked from scratch.
        let previous = prior.value.and_then(|d| {
            if d.seat != seat || d.agent.name() != name {
                return None;
            }
            let clean = Input {
                packet: d.input.packet,
                ..Input::default()
            };
            check::input(&clean, &live).ok().map(|_| clean.packet)
        });
        consume(&live, prior.stamp, previous)
    }
    pub(crate) fn preview_handoff(
        &self,
        host: &Host,
        f: Focus,
        request: Request,
    ) -> Checked<Preview> {
        let mut slot = host.handoff.lock().map_err(|_| Stale)?;
        slot.take();
        let id = Uuid::new_v4();
        let view = self.handoff_plan(request.target_agent, id, |live, _, previous| {
            let mut result = preview(&request.input, live, now())?;
            result.previous_packet = previous;
            Ok(result)
        })?;
        if !current(&f) || !self.active() || now() >= view.expires_at_ms {
            return Err(Stale);
        }
        if view.gaps.is_empty() {
            *slot = Some(Ticket {
                id,
                issued: Instant::now(),
                scope: self.scope.ok_or(Stale)?,
                digest: view.context_manifest_digest.clone(),
                epoch: f.epoch,
            });
        }
        Ok(view)
    }
    pub(crate) fn prepare_handoff(&self, host: &Host, f: Focus, req: Prepare) -> Checked<Draft> {
        let ticket = host
            .handoff
            .lock()
            .map_err(|_| Stale)?
            .take()
            .ok_or(Stale)?;
        if ticket.epoch != f.epoch
            || Some(ticket.scope) != self.scope
            || !current(&f)
            || ticket.digest != req.approval.context_manifest_digest
        {
            return Err(Stale);
        }
        if ticket.issued.elapsed() >= Duration::from_millis(REVIEW_MS) {
            return Err(Expired);
        }
        let agent = req.target_agent;
        let (draft, seat, prior) = self.handoff_plan(agent, ticket.id, |live, prior, _| {
            Ok((
                confirm(&req.input, live, &req.approval, now())?,
                live.target_seat_ref,
                prior,
            ))
        })?;
        // Keep only the user's packet and versioned references. Rendered rules,
        // generated results and organization data are never copied to disk.
        let key = self.key(&format!("handoff/{seat}"));
        let deadline = req.approval.expires_at_ms;
        let bound = BoundDraft {
            agent,
            seat,
            input: req.input,
            approval: req.approval,
        };
        self.anchor().map_err(|_| Stale)?;
        let stamp = store::write(&key, prior, &bound, || {
            current(&f) && self.active() && now() < deadline
        })
        .map_err(|_| Stale)?;
        let check = store::read::<Option<BoundDraft>>(&key).map_err(|_| Stale)?;
        if check.stamp != Some(stamp)
            || !current(&f)
            || now() >= deadline
            || !check.value.is_some_and(|r| {
                r.seat == seat && r.approval.context_manifest_digest == ticket.digest
            })
        {
            return Err(Stale);
        }
        Ok(draft)
    }
}

#[cfg(test)]
mod tests {
    use super::super::super::tests::{main_focus, workspace};
    use super::*;
    use serde_json::json;
    #[test]
    #[serial_test::serial]
    fn project511_manual_handoff_claim_only_once_without_overwriting_the_editor() {
        let tmp = tempfile::tempdir().unwrap();
        let _home = crate::config::TestHomeGuard::set(tmp.path());
        let w = workspace("https://primary.invalid");
        let host = Host::default();
        let input = Input {
            packet: HandoffPacket {
                goal: "编辑报告".into(),
                next_step: "核对意见".into(),
                ..Default::default()
            },
            ..Default::default()
        };
        let review = || {
            w.preview_handoff(
                &host,
                main_focus(),
                Request {
                    target_agent: Agent::ClaudeCode,
                    input: input.clone(),
                },
            )
            .unwrap()
        };
        let make = |view: &Preview, agent| Prepare {
            input: input.clone(),
            target_agent: agent,
            approval: Approval {
                context_manifest_digest: view.context_manifest_digest.clone(),
                grant_generation: view.grant_generation,
                expires_at_ms: view.expires_at_ms,
            },
        };
        let p = review();
        assert!(p.gaps.is_empty());
        assert_eq!(p.target_agent, "claude-code");
        assert!(w
            .prepare_handoff(&host, main_focus(), make(&p, Agent::Omp))
            .is_err());
        assert!(w
            .prepare_handoff(&host, main_focus(), make(&p, Agent::ClaudeCode))
            .is_err());
        let p = review();
        let d = w
            .prepare_handoff(&host, main_focus(), make(&p, Agent::ClaudeCode))
            .unwrap();
        assert_eq!(d.content, "目标\n编辑报告\n\n下一步\n核对意见");
        assert!(d.manual_paste_only && d.verify_billing);
        assert!(w
            .prepare_handoff(&host, main_focus(), make(&p, Agent::ClaudeCode))
            .is_err());
        assert!(host.draft(&w).unwrap().draft.is_none());
        let other = w
            .preview_handoff(
                &host,
                main_focus(),
                Request {
                    target_agent: Agent::Omp,
                    input: input.clone(),
                },
            )
            .unwrap();
        assert!(other.previous_packet.is_none());
        let prior = review();
        assert_eq!(json!(prior)["previousPacket"], json!(input.packet));
        let second_host = Host::default();
        let competing = w
            .preview_handoff(
                &second_host,
                main_focus(),
                Request {
                    target_agent: Agent::ClaudeCode,
                    input: input.clone(),
                },
            )
            .unwrap();
        w.prepare_handoff(&host, main_focus(), make(&prior, Agent::ClaudeCode))
            .unwrap();
        assert!(w
            .prepare_handoff(
                &second_host,
                main_focus(),
                make(&competing, Agent::ClaudeCode)
            )
            .is_err());
        let old = review();
        super::super::super::memory::tests::add(&w, "personal", "只包含重点");
        assert!(w
            .prepare_handoff(&host, main_focus(), make(&old, Agent::ClaudeCode))
            .is_err());
        let current = review();
        assert_eq!(json!(current)["rules"][0]["scope"], "personal");
    }
}
