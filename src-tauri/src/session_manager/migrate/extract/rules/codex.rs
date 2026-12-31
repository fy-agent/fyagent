//! `codex.rollout.phase-v1`.
//!
//! Response items provide the lossless text. User messages require structured
//! provenance. Assistant finality comes from a phase or a corroborated
//! same-turn completion (see `turn_events`). Runtime
//! metadata, event mirrors and tool payloads never supply transcript text.

mod turn_events;

use std::borrow::Cow;
use std::collections::HashMap;
use std::path::Path;

use serde_json::Value;

use crate::session_manager::migrate::extract::strict_text::extract_text_strict;
use crate::session_manager::migrate::extract::{
    parse_timestamp_ms, read_jsonl_records, Classification, ExtractionRule, RawRecord, RawSource,
};
use crate::session_manager::migrate::model::{MigrationResult, OmittedCounts};

const PROVIDER_ID: &str = "codex";
pub const RULE_ID: &str = "codex.rollout.phase-v1";

/// Exact producer versions covered by rollout fixtures.
pub const VERIFIED_VERSIONS: &[&str] = &["=0.154.0", "=0.166.0"];

const RUNTIME_KINDS: &[&str] = &[
    "agents_md.instructions",
    "environments.environment_context",
    "host_skills.instructions",
    "permissions.instructions",
    "collaboration_mode.instructions",
    "multi_agent.role_instructions",
    "multi_agent.mode_instructions",
];

const USER_CONTENT_KINDS: &[&str] = &["user.text", "user.image"];

const TOOL_PAYLOAD_TYPES: &[&str] = &[
    "tool_call",
    "tool_output",
    "function_call",
    "function_call_output",
    "local_shell_call",
    "local_shell_call_output",
    "custom_tool_call",
    "custom_tool_call_output",
    "web_search_call",
];

pub struct CodexRolloutPhaseV1;

impl ExtractionRule for CodexRolloutPhaseV1 {
    fn provider_id(&self) -> &'static str {
        PROVIDER_ID
    }

    fn rule_id(&self) -> &'static str {
        RULE_ID
    }

    fn verified_versions(&self) -> &'static [&'static str] {
        VERIFIED_VERSIONS
    }

    fn load_source(&self, source_path: &str) -> MigrationResult<RawSource> {
        let path = Path::new(source_path)
            .canonicalize()
            .map_err(|e| super::super::storage::unreadable(PROVIDER_ID, e))?;
        let mut records = read_jsonl_records(PROVIDER_ID, &path)?;
        let Some((header, remaining)) = records.split_first() else {
            return Err(super::super::storage::unreadable(
                PROVIDER_ID,
                "会话文件为空",
            ));
        };
        if header.value["type"] != "session_meta"
            || remaining
                .iter()
                .any(|record| record.value["type"] == "session_meta")
        {
            return Err(super::super::storage::unreadable(
                PROVIDER_ID,
                "会话文件应以唯一的 session_meta 会话头开头",
            ));
        }
        let payload = &header.value["payload"];
        if !payload.is_object() {
            return Err(super::super::storage::unreadable(
                PROVIDER_ID,
                "会话头缺少有效的 payload 对象",
            ));
        }
        for field in ["id", "cli_version"] {
            if !payload[field].is_null()
                && !payload[field]
                    .as_str()
                    .is_some_and(|s| !s.trim().is_empty())
            {
                return Err(super::super::storage::unreadable(
                    PROVIDER_ID,
                    format!("会话头的 {field} 必须为非空字符串"),
                ));
            }
        }
        turn_events::resolve_completed_turns(&mut records)?;
        validate_final_events(&records)?;
        let home = crate::codex_config::get_codex_config_dir()
            .canonicalize()
            .ok();
        let store = home.filter(|home| {
            ["sessions", "archived_sessions"].iter().any(|name| {
                home.join(name)
                    .canonicalize()
                    .ok()
                    .is_some_and(|dir| path.starts_with(dir))
            })
        });
        let store_key = store
            .as_deref()
            .unwrap_or(&path)
            .to_string_lossy()
            .into_owned();
        let fingerprint = store.as_ref().and_then(|root| {
            use std::io::Read;
            let file = std::fs::File::open(root.join("installation_id")).ok()?;
            let mut raw = String::new();
            file.take(257).read_to_string(&mut raw).ok()?;
            if raw.len() > 256 {
                return None;
            }
            uuid::Uuid::parse_str(raw.trim())
                .ok()
                .map(|id| id.to_string())
        });
        let mut source = build_source(records, store_key, fingerprint);
        source.canonical_store_path = store;
        Ok(source)
    }

    fn classify(&self, record: &RawRecord) -> Classification {
        classify_record(&record.value)
    }
}

