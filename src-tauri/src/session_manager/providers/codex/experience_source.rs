//! Read-only check for a single new Codex submission. This does not grant read
//! access, scan history, generate instructions, or move a durable cursor.
use crate::session_manager::migrate::{
    extract::{rules::codex::CodexRolloutPhaseV1, Classification, ExtractionRule, RawRecord},
    identity::validate_identity_field,
    package::reject_duplicate_keys,
};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

/// Native, independently verified values only. The owner rechecks this binding
/// before reading and before committing. The directory is already canonical.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Scope<'a> {
    pub desktop_user: &'a str,
    pub account: &'a str,
    pub project: &'a str,
    pub directory: &'a str,
    pub work_kind: &'a str,
    pub task: &'a str,
    pub thread: &'a str,
    pub turn: &'a str,
    pub grant_epoch: u64,
}

/// An independent native submission must attest the *entire* body as the
/// person's own words, excluding quotes, paste, tools and generated context.
/// Never derive this proof from a rollout, a prompt or a user-role label.
/// If the client cannot provide that distinction the caller must pass None.
pub(super) struct PersonalInput<'a> {
    pub(super) scope: Scope<'a>,
    pub(super) message: &'a str,
    pub(super) revision: &'a str,
    /// Timestamp of the bound response, not receipt or wall clock time.
    pub(super) response_ms: i64,
    pub(super) text_sha256: [u8; 32],
}

/// One verified rollout snapshot, with line endings intact. These records can
/// be non-adjacent. Do not synthesize missing context or infer it from paths.
pub(super) struct Lines<'a> {
    pub(super) header: &'a [u8],
    pub(super) start: &'a [u8],
    pub(super) context: &'a [u8],
    pub(super) response: &'a [u8],
}

/// Deduplicate by the original utterance within the verified account. Exclude
/// the log path, offset, revision and current enablement epoch.
#[derive(Clone, Copy, Hash, PartialEq, Eq)]
pub struct MessageKey<'a> {
    pub desktop_user: &'a str,
    pub account: &'a str,
    pub thread: &'a str,
    pub turn: &'a str,
    pub message: &'a str,
}

pub struct Source<'a> {
    pub key: MessageKey<'a>,
    pub scope: Scope<'a>,
    pub revision: &'a str,
    pub ordinal: u64,
    pub at_ms: i64,
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum Skip {
    Unverified,
    ScopeChanged,
    Incomplete,
    Malformed,
    Unsupported,
    Replay,
    NotPersonal,
    Mismatch,
}

fn line(bytes: &[u8], kind: &str) -> Result<(u64, i64, Value), Skip> {
    // Deliberately narrower than the display reader. Do not parse a final
    // partial line, even when its available bytes happen to form valid JSON.
    if bytes.len() > 64 * 1024 {
        return Err(Skip::Unsupported);
    }
    let raw = bytes.strip_suffix(b"\n").ok_or(Skip::Incomplete)?;
    let raw = raw.strip_suffix(b"\r").unwrap_or(raw);
    let raw = std::str::from_utf8(raw).map_err(|_| Skip::Malformed)?;
    if raw.contains(['\r', '\n']) || reject_duplicate_keys(raw).is_err() {
        return Err(Skip::Malformed);
    }
    let record: Value = serde_json::from_str(raw).map_err(|_| Skip::Malformed)?;
    if record["type"] != kind || !record["payload"].is_object() {
        return Err(Skip::Unsupported);
    }
    let keys = if kind == "response_item" {
        "timestamp ordinal type payload metadata"
    } else {
        "timestamp ordinal type payload"
    };
    if !only(&record, keys) {
        return Err(Skip::Unsupported);
    }
    let ordinal = record["ordinal"].as_u64().ok_or(Skip::Malformed)?;
    let at_ms =
        chrono::DateTime::parse_from_rfc3339(record["timestamp"].as_str().ok_or(Skip::Malformed)?)
            .map_err(|_| Skip::Malformed)?
            .timestamp_millis();
    Ok((ordinal, at_ms, record))
}

