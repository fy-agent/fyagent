use super::super::privacy::sensitive;
use super::*;
use once_cell::sync::Lazy;
use regex::Regex;

const MAX_BYTES: usize = 65_536;
const MAX_ITEMS: usize = 64;

// A second local veto for material that must not cross seats. Do not echo
// any rejected value. No path lookup, session expansion or URL resolution.
static PRIVATE: Lazy<Regex> = Lazy::new(|| {
    Regex::new(r#"(?ix)
        \p{Cf} | [\x00-\x08\x0b\x0c\x0e-\x1f\x7f-\x9f]
        | \bfile:/ | %(?:2f|5c|2e)
        | (?:^|[^a-z0-9_./-])(?: [a-z]:[/\\] | \\\S | ~[/\\] | \.\.[/\\] | /[^\s/] | \$\{?home\b | %userprofile% )
        | (?:^|[^a-z0-9_:.-])//\S
        | (?:^|[\s"'<\[\{])\*{0,2}(?:user|assistant|system|developer|tool|human|用户|助手|系统|工具)\*{0,2}[\x20\t]*(?:[:：>]|\r?\n)
        | (?:messages|transcript|raw[_-]?session|history|role|聊天记录|原始会话)["']?\s*[:=：]
        | (?:authorization|cookie|session[_-]?id|api[_-]?key|access[_-]?token|refresh[_-]?token)["']?\s*[:=：]
    "#).expect("fixed handoff checks")
});

pub(super) fn portable(text: &str) -> bool {
    text.len() <= MAX_BYTES && !sensitive(text) && !PRIVATE.is_match(text)
}

pub(super) fn id(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 128
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
        && !sensitive(value)
}

pub(super) fn label(value: &str) -> bool {
    !value.trim().is_empty()
        && value.len() <= 2048
        && !value.chars().any(char::is_control)
        && portable(value)
}

pub(super) fn billing(value: &Billing<'_>) -> bool {
    [value.identity_revision, value.model, value.disclosure]
        .iter()
        .all(|s| {
            !matches!(
                s.trim().to_ascii_lowercase().as_str(),
                "" | "unknown" | "n/a" | "未知" | "待确认" | "未核实"
            )
        })
        && label(value.model)
        && label(value.disclosure)
}

fn relative(path: &str) -> bool {
    !path.contains(['\\', ':', '%', '?', '*', '|', '"', '<', '>'])
        && !path.chars().any(char::is_control)
        && path
            .split('/')
            .all(|p| !p.trim().is_empty() && p == p.trim() && !matches!(p, "." | ".."))
}

pub(super) fn input(req: &Input, live: &Live<'_>) -> Result<(), Gap> {
    if live.project_id.is_nil()
        || live.scope.is_nil()
        || live.target_seat_ref.is_nil()
        || live.source_session_ref.is_some_and(|id| id.is_nil())
        || live.memory_revision.is_some_and(|id| id.is_nil())
        || !id(live.target_agent)
        || live.source_revision.trim().is_empty()
        || !(1..=MAX_SAFE_INTEGER).contains(&live.grant_generation)
        || req.artifact_ids.iter().any(Uuid::is_nil)
        || req.rule_ids.iter().any(|key| !id(key))
    {
        return Err(Invalid);
    }
    let p = &req.packet;
    let fields = [&p.confirmed_decisions, &p.open_questions, &p.touched_files];
    if fields.iter().any(|list| list.len() > MAX_ITEMS)
        || req.artifact_ids.len() > MAX_ITEMS
        || req.rule_ids.len() > MAX_ITEMS
    {
        return Err(TooLarge);
    }
    let mut remaining = MAX_BYTES;
    for text in [&p.goal, &p.next_step]
        .into_iter()
        .chain(fields.into_iter().flatten())
    {
        remaining = remaining.checked_sub(text.len()).ok_or(TooLarge)?;
        if !portable(text) {
            return Err(Sensitive);
        }
    }
    if fields.into_iter().flatten().any(|s| s.trim().is_empty())
        || p.touched_files.iter().any(|s| !relative(s))
    {
        return Err(Invalid);
    }
    Ok(())
}

pub(super) fn render(view: &Preview) -> Result<String, Gap> {
    let p = &view.packet;
    let mut content = String::new();
    let mut add = |title: &str, text: &str| -> Result<(), Gap> {
        if content.len() + title.len() + text.len() + 4 > MAX_BYTES {
            return Err(TooLarge);
        }
        if !content.is_empty() {
            content.push_str("\n\n");
        }
        content.push_str(title);
        content.push('\n');
        content.push_str(text);
        Ok(())
    };
    add("目标", &p.goal)?;
    for (name, items) in [
        ("已确认事项", &p.confirmed_decisions),
        ("待解决的问题", &p.open_questions),
        ("涉及文件", &p.touched_files),
    ] {
        if !items.is_empty() {
            add(name, &items.join("\n"))?;
        }
    }
    for item in view.artifacts.iter().filter(|x| x.selected) {
        add("成果引用", &format!("{}（{}）", item.title, item.id))?;
    }
    for rule in view.rules.iter().filter(|x| x.selected) {
        add("选定的规则与记忆", &rule.text)?;
    }
    add("下一步", &p.next_step)?;
    if !portable(&content) {
        return Err(Sensitive);
    }
    Ok(content)
}
