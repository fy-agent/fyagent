#![cfg(test)]
use super::*;

use crate::services::session_usage::get_sync_state;

use tempfile::tempdir;

const PARENT_ID: &str = "00000000-0000-4000-8000-000000000001";

const CHILD_A_ID: &str = "00000000-0000-4000-8000-000000000002";

const CHILD_B_ID: &str = "00000000-0000-4000-8000-000000000003";

struct TestHomeGuard(Option<std::ffi::OsString>);

impl TestHomeGuard {
    fn set(path: &Path) -> Self {
        let previous = std::env::var_os("FYAGENT_TEST_HOME");
        std::env::set_var("FYAGENT_TEST_HOME", path);
        Self(previous)
    }
}

impl Drop for TestHomeGuard {
    fn drop(&mut self) {
        match self.0.take() {
            Some(value) => std::env::set_var("FYAGENT_TEST_HOME", value),
            None => std::env::remove_var("FYAGENT_TEST_HOME"),
        }
    }
}

fn write_jsonl(path: &Path, values: &[serde_json::Value]) {
    let contents = values
        .iter()
        .map(serde_json::Value::to_string)
        .collect::<Vec<_>>()
        .join("\n")
        + "\n";
    fs::write(path, contents).unwrap();
}

fn rollout_path(dir: &Path, thread_id: &str) -> PathBuf {
    dir.join(format!("rollout-2026-07-10T03-00-00-{thread_id}.jsonl"))
}

fn session_meta_at(
    thread_id: &str,
    forked_from_id: Option<&str>,
    spawned_from_id: Option<&str>,
    timestamp: &str,
) -> serde_json::Value {
    let source = spawned_from_id.map_or_else(
        || serde_json::Value::String("cli".to_string()),
        |parent| {
            serde_json::json!({
                "subagent": {
                    "thread_spawn": { "parent_thread_id": parent }
                }
            })
        },
    );
    serde_json::json!({
        "timestamp": timestamp,
        "type": "session_meta",
        "payload": {
            "id": thread_id,
            "forked_from_id": forked_from_id,
            "source": source
        }
    })
}

fn session_meta(thread_id: &str) -> serde_json::Value {
    session_meta_at(thread_id, None, None, "2026-07-10T03:00:00Z")
}

fn turn_context_for_model_at(model: &str, timestamp: &str) -> serde_json::Value {
    serde_json::json!({
        "timestamp": timestamp,
        "type": "turn_context",
        "payload": { "model": model }
    })
}

fn turn_context_at(timestamp: &str) -> serde_json::Value {
    turn_context_for_model_at("gpt-5.6-sol", timestamp)
}

fn turn_context() -> serde_json::Value {
    turn_context_at("2026-07-10T03:00:01Z")
}

fn token_count_at(input: u64, cached: u64, output: u64, timestamp: &str) -> serde_json::Value {
    serde_json::json!({
        "timestamp": timestamp,
        "type": "event_msg",
        "payload": {
            "type": "token_count",
            "info": { "total_token_usage": {
                "input_tokens": input,
                "cached_input_tokens": cached,
                "output_tokens": output,
                "reasoning_output_tokens": 0,
                "total_tokens": input + output
            }}
        }
    })
}

fn token_count(input: u64, cached: u64, output: u64) -> serde_json::Value {
    token_count_at(input, cached, output, "2026-07-10T03:00:02Z")
}

fn token_count_without_timestamp(input: u64, cached: u64, output: u64) -> serde_json::Value {
    let mut value = token_count(input, cached, output);
    value
        .as_object_mut()
        .expect("token_count must be an object")
        .remove("timestamp");
    value
}

#[allow(clippy::too_many_arguments)]
fn token_count_with_last_at(
    total_input: u64,
    total_cached: u64,
    total_output: u64,
    last_input: u64,
    last_cached: u64,
    last_output: u64,
    limit_id: &str,
    timestamp: &str,
) -> serde_json::Value {
    serde_json::json!({
        "timestamp": timestamp,
        "type": "event_msg",
        "payload": {
            "type": "token_count",
            "info": {
                "total_token_usage": {
                    "input_tokens": total_input,
                    "cached_input_tokens": total_cached,
                    "output_tokens": total_output,
                    "reasoning_output_tokens": 0,
                    "total_tokens": total_input + total_output
                },
                "last_token_usage": {
                    "input_tokens": last_input,
                    "cached_input_tokens": last_cached,
                    "output_tokens": last_output,
                    "reasoning_output_tokens": 0,
                    "total_tokens": last_input + last_output
                }
            },
            "rate_limits": { "limit_id": limit_id }
        }
    })
}

