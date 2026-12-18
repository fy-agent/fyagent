//! A preview is descriptive. A send reconstructs the selected text using the
//! native source, current project and current permissions, never renderer text.
use super::*;
use crate::services::memory_policy::{self as policy, Scope, UserScope};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::collections::BTreeSet;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct InspectRequest {
    pub prompt_text: String,
    pub source_revision: String,
    pub excluded_ids: BTreeSet<Uuid>,
    pub prefer_project: BTreeSet<String>,
    #[serde(default)]
    pub tool_ids: Vec<Uuid>,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct Approval {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run_token: Option<Uuid>,
    #[serde(skip)]
    pub(super) method: Option<methods::host::Pin>,
    pub digest: String,
    pub excluded_ids: BTreeSet<Uuid>,
    pub prefer_project: BTreeSet<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tool_ids: Vec<Uuid>,
}

pub(super) struct TaskInput {
    pub instructions: Option<String>,
    pub schemas: Vec<String>,
}

struct Plan {
    tools: catalog::Selection,
    authority: Option<Uuid>,
    view: Value,
    digest: String,
    instructions: Option<String>,
    blocked: bool,
    has_options: bool,
    selected_user_items: std::collections::BTreeMap<Uuid, u64>,
}

impl Workspace {
    fn context_plan(&self, req: &InspectRequest) -> Result<Plan> {
        if req.prompt_text.trim().is_empty() || req.prompt_text.contains('\0') {
            return Err(UnsafeInput);
        }
        if req.prompt_text.len() > 65536 {
            return Err(TooLong);
        }
        let source = self.source()?.ok_or(Unavailable)?;
        if req.source_revision != source.revision {
            return Err(SourceChanged);
        }
        let doc = self.load_memory()?;
        let id = self.id.to_string();
        let excluded: BTreeSet<_> = req.excluded_ids.iter().map(Uuid::to_string).collect();
        let team = self.team_policy()?;
        let context = policy::Context {
            project_id: Some(&id),
            agent: "codex",
            now: chrono::Utc::now().timestamp(),
            excluded: &excluded,
            prefer_project: &req.prefer_project,
            team: team.lease(),
        };
        let items = doc
            .library
            .for_task(self, &source.revision, &req.prompt_text);
        let inspection =
            policy::inspect(&items, &doc.library.floors, &context).map_err(|_| Stale)?;
        if excluded
            .iter()
            .any(|key| !inspection.visible.iter().any(|m| m.id == *key))
        {
            return Err(Stale);
        }
        let mut memories = Vec::new();
        let mut selected_user_items = std::collections::BTreeMap::new();
        let mut unsafe_context = false;
        let chosen = inspection.selected().ok();
        for m in &inspection.visible {
            let required = matches!(m.scope, Scope::TeamReadOnly { required: true, .. });
            let scope = match m.scope {
                Scope::User(UserScope::Project { .. }) => "project",
                Scope::User(UserScope::Personal { .. }) => "personal",
                Scope::TeamReadOnly { .. } => "team",
            };
            let selected = chosen.is_some_and(|set| set.iter().any(|selected| selected.id == m.id));
            let flagged = privacy::sensitive(&m.text);
            unsafe_context |= flagged && selected;
            if selected && !flagged && matches!(m.scope, Scope::User(_)) {
                if let Ok(id) = Uuid::parse_str(&m.id) {
                    selected_user_items.insert(id, m.revision);
                }
            }
            memories.push(json!({"id":m.id,"version":m.revision,"text":if flagged{"[含敏感信息，已隐藏]"}else{m.text.as_str()},"scope":scope,"ruleKey":m.rule_key,"required":required,"selected":selected,"sensitive":flagged}));
        }
        let sensitive = privacy::sensitive(&req.prompt_text);
        let blocked = sensitive || unsafe_context || chosen.is_none();
        let instructions = if !blocked {
            chosen.filter(|m| !m.is_empty()).map(|items| {
                items
                    .iter()
                    .map(|m| m.text.as_str())
                    .collect::<Vec<_>>()
                    .join("\n\n")
            })
        } else {
            None
        };
        let bytes = req.prompt_text.len() + instructions.as_ref().map_or(0, String::len);
        // A missing local catalogue must not prevent a plain text task.
        let tools = match self.task_tools(&req.tool_ids, team.stamp) {
            Err(_) if req.tool_ids.is_empty() => catalog::Selection::default(),
            result => result?,
        };
        let budget = tools.budget();
        let too_large = bytes + tools.tokens > 65536
            || budget.as_ref().is_some_and(|b| {
                b.status == crate::services::mcp::catalog_budget::Status::RequiresConfirmation
            });
        let blocked = blocked || too_large;
        let instructions = instructions.filter(|_| !blocked);
        let digest = format!(
            "{:x}",
            Sha256::digest(
                serde_json::to_vec(&(
                    "workbench-context-v1",
                    self.scope,
                    self.id,
                    doc.revision,
                    team.stamp,
                    &req.prompt_text,
                    &source.revision,
                    &req.excluded_ids,
                    &req.prefer_project,
                    &memories,
                    &inspection.conflicts,
                    &instructions
                ))
                .map_err(|_| Storage)?
            )
        );
        let digest = tools.bind(digest)?;
        let redacted = sensitive
            .then(|| {
                req.prompt_text
                    .lines()
                    .map(|line| {
                        if privacy::sensitive(line) {
                            "[已移除敏感内容]"
                        } else {
                            line
                        }
                    })
                    .collect::<Vec<_>>()
                    .join("\n")
            })
            .filter(|s| !privacy::sensitive(s));
        let mut view = json!({
            "digest":digest, "sourceRevision":source.revision, "agentId":"codex",
            "modelLabel":source.model_id, "billingDisclosure":source.billing_disclosure,
            "estimatedTokens":bytes.div_ceil(3)+tools.tokens, "toolTokens":tools.tokens,
            "availableTools":tools.options, "memories":memories, "conflicts":inspection.conflicts,
            "sensitive":sensitive, "redactedPrompt":redacted, "blocked":blocked, "tooLarge":too_large
        });
        if let Some(budget) = budget {
            view["toolBudget"] = json!(budget);
        }
        Ok(Plan {
            tools,
            authority: team.stamp,
            view,
            digest,
            instructions,
            blocked,
            has_options: !memories.is_empty(),
            selected_user_items,
        })
    }
    pub(crate) fn inspect_context(&self, req: InspectRequest) -> Result<Value> {
        Ok(self.context_plan(&req)?.view)
    }
    pub(super) fn instructions(
        &self,
        text: &str,
        revision: &str,
        approval: Option<&Approval>,
    ) -> Result<Option<String>> {
        Ok(self.task_input(text, revision, approval)?.instructions)
    }

    pub(super) fn task_input(
        &self,
        text: &str,
        revision: &str,
        approval: Option<&Approval>,
    ) -> Result<TaskInput> {
        let req = InspectRequest {
            tool_ids: approval.map(|a| a.tool_ids.clone()).unwrap_or_default(),
            prompt_text: text.to_owned(),
            source_revision: revision.to_owned(),
            excluded_ids: approval.map(|a| a.excluded_ids.clone()).unwrap_or_default(),
            prefer_project: approval
                .map(|a| a.prefer_project.clone())
                .unwrap_or_default(),
        };
        let plan = self.context_plan(&req)?;
        if plan.blocked {
            return Err(UnsafeInput);
        }
        if let Some(pin) = approval.and_then(|a| a.method) {
            self.check_method_binding(&self.book()?.value, pin, Some(&plan.selected_user_items))?;
        }
        match approval {
            Some(approved) if plan.digest != approved.digest => Err(Stale),
            None if plan.has_options => Err(Stale),
            _ => Ok(TaskInput {
                instructions: plan.instructions,
                schemas: plan.tools.authorize(self, &plan.digest, plan.authority)?,
            }),
        }
    }
}
