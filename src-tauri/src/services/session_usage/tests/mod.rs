#![cfg(test)]
use super::*;

/// 构造一行带计费 token 的 assistant JSONL
fn assistant_line(msg_id: &str, output_tokens: u32) -> String {
    format!(
        r#"{{"type":"assistant","message":{{"id":"{msg_id}","model":"claude-opus-4-8","usage":{{"input_tokens":10,"output_tokens":{output_tokens},"cache_read_input_tokens":100,"cache_creation_input_tokens":50}},"stop_reason":"end_turn"}},"timestamp":"2026-06-07T13:01:23Z","sessionId":"session-x"}}"#
    )
}

fn byte_cursor(db: &Database, path: &Path) -> Option<i64> {
    load_sync_cursors(db)
        .unwrap()
        .get(path.to_string_lossy().as_ref())
        .and_then(|c| c.last_byte_offset)
}

fn sync_with_cursor(db: &Database, path: &Path) -> Result<ClaudeFileSync, AppError> {
    let cursors = load_sync_cursors(db)?;
    let cursor = cursors.get(path.to_string_lossy().as_ref()).copied();
    sync_single_file(db, path, cursor.as_ref())
}

fn bump_mtime(path: &Path) {
    // 测试内两次写入可能落在文件系统 mtime 精度的同一 tick 里，
    // 显式后移 mtime 确保第二轮扫描不被 mtime 门挡住
    let later = SystemTime::now() + std::time::Duration::from_secs(2);
    let file = fs::OpenOptions::new().append(true).open(path).unwrap();
    file.set_times(fs::FileTimes::new().set_modified(later))
        .unwrap();
}

fn chain_uuid(n: u8) -> String {
    format!("00000000-0000-4000-8000-0000000000{n:02x}")
}

/// 一行不带用量的日志（用户消息、工具结果、attachment），只有链信息
fn chain_line(kind: &str, uuid: u8, parent: Option<u8>, timestamp: &str) -> String {
    let parent = parent.map_or("null".to_string(), |p| format!("\"{}\"", chain_uuid(p)));
    format!(
        r#"{{"parentUuid":{parent},"type":"{kind}","uuid":"{}","timestamp":"{timestamp}","sessionId":"session-t"}}"#,
        chain_uuid(uuid)
    )
}

/// 一条回复里的一个内容块；同一条回复的各块共用 message.id 和最终用量
/// （主会话的写法：整条回复结束时一次写完）
fn assistant_block(
    msg_id: &str,
    uuid: u8,
    parent: u8,
    block_index: u32,
    timestamp: &str,
) -> String {
    assistant_block_with(msg_id, uuid, parent, block_index, timestamp, 900, true)
}

/// 子代理的写法是逐块写：非末块只带当时的输出 token，也没有 stop_reason
fn assistant_block_with(
    msg_id: &str,
    uuid: u8,
    parent: u8,
    block_index: u32,
    timestamp: &str,
    output_tokens: u32,
    finished: bool,
) -> String {
    let stop_reason = if finished { "\"tool_use\"" } else { "null" };
    format!(
        r#"{{"parentUuid":"{}","type":"assistant","uuid":"{}","apiBlockIndex":{block_index},"message":{{"id":"{msg_id}","model":"claude-opus-4-8","usage":{{"input_tokens":10,"output_tokens":{output_tokens},"cache_read_input_tokens":0,"cache_creation_input_tokens":0}},"stop_reason":{stop_reason}}},"timestamp":"{timestamp}","sessionId":"session-t"}}"#,
        chain_uuid(parent),
        chain_uuid(uuid)
    )
}

fn append_lines(file: &Path, lines: &[String]) {
    let mut content = fs::read(file).unwrap_or_default();
    content.extend_from_slice((lines.join("\n") + "\n").as_bytes());
    fs::write(file, &content).unwrap();
    bump_mtime(file);
}

/// (输出 token, 合计成本, 耗时)
fn stored_row(db: &Database, msg_id: &str) -> Option<(i64, String, i64)> {
    let conn = db.conn.lock().unwrap();
    conn.query_row(
        "SELECT output_tokens, total_cost_usd, latency_ms FROM proxy_request_logs
             WHERE request_id = ?1",
        [format!("session:{msg_id}")],
        |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
    )
    .optional()
    .unwrap()
}

fn latency_of(db: &Database, msg_id: &str) -> i64 {
    let conn = db.conn.lock().unwrap();
    conn.query_row(
        "SELECT latency_ms FROM proxy_request_logs WHERE request_id = ?1",
        [format!("session:{msg_id}")],
        |row| row.get(0),
    )
    .unwrap()
}

fn temp_session_file() -> (PathBuf, PathBuf) {
    let tmp = std::env::temp_dir().join(format!("cc-switch-test-{}", uuid::Uuid::new_v4()));
    fs::create_dir_all(&tmp).unwrap();
    let file = tmp.join("session.jsonl");
    (tmp, file)
}

mod latency;
mod sync;
