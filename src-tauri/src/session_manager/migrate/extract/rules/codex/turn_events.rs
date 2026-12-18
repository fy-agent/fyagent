//! Join the 0.166 native event mirrors to their response items. Only the
//! response item supplies exported text; the events can establish its phase.
use std::borrow::Cow;
use std::collections::HashMap;

use serde_json::Value;

use super::{citation_suffix, join_text, output_text, user_mirror_key, RawRecord};
use crate::session_manager::migrate::model::{MigrationError, MigrationResult};

fn invalid(index: usize, reason: &str) -> MigrationError {
    MigrationError::FinalAnswerIndeterminate {
        seq: index as u32,
        reason: reason.into(),
    }
}

fn nonempty(value: &Value) -> Option<&str> {
    value.as_str().filter(|value| !value.trim().is_empty())
}

fn can_be_final(phase: &Value) -> bool {
    phase.is_null() || phase == "final_answer"
}

fn response_turn_id(record_value: &Value) -> Option<&str> {
    let passthrough =
        nonempty(&record_value["payload"]["internal_chat_message_metadata_passthrough"]["turn_id"]);
    let retained = nonempty(&record_value["metadata"]["retained_source"]["id"]["turn_id"]);
    match (passthrough, retained) {
        (Some(p), Some(r)) if p != r => None,
        (Some(p), _) => Some(p),
        (None, Some(r)) => Some(r),
        (None, None) => None,
    }
}

fn is_turn_boundary(record: &RawRecord) -> bool {
    record.value["type"] == "event_msg"
        && matches!(
            record.value["payload"]["type"].as_str(),
            Some("task_started" | "task_complete" | "turn_aborted")
        )
}

/// Some native events move the citation appendix into a structured field.
/// The response item retains the complete original text in that case.
fn confirmed_display_text<'a>(item: &'a Value, response: &str) -> Option<Cow<'a, str>> {
    let blocks = item["content"].as_array()?;
    if !blocks
        .iter()
        .all(|b| b["type"] == "Text" && b["text"].is_string())
    {
        return None;
    }
    let displayed = join_text(blocks.iter().filter_map(|b| b["text"].as_str()));
    if displayed == response {
        return Some(displayed);
    }
    let has_separate_citation =
        item["memory_citation"].is_object() && citation_suffix(response, &displayed);
    has_separate_citation.then_some(displayed)
}

#[derive(Default)]
struct Turn<'a> {
    start: Option<usize>,
    complete: Option<(usize, Option<&'a str>)>,
    terminal_matches: usize,
}

// UserMessage IDs differ from response IDs. Match the text and attachment
// count within each turn, consuming one response per completed event.
fn validate_user_events(records: &[RawRecord]) -> MigrationResult<()> {
    let mut responses = HashMap::new();
    for record in records {
        let response = &record.value["payload"];
        if record.value["type"] != "response_item" || response["role"] != "user" {
            continue;
        }
        let Some(turn) = response_turn_id(&record.value) else {
            continue;
        };
        if let Some((text, attachments)) = user_mirror_key(response) {
            let key = (turn, text, attachments);
            *responses.entry(key).or_insert(0usize) += 1;
        }
    }
    for (index, record) in records.iter().enumerate() {
        let event = &record.value["payload"];
        if record.value["type"] != "event_msg"
            || event["type"] != "item_completed"
            || event["item"]["type"] != "UserMessage"
        {
            continue;
        }
        let turn =
            nonempty(&event["turn_id"]).ok_or_else(|| invalid(index, "用户消息事件缺少轮次 ID"))?;
        let blocks = event["item"]["content"]
            .as_array()
            .ok_or_else(|| invalid(index, "用户消息事件缺少内容列表"))?;
        let mut attachments = 0;
        for block in blocks {
            match block["type"].as_str() {
                Some("text") if block["text"].is_string() => {}
                Some("text") => return Err(invalid(index, "用户消息事件缺少文本内容")),
                Some("image" | "local_image" | "input_file") => attachments += 1,
                _ => return Err(invalid(index, "用户消息事件包含未知内容类型")),
            }
        }
        let text = join_text(
            blocks
                .iter()
                .filter(|b| b["type"] == "text")
                .filter_map(|b| b["text"].as_str()),
        );
        let count = responses.get_mut(&(turn, text, attachments));
        match count {
            Some(count) if *count > 0 => *count -= 1,
            _ => {
                return Err(invalid(
                    index,
                    "记录了用户消息事件，但找不到同一轮匹配的真实用户正文",
                ))
            }
        }
    }
    Ok(())
}

