#![cfg(test)]
use super::{
    detect_provider, parse_afp_tiers, parse_coding_plan_tiers, parse_command_code_quota,
    parse_minimax_tiers, parse_opencode_go_tiers, parse_zhipu_token_tiers, query_command_code_at,
    query_zhipu_team_at, volcengine_canonical_query, volcengine_is_auth_error_code,
    volcengine_region, volcengine_response_error, volcengine_sign, zhipu_quota_base,
    CodingPlanProvider, CredentialStatus, TIER_FIVE_HOUR, TIER_MONTHLY, TIER_WEEKLY_LIMIT,
};

use serde_json::json;

// ── 传输层错误通道语义：瞬时 → Err（前端 reject/retry），确定性 → Ok(success:false) ──
//
// 直接向内部 HTTP 适配器注入本地 listener，驱动真实 HTTP
// 路径，锁定 send 失败 / 读体中断 / 4xx / 非法 JSON 各自落在哪条通道。
// balance / subscription 服务与本文件共用同一折叠模式，这里的用例同时充当
// 三个服务的语义回归锚。

use super::{get_coding_plan_quota, query_zenmux_at};

use std::io::{Read, Write};

/// 测试进程内可能有其他用例临时 set_var HTTP_PROXY（http_client 的
/// loopback 检测测试），NO_PROXY 保证本地回环请求始终直连。
fn ensure_no_proxy_for_loopback() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        std::env::set_var("NO_PROXY", "127.0.0.1,localhost");
        std::env::set_var("no_proxy", "127.0.0.1,localhost");
    });
}

/// 起一个只服务一次连接的本地 HTTP server。`response=None` 表示读完请求
/// 直接断开（模拟响应前连接中断）。返回可命中 ZenMux 分支的 base_url。
fn spawn_once_server(response: Option<String>) -> (String, std::thread::JoinHandle<()>) {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind local listener");
    let port = listener.local_addr().expect("local addr").port();
    let handle = std::thread::spawn(move || {
        if let Ok((mut stream, _)) = listener.accept() {
            let mut buf = [0u8; 2048];
            let _ = stream.read(&mut buf);
            if let Some(resp) = response {
                let _ = stream.write_all(resp.as_bytes());
                let _ = stream.flush();
            }
        }
    });
    (format!("http://127.0.0.1:{port}/zenmux"), handle)
}

fn http_response(status_line: &str, body: &str) -> String {
    format!(
            "HTTP/1.1 {status_line}\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
            body.len()
        )
}

/// 起一个本地 HTTP server，按顺序返回 responses，并记录每次请求的 path。
fn spawn_sequence_server(
    responses: Vec<Option<String>>,
) -> (
    String,
    std::sync::Arc<std::sync::Mutex<Vec<String>>>,
    std::thread::JoinHandle<()>,
) {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind local listener");
    let port = listener.local_addr().expect("local addr").port();
    let captured_paths = std::sync::Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
    let captured_paths_clone = captured_paths.clone();
    let handle = std::thread::spawn(move || {
        for response in responses {
            if let Ok((mut stream, _)) = listener.accept() {
                let mut buf = [0u8; 2048];
                let _ = stream.read(&mut buf);
                let text = String::from_utf8_lossy(&buf).to_string();
                let path = text
                    .lines()
                    .next()
                    .and_then(|line| line.split_whitespace().nth(1))
                    .map(|path| path.to_string())
                    .unwrap_or_default();
                captured_paths_clone.lock().unwrap().push(path);
                if let Some(response) = response {
                    let _ = stream.write_all(response.as_bytes());
                    let _ = stream.flush();
                }
            }
        }
    });
    (format!("http://127.0.0.1:{port}"), captured_paths, handle)
}

// ── 智谱团队套餐（Team Plan）──

/// 起一个只服务一次连接的本地 HTTP server，捕获原始请求文本（请求行 + 头），
/// 用于断言 team 查询发出的 URL query 与组织/项目请求头。`response=None` 时只捕获不回包。
fn spawn_request_capturing_server(
    response: Option<String>,
) -> (
    String,
    std::sync::Arc<std::sync::Mutex<Option<String>>>,
    std::thread::JoinHandle<()>,
) {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind local listener");
    let port = listener.local_addr().expect("local addr").port();
    let captured = std::sync::Arc::new(std::sync::Mutex::new(None::<String>));
    let captured_clone = captured.clone();
    let handle = std::thread::spawn(move || {
        if let Ok((mut stream, _)) = listener.accept() {
            let mut buf: Vec<u8> = Vec::new();
            let mut tmp = [0u8; 4096];
            // GET 无 body，读到 header 末尾（\r\n\r\n）即可
            while !buf.windows(4).any(|w| w == b"\r\n\r\n") {
                match stream.read(&mut tmp) {
                    Ok(0) | Err(_) => break,
                    Ok(n) => {
                        buf.extend_from_slice(&tmp[..n]);
                        if buf.len() > 16 * 1024 {
                            break;
                        }
                    }
                }
            }
            *captured_clone.lock().unwrap() = Some(String::from_utf8_lossy(&buf).into_owned());
            if let Some(resp) = response {
                let _ = stream.write_all(resp.as_bytes());
                let _ = stream.flush();
            }
        }
    });
    (format!("http://127.0.0.1:{port}/team"), captured, handle)
}

mod command;
mod volcengine;