/// Package v1 keeps message order but carries no turn IDs. Before flattening,
/// ensure every final following a user belongs to that user's native turn.
#[derive(Default)]
pub(in crate::session_manager::migrate::extract) struct TurnOwnership<'a> {
    context: Option<&'a str>,
    boundary: usize,
    last_user: Option<(usize, Option<&'a str>)>,
}

impl<'a> TurnOwnership<'a> {
    pub(in crate::session_manager::migrate::extract) fn observe(
        &mut self,
        record: &'a RawRecord,
        classification: &Classification,
    ) -> MigrationResult<()> {
        let value = &record.value;
        let payload = &value["payload"];
        let error = || {
            super::super::storage::unreadable(
                PROVIDER_ID,
                "无法确认提问和最终回复属于同一轮，不能将不同轮次导出为一组问答。",
            )
        };
        let turn_id = |field: &'a Value| match field {
            Value::Null => Ok(None),
            Value::String(id) if !id.trim().is_empty() => Ok(Some(id.as_str())),
            _ => Err(error()),
        };
        match (value["type"].as_str(), payload["type"].as_str()) {
            (Some("event_msg"), Some("task_started" | "task_complete" | "turn_aborted")) => {
                self.boundary += 1;
                self.context = if payload["type"] == "task_started" {
                    turn_id(&payload["turn_id"])?
                } else {
                    None
                };
            }
            (Some("turn_context"), _) => {
                if let Some(id) = turn_id(&payload["turn_id"])? {
                    if self.context.is_some_and(|previous| previous != id) {
                        self.boundary += 1;
                    }
                    self.context = Some(id);
                }
            }
            _ => {}
        }
        if !matches!(
            classification,
            Classification::RealUser { .. } | Classification::FinalAnswer { .. }
        ) {
            return Ok(());
        }
        let passthrough =
            turn_id(&payload["internal_chat_message_metadata_passthrough"]["turn_id"])?;
        let retained = turn_id(&value["metadata"]["retained_source"]["id"]["turn_id"])?;
        let mut owner_id = self.context;
        for id in [passthrough, retained].into_iter().flatten() {
            if owner_id.is_some_and(|previous| previous != id) {
                return Err(error());
            }
            owner_id = Some(id);
        }
        // Both IDs may be absent in legacy rollouts. Only the uninterrupted
        // ordered stream can then bind the pair. A partially identified pair
        // needs a native context that supplies the missing ID.
        let owner = (self.boundary, owner_id);
        if matches!(classification, Classification::RealUser { .. }) {
            self.last_user = Some(owner);
        } else if self.last_user.is_some_and(|last| last != owner) {
            return Err(error());
        }
        Ok(())
    }
}

fn build_source(
    records: Vec<RawRecord>,
    store_key: String,
    store_fingerprint: Option<String>,
) -> RawSource {
    let mut session_id = None;
    let mut source_cli_version = None;
    let mut workspace_path = None;
    let mut created_at = None;
    let mut last_active_at = None;

    for record in &records {
        if created_at.is_none() {
            created_at = record.ts;
        }
        if record.ts.is_some() {
            last_active_at = record.ts;
        }
        if record.value.get("type").and_then(Value::as_str) != Some("session_meta") {
            continue;
        }
        let Some(payload) = record.value.get("payload") else {
            continue;
        };
        if source_cli_version.is_none() {
            source_cli_version = payload
                .get("cli_version")
                .and_then(Value::as_str)
                .map(str::to_string);
        }
        if session_id.is_none() {
            session_id = payload
                .get("id")
                .and_then(Value::as_str)
                .map(str::to_string);
        }
        if workspace_path.is_none() {
            workspace_path = payload
                .get("cwd")
                .and_then(Value::as_str)
                .map(str::to_string);
        }
        if let Some(ts) = payload.get("timestamp").and_then(parse_timestamp_ms) {
            created_at.get_or_insert(ts);
        }
    }

    RawSource {
        records,
        source_cli_version,
        canonical_store_path: None,
        session_id,
        workspace_path,
        // The rollout does not carry a user-facing title; the display reader
        // derives one from other stores. A package must not invent one.
        title: None,
        created_at,
        last_active_at,
        store_key,
        store_fingerprint,
    }
}