type Mirrors<'a> = HashMap<(&'a str, &'a str), (usize, bool)>;

struct Evidence<'a> {
    turns: HashMap<&'a str, Turn<'a>>,
    mirrors: Mirrors<'a>,
}

fn collect_evidence(records: &[RawRecord]) -> MigrationResult<Evidence<'_>> {
    let mut turns = HashMap::<&str, Turn>::new();
    let mut mirrors = HashMap::new();
    for (index, record) in records.iter().enumerate() {
        let value = &record.value;
        if value["type"] != "event_msg" {
            continue;
        }
        let event = &value["payload"];
        if event["type"] == "item_completed" && nonempty(&event["item"]["type"]).is_none() {
            return Err(invalid(index, "已完成事件缺少有效的 item.type"));
        }
        let Some(turn_id) = nonempty(&event["turn_id"]) else {
            if event["type"] == "item_completed" && event["item"]["type"] == "AgentMessage" {
                return Err(invalid(index, "助手消息事件缺少轮次 ID"));
            }
            continue;
        };
        let turn = turns.entry(turn_id).or_default();
        match event["type"].as_str() {
            Some("task_started") => {
                if turn.start.replace(index).is_some() {
                    return Err(invalid(index, "同一轮出现重复的开始事件"));
                }
            }
            Some("task_complete") => {
                let last = &event["last_agent_message"];
                if !last.is_null() && !last.is_string() {
                    return Err(invalid(index, "结束事件中的助手回复不是文本"));
                }
                if turn.complete.replace((index, last.as_str())).is_some() {
                    return Err(invalid(index, "同一轮出现重复的结束事件"));
                }
            }
            Some("item_completed") if event["item"]["type"] == "AgentMessage" => {
                let item = &event["item"];
                let id = nonempty(&item["id"])
                    .ok_or_else(|| invalid(index, "助手消息事件缺少消息 ID"))?;
                if mirrors.insert((turn_id, id), (index, false)).is_some() {
                    return Err(invalid(index, "同一轮的助手消息事件 ID 重复"));
                }
            }
            _ => {}
        }
    }

    Ok(Evidence { turns, mirrors })
}

