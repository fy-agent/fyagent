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
        if !payload["id"].is_null() && !payload["id"].as_str().is_some_and(|s| !s.trim().is_empty())
        {
            return Err(super::super::storage::unreadable(
                PROVIDER_ID,
                "会话头的 id 必须为非空字符串",
            ));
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
                .filter(|version| !version.trim().is_empty())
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
mod tests {
    use super::*;
    use crate::session_manager::migrate::extract::build_session;
    use crate::session_manager::migrate::model::{MessageKind, MigrationError, PathFamily};
    use serde_json::json;

    /// Rollout lines in the shape recorded by the 0.154.0 isolated probe
    /// (`evidence/codex-probe/findings.md`, technical design §6.4 table).
    fn line(payload: Value) -> RawRecord {
        RawRecord {
            value: json!({
                "timestamp": "2026-09-22T01:16:15Z",
                "type": "response_item",
                "payload": payload,
            }),
            ts: Some(1_790_000_000_000),
        }
    }

    fn user_text(text: &str) -> Value {
        json!({
            "type": "message",
            "role": "user",
            "content": [{"type": "input_text", "text": text}],
            "internal_chat_message_metadata_passthrough": {
                "turn_id": "turn-1",
                "content_item_kinds": ["user.text"]
            }
        })
    }

    fn final_answer(text: &str) -> Value {
        json!({
            "type": "message",
            "role": "assistant",
            "phase": "final_answer",
            "content": [{"type": "output_text", "text": text}],
            "internal_chat_message_metadata_passthrough": {
                "turn_id": "turn-1",
                "content_item_kinds": ["assistant.text"]
            }
        })
    }

    fn session_meta() -> RawRecord {
        RawRecord {
            value: json!({
                "timestamp": "2026-09-22T01:16:14Z",
                "type": "session_meta",
                "payload": {"id": "01a0c4f7-e678-7063-8763-390ed30a27e1", "cwd": "/tmp/my-project", "cli_version": "0.154.0"}
            }),
            ts: Some(1_790_000_000_000),
        }
    }

    fn extract(
        records: Vec<RawRecord>,
    ) -> MigrationResult<crate::session_manager::migrate::model::MigratableSession> {
        extract_from_store(records, "unit-test-store", "unit-test-source")
    }

    fn extract_from_store(
        records: Vec<RawRecord>,
        store_key: &str,
        source_path: &str,
    ) -> MigrationResult<crate::session_manager::migrate::model::MigratableSession> {
        let state = tempfile::tempdir().expect("state dir");
        crate::session_manager::migrate::identity::with_local_state_dir(state.path(), || {
            let source = build_source(records, store_key.to_string(), None);
            build_session(&CodexRolloutPhaseV1, &source, source_path)
        })
    }

    #[test]
    fn ignore_optional_cli_metadata_but_reject_corrupt_identity() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("session.jsonl");
        let path = path.to_str().unwrap();
        for payload in [
            json!({}),
            json!({"id":null,"cli_version":null}),
            json!({"cli_version":166}),
            json!({"cli_version":""}),
            json!({"cli_version":"experimental"}),
        ] {
            let record = json!({"type":"session_meta","payload":payload});
            std::fs::write(path, record.to_string()).unwrap();
            assert!(CodexRolloutPhaseV1.load_source(path).is_ok());
        }
        for payload in [json!({"id":[]}), json!([])] {
            let record = json!({"type":"session_meta","payload":payload});
            std::fs::write(path, record.to_string()).unwrap();
            assert!(matches!(
                CodexRolloutPhaseV1.load_source(path),
                Err(MigrationError::SourceUnreadable { .. })
            ));
        }
    }

    #[test]
    fn rejects_unknown_envelopes_and_untyped_user_blocks() {
        let unknown = json!({"type":"new_record_type","payload":{}});
        assert!(matches!(
            classify_record(&unknown),
            Classification::Indeterminate { .. }
        ));
        let mut user = user_text("question");
        user["content"] = json!([{"text":"untyped"}]);
        assert!(matches!(
            classify_record(&line(user).value),
            Classification::Indeterminate { .. }
        ));
        for kind in ["tool_call", "tool_output"] {
            assert_eq!(
                classify_record(&line(json!({"type":kind,"text":"not a final answer"})).value),
                Classification::ToolEvent
            );
        }
    }

    #[test]
    fn keeps_user_text_and_final_answers_in_order() {
        let session = extract(vec![
            session_meta(),
            line(user_text("My codeword is maple-73.")),
            line(final_answer("Noted.")),
            line(user_text("Repeat it.")),
            line(final_answer("maple-73")),
        ])
        .expect("extract");

        let projection: Vec<(MessageKind, &str)> = session
            .messages
            .iter()
            .map(|message| (message.kind, message.text.as_str()))
            .collect();
        assert_eq!(
            projection,
            vec![
                (MessageKind::UserText, "My codeword is maple-73."),
                (MessageKind::AssistantFinal, "Noted."),
                (MessageKind::UserText, "Repeat it."),
                (MessageKind::AssistantFinal, "maple-73"),
            ]
        );
        assert_eq!(session.extraction.rule_id, RULE_ID);
        assert_eq!(
            session.extraction.rule_verified_versions,
            vec!["=0.154.0", "=0.166.0"]
        );
        assert!(session.extraction.open_user_messages.is_empty());
        assert_eq!(
            session.messages.iter().map(|m| m.seq).collect::<Vec<_>>(),
            vec![0, 1, 2, 3]
        );
    }

    #[test]
    fn drops_developer_and_user_role_runtime_injections() {
        let injected_as_user = json!({
            "type": "message",
            "role": "user",
            "content": [{"type": "input_text", "text": "# AGENTS.md instructions"}],
            "internal_chat_message_metadata_passthrough": {
                "content_item_kinds": ["agents_md.instructions", "environments.environment_context"]
            }
        });
        let developer = json!({
            "type": "message",
            "role": "developer",
            "content": [{"type": "input_text", "text": "<permissions>"}],
            "internal_chat_message_metadata_passthrough": {
                "content_item_kinds": ["permissions.instructions"]
            }
        });

        let session = extract(vec![
            session_meta(),
            line(developer),
            line(injected_as_user),
            line(user_text("Fix the login bug")),
            line(final_answer("Fixed.")),
        ])
        .expect("extract");

        assert_eq!(session.messages.len(), 2);
        assert_eq!(session.messages[0].text, "Fix the login bug");
        assert_eq!(session.extraction.omitted.runtime_injections, 2);
        assert!(!session
            .messages
            .iter()
            .any(|message| message.text.contains("AGENTS.md")));
    }

    #[test]
    fn commentary_is_omitted_not_treated_as_a_final_answer() {
        let commentary = json!({
            "type": "message",
            "role": "assistant",
            "phase": "commentary",
            "content": [{"type": "output_text", "text": "Checking now."}],
        });
        let session = extract(vec![
            session_meta(),
            line(user_text("Do it")),
            line(commentary),
            line(final_answer("Done")),
        ])
        .expect("extract");

        assert_eq!(session.messages.len(), 2);
        assert_eq!(session.extraction.omitted.commentary_messages, 1);
        assert!(!session
            .messages
            .iter()
            .any(|message| message.text.contains("Checking now")));
    }

    #[test]
    fn missing_phase_blocks_the_export_at_any_position() {
        let no_phase = json!({
            "type": "message",
            "role": "assistant",
            "content": [{"type": "output_text", "text": "Probably done?"}],
        });

        // Mid-transcript.
        let error = extract(vec![
            session_meta(),
            line(user_text("q1")),
            line(no_phase.clone()),
            line(user_text("q2")),
            line(final_answer("a2")),
        ])
        .expect_err("missing phase must block");
        assert!(matches!(
            error,
            MigrationError::FinalAnswerIndeterminate { ref reason, .. } if reason == "缺少回复阶段 phase，无法确认最终回复"
        ));

        // Last turn: no exemption.
        let error = extract(vec![session_meta(), line(user_text("q1")), line(no_phase)])
            .expect_err("missing phase must block on the final turn too");
        assert_eq!(error.code(), "finalAnswerIndeterminate");
    }

    #[test]
    fn unknown_inject_only_items_are_not_re_exportable() {
        // Restored threads come back with content_item_kinds ["unknown"].
        // Accepting them would let a round trip launder unverified content.
        let injected_user = json!({
            "type": "message",
            "role": "user",
            "content": [{"type": "input_text", "text": "migrated question"}],
            "internal_chat_message_metadata_passthrough": {"content_item_kinds": ["unknown"]}
        });
        let error = extract(vec![session_meta(), line(injected_user)])
            .expect_err("unknown kinds must block");
        assert!(matches!(
            error,
            MigrationError::FinalAnswerIndeterminate { ref reason, .. }
                if reason.contains("来源标记无法识别")
        ));
    }

    #[test]
    fn mixed_user_and_runtime_provenance_blocks_instead_of_losing_user_text() {
        let mut user = user_text("genuine question");
        user["internal_chat_message_metadata_passthrough"]["content_item_kinds"] =
            json!(["user.text", "agents_md.instructions"]);
        assert!(matches!(
            classify_record(&line(user).value),
            Classification::Indeterminate { .. }
        ));
        let mut user = user_text("genuine question");
        user["internal_chat_message_metadata_passthrough"]["content_item_kinds"] =
            json!(["user.text", null]);
        assert!(matches!(
            classify_record(&line(user).value),
            Classification::Indeterminate { .. }
        ));
    }

    #[test]
    fn item_provenance_must_cover_each_block_and_agree_with_kinds() {
        let mut user = user_text("question");
        let meta = "internal_chat_message_metadata_passthrough";
        user[meta]["content_item_metadata"] = json!([{"provenance":{"type":"harness"}}]);
        assert!(matches!(
            classify_user(&user),
            Classification::Indeterminate { .. }
        ));
        user[meta]
            .as_object_mut()
            .unwrap()
            .remove("content_item_kinds");
        assert_eq!(classify_user(&user), Classification::RuntimeInjection);
        user[meta]["content_item_metadata"][0]["provenance"]["type"] = json!("user");
        assert!(matches!(
            classify_user(&user),
            Classification::RealUser { .. }
        ));
        user["content"]
            .as_array_mut()
            .unwrap()
            .push(json!({"type":"input_text","text":"extra"}));
        assert!(matches!(
            classify_user(&user),
            Classification::Indeterminate { .. }
        ));
    }

    #[test]
    fn recorded_final_missing_response_after_crash_blocks_and_counts_duplicates() {
        let event = || RawRecord {
            value: json!({"type":"event_msg","payload":{"type":"agent_message","phase":"final_answer","message":"same final"}}),
            ts: None,
        };
        let response = || line(final_answer("same final"));
        assert!(validate_final_events(&[event(), response()]).is_ok());
        assert!(validate_final_events(&[event(), response(), event()]).is_err());
        assert!(validate_final_events(&[event(), response(), event(), response()]).is_ok());
        let mut cited = event();
        cited.value["payload"]["memory_citation"] = json!({"entries":[]});
        for (suffix, valid) in [
            ("<oai-mem-citation>a</oai-mem-citation>", true),
            ("<oai-mem-citation></oai-mem-citation>", true),
            (
                "<oai-mem-citation>foo</oai-mem-citation>bar<oai-mem-citation>baz</oai-mem-citation>",
                false,
            ),
            (
                "<oai-mem-citation>a<oai-mem-citation>b</oai-mem-citation>",
                false,
            ),
            (
                "<oai-mem-citation>a</oai-mem-citation>hidden</oai-mem-citation>",
                false,
            ),
            ("hidden <oai-mem-citation>a</oai-mem-citation>", false),
            ("<oai-mem-citation>a</oai-mem-citation>hidden", false),
            (
                "<oai-mem-citation>a</oai-mem-citation><oai-mem-citation>b</oai-mem-citation>",
                false,
            ),
        ] {
            let response = line(final_answer(&format!("same final\n{suffix}")));
            assert_eq!(
                validate_final_events(&[cited.clone(), response]).is_ok(),
                valid,
                "unexpected citation validation for {suffix:?}"
            );
        }
        // Cited turn followed by uncited turn with identical displayed base text
        // must match the cited response first so the uncited turn is not starved.
        let cited_response = line(final_answer(
            "same final\n<oai-mem-citation>a</oai-mem-citation>",
        ));
        assert!(validate_final_events(&[cited, cited_response, event(), response()]).is_ok());
        let mut legacy = event();
        legacy.value["payload"]
            .as_object_mut()
            .unwrap()
            .remove("phase");
        assert!(validate_final_events(&[legacy]).is_ok());
    }

    #[test]
    fn missing_user_kinds_block_instead_of_defaulting_to_real_user() {
        let no_kinds = json!({
            "type": "message",
            "role": "user",
            "content": [{"type": "input_text", "text": "who wrote this?"}],
        });
        let error = extract(vec![session_meta(), line(no_kinds)]).expect_err("must block");
        assert!(matches!(
            error,
            MigrationError::FinalAnswerIndeterminate { ref reason, .. }
                if reason == "用户消息缺少可验证的来源标记 content_item_kinds"
        ));
    }

    #[test]
    fn a_final_answer_with_a_non_text_block_is_indeterminate() {
        let mixed = json!({
            "type": "message",
            "role": "assistant",
            "phase": "final_answer",
            "content": [
                {"type": "output_text", "text": "see the image"},
                {"type": "image", "source": {}}
            ],
        });
        let error = extract(vec![session_meta(), line(user_text("q")), line(mixed)])
            .expect_err("must block");
        assert!(matches!(
            error,
            MigrationError::FinalAnswerIndeterminate { ref reason, .. }
                if reason == "最终回复缺少有效的 output_text 正文块"
        ));
    }

    #[test]
    fn tool_events_and_reasoning_are_counted_and_never_inlined() {
        let call = RawRecord {
            value: json!({
                "timestamp": "2026-09-22T01:16:16Z",
                "type": "response_item",
                "payload": {"type": "function_call", "name": "shell", "call_id": "c1"}
            }),
            ts: None,
        };
        let output = RawRecord {
            value: json!({
                "timestamp": "2026-09-22T01:16:17Z",
                "type": "response_item",
                "payload": {"type": "function_call_output", "call_id": "c1",
                            "output": "TOOL_OUTPUT_MUST_NOT_BE_KEPT"}
            }),
            ts: None,
        };
        let reasoning = RawRecord {
            value: json!({
                "timestamp": "2026-09-22T01:16:18Z",
                "type": "response_item",
                "payload": {"type": "reasoning", "summary": []}
            }),
            ts: None,
        };

        let session = extract(vec![
            session_meta(),
            line(user_text("list files")),
            call,
            output,
            reasoning,
            line(final_answer("Two files.")),
        ])
        .expect("extract");

        assert_eq!(session.messages.len(), 2);
        assert_eq!(session.extraction.omitted.tool_events, 2);
        assert_eq!(session.extraction.omitted.reasoning_blocks, 1);
        let body = session
            .messages
            .iter()
            .map(|message| message.text.as_str())
            .collect::<String>();
        assert!(!body.contains("TOOL_OUTPUT_MUST_NOT_BE_KEPT"));
        assert!(!body.contains("[Tool:"));
    }

    #[test]
    fn unanswered_and_repeated_questions_stay_in_the_transcript() {
        let session = extract(vec![
            session_meta(),
            line(user_text("first ask")),
            line(user_text("resend after interrupt")),
            line(final_answer("answer")),
            line(user_text("trailing question")),
        ])
        .expect("extract");

        assert_eq!(session.messages.len(), 4);
        assert_eq!(session.extraction.open_user_messages, vec![0, 3]);
    }

    #[test]
    fn package_keeps_only_the_workspace_basename_and_path_family() {
        let session = extract(vec![
            session_meta(),
            line(user_text("q")),
            line(final_answer("a")),
        ])
        .expect("extract");

        assert_eq!(session.workspace_label.as_deref(), Some("my-project"));
        assert_eq!(session.extraction.source_path_family, PathFamily::Posix);
        let encoded = serde_json::to_string(&session).expect("encode");
        assert!(!encoded.contains("/tmp/my-project"));
    }

    #[test]
    fn body_paths_are_preserved_verbatim() {
        // Product decision: a Windows path inside an answer stays as written,
        // and the UI warns using sourcePathFamily instead.
        let session = extract(vec![
            session_meta(),
            line(user_text("where is it?")),
            line(final_answer("It lives at C:\\work\\repo\\main.rs")),
        ])
        .expect("extract");
        assert_eq!(
            session.messages[1].text,
            "It lives at C:\\work\\repo\\main.rs"
        );
    }

    #[test]
    fn identical_transcripts_from_different_sources_keep_separate_snapshots() {
        let records = || {
            vec![
                session_meta(),
                line(user_text("same question")),
                line(final_answer("same answer")),
            ]
        };
        let state = tempfile::tempdir().expect("state dir");
        let (first, second) =
            crate::session_manager::migrate::identity::with_local_state_dir(state.path(), || {
                let first = build_session(
                    &CodexRolloutPhaseV1,
                    &build_source(records(), "store-a".to_string(), None),
                    "source-a",
                )
                .expect("first");
                let second = build_session(
                    &CodexRolloutPhaseV1,
                    &build_source(records(), "store-b".to_string(), None),
                    "source-b",
                )
                .expect("second");
                (first, second)
            });

        assert_eq!(first.content_digest, second.content_digest);
        assert_ne!(first.origin.origin_id, second.origin.origin_id);
        assert_ne!(first.snapshot_id, second.snapshot_id);
    }

    #[test]
    fn only_complete_single_line_image_wrappers_are_stripped() {
        let image = json!({"type":"input_image"});
        let text = |s: &str| json!({"type":"input_text","text":s});
        for path in ["a\nb", "a\rb", "a\0b", "a<b", "a>b", "a\"b"] {
            let open = text(&format!("<image name=[Image #1] path=\"/tmp/{path}\">"));
            let blocks = [open, image.clone(), text("</image>"), text("question")];
            if path.contains('"') {
                assert_eq!(extract_user_content(&blocks).unwrap().text, "question");
            } else {
                assert!(extract_user_content(&blocks).is_none());
            }
        }
        for tag in [
            "</image>",
            "</IMAGE>",
            "</image >",
            "</ image>",
            "prefix <image path=/tmp/private>",
            "<image name=[Image #abc] path=\"/Users/secret/a.png\">",
            "<image name=[Image #] path=\"/Users/secret/a.png\">",
            "<image name=[Image #0] path=\"/Users/secret/a.png\">",
            "<image name=[Image #01] path=\"/Users/secret/a.png\">",
            "<image name=[Image #1] path=\"/Users/secret/a.png\"> trailing",
            "<IMAGE name=[Image #1] path=\"C:\\Users\\secret\\a.png\">",
            "< image name=[Image #1] path=\"C:\\Users\\secret\\a.png\">",
            "<\tImage path=\"C:\\Users\\secret\\a.png\">",
        ] {
            assert!(
                extract_user_content(&[image.clone(), text(tag)]).is_none(),
                "expected adjacent post-image tag to fail closed: {tag:?}"
            );
            assert!(
                extract_user_content(&[text(tag), image.clone()]).is_none(),
                "expected adjacent pre-image tag to fail closed: {tag:?}"
            );
            assert!(
                extract_user_content(&[text(tag), image.clone(), text("</image>")]).is_none(),
                "expected malformed 3-block wrapper to fail closed: {tag:?}"
            );
            // When NOT adjacent to input_image, legitimate user discussion of <image>
            // tags must be preserved verbatim.
            assert_eq!(
                extract_user_content(&[text(tag)]).unwrap().text,
                tag,
                "expected standalone user discussion to be preserved: {tag:?}"
            );
        }
        // Valid Windows path, bracketed path, path-less tag, and multi-digit #10 strip cleanly,
        // while subsequent non-adjacent user discussion of <image> stays intact.
        for open_tag in [
            "<image name=[Image #1] path=\"C:\\Users\\secret\\a.png\">",
            "<image name=[Image #10] path=\"/tmp/shot[2].png\">",
            "<image name=[Image #2]>",
        ] {
            let discussion = "Explain <IMAGE name=[Image #abc] path=\"/Users/secret/a.png\">";
            let blocks = [
                text(open_tag),
                image.clone(),
                text("</image>"),
                text(discussion),
            ];
            let extracted = extract_user_content(&blocks).unwrap();
            assert_eq!(extracted.text, discussion);
            assert_eq!(extracted.omitted.attachments, 1);
            assert_eq!(extracted.omitted.runtime_injections, 2);
        }
    }

    #[test]
    fn classify_user_strips_synthetic_image_wrappers_and_rejects_image_only_wrappers() {
        let with_prompt = json!({
            "type": "message",
            "role": "user",
            "content": [
                {"type": "input_text", "text": "<image name=[Image #1] path=\"/Users/alice/secret.png\">"},
                {"type": "input_image", "image_url": "data:image/png;base64,AA=="},
                {"type": "input_text", "text": "</image>"},
                {"type": "input_text", "text": "解释这张图"}
            ],
            "internal_chat_message_metadata_passthrough": {
                "turn_id": "turn-1",
                "content_item_kinds": ["user.text", "user.image", "user.text", "user.text"]
            }
        });
        assert_eq!(
            classify_user(&with_prompt),
            Classification::RealUser {
                text: "解释这张图".to_string(),
                omitted: OmittedCounts {
                    attachments: 1,
                    runtime_injections: 2,
                    ..OmittedCounts::default()
                },
            }
        );

        let image_only = json!({
            "type": "message",
            "role": "user",
            "content": [
                {"type": "input_text", "text": "<image name=[Image #1] path=\"/Users/alice/secret.png\">"},
                {"type": "input_image", "image_url": "data:image/png;base64,AA=="},
                {"type": "input_text", "text": "</image>"}
            ],
            "internal_chat_message_metadata_passthrough": {
                "turn_id": "turn-1",
                "content_item_kinds": ["user.text", "user.image", "user.text"]
            }
        });
        assert!(matches!(
            classify_user(&image_only),
            Classification::Indeterminate { ref reason }
                if reason == "用户消息缺少有效的 input_text 正文块"
        ));
    }
}