#[cfg(test)]
#[test]
fn mirror_text_borrows_single_fragments_and_joins_utf8_blocks() {
    let only = String::from("问题");
    assert!(
        matches!(join_text([only.as_str()].into_iter()), Cow::Borrowed(s) if s.as_ptr() == only.as_ptr())
    );
    let blocks = serde_json::json!([{"type":"input_image"}, {"type":"input_text", "text":only}]);
    let content = extract_user_content(blocks.as_array().unwrap()).unwrap();
    assert!(
        matches!(content.text, Cow::Borrowed(s) if s.as_ptr() == blocks[1]["text"].as_str().unwrap().as_ptr())
    );
    let wrapped = serde_json::json!([
        {"type":"input_text","text":"<image name=[Image #1] path=\"/tmp/a.png\">"},
        {"type":"input_image"},
        {"type":"input_text","text":"</image>"},
        {"type":"input_text","text":only}
    ]);
    let content = extract_user_content(wrapped.as_array().unwrap()).unwrap();
    assert!(
        matches!(content.text, Cow::Borrowed(s) if s.as_ptr() == wrapped[3]["text"].as_str().unwrap().as_ptr())
    );
    let multi = serde_json::json!([
        {"type":"input_text","text":"问"},
        {"type":"input_text","text":"题"}
    ]);
    let content = extract_user_content(multi.as_array().unwrap()).unwrap();
    assert!(matches!(content.text, Cow::Owned(ref s) if s == &only && s.capacity() == only.len()));
    let payload = serde_json::json!({"content":[{"type":"output_text","text":only}]});
    assert!(
        matches!(output_text(&payload), Some(Cow::Borrowed(s)) if s.as_ptr() == payload["content"][0]["text"].as_str().unwrap().as_ptr())
    );
    assert!(
        matches!(join_text(["问", "题"].into_iter()), Cow::Owned(s) if s == only && s.capacity() == only.len())
    );
}

fn join_text<'a>(mut parts: impl Iterator<Item = &'a str> + Clone) -> Cow<'a, str> {
    let Some(first) = parts.next() else {
        return Cow::Borrowed("");
    };
    let Some(second) = parts.next() else {
        return Cow::Borrowed(first);
    };
    let mut text = String::with_capacity(
        first.len() + second.len() + parts.clone().map(str::len).sum::<usize>(),
    );
    text.push_str(first);
    text.push_str(second);
    for part in parts {
        text.push_str(part);
    }
    Cow::Owned(text)
}

fn output_text(payload: &Value) -> Option<Cow<'_, str>> {
    let blocks = payload["content"].as_array()?;
    all_blocks_are_output_text(payload.get("content"))
        .then(|| join_text(blocks.iter().filter_map(|b| b["text"].as_str())))
}

fn citation_suffix(response: &str, displayed: &str) -> bool {
    const OPEN: &str = "<oai-mem-citation>";
    const CLOSE: &str = "</oai-mem-citation>";
    response
        .strip_prefix(displayed)
        .and_then(|s| s.trim().strip_prefix(OPEN))
        .and_then(|s| s.strip_suffix(CLOSE))
        .is_some_and(|body| !body.contains(OPEN) && !body.contains(CLOSE))
}