fn sync_test_file(
    db: &Database,
    file: &Path,
    all_files: &[&Path],
) -> Result<CodexFileSyncResult, AppError> {
    let files = all_files
        .iter()
        .map(|path| path.to_path_buf())
        .collect::<Vec<_>>();
    let mut pass = CodexSyncPass::load(db)?;
    sync_single_codex_file(db, file, &build_rollout_index(&files), &mut pass)
}

fn assert_unchanged_codex_file_is_skipped(db: &Database, file: &Path) -> Result<(), AppError> {
    let changes_before: i64 = {
        let conn = lock_conn!(db.conn);
        conn.query_row("SELECT total_changes()", [], |row| row.get(0))?
    };
    // Reload the persisted cursor each time: returning zero imports alone
    // does not prove that the file was skipped rather than fully reparsed.
    for _ in 0..3 {
        assert_eq!(sync_test_file(db, file, &[file])?.imported, 0);
    }
    let conn = lock_conn!(db.conn);
    let changes_after: i64 = conn.query_row("SELECT total_changes()", [], |row| row.get(0))?;
    assert_eq!(
        changes_after, changes_before,
        "unchanged file rewrote its cursor"
    );
    Ok(())
}

/// 文件系统给不出稳定文件标识时，父时间线按设计不进缓存，
/// 这类环境只校验结果、不校验缓存复用。
fn parent_cache_supported(path: &Path) -> bool {
    let supported = ParentFileStamp::from_file(&fs::File::open(path).unwrap()).is_some();
    if !supported {
        eprintln!(
            "no file identity for {}; skipping parent cache assertions",
            path.display()
        );
    }
    supported
}

fn parent_behind_files(dir: &Path) -> (PathBuf, PathBuf) {
    let parent = rollout_path(dir, PARENT_ID);
    let child = rollout_path(dir, CHILD_A_ID);
    write_jsonl(
        &parent,
        &[
            session_meta(PARENT_ID),
            token_count_at(100, 50, 10, "2026-07-10T03:00:01Z"),
        ],
    );
    write_jsonl(
        &child,
        &[
            session_meta_at(CHILD_A_ID, Some(PARENT_ID), None, "2026-07-10T03:00:05Z"),
            token_count_at(100, 50, 10, "2026-07-10T03:00:06Z"),
            token_count_at(250, 80, 30, "2026-07-10T03:00:07Z"),
        ],
    );
    (parent, child)
}

fn catch_up_parent(parent: &Path) {
    write_jsonl(
        parent,
        &[
            session_meta(PARENT_ID),
            token_count_at(100, 50, 10, "2026-07-10T03:00:01Z"),
            turn_context_at("2026-07-10T03:00:10Z"),
        ],
    );
}

fn grow_parent_still_behind(parent: &Path) {
    write_jsonl(
        parent,
        &[
            session_meta(PARENT_ID),
            token_count_at(100, 50, 10, "2026-07-10T03:00:01Z"),
            token_count_at(150, 60, 15, "2026-07-10T03:00:02Z"),
        ],
    );
}

fn usage_count(db: &Database) -> Result<i64, AppError> {
    let conn = lock_conn!(db.conn);
    conn.query_row(
        "SELECT COUNT(*) FROM proxy_request_logs WHERE data_source = 'codex_session'",
        [],
        |row| row.get(0),
    )
    .map_err(|e| AppError::Database(e.to_string()))
}

fn per_file_warn_count(logs: &[RecordedSyncLog]) -> usize {
    logs.iter()
        .filter(|log| matches!(log, RecordedSyncLog::PerFileWarn { .. }))
        .count()
}

fn sync_info_count(logs: &[RecordedSyncLog]) -> usize {
    logs.iter()
        .filter(|log| matches!(log, RecordedSyncLog::SyncInfo { .. }))
        .count()
}

