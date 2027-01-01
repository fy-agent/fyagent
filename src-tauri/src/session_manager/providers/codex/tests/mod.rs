#![cfg(test)]
use super::*;

use crate::codex_state_db::CODEX_STATE_DB_FILENAME;

use crate::session_manager::model::{DiffOp, ImageSource};

use tempfile::tempdir;

fn write_codex_session(path: &Path, session_id: &str, message: &str) {
    let metadata = serde_json::json!({
        "timestamp": "2026-03-06T21:50:12Z",
        "type": "session_meta",
        "payload": { "id": session_id, "cwd": "/tmp/project" }
    });
    let user_message = serde_json::json!({
        "timestamp": "2026-03-06T21:50:13Z",
        "type": "response_item",
        "payload": { "type": "message", "role": "user", "content": message }
    });
    std::fs::write(path, format!("{metadata}\n{user_message}\n")).expect("write session");
}

// ─── load_messages：结构化 blocks（§4.2）────────────────────────────

const T1: &str = "turn-1";

const T2: &str = "turn-2";

const T3: &str = "turn-3";

const PNG: &str = "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8z8BQDwAEhQGAhKmMIQAAAABJRU5ErkJggg==";

fn ts(sec: u32) -> String {
    format!("2026-10-03T08:00:{sec:02}.000Z")
}

fn line(sec: u32, ty: &str, payload: Value) -> String {
    serde_json::json!({ "timestamp": ts(sec), "ordinal": sec, "type": ty, "payload": payload })
        .to_string()
}

fn item(sec: u32, item: Value) -> String {
    line(
        sec,
        "event_msg",
        serde_json::json!({ "type": "item_completed", "turn_id": T1, "item": item }),
    )
}