/// A known final event can precede its lossless response item when a crash
/// interrupts persistence. Do not treat that recorded answer as "no answer".
/// The event never supplies exported text, and unphased legacy events make no
/// new finality claim. Counts preserve repeated identical final messages.
fn validate_final_events(records: &[RawRecord]) -> MigrationResult<()> {
    let mut responses: HashMap<Cow<'_, str>, usize> = HashMap::new();
    for record in records {
        let value = &record.value;
        if value.get("type").and_then(Value::as_str) != Some("response_item") {
            continue;
        }
        let Some(payload) = value.get("payload") else {
            continue;
        };
        if payload.get("type").and_then(Value::as_str) == Some("message")
            && payload.get("role").and_then(Value::as_str) == Some("assistant")
            && payload.get("phase").and_then(Value::as_str) == Some("final_answer")
        {
            if let Some(text) = output_text(payload) {
                *responses.entry(text).or_default() += 1;
            }
        }
    }
    for (index, record) in records.iter().enumerate() {
        let value = &record.value;
        if value.get("type").and_then(Value::as_str) != Some("event_msg") {
            continue;
        }
        let Some(payload) = value.get("payload") else {
            continue;
        };
        if payload.get("type").and_then(Value::as_str) != Some("agent_message")
            || payload.get("phase").and_then(Value::as_str) != Some("final_answer")
        {
            continue;
        }
        let text = payload.get("message").and_then(Value::as_str);
        let matched = text.is_some_and(|text| {
            if payload["memory_citation"].is_object() {
                if let Some(count) = responses.iter_mut().find_map(|(full, count)| {
                    (*count > 0 && citation_suffix(full, text)).then_some(count)
                }) {
                    *count -= 1;
                    return true;
                }
            }
            if let Some(count) = responses.get_mut(text).filter(|count| **count > 0) {
                *count -= 1;
                return true;
            }
            false
        });
        if !matched {
            return Err(
                crate::session_manager::migrate::model::MigrationError::FinalAnswerIndeterminate {
                    seq: index as u32,
                    reason: "记录了最终回复事件，但找不到与之匹配的完整回复正文".into(),
                },
            );
        }
    }
    Ok(())
}