fn aggregate_debug_count(logs: &[RecordedSyncLog]) -> usize {
    logs.iter()
        .filter(|log| matches!(log, RecordedSyncLog::AggregateDebug { .. }))
        .count()
}

fn logs_contain_sensitive_text(logs: &[RecordedSyncLog]) -> bool {
    let rendered = format!("{logs:?}");
    rendered.contains("rollout-")
        || rendered.contains(PARENT_ID)
        || rendered.contains(CHILD_A_ID)
        || rendered.contains("/Users/")
        || rendered.contains("C:\\")
        || rendered.contains(".jsonl")
}

/// 按 Codex 实际写出的键顺序（timestamp、type、payload）拼一行；`json!` 会把键
/// 按字母排序，行头判断种类靠的是真实顺序
fn raw_line(timestamp: &str, kind: &str, payload: &str) -> String {
    format!(r#"{{"timestamp":"{timestamp}","type":"{kind}","payload":{payload}}}"#)
}

fn raw_item(timestamp: &str, payload: &str) -> String {
    raw_line(timestamp, "response_item", payload)
}

fn raw_usage(input: u64, output: u64) -> String {
    format!(
        r#"{{"input_tokens":{input},"cached_input_tokens":0,"output_tokens":{output},"reasoning_output_tokens":0,"total_tokens":{}}}"#,
        input + output
    )
}

/// `total` 是累计用量，`last` 是这一次请求的用量
fn raw_token_count(timestamp: &str, total: (u64, u64), last: (u64, u64)) -> String {
    raw_line(
        timestamp,
        "event_msg",
        &format!(
            r#"{{"type":"token_count","info":{{"total_token_usage":{},"last_token_usage":{}}},"rate_limits":{{"limit_id":"codex"}}}}"#,
            raw_usage(total.0, total.1),
            raw_usage(last.0, last.1)
        ),
    )
}

fn parsed_latencies(lines: &[String]) -> Vec<Option<i64>> {
    let dir = tempdir().unwrap();
    let file = rollout_path(dir.path(), PARENT_ID);
    fs::write(&file, lines.join("\n") + "\n").unwrap();
    parse_codex_file(&file, Some(PARENT_ID.to_string()))
        .unwrap()
        .token_events
        .iter()
        .filter(|event| event.event_index.is_some())
        .map(|event| event.latency_ms)
        .collect()
}

const USER_MESSAGE: &str = r#"{"type":"message","role":"user","content":[]}"#;

const ASSISTANT_MESSAGE: &str = r#"{"type":"message","role":"assistant","content":[]}"#;

const REASONING: &str = r#"{"type":"reasoning","summary":[]}"#;

const TOOL_CALL: &str = r#"{"type":"custom_tool_call","call_id":"c1","name":"shell"}"#;

const TOOL_OUTPUT: &str = r#"{"type":"custom_tool_call_output","call_id":"c1","output":"ok"}"#;

fn test_parent_file_stamp(modified_nanos: i64, size: u64) -> ParentFileStamp {
    ParentFileStamp {
        modified_nanos,
        size,
        #[cfg(target_os = "macos")]
        device: 1,
        #[cfg(target_os = "macos")]
        inode: 1,
        #[cfg(windows)]
        volume_serial: 1,
        #[cfg(windows)]
        file_id: [0; 16],
    }
}

fn test_timeline_with_events(count: usize) -> Arc<ParentTokenTimeline> {
    let mut events = Vec::with_capacity(count);
    for i in 0..count {
        events.push(TimestampedTokenSignature {
            timestamp: DateTime::from_timestamp(1_700_000_000 + i as i64, 0).unwrap(),
            signature: TokenUsageSignature {
                total: Some(TokenCountersSignature {
                    input: Some(i as u64),
                    cached_input: Some(0),
                    output: Some(1),
                    reasoning_output: None,
                    total: Some(i as u64 + 1),
                }),
                last: None,
            },
        });
    }
    events.shrink_to_fit();
    Arc::new(ParentTokenTimeline {
        events,
        max_timestamp: DateTime::from_timestamp(1_700_000_000 + count as i64, 0),
        has_token_without_timestamp: false,
    })
}

mod codex;
mod delta;
mod normalize;
mod parent;