/// 覆盖 §4.2 各映射的小型 rollout
fn rollout_fixture() -> Vec<String> {
    use serde_json::json;
    let exec_read = "const r = await tools.exec_command({cmd:\"sed -n '1,80p' README.md\", workdir:\"/p\"});\ntext(r.output);";
    let exec_rg = "text((await tools.exec_command({cmd:\"rg -n \\\"--legacy\\\" docs\",\"max_output_tokens\":2000})).output)";
    let exec_multi = "text((await tools.exec_command({cmd:\"git status\"})).output);\ntext((await tools.exec_command({cmd:\"cargo test\"})).output);";
    let patch = "*** Begin Patch\n*** Update File: README.md\n@@\n ```bash\n-brew install demo\n-demo init --legacy\n+cargo install demo\n+demo init\n+demo doctor\n ```\n*** End Patch";
    vec![
        line(0, "session_meta", json!({ "id": "s1", "cwd": "/p" })),
        line(
            0,
            "event_msg",
            json!({ "type": "task_started", "turn_id": T1 }),
        ),
        line(
            0,
            "turn_context",
            json!({ "turn_id": T1, "model": "gpt-6.1", "cwd": "/p", "summary": "auto" }),
        ),
        line(
            0,
            "response_item",
            json!({ "type": "message", "id": "msg_dev", "role": "developer",
                "content": [{ "type": "input_text", "text": "<permissions instructions>\nsandbox\n</permissions instructions>" }] }),
        ),
        line(
            0,
            "response_item",
            json!({ "type": "message", "role": "user",
                "content": [{ "type": "input_text", "text": "# AGENTS.md instructions for /p\n\n<INSTRUCTIONS>\n- 中文\n</INSTRUCTIONS>" }] }),
        ),
        line(
            0,
            "response_item",
            json!({ "type": "message", "role": "user",
                "content": [{ "type": "input_text", "text": "<environment_context>\n  <cwd>/p</cwd>\n</environment_context>" }] }),
        ),
        line(
            2,
            "response_item",
            json!({ "type": "message", "id": "msg_user", "role": "user", "content": [
                { "type": "input_text", "text": "按截图更新 README" },
                { "type": "input_text", "text": "<image name=[Image #1] path=\"/tmp/a.png\">" },
                { "type": "input_image", "image_url": PNG, "detail": "high" },
                { "type": "input_text", "text": "</image>" },
            ] }),
        ),
        line(
            6,
            "response_item",
            json!({ "type": "reasoning", "id": "rs_1",
                "summary": [{ "type": "summary_text", "text": "**Inspecting README**" }], "encrypted_content": "gAAA" }),
        ),
        // exec + CommandExecution（parsed_cmd=read）
        line(
            8,
            "response_item",
            json!({ "type": "custom_tool_call", "id": "ctc_1", "status": "completed",
                "call_id": "call_read", "name": "exec", "input": exec_read }),
        ),
        item(
            8,
            json!({ "type": "CommandExecution", "id": "exec-1", "command": ["/bin/zsh", "-lc", "sed -n '1,80p' README.md"],
                "cwd": "file:///p", "parsed_cmd": [{ "type": "read", "cmd": "sed -n '1,80p' README.md", "name": "README.md" }],
                "source": "unified_exec_startup", "status": "completed", "exit_code": 0,
                "duration": { "secs": 0, "nanos": 118_000_000 }, "aggregated_output": "# demo\n", "formatted_output": "# demo\n" }),
        ),
        line(
            9,
            "response_item",
            json!({ "type": "custom_tool_call_output", "id": "ctco_1", "call_id": "call_read", "output": [
                { "type": "input_text", "text": "Script completed\nWall time 0.1 seconds\nOutput:\n" },
                { "type": "input_text", "text": "# demo\n\n## Install\n" },
            ] }),
        ),
        // exec 没有 CommandExecution：正则兜底取 cmd
        line(
            10,
            "response_item",
            json!({ "type": "custom_tool_call", "id": "ctc_2", "call_id": "call_rg", "name": "exec", "input": exec_rg }),
        ),
        line(
            11,
            "response_item",
            json!({ "type": "custom_tool_call_output", "id": "ctco_2", "call_id": "call_rg",
                "output": "Script completed\nWall time 0.042 seconds\nOutput:\n" }),
        ),
        // exec 一次跑两条命令：拆成 #1、#2，第二条失败
        line(
            12,
            "response_item",
            json!({ "type": "custom_tool_call", "id": "ctc_3", "call_id": "call_multi", "name": "exec", "input": exec_multi }),
        ),
        item(
            12,
            json!({ "type": "CommandExecution", "id": "exec-2", "command": ["/bin/zsh", "-lc", "git status"], "cwd": "file:///p",
                "parsed_cmd": [{ "type": "unknown", "cmd": "git status" }], "status": "completed", "exit_code": 0,
                "duration": { "secs": 0, "nanos": 5_000_000 }, "aggregated_output": "On branch main\n" }),
        ),
        item(
            13,
            json!({ "type": "CommandExecution", "id": "exec-3", "command": ["/bin/zsh", "-lc", "cargo test"], "cwd": "file:///p",
                "parsed_cmd": [{ "type": "unknown", "cmd": "cargo test" }], "status": "failed", "exit_code": 101,
                "duration": { "secs": 3, "nanos": 0 }, "aggregated_output": "test failed\n" }),
        ),
        line(
            13,
            "response_item",
            json!({ "type": "custom_tool_call_output", "id": "ctco_3", "call_id": "call_multi", "output": [
                { "type": "input_text", "text": "Script completed\nWall time 3.1 seconds\nOutput:\n" },
                { "type": "input_text", "text": "On branch main\ntest failed\n" },
            ] }),
        ),
        // 两条加密思考只留一条；apply_patch + FileChange
        line(
            14,
            "response_item",
            json!({ "type": "reasoning", "id": "rs_2", "summary": [], "encrypted_content": "gAAA" }),
        ),
        line(
            14,
            "response_item",
            json!({ "type": "reasoning", "id": "rs_3", "summary": [], "encrypted_content": "gAAB" }),
        ),
        line(
            15,
            "response_item",
            json!({ "type": "custom_tool_call", "id": "ctc_4", "call_id": "call_patch", "name": "apply_patch", "input": patch }),
        ),
        item(
            15,
            json!({ "type": "FileChange", "id": "exec-4", "changes": { "/p/README.md": { "type": "update",
                "unified_diff": "@@ -1,4 +1,5 @@\n ```bash\n-brew install demo\n-demo init --legacy\n+cargo install demo\n+demo init\n+demo doctor\n ```\n", "move_path": null } },
                "status": "completed", "stdout": "Success.", "stderr": "" }),
        ),
        line(
            16,
            "response_item",
            json!({ "type": "custom_tool_call_output", "id": "ctco_4", "call_id": "call_patch",
                "output": "Exit code: 0\nWall time: 0.064 seconds\nOutput:\nSuccess. Updated the following files:\nM README.md\n" }),
        ),
        // function_call namespace=mcp__* + McpToolCall + 输出里的图片
        line(
            20,
            "response_item",
            json!({ "type": "function_call", "id": "fc_1", "name": "js", "namespace": "mcp__cua_repl",
                "arguments": "{\"code\":\"await page.goto('http://localhost:4173');\",\"title\":\"打开页面\"}", "call_id": "call_mcp" }),
        ),
        item(
            22,
            json!({ "type": "McpToolCall", "id": "call_mcp", "server": "cua_repl", "tool": "js", "arguments": { "code": "x" },
                "status": "completed", "result": { "content": [{ "type": "text", "text": "Navigated" }], "isError": false },
                "duration": { "secs": 2, "nanos": 810_000_000 } }),
        ),
        line(
            23,
            "response_item",
            json!({ "type": "function_call_output", "id": "fco_1", "call_id": "call_mcp", "output": [
                { "type": "input_text", "text": "Wall time: 2.8 seconds\nOutput:\nNavigated to http://localhost:4173" },
                { "type": "input_image", "image_url": PNG },
            ] }),
        ),
        // web_search_call 没有 id：借用前面 WebSearch 项的 id
        item(
            25,
            json!({ "type": "WebSearch", "id": "ws_1", "query": "demo doctor", "action": { "type": "search", "query": "demo doctor" } }),
        ),
        line(
            26,
            "response_item",
            json!({ "type": "web_search_call", "status": "completed", "action": { "type": "search", "query": "demo doctor" } }),
        ),
        // 后台进程结束：没有可归属的调用，单独成块
        item(
            27,
            json!({ "type": "CommandExecution", "id": "exec-bg", "command": ["/bin/zsh", "-lc", "pnpm install"], "cwd": "file:///p",
                "parsed_cmd": [], "status": "completed", "exit_code": 0, "duration": { "secs": 9, "nanos": 0 }, "aggregated_output": "done\n" }),
        ),
        item(
            28,
            json!({ "type": "ImageView", "id": "exec-5", "path": "file:///p/shot.png" }),
        ),
        item(
            29,
            json!({ "type": "AgentMessage", "id": "msg_final", "content": [{ "type": "Text", "text": "已更新" }], "phase": "final_answer" }),
        ),
        line(
            30,
            "response_item",
            json!({ "type": "message", "id": "msg_final", "role": "assistant",
                "content": [{ "type": "output_text", "text": "README 已更新。" }] }),
        ),
        line(
            30,
            "token_usage_record",
            json!({ "turn_id": T1, "usage": { "input_tokens": 10 },
                "turn_token_usage": { "input_tokens": 48211, "cached_input_tokens": 40960, "cache_write_input_tokens": 0, "output_tokens": 1290, "reasoning_output_tokens": 512, "total_tokens": 49501 } }),
        ),
        line(
            31,
            "event_msg",
            json!({ "type": "task_complete", "turn_id": T1, "last_agent_message": "README 已更新。" }),
        ),
        // 第二轮：模型切换 + 中断
        line(
            40,
            "event_msg",
            json!({ "type": "thread_settings_applied", "thread_settings": { "model": "gpt-6.1-codex" } }),
        ),
        line(
            40,
            "event_msg",
            json!({ "type": "task_started", "turn_id": T2 }),
        ),
        line(
            41,
            "response_item",
            json!({ "type": "message", "role": "user", "content": [{ "type": "input_text", "text": "再跑一遍 pnpm build" }] }),
        ),
        line(
            45,
            "response_item",
            json!({ "type": "function_call", "id": "fc_2", "name": "exec_command",
                "arguments": "{\"cmd\":\"pnpm build\",\"workdir\":\"/p/docs\"}", "call_id": "call_build" }),
        ),
        line(
            50,
            "event_msg",
            json!({ "type": "turn_aborted", "turn_id": T2, "reason": "interrupted", "duration_ms": 95000 }),
        ),
        // 第三轮：压缩、IDE 上下文提问、子代理消息
        line(
            55,
            "compacted",
            json!({ "message": "Summary: README updated.", "replacement_history": [{ "type": "message", "role": "user", "content": [] }] }),
        ),
        item(55, json!({ "type": "ContextCompaction", "id": "cmp-1" })),
        line(
            56,
            "event_msg",
            json!({ "type": "task_started", "turn_id": T3 }),
        ),
        line(
            57,
            "response_item",
            json!({ "type": "message", "role": "user", "content": [{ "type": "input_text",
                "text": "# Context from my IDE setup:\n\n## Open tabs:\n- README.md\n\n## My request for Codex:\n检查 docs 死链" }] }),
        ),
        line(
            58,
            "response_item",
            json!({ "type": "agent_message", "id": "amsg_1", "author": "/root/docs", "recipient": "/root",
                "content": [{ "type": "input_text", "text": "Found 2 broken links\ndocs/a.md:14" }, { "type": "encrypted_content", "encrypted_content": "gAAA" }] }),
        ),
    ]
}