fn resolve_phases(
    records: &[RawRecord],
    evidence: Evidence<'_>,
) -> MigrationResult<Vec<(usize, &'static str)>> {
    let Evidence {
        mut turns,
        mut mirrors,
    } = evidence;
    let mut phases = Vec::new();
    let mut inferred_terminals = Vec::new();
    for (index, record) in records.iter().enumerate() {
        let value = &record.value;
        let response = &value["payload"];
        if value["type"] != "response_item"
            || response["type"] != "message"
            || response["role"] != "assistant"
        {
            continue;
        }
        let Some(turn_id) = response_turn_id(value) else {
            continue;
        };
        let Some(turn) = turns.get_mut(turn_id) else {
            continue;
        };
        let text = output_text(response);
        let last_message = turn.complete.and_then(|(end, last)| {
            last.filter(|_| index < end && turn.start.is_none_or(|start| start < index))
        });
        let matches_response = last_message.is_some() && last_message == text.as_deref();
        let Some((mirror_index, matched)) =
            nonempty(&response["id"]).and_then(|id| mirrors.get_mut(&(turn_id, id)))
        else {
            if matches_response && can_be_final(&response["phase"]) {
                turn.terminal_matches += 1;
            }
            continue;
        };
        if *matched {
            return Err(invalid(index, "同一轮出现多个相同 ID 的助手回复正文"));
        }
        *matched = true;
        let mirror = &records[*mirror_index].value["payload"]["item"];
        if !mirror["phase"].is_null()
            && !matches!(
                mirror["phase"].as_str(),
                Some("final_answer" | "commentary")
            )
        {
            return Err(invalid(*mirror_index, "助手消息事件包含无法识别的回复阶段"));
        }
        let displayed = text
            .as_deref()
            .and_then(|text| confirmed_display_text(mirror, text))
            .ok_or_else(|| invalid(index, "助手回复正文与同一消息事件的内容不一致"))?;
        let matches_display = last_message == Some(displayed.as_ref());
        if (matches_response || matches_display)
            && can_be_final(&response["phase"])
            && can_be_final(&mirror["phase"])
        {
            turn.terminal_matches += 1;
        }
        if !response["phase"].is_null() {
            if !mirror["phase"].is_null() && response["phase"] != mirror["phase"] {
                return Err(invalid(index, "助手回复正文和同一消息事件的阶段不一致"));
            }
            continue;
        }
        if mirror["phase"] == "final_answer" {
            phases.push((index, "final_answer"));
        } else if mirror["phase"] == "commentary" {
            phases.push((index, "commentary"));
        } else if matches_response || matches_display {
            // Both phases are absent in ordinary 0.166.0 rollouts from
            // providers that omit phase. Require identical lossless text in
            // the same-ID event and the same-turn completion, allowing either
            // relative order within the same turn and without requiring an
            // explicit task_started record when boundaries remain unambiguous.
            let valid_order = turn.complete.is_some_and(|(end, _)| {
                let within_start = turn
                    .start
                    .is_none_or(|start| start < *mirror_index && start < index);
                let before_end = *mirror_index < end && index < end;
                let lo = (*mirror_index).min(index);
                within_start && before_end && !records[lo + 1..end].iter().any(is_turn_boundary)
            });
            if !valid_order {
                return Err(invalid(index, "助手消息事件与正文顺序不符合本轮记录"));
            }
            inferred_terminals.push((index, turn_id));
            phases.push((index, "final_answer"));
        }
    }

    if let Some(index) = mirrors
        .values()
        .filter(|(index, matched)| {
            let phase = &records[*index].value["payload"]["item"]["phase"];
            !matched && phase != "commentary"
        })
        .map(|(index, _)| *index)
        .min()
    {
        return Err(invalid(
            index,
            "记录了助手消息事件，但找不到同一轮同一消息 ID 的完整回复正文",
        ));
    }
    if let Some(index) = turns
        .values()
        .filter_map(|turn| {
            let (index, answer) = turn.complete?;
            (answer.is_some_and(|s| !s.is_empty()) && turn.terminal_matches == 0).then_some(index)
        })
        .min()
    {
        return Err(invalid(
            index,
            "轮次结束事件记录了助手消息，但同轮回复正文缺失或内容不匹配",
        ));
    }
    for (index, turn_id) in inferred_terminals {
        if turns[turn_id].terminal_matches != 1 {
            return Err(invalid(
                index,
                "同一轮存在多个与结束事件相同的正文，无法确认最终回复",
            ));
        }
    }
    Ok(phases)
}