const SESSION_META_KEYS: &str = "\
    id session_id timestamp cwd cli_version originator source thread_source \
    forked_from_id attached_thread forked_from_ordinal_exclusive parent_thread_id \
    subagent_history_start_ordinal agent_nickname agent_role agent_path history_base \
    creator_user_id creator_account_id runtime_workspace_roots model_provider \
    base_instructions dynamic_tools selected_capability_roots memory_mode \
    history_mode multi_agent_version context_window git";

const TASK_STARTED_KEYS: &str = "\
    type turn_id root_turn_id turn_attribution trace_id \
    started_at model_context_window collaboration_mode_kind";

const TURN_CONTEXT_KEYS: &str = "\
    turn_id root_turn_id cwd model summary \
    approval_policy approvals_reviewer sandbox_policy \
    permission_profile active_permission_profile file_system_sandbox_policy \
    disabled_plugin_ids comp_hash collaboration_mode \
    multi_agent_version realtime_active cyber_access_program effort";

fn only(value: &Value, names: &str) -> bool {
    value.as_object().is_some_and(|obj| {
        obj.keys()
            .all(|k| names.split_ascii_whitespace().any(|name| k == name))
    })
}

fn opt_field(obj: &Value, key: &str, valid: impl FnOnce(&Value) -> bool) -> bool {
    obj.get(key).is_none_or(valid)
}

fn session_meta_extras_valid(session: &Value) -> bool {
    opt_field(session, "attached_thread", |v| v == false)
        && opt_field(session, "history_mode", |v| {
            matches!(v.as_str(), Some("legacy" | "paginated"))
        })
        && [
            "creator_user_id",
            "creator_account_id",
            "model_provider",
            "memory_mode",
            "multi_agent_version",
        ]
        .iter()
        .all(|key| opt_field(session, key, |v| v.is_null() || v.is_string()))
        && ["base_instructions", "context_window", "git"]
            .iter()
            .all(|key| opt_field(session, key, |v| v.is_null() || v.is_object()))
        && [
            "runtime_workspace_roots",
            "dynamic_tools",
            "selected_capability_roots",
        ]
        .iter()
        .all(|key| opt_field(session, key, |v| v.is_null() || v.is_array()))
}

fn turn_context_extras_valid(turn_context: &Value) -> bool {
    opt_field(turn_context, "model", Value::is_string)
        && opt_field(turn_context, "approval_policy", |v| {
            v.is_string() || v.is_object()
        })
        && opt_field(turn_context, "sandbox_policy", Value::is_object)
        && opt_field(turn_context, "disabled_plugin_ids", |v| {
            v.is_null() || v.is_array()
        })
        && opt_field(turn_context, "realtime_active", |v| {
            v.is_null() || v.is_boolean()
        })
        && [
            "summary",
            "approvals_reviewer",
            "comp_hash",
            "multi_agent_version",
            "cyber_access_program",
            "effort",
        ]
        .iter()
        .all(|key| opt_field(turn_context, key, |v| v.is_null() || v.is_string()))
        && [
            "permission_profile",
            "active_permission_profile",
            "file_system_sandbox_policy",
            "collaboration_mode",
        ]
        .iter()
        .all(|key| opt_field(turn_context, key, |v| v.is_null() || v.is_object()))
}

/// A colon can introduce a pasted speaker or role. Admit only concise,
/// independently attested requests with an explicit first-person or future
/// framing. Any ambiguity vetoes capture, never grants it.
fn allow_chinese_colon(text: &str) -> bool {
    let text = text.trim();
    let Some((head, tail)) = text.split_once('：') else {
        return false;
    };
    let tail = tail.trim();
    text.chars().count() <= 64
        && head.chars().count() >= 4
        && ["以后", "今后", "我希望", "我要求", "我想", "请以后"]
            .iter()
            .any(|prefix| head.split_whitespace().any(|word| word.starts_with(prefix)))
        && head
            .chars()
            .last()
            .is_some_and(|c| c.is_alphanumeric() || c == '）')
        && !tail.contains('：')
        && tail.chars().next().is_some_and(char::is_alphanumeric)
        && tail.chars().filter(|c| c.is_alphanumeric()).count() >= 2
        && ![
            "客户",
            "老板",
            "领导",
            "同事",
            "对方",
            "系统",
            "助手",
            "用户",
            "原文",
            "原话",
            "转述",
            "转发",
            "引用",
            "模板",
            "消息",
            "邮件",
            "写着",
            "写道",
            "告诉我",
            "说",
        ]
        .iter()
        .any(|label| text.contains(label))
}