fn classify_record(value: &Value) -> Classification {
    let Some(payload) = value.get("payload").filter(|value| value.is_object()) else {
        return Classification::Indeterminate {
            reason: "记录缺少有效的 payload 对象".into(),
        };
    };
    match value.get("type").and_then(Value::as_str) {
        Some("response_item") => {}
        Some("event_msg") if payload.get("type").and_then(Value::as_str).is_some() => {
            return Classification::Skip;
        }
        Some(
            "session_meta"
            | "turn_context"
            | "compacted"
            | "world_state"
            | "token_usage_record"
            | "inter_agent_communication_metadata",
        ) => {
            return Classification::Skip;
        }
        _ => {
            return Classification::Indeterminate {
                reason: "无法识别记录类型，或事件缺少 type 字段".into(),
            }
        }
    }
    let payload_type = payload.get("type").and_then(Value::as_str).unwrap_or("");
    if TOOL_PAYLOAD_TYPES.contains(&payload_type) {
        return Classification::ToolEvent;
    }
    if matches!(
        payload_type,
        "additional_tools" | "configuration_update" | "agent_message"
    ) {
        // Tool definitions, live settings and inter-agent traffic are not user turns.
        return Classification::RuntimeInjection;
    }
    if payload_type == "reasoning" {
        return Classification::Reasoning;
    }
    if payload_type != "message" {
        return Classification::Indeterminate {
            reason: format!("无法识别的回复记录类型 `{payload_type}`"),
        };
    }

    let role = payload.get("role").and_then(Value::as_str).unwrap_or("");
    if role == "developer" || role == "system" {
        return Classification::RuntimeInjection;
    }

    match role {
        "user" => classify_user(payload),
        "assistant" => classify_assistant(payload),
        other => Classification::Indeterminate {
            reason: format!("无法识别的消息角色 `{other}`"),
        },
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum UserOrigin {
    User,
    Runtime,
}

fn user_origin(payload: &Value) -> Result<UserOrigin, Classification> {
    let metadata = &payload["internal_chat_message_metadata_passthrough"];
    let kinds = metadata.get("content_item_kinds");
    let blocks = payload["content"].as_array();
    let origin_from_kinds = match kinds {
        None => None,
        Some(Value::Array(items)) if !items.is_empty() => {
            if items.iter().all(|v| {
                v.as_str()
                    .is_some_and(|kind| USER_CONTENT_KINDS.contains(&kind))
            }) {
                Some(UserOrigin::User)
            } else if items
                .iter()
                .all(|v| v.as_str().is_some_and(|kind| RUNTIME_KINDS.contains(&kind)))
            {
                Some(UserOrigin::Runtime)
            } else {
                return Err(Classification::Indeterminate {
                    reason: "用户消息的来源标记无法识别或相互冲突".into(),
                });
            }
        }
        Some(_) => {
            return Err(Classification::Indeterminate {
                reason: "用户消息的 content_item_kinds 必须为非空列表".into(),
            })
        }
    };
    let origin_from_blocks = match metadata.get("content_item_metadata") {
        None => None,
        Some(Value::Array(items))
            if !items.is_empty() && Some(items.len()) == blocks.map(Vec::len) =>
        {
            if items.iter().all(|v| v["provenance"]["type"] == "user") {
                Some(UserOrigin::User)
            } else if items.iter().all(|v| {
                matches!(
                    v["provenance"]["type"].as_str(),
                    Some("agents_md" | "harness" | "skills")
                )
            }) {
                Some(UserOrigin::Runtime)
            } else {
                return Err(Classification::Indeterminate {
                    reason: "用户消息的逐块 provenance 无法识别或相互冲突".into(),
                });
            }
        }
        Some(_) => {
            return Err(Classification::Indeterminate {
                reason: "用户消息的逐块 provenance 数量不匹配或格式损坏".into(),
            })
        }
    };
    if origin_from_kinds.is_some()
        && origin_from_blocks.is_some()
        && origin_from_kinds != origin_from_blocks
    {
        return Err(Classification::Indeterminate {
            reason: "用户消息的 content_item_kinds 与逐块 provenance 冲突".into(),
        });
    }
    match origin_from_kinds.or(origin_from_blocks) {
        Some(origin) => Ok(origin),
        None => Err(Classification::Indeterminate {
            reason: "用户消息缺少可验证的来源标记 content_item_kinds".into(),
        }),
    }
}

struct ExtractedUserContent<'a> {
    text: Cow<'a, str>,
    has_real_text_block: bool,
    omitted: OmittedCounts,
}

fn is_image_open_tag(block: &Value) -> bool {
    if block["type"] != "input_text" {
        return false;
    }
    let Some((number, suffix)) = block["text"]
        .as_str()
        .and_then(|text| text.strip_prefix("<image name=[Image #"))
        .and_then(|text| text.split_once(']'))
    else {
        return false;
    };
    let valid_path = suffix
        .strip_prefix(" path=\"")
        .and_then(|s| s.strip_suffix("\">"))
        .is_some_and(|path| {
            !path.is_empty()
                && !path
                    .bytes()
                    .any(|b| matches!(b, b'\n' | b'\r' | 0 | b'<' | b'>'))
        });
    let positive_number = matches!(
        number.as_bytes(),
        [b'1'..=b'9', rest @ ..] if rest.iter().all(u8::is_ascii_digit)
    );
    positive_number && (suffix == ">" || valid_path)
}

fn contains_image_tag_marker(text: &str) -> bool {
    let bytes = text.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] != b'<' {
            i += 1;
            continue;
        }
        i += 1;
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if i < bytes.len() && bytes[i] == b'/' {
            i += 1;
            while i < bytes.len() && bytes[i].is_ascii_whitespace() {
                i += 1;
            }
        }
        if bytes
            .get(i..i + 5)
            .is_some_and(|tag| tag.eq_ignore_ascii_case(b"image"))
        {
            return true;
        }
    }
    false
}

/// Codex 0.166+ surrounds an `input_image` with synthetic `input_text` blocks
/// (`<image name=[Image #N] path="...">` and `</image>`). Strip only complete
/// 3-block wrappers around a real `input_image` so host paths never leak into
/// exported `UserText`, while keeping literal user text intact.
fn visit_user_content<'a>(
    blocks: &'a [Value],
    mut visit: impl FnMut(&'a str),
) -> Option<OmittedCounts> {
    let mut omitted = OmittedCounts::default();
    let mut remaining = blocks;
    let mut previous_image = false;
    while let [first, rest @ ..] = remaining {
        if let [image, close, tail @ ..] = rest {
            if is_image_open_tag(first)
                && image.get("type").and_then(Value::as_str) == Some("input_image")
                && close.get("type").and_then(Value::as_str) == Some("input_text")
                && close.get("text").and_then(Value::as_str) == Some("</image>")
            {
                omitted.attachments += 1;
                omitted.runtime_injections += 2;
                remaining = tail;
                previous_image = false;
                continue;
            }
        }
        match first.get("type").and_then(Value::as_str) {
            Some("input_text") => {
                let fragment = first.get("text").and_then(Value::as_str)?;
                let adjacent_to_image =
                    previous_image || rest.first().is_some_and(|b| b["type"] == "input_image");
                if adjacent_to_image && contains_image_tag_marker(fragment) {
                    return None;
                }
                visit(fragment);
            }
            Some("input_image" | "input_file") => {
                omitted.attachments += 1;
            }
            _ => return None,
        }
        previous_image = first["type"] == "input_image";
        remaining = rest;
    }
    Some(omitted)
}

