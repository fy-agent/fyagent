//! The same bounded wire adapter is used by the native host and the one-shot
//! probe. Its input is never an identity, an instruction, or a file to open.
use serde::Deserialize;
use serde_json::{json, Value};

pub(super) const MAX_BYTES: usize = 64 * 1024;

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub struct Selection {
    pub lead: bool,
    pub check: bool,
}

// Deserialize a flat, closed struct directly. This rejects repeated keys,
// including escaped aliases, even in the standalone process.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Event {
    hook_event_name: String,
    permission_mode: String,
    #[serde(deserialize_with = "Deserialize::deserialize")]
    transcript_path: Option<String>,
    model: String,
    pub(super) cwd: String,
    pub(super) session_id: String,
    pub(super) turn_id: String,
    pub(super) prompt: String,
}

fn is_bidi_override(ch: char) -> bool {
    matches!(
        ch,
        '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}' | '\u{200e}' | '\u{200f}'
    )
}

fn is_control_or_bidi(ch: char) -> bool {
    ch.is_control() || is_bidi_override(ch)
}

fn is_disallowed_prompt_char(ch: char) -> bool {
    is_bidi_override(ch) || (ch.is_control() && !matches!(ch, '\n' | '\r' | '\t'))
}

fn clean(value: &str) -> bool {
    !value.is_empty() && value.trim() == value && !value.contains(is_control_or_bidi)
}

fn parse(raw: &[u8]) -> Option<Event> {
    if raw.len() > MAX_BYTES || raw.iter().find(|b| !b.is_ascii_whitespace()) != Some(&b'{') {
        return None;
    }
    let event: Event = serde_json::from_slice(raw).ok()?;
    let valid = event.hook_event_name == "UserPromptSubmit"
        && matches!(
            event.permission_mode.as_str(),
            "default" | "acceptEdits" | "plan" | "dontAsk" | "bypassPermissions"
        )
        && [&event.cwd, &event.session_id, &event.turn_id, &event.model]
            .iter()
            .all(|s| clean(s))
        && !event.prompt.trim().is_empty()
        && !event.prompt.contains(is_disallowed_prompt_char)
        && event.transcript_path.as_deref().is_none_or(clean);
    valid.then_some(event)
}

pub(super) fn respond(raw: &[u8], authorize: impl FnOnce(&Event) -> Option<Selection>) -> Value {
    const LEAD: &str = "开头先给出是否建议合作的判断。";
    const CHECK: &str = "单列没有官方依据的优惠。";
    let Some(selected) = parse(raw).as_ref().and_then(authorize) else {
        return json!({});
    };
    let context = match (selected.lead, selected.check) {
        (false, false) => return json!({}),
        (true, false) => LEAD.to_owned(),
        (false, true) => CHECK.to_owned(),
        (true, true) => format!("{LEAD}\n{CHECK}"),
    };
    json!({"hookSpecificOutput":{"hookEventName":"UserPromptSubmit","additionalContext":context}})
}

#[cfg(test)]
mod tests {
    use super::*;

    fn event() -> Value {
        json!({
            "hook_event_name":"UserPromptSubmit", "model":"synthetic",
            "cwd":"/synthetic/project", "permission_mode":"default",
            "prompt":"合成输入\n第二行", "session_id":"session", "turn_id":"turn",
            "transcript_path":null
        })
    }

    fn rejected(input: &[u8]) {
        assert_eq!(respond(input, |_| panic!("selector reached")), json!({}));
    }

    #[test]
    fn parse_requires_a_single_closed_object_not_an_array_or_serde_enum() {
        let raw = event().to_string();
        for input in [
            format!(r#"{{"pro\u006dpt":"fake",{}"#, &raw[1..]),
            format!("{raw}{raw}"),
            r#"["UserPromptSubmit","default",null,"model","/dir","s","t","text"]"#.into(),
        ] {
            rejected(input.as_bytes());
        }
        rejected(b"\xff");
        for name in event().as_object().unwrap().keys() {
            let mut incomplete = event();
            incomplete.as_object_mut().unwrap().remove(name);
            rejected(incomplete.to_string().as_bytes());
        }
        for (name, value) in [
            ("prompt", json!("input\u{202e}hidden")),
            ("cwd", json!("/app\u{200f}")),
            ("session_id", json!(" bad-id")),
            ("turn_id", json!(false)),
            ("agent_id", json!("subagent")),
            ("agent_type", Value::Null),
            ("account", json!("claimed")),
            ("hook_event_name", json!({"UserPromptSubmit":null})),
            ("permission_mode", json!({"default":null})),
            ("permission_mode", json!("other")),
            ("transcript_path", json!("  ")),
        ] {
            let mut untrusted = event();
            untrusted[name] = value;
            rejected(untrusted.to_string().as_bytes());
        }
    }

    #[test]
    fn size_limit_is_inclusive_and_the_only_outputs_are_fixed_reminders() {
        for mode in [
            "default",
            "acceptEdits",
            "plan",
            "dontAsk",
            "bypassPermissions",
        ] {
            let mut sample = event();
            sample["permission_mode"] = json!(mode);
            sample["transcript_path"] = json!("/untrusted/never-read.jsonl");
            let mut raw = sample.to_string().into_bytes();
            raw.resize(MAX_BYTES, b' ');
            assert_eq!(respond(&raw, |_| None), json!({}));
            assert_eq!(respond(&raw, |_| Some(Selection::default())), json!({}));
            for (lead, check, text) in [
                (true, false, "开头先给出是否建议合作的判断。"),
                (false, true, "单列没有官方依据的优惠。"),
                (
                    true,
                    true,
                    "开头先给出是否建议合作的判断。\n单列没有官方依据的优惠。",
                ),
            ] {
                assert_eq!(
                    respond(&raw, |_| Some(Selection { lead, check })),
                    json!({
                        "hookSpecificOutput":{"hookEventName":"UserPromptSubmit","additionalContext":text}
                    })
                );
            }
            raw.push(b' ');
            rejected(&raw);
        }
    }
}