fn check_rollout(lines: Lines<'_>, input: &PersonalInput<'_>) -> Result<(u64, i64), Skip> {
    let s = input.scope;
    let (head, _, header) = line(lines.header, "session_meta")?;
    let session = &header["payload"];
    // Codex 0.166.0 protocol/src/protocol.rs SessionMetaLine (SessionMeta + git):
    // reject forks, attached threads, inherited history bases, and subagent headers.
    if !session["forked_from_id"].is_null()
        || !session["forked_from_ordinal_exclusive"].is_null()
        || !session["parent_thread_id"].is_null()
        || !session["subagent_history_start_ordinal"].is_null()
        || !session["agent_nickname"].is_null()
        || !session["agent_role"].is_null()
        || !session["agent_type"].is_null()
        || !session["agent_path"].is_null()
        || !session["history_base"].is_null()
        || session["attached_thread"] == true
        || session["source"].get("subagent").is_some()
        || session["thread_source"] == "subagent"
    {
        return Err(Skip::Replay);
    }
    if session
        .get("thread_source")
        .is_some_and(|v| !v.is_null() && v != "user")
    {
        return Err(Skip::NotPersonal);
    }
    let (started, _, start) = line(lines.start, "event_msg")?;
    let (ctx, _, context) = line(lines.context, "turn_context")?;
    let turn = &start["payload"];
    let turn_context = &context["payload"];
    let (ordinal, at_ms, value) = line(lines.response, "response_item")?;
    if head != 0 || !(head < started && started < ctx && ctx < ordinal) {
        return Err(Skip::Malformed);
    }
    // Codex 0.166.0 tui/src/app/user_turn_submission.rs uses "user".
    // Treat this as a necessary filter only. It cannot attest a person.
    let attribution = &turn["turn_attribution"];
    if attribution["turn_id"] != s.turn {
        return Err(Skip::Mismatch);
    }
    if attribution["turn_trigger"] != "user"
        || !attribution["parent_turn_id"].is_null()
        || !attribution["initiating_agent_path"].is_null()
    {
        return Err(Skip::NotPersonal);
    }
    if attribution["root_turn_id"] != s.turn
        || turn["root_turn_id"] != s.turn
        || turn_context
            .get("root_turn_id")
            .is_some_and(|v| v != s.turn)
    {
        return Err(Skip::Mismatch);
    }
    // The extra fields describe a source, never a grant. Accept the tested
    // pairs together or neither, without weakening turn or submission checks.
    let desktop_fields = match (session.get("source"), session.get("originator")) {
        (None, None) => true,
        (Some(source), Some(origin)) => matches!(
            (source.as_str(), origin.as_str()),
            (Some("desktop"), Some("codex_desktop")) | (Some("vscode"), Some("Codex Desktop"))
        ),
        _ => false,
    };
    if session["cli_version"] != "0.166.0"
        || !desktop_fields
        || !only(session, SESSION_META_KEYS)
        || !session_meta_extras_valid(session)
        || turn["type"] != "task_started"
        || !only(turn, TASK_STARTED_KEYS)
        || !opt_field(turn, "trace_id", |v| v.is_null() || v.is_string())
        || !only(
            attribution,
            "turn_id root_turn_id turn_trigger parent_turn_id initiating_agent_path",
        )
        || !only(turn_context, TURN_CONTEXT_KEYS)
        || !turn_context_extras_valid(turn_context)
    {
        return Err(Skip::Unsupported);
    }
    if session["id"] != s.thread
        || session.get("session_id").is_some_and(|v| v != s.thread)
        || session["cwd"] != s.directory
        || turn["turn_id"] != s.turn
        || turn_context["turn_id"] != s.turn
        || turn_context["cwd"] != s.directory
    {
        return Err(Skip::Mismatch);
    }

    check_message(value, at_ms, input)?;
    Ok((ordinal, at_ms))
}