fn extract_user_content(blocks: &[Value]) -> Option<ExtractedUserContent<'_>> {
    let mut first = None;
    let mut multiple = false;
    let mut bytes = 0;
    let omitted = visit_user_content(blocks, |part| {
        multiple |= first.replace(part).is_some();
        bytes += part.len();
    })?;
    let has_real_text_block = first.is_some();
    let text = if multiple {
        let mut joined = String::with_capacity(bytes);
        visit_user_content(blocks, |part| joined.push_str(part))?;
        Cow::Owned(joined)
    } else {
        Cow::Borrowed(first.unwrap_or(""))
    };
    Some(ExtractedUserContent {
        text,
        has_real_text_block,
        omitted,
    })
}

fn user_mirror_key(payload: &Value) -> Option<(Cow<'_, str>, u32)> {
    if !matches!(user_origin(payload), Ok(UserOrigin::User)) {
        return None;
    }
    let blocks = payload.get("content")?.as_array()?;
    let extracted = extract_user_content(blocks)?;
    if !extracted.has_real_text_block && extracted.omitted.attachments == 0 {
        return None;
    }
    Some((extracted.text, extracted.omitted.attachments))
}

fn classify_user(payload: &Value) -> Classification {
    match user_origin(payload) {
        Ok(UserOrigin::Runtime) => return Classification::RuntimeInjection,
        Ok(UserOrigin::User) => {}
        Err(indeterminate) => return indeterminate,
    }
    let kinds = payload["internal_chat_message_metadata_passthrough"].get("content_item_kinds");
    let Some(extracted) = payload
        .get("content")
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .and_then(extract_user_content)
    else {
        return Classification::Indeterminate {
            reason: "用户消息缺少有效的 input_text 正文块".to_string(),
        };
    };
    if !extracted.has_real_text_block
        || kinds
            .and_then(Value::as_array)
            .is_some_and(|items| !items.iter().any(|kind| kind == "user.text"))
    {
        return Classification::Indeterminate {
            reason: "用户消息缺少有效的 input_text 正文块".to_string(),
        };
    }
    Classification::RealUser {
        text: extracted.text.into_owned(),
        omitted: extracted.omitted,
    }
}

fn classify_assistant(payload: &Value) -> Classification {
    match payload.get("phase").and_then(Value::as_str) {
        Some("commentary") => Classification::Commentary,
        Some("final_answer") => {
            if !all_blocks_are_output_text(payload.get("content")) {
                return Classification::Indeterminate {
                    reason: "最终回复缺少有效的 output_text 正文块".to_string(),
                };
            }
            let strict = extract_text_strict(payload.get("content").unwrap_or(&Value::Null));
            Classification::FinalAnswer {
                text: strict.text,
                omitted: strict.omitted,
            }
        }
        Some(other) => Classification::Indeterminate {
            reason: format!("无法识别的回复阶段 `{other}`"),
        },
        None => Classification::Indeterminate {
            reason: "缺少回复阶段 phase，无法确认最终回复".to_string(),
        },
    }
}

fn all_blocks_are_output_text(content: Option<&Value>) -> bool {
    match content {
        Some(Value::Array(items)) => {
            !items.is_empty()
                && items.iter().all(|item| {
                    item.get("type").and_then(Value::as_str) == Some("output_text")
                        && item.get("text").and_then(Value::as_str).is_some()
                })
        }
        // A bare string body has no block structure to verify against the
        // observed 0.154.0 shape, so it is not accepted as a proven final
        // answer.
        _ => false,
    }
}

#[cfg(test)]
mod tests;