pub(super) fn resolve_completed_turns(records: &mut [RawRecord]) -> MigrationResult<()> {
    validate_user_events(records)?;
    let phases = resolve_phases(records, collect_evidence(records)?)?;
    for (index, phase) in phases {
        records[index].value["payload"]["phase"] = Value::from(phase);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const MULTI: &str = include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../tests/session-migration/fixtures/codex-0.166.0/multi.jsonl"
    ));
    const PHASED: &str = include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../tests/session-migration/fixtures/codex-0.166.0/phased.jsonl"
    ));

    fn fixture(lines: &str) -> Vec<RawRecord> {
        lines
            .lines()
            .map(|line| RawRecord {
                value: serde_json::from_str(line).unwrap(),
                ts: None,
            })
            .collect()
    }

    fn last_response(records: &[RawRecord]) -> usize {
        records
            .iter()
            .rposition(|r| r.value["payload"]["role"] == "assistant")
            .unwrap()
    }

    #[test]
    fn commentary_is_not_terminal_evidence() {
        for mirror_declares in [true, false] {
            let mut records = fixture(MULTI);
            let last = last_response(&records);
            let mut mirror = records[last - 1].clone();
            let mut response = records[last].clone();
            response.value["payload"]["id"] = json!("status");
            mirror.value["payload"]["item"]["id"] = json!("status");
            if mirror_declares {
                mirror.value["payload"]["item"]["phase"] = json!("commentary");
            } else {
                response.value["payload"]["phase"] = json!("commentary");
            }
            records.splice(last - 1..last - 1, [mirror, response]);
            let mut missing = records.clone();
            missing.drain(last + 1..=last + 2);
            assert!(matches!(
                resolve_completed_turns(&mut missing),
                Err(MigrationError::FinalAnswerIndeterminate { .. })
            ));
            resolve_completed_turns(&mut records).unwrap();
            assert_eq!(records[last + 2].value["payload"]["phase"], "final_answer");
        }
        // Commentary response without a mirror also cannot satisfy task_complete.
        let mut records = fixture(MULTI);
        let last = last_response(&records);
        let mut commentary_only = records[last].clone();
        commentary_only.value["payload"]["id"] = json!("status-no-mirror");
        commentary_only.value["payload"]["phase"] = json!("commentary");
        records.splice(last - 1..=last, [commentary_only]);
        assert!(matches!(
            resolve_completed_turns(&mut records),
            Err(MigrationError::FinalAnswerIndeterminate { .. })
        ));
    }

    #[test]
    fn malformed_completion_and_unmatched_unknown_phase_block() {
        let mut records = fixture(PHASED);
        let last = last_response(&records);
        records.remove(last);
        records[last - 1].value["payload"]["item"]["phase"] = json!("unknown");
        records.last_mut().unwrap().value["payload"]["last_agent_message"] = Value::Null;
        assert!(resolve_completed_turns(&mut records).is_err());

        for malformed in [json!(42), json!(true), json!([]), json!({})] {
            let mut records = fixture(PHASED);
            records.last_mut().unwrap().value["payload"]["last_agent_message"] = malformed;
            assert!(resolve_completed_turns(&mut records).is_err());
        }

        // Duplicate task_complete in every Null / String combination must fail closed.
        for (first, second) in [
            (Value::Null, Value::Null),
            (json!("Fixture answer 1"), Value::Null),
            (Value::Null, json!("Fixture answer 1")),
        ] {
            let mut records = fixture(PHASED);
            records.last_mut().unwrap().value["payload"]["last_agent_message"] = first;
            let mut dup = records.last().unwrap().clone();
            dup.value["payload"]["last_agent_message"] = second;
            records.push(dup);
            assert!(resolve_completed_turns(&mut records).is_err());
        }

        // Unrecognized non-commentary response phase never counts as terminal match.
        let mut records = fixture(MULTI);
        let last = last_response(&records);
        records[last].value["payload"]["phase"] = json!("draft");
        assert!(matches!(
            resolve_completed_turns(&mut records),
            Err(MigrationError::FinalAnswerIndeterminate { .. })
        ));
    }

    #[test]
    fn incomplete_or_cross_turn_mirrors_block_even_after_a_complete_pair() {
        let original = fixture(MULTI);
        let last = last_response(&original);
        let mut missing = original.clone();
        missing.remove(last);
        assert!(resolve_completed_turns(&mut missing).is_err());

        let mut cross_turn = original.clone();
        cross_turn[last].value["payload"]["internal_chat_message_metadata_passthrough"]
            ["turn_id"] = json!("other-turn");
        assert!(resolve_completed_turns(&mut cross_turn).is_err());

        let mut late = original;
        let response = late.remove(last);
        late.push(response);
        assert!(resolve_completed_turns(&mut late).is_err());
    }

    #[test]
    fn completion_without_a_start_still_requires_its_response() {
        let mut records = fixture(MULTI);
        let turn = records.last().unwrap().value["payload"]["turn_id"].clone();
        records.retain(|record| {
            let p = &record.value["payload"];
            !(p["turn_id"] == turn
                && (p["type"] == "task_started" || p["item"]["type"] == "AgentMessage"))
        });
        let last = last_response(&records);
        records[last].value["payload"]["phase"] = json!("final_answer");
        resolve_completed_turns(&mut records).unwrap();
        records.remove(last);
        assert!(matches!(resolve_completed_turns(&mut records),
            Err(MigrationError::FinalAnswerIndeterminate { reason, .. }) if reason.contains("同轮回复正文缺失")));
    }

    fn image_question(response_content: Value, event_content: Value) -> Vec<RawRecord> {
        let mut records = fixture(PHASED);
        let event = records
            .iter()
            .position(|r| r.value["payload"]["item"]["type"] == "UserMessage")
            .unwrap();
        let body = &mut records[event - 1].value["payload"];
        let kinds: Vec<_> = response_content
            .as_array()
            .unwrap()
            .iter()
            .map(|block| {
                if block["type"] == "input_image" {
                    "user.image"
                } else {
                    "user.text"
                }
            })
            .collect();
        body["internal_chat_message_metadata_passthrough"] = json!({
            "turn_id": body["internal_chat_message_metadata_passthrough"]["turn_id"],
            "content_item_kinds": kinds
        });
        body["content"] = response_content;
        records[event].value["payload"]["item"]["content"] = event_content;
        records
    }

    #[test]
    fn wrapped_image_questions_keep_their_text_and_allow_image_only_events() {
        for prompt in [Some("question A"), None, Some("</image>")] {
            let mut body = vec![
                json!({"type":"input_text","text":"<image name=[Image #1] path=\"/tmp/a.png\">"}),
                json!({"type":"input_image","image_url":"data:image/png;base64,AA=="}),
                json!({"type":"input_text","text":"</image>"}),
            ];
            let mut event = vec![json!({"type":"local_image","path":"/tmp/a.png"})];
            if let Some(prompt) = prompt {
                body.push(json!({"type":"input_text","text":prompt}));
                event.push(json!({"type":"text","text":prompt}));
            }
            let mut valid = image_question(json!(body), json!(event));
            resolve_completed_turns(&mut valid).unwrap();
            event.push(json!({"type":"text","text":"different"}));
            let mut conflict = image_question(json!(body), json!(event));
            assert!(matches!(resolve_completed_turns(&mut conflict),
                Err(MigrationError::FinalAnswerIndeterminate { reason, .. }) if reason.contains("真实用户正文")));
        }
    }

    #[test]
    fn unwrapped_image_never_swallows_user_text_that_resembles_a_tag() {
        for literal in [
            "<image name=X>question A<other>",
            "<image name=[Image #1] path=\"x\">question A<other path=\"y\">",
        ] {
            let body = json!([
                {"type":"input_text","text":literal},
                {"type":"input_image","image_url":"data:image/png;base64,AA=="},
                {"type":"input_text","text":"</image>"}
            ]);
            let image = json!({"type":"image","url":"data:image/png;base64,AA=="});
            let mut valid = image_question(
                body.clone(),
                json!([
                    {"type":"text","text":literal},image,{"type":"text","text":"</image>"}
                ]),
            );
            assert!(resolve_completed_turns(&mut valid).is_err());
            let mut lost = image_question(body, json!([image]));
            assert!(matches!(resolve_completed_turns(&mut lost),
                Err(MigrationError::FinalAnswerIndeterminate { reason, .. }) if reason.contains("真实用户正文")));
        }
    }

    #[test]
    fn missing_second_user_cannot_be_filled_by_a_previous_turn() {
        let mut records = fixture(MULTI);
        let last_user = records
            .iter()
            .rposition(|r| r.value["payload"]["role"] == "user")
            .unwrap();
        records.remove(last_user);
        assert!(matches!(resolve_completed_turns(&mut records),
            Err(MigrationError::FinalAnswerIndeterminate { reason, .. }) if reason.contains("真实用户正文")));
    }

    #[test]
    fn conflicting_mirror_text_or_phase_blocks_even_with_explicit_final() {
        let original = fixture(PHASED);
        let last = last_response(&original);
        let mut changed = original.clone();
        changed[last].value["payload"]["content"][0]["text"] = json!("different");
        assert!(resolve_completed_turns(&mut changed).is_err());

        // response=commentary vs mirror=final_answer
        let mut conflict = original.clone();
        conflict[last].value["payload"]["phase"] = json!("commentary");
        assert!(matches!(
            resolve_completed_turns(&mut conflict),
            Err(MigrationError::FinalAnswerIndeterminate { ref reason, .. })
                if reason.contains("阶段不一致")
        ));

        // response=final_answer vs mirror=commentary (with and without task_complete)
        let mut reverse = original;
        reverse[last - 1].value["payload"]["item"]["phase"] = json!("commentary");
        assert!(matches!(
            resolve_completed_turns(&mut reverse),
            Err(MigrationError::FinalAnswerIndeterminate { ref reason, .. })
                if reason.contains("阶段不一致")
        ));
        reverse.pop(); // remove task_complete
        assert!(matches!(
            resolve_completed_turns(&mut reverse),
            Err(MigrationError::FinalAnswerIndeterminate { ref reason, .. })
                if reason.contains("阶段不一致")
        ));
    }

    #[test]
    fn completion_must_match_this_turn_even_if_another_message_survives() {
        let mut records = fixture(MULTI);
        records.last_mut().unwrap().value["payload"]["last_agent_message"] =
            json!("a final response lost after a status update");
        assert!(resolve_completed_turns(&mut records).is_err());
    }

    #[test]
    fn completion_can_match_the_native_display_of_a_cited_response() {
        let mut records = fixture(MULTI);
        let index = last_response(&records);
        records[index - 1].value["payload"]["item"]["memory_citation"] = json!({"entries":[]});
        let original = "Fixture answer 2\n<oai-mem-citation>fixture</oai-mem-citation>";
        records[index].value["payload"]["content"][0]["text"] = json!(original);
        resolve_completed_turns(&mut records).unwrap();
        assert_eq!(records[index].value["payload"]["phase"], "final_answer");
        assert_eq!(
            records[index].value["payload"]["content"][0]["text"],
            original
        );
        // Single-block mirror display borrows verbatim without cloning.
        let mirror_item = &records[index - 1].value["payload"]["item"];
        let borrowed = confirmed_display_text(mirror_item, original).unwrap();
        assert!(
            matches!(borrowed, Cow::Borrowed(s) if s.as_ptr() == mirror_item["content"][0]["text"].as_str().unwrap().as_ptr())
        );
        for smuggled in [
            format!("{original}hidden<oai-mem-citation>b</oai-mem-citation>"),
            "Fixture answer 2\n<oai-mem-citation>a<oai-mem-citation>b</oai-mem-citation>"
                .to_string(),
            "Fixture answer 2\n<oai-mem-citation>a</oai-mem-citation>hidden</oai-mem-citation>"
                .to_string(),
            "Fixture answer 2 hidden <oai-mem-citation>a</oai-mem-citation>".to_string(),
            "Fixture answer 2\n<oai-mem-citation>a</oai-mem-citation>trailing".to_string(),
        ] {
            let mut tampered = records.clone();
            tampered[index].value["payload"]["content"][0]["text"] = json!(smuggled);
            assert!(
                resolve_completed_turns(&mut tampered).is_err(),
                "expected smuggled citation to fail closed: {smuggled:?}"
            );
        }
    }

    #[test]
    fn repeated_body_and_unconfirmed_intermediate_text_never_gain_finality() {
        let mut records = fixture(MULTI);
        let last = last_response(&records);
        let mut extra = records[last].clone();
        extra.value["payload"]["id"] = json!("other-reply");
        records.insert(last, extra);
        assert!(resolve_completed_turns(&mut records).is_err());
        records[last].value["payload"]["content"][0]["text"] = json!("intermediate");
        resolve_completed_turns(&mut records).unwrap();
        assert!(records[last].value["payload"]["phase"].is_null());
        assert_eq!(records[last + 1].value["payload"]["phase"], "final_answer");
    }

    #[test]
    fn retained_source_turn_id_fallback_matches_user_and_assistant_events() {
        let mut records = fixture(MULTI);
        for record in &mut records {
            if record.value["type"] == "response_item" {
                if let Some(passthrough) = record.value["payload"]
                    ["internal_chat_message_metadata_passthrough"]
                    .as_object_mut()
                {
                    passthrough.remove("turn_id");
                }
            }
        }
        resolve_completed_turns(&mut records).unwrap();
        let last = last_response(&records);
        assert_eq!(records[last].value["payload"]["phase"], "final_answer");
    }

    #[test]
    fn user_event_accepts_input_file_attachment_block() {
        let mut records = fixture(PHASED);
        let event = records
            .iter()
            .position(|r| r.value["payload"]["item"]["type"] == "UserMessage")
            .unwrap();
        let body = &mut records[event - 1].value["payload"];
        body["content"] = json!([
            {"type": "input_file", "filename": "report.pdf"},
            {"type": "input_text", "text": "总结附件"}
        ]);
        body["internal_chat_message_metadata_passthrough"]["content_item_kinds"] =
            json!(["user.text"]);
        body["internal_chat_message_metadata_passthrough"]
            .as_object_mut()
            .unwrap()
            .remove("content_item_metadata");
        records[event].value["payload"]["item"]["content"] = json!([
            {"type": "input_file", "filename": "report.pdf"},
            {"type": "text", "text": "总结附件"}
        ]);
        resolve_completed_turns(&mut records).unwrap();
    }

    #[test]
    fn unphased_assistant_pair_accepts_response_before_mirror_and_missing_task_started() {
        // Case 1: response_item(assistant) precedes item_completed(AgentMessage) in the same turn.
        let mut swapped = fixture(MULTI);
        let last = last_response(&swapped);
        swapped.swap(last - 1, last);
        resolve_completed_turns(&mut swapped).unwrap();
        assert_eq!(swapped[last - 1].value["payload"]["phase"], "final_answer");

        // Case 2: missing task_started still resolves unambiguously within the turn.
        let mut no_start = fixture(MULTI);
        let turn = no_start.last().unwrap().value["payload"]["turn_id"].clone();
        no_start.retain(|record| {
            !(record.value["payload"]["type"] == "task_started"
                && record.value["payload"]["turn_id"] == turn)
        });
        resolve_completed_turns(&mut no_start).unwrap();
        let last_no_start = last_response(&no_start);
        assert_eq!(
            no_start[last_no_start].value["payload"]["phase"],
            "final_answer"
        );

        // Case 3: mirror after task_complete must still be rejected.
        let mut after_complete = fixture(MULTI);
        let last_idx = last_response(&after_complete);
        let mirror = after_complete.remove(last_idx - 1);
        after_complete.push(mirror);
        assert!(resolve_completed_turns(&mut after_complete).is_err());
    }
}
