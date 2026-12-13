//! A task may carry reviewed descriptions as untrusted text. No executable
//! capability, server configuration or transport is handed to the model.
use super::*;
use sha2::{Digest, Sha256};
use std::collections::BTreeSet;

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Descriptions {
    version: String,
    tools: Vec<Description>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Description {
    id: Uuid,
    name: String,
    schema: String,
}

fn safe(text: &str) -> bool {
    !privacy::sensitive(text)
        && !text.chars().any(|c| c.is_control() || matches!(c, '\u{061c}' | '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}'))
}

impl Descriptions {
    pub(super) fn from_probe(captured: list::Captured) -> Option<Self> {
        if captured.version.len() > 512 || !safe(&captured.version) {
            return None;
        }
        let tools = captured
            .tools
            .into_iter()
            .filter_map(|mut tool| {
                // Only persist the fields the task can actually review.
                tool.as_object_mut()?.retain(|key, _| {
                    matches!(key.as_str(), "name" | "description" | "inputSchema")
                });
                let schema = tool.to_string();
                if schema.len() as u64 > LIMITS.project
                    || !safe(&schema)
                    || tool["description"]
                        .as_str()
                        .is_some_and(|s| privacy::sensitive(s))
                {
                    return None;
                }
                Some(Description {
                    id: Uuid::new_v4(),
                    name: tool["name"].as_str()?.to_owned(),
                    schema,
                })
            })
            .collect::<Vec<_>>();
        (!tools.is_empty()).then_some(Self {
            version: captured.version,
            tools,
        })
    }
}

#[derive(Serialize)]
struct Pick {
    id: Uuid,
    snapshot: policy::Snapshot,
    apps: Value,
    origin: String,
    schema: String,
}

#[derive(Default)]
pub(in crate::services::workbench) struct Selection {
    pub options: Vec<Value>,
    pub tokens: usize,
    selected: Vec<Pick>,
}

impl Selection {
    pub fn bind(&self, digest: String) -> Result<String> {
        if self.selected.is_empty() {
            return Ok(digest);
        }
        let bytes = serde_json::to_vec(&("workbench-descriptions-v1", digest, &self.selected))
            .map_err(|_| Storage)?;
        Ok(format!("{:x}", Sha256::digest(bytes)))
    }

    pub fn budget(&self) -> Option<cost::BudgetLine> {
        (self.tokens > 0).then(|| cost::line(Some(self.tokens as u64), LIMITS.project))
    }

    pub fn authorize(
        &self,
        w: &Workspace,
        digest: &str,
        authority: Option<Uuid>,
    ) -> Result<Vec<String>> {
        if self.selected.is_empty() {
            return Ok(Vec::new());
        }
        let team = w.team_policy()?;
        w.checked_project_book()?;
        if team.stamp != authority {
            return Err(Stale);
        }
        let mut schemas = Vec::new();
        for pick in &self.selected {
            let bans = team.catalog_bans(&pick.origin);
            let live = policy::Live {
                current: &pick.snapshot,
                now: chrono::Utc::now().timestamp_millis(),
                revoked: false,
                isolated: true,
                bans: Some(&bans),
                active: Some(&[]),
            };
            // The caller has compared the user's confirmation digest against
            // the freshly rebuilt plan including this exact snapshot.
            let grant = policy::approve(
                Some(policy::Confirmation {
                    id: digest,
                    reviewed: &pick.snapshot,
                }),
                None,
                &live,
            )
            .map_err(|_| Stale)?;
            policy::check(Some(&grant), &live).map_err(|_| Stale)?;
            schemas.push(pick.schema.clone());
        }
        Ok(schemas)
    }
}

impl Workspace {
    pub(in crate::services::workbench) fn task_tools(
        &self,
        ids: &[Uuid],
        authority: Option<Uuid>,
    ) -> Result<Selection> {
        let mut wanted: BTreeSet<_> = ids.iter().copied().collect();
        if wanted.len() != ids.len() || ids.len() > 32 {
            return Err(UnsafeInput);
        }
        let mut selection = Selection::default();
        let project = self.id.to_string();
        let doc = self.catalog_storage()?;
        let rows = doc.value.project_rows(&project)?;
        if rows.is_empty() && wanted.is_empty() {
            return Ok(selection);
        }
        self.checked_project_book()?;
        let now = chrono::Utc::now().timestamp_millis();
        let team = self.team_policy()?;
        if team.stamp != authority {
            return Err(Stale);
        }
        for (id, row) in rows {
            let Some(data) = &row.descriptions else {
                continue;
            };
            if id.len() > 512 || !safe(id) {
                continue;
            }
            let Some(server) = self.db.get_mcp_server(id).map_err(storage)? else {
                continue;
            };
            let Some(origin) = destination(&server) else {
                continue;
            };
            if server.id != id || team.authorize("codex", id, origin, false).is_err() {
                continue;
            }
            let digest = list::source_digest(&server);
            let cost = cost::evaluate(
                Entry {
                    project_id: &project,
                    source_id: id,
                    source_digest: &digest,
                    report: Some(&row.report),
                },
                None,
                LIMITS,
                now,
            )
            .single;
            if !matches!(
                CatalogState::observed(Some(row), &digest, cost, now),
                CatalogState::Verified
            ) {
                continue;
            }
            let Some(hash) = &row.report.schema_digest else {
                continue;
            };
            let expires = row.report.verified_at.saturating_add(LIMITS.max_age_ms);
            let bans = team.catalog_bans(origin);
            for tool in &data.tools {
                let mut pin = snapshot(self, &server, expires);
                pin.operation = policy::Operation::LoadSchema(tool.name.clone());
                pin.facts = Some(policy::Facts {
                    kind: policy::Kind::Mcp,
                    lock: policy::CapabilityLock {
                        version: data.version.clone(),
                        artifact_hash: digest.clone(),
                        schema_hash: hash.clone(),
                    },
                    effects: policy::Effects {
                        untrusted_input: true,
                        sensitive_read: false,
                        disk_write: false,
                        network_send: false,
                    },
                });
                let live = policy::Live {
                    current: &pin,
                    now,
                    revoked: false,
                    isolated: true,
                    bans: Some(&bans),
                    active: Some(&[]),
                };
                if !policy::can_preview_schema(&live) {
                    continue;
                }
                let selected = wanted.remove(&tool.id);
                selection.options.push(json!({"id":tool.id,"serverId":id,"toolName":tool.name,"estimatedTokens":tool.schema.len(),"expiresAt":expires,"selected":selected,"schema":selected.then_some(&tool.schema)}));
                if selected {
                    selection.tokens += tool.schema.len();
                    selection.selected.push(Pick {
                        id: tool.id,
                        snapshot: pin,
                        origin: origin.into(),
                        apps: json!(server.apps),
                        schema: tool.schema.clone(),
                    });
                }
            }
        }
        if !wanted.is_empty() {
            return Err(Stale);
        }
        Ok(selection)
    }
}