fn load_fixture(lines: &[String]) -> (tempfile::TempDir, PathBuf, Vec<SessionMessage>) {
    let temp = tempdir().expect("tempdir");
    let path = temp.path().join("rollout.jsonl");
    std::fs::write(&path, lines.join("\n") + "\n").expect("write");
    let msgs = load_messages(&path).expect("load");
    (temp, path, msgs)
}

fn calls(msgs: &[SessionMessage]) -> Vec<&SessionBlock> {
    msgs.iter()
        .flat_map(|m| &m.blocks)
        .filter(|b| matches!(b, SessionBlock::ToolCall { .. }))
        .collect()
}

fn find_call<'m>(msgs: &'m [SessionMessage], call_id: &str) -> &'m SessionBlock {
    calls(msgs)
        .into_iter()
        .find(|b| matches!(b, SessionBlock::ToolCall { id, .. } if id == call_id))
        .unwrap_or_else(|| panic!("tool_call {call_id} 不存在"))
}

fn find_result<'m>(msgs: &'m [SessionMessage], id: &str) -> &'m SessionBlock {
    msgs.iter()
        .flat_map(|m| &m.blocks)
        .find(|b| matches!(b, SessionBlock::ToolResult { call_id, .. } if call_id == id))
        .unwrap_or_else(|| panic!("tool_result {id} 不存在"))
}

/// 按 ContentRef 回读原文件（与 P2 的读取约定一致：行区间 + JSON Pointer）
fn resolve(path: &Path, content: &ContentRef) -> Value {
    let ContentRef::Jsonl {
        offset,
        len,
        pointer,
    } = content
    else {
        panic!("不是 jsonl 引用: {content:?}");
    };
    let bytes = std::fs::read(path).unwrap();
    let slice = &bytes[*offset as usize..(*offset + u64::from(*len)) as usize];
    assert!(
        offset == &0 || bytes[*offset as usize - 1] == b'\n',
        "起点不在行首"
    );
    assert!(
        slice.ends_with(b"\n") && !slice[..slice.len() - 1].contains(&b'\n'),
        "区间不是完整一行"
    );
    let value: Value = serde_json::from_slice(slice).unwrap();
    value
        .pointer(pointer)
        .cloned()
        .unwrap_or_else(|| panic!("pointer {pointer} 无法解析"))
}

mod load;
mod parse;