fn check_message(value: Value, at_ms: i64, input: &PersonalInput<'_>) -> Result<(), Skip> {
    let record = RawRecord {
        value,
        ts: Some(at_ms),
    };
    let Classification::RealUser { text, omitted } = CodexRolloutPhaseV1.classify(&record) else {
        return Err(Skip::NotPersonal);
    };
    let payload = &record.value["payload"];
    let info = &payload["internal_chat_message_metadata_passthrough"];
    let meta = &record.value["metadata"];
    let retained = &meta["retained_source"];
    if !only(
        payload,
        "type id role content internal_chat_message_metadata_passthrough",
    ) || !only(
        info,
        "turn_id create_time content_item_kinds content_item_metadata",
    ) || !only(
        meta,
        "retained_source client_authored user_input_order mcp_attribution",
    ) || !only(retained, "id revision complete")
        // Codex 0.166.0 history/src/lib.rs: developer/tool retention
        // metadata. Only the fixture's default is in scope for a user item.
        || meta["client_authored"] != false
        || !meta["user_input_order"].is_u64()
        || !info["create_time"].is_number()
        // Codex 0.166.0 history/src/lib.rs skips None mcp_attribution on write;
        // accept omission or explicit {"status":"none"}, forbid all other values.
        || meta
            .get("mcp_attribution")
            .is_some_and(|v| *v != json!({"status":"none"}))
        || omitted != Default::default()
        || payload["content"].as_array().map(Vec::len) != Some(1)
        || !only(&payload["content"][0], "type text")
        || info["content_item_kinds"] != json!(["user.text"])
        || info["content_item_metadata"] != json!([{"provenance":{"type":"user"}}])
    {
        return Err(Skip::NotPersonal);
    }
    if retained["complete"] != true {
        return Err(Skip::Incomplete);
    }
    if input.response_ms != at_ms
        || payload["id"] != input.message
        || info["turn_id"] != input.scope.turn
        || retained["id"]
            != json!({"message_id":input.message,"turn_id":input.scope.turn,"role":"user"})
        || retained["revision"] != input.revision
        || <[u8; 32]>::from(Sha256::digest(text.as_bytes())) != input.text_sha256
    {
        return Err(Skip::Mismatch);
    }
    // Extra veto for quoted, tagged, fenced, multi-line and template fragments.
    // Plain text alone is never evidence of authorship.
    if text.trim().is_empty() {
        return Err(Skip::NotPersonal);
    }
    if text.contains('：') && !allow_chinese_colon(&text) {
        return Err(Skip::NotPersonal);
    }
    let mut chars = text.chars().peekable();
    let mut after_word = false;
    while let Some(c) = chars.next() {
        let word = c.is_alphanumeric();
        let inner = matches!(c, '-' | '_' | '/')
            && after_word
            && chars.peek().is_some_and(|next| next.is_alphanumeric());
        if !(word || inner || " ，。、,.！!？?（）：".contains(c)) {
            return Err(Skip::NotPersonal);
        }
        after_word = word;
    }
    Ok(())
}

/// No mutation on either path. Recheck the key atomically when persisting.
pub(super) fn verify<'a>(
    current: Option<Scope<'_>>,
    input: Option<PersonalInput<'a>>,
    lines: Lines<'_>,
    already_recorded: impl FnOnce(&MessageKey<'a>) -> Option<bool>,
) -> Result<Source<'a>, Skip> {
    let input = input.ok_or(Skip::Unverified)?;
    let s = input.scope;
    if current != Some(s)
        || s.grant_epoch == 0
        || [
            s.desktop_user,
            s.account,
            s.project,
            s.directory,
            s.work_kind,
            s.task,
            s.thread,
            s.turn,
            input.message,
            input.revision,
        ]
        .iter()
        .any(|id| id.trim() != *id || validate_identity_field("source", id).is_err())
    {
        return Err(Skip::ScopeChanged);
    }

    let (ordinal, at_ms) = check_rollout(lines, &input)?;
    let key = MessageKey {
        desktop_user: s.desktop_user,
        account: s.account,
        thread: s.thread,
        turn: s.turn,
        message: input.message,
    };
    if already_recorded(&key).ok_or(Skip::Unverified)? {
        return Err(Skip::Replay);
    }
    Ok(Source {
        key,
        scope: s,
        revision: input.revision,
        ordinal,
        at_ms,
    })
}

#[cfg(test)]
#[path = "experience_source/tests.rs"]
mod tests;
