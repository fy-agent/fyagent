#![cfg(test)]
use super::*;

#[tokio::test]
async fn source512_post_body_disconnect_does_not_resend_via_another_transport() {
    let _ = rustls::crypto::ring::default_provider().install_default();
    use std::time::Duration;
    use tokio::io::AsyncReadExt;
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let service = tokio::spawn(async move {
        let mut received = 0;
        while let Ok(Ok((mut socket, _))) =
            tokio::time::timeout(Duration::from_millis(800), listener.accept()).await
        {
            let mut request = [0; 2048];
            let mut used = 0;
            while !request[..used].ends_with(b"submit-once") {
                let n = socket.read(&mut request[used..]).await.unwrap();
                assert!(n > 0);
                used += n;
            }
            received += 1;
            // The request has reached the recipient, but we never send a response.
            drop(socket);
            if received == 2 {
                break;
            }
        }
        received
    });
    let mut extensions = http::Extensions::new();
    extensions.insert(OriginalHeaderCases::from_raw_bytes(
        b"POST /v1/messages HTTP/1.1\r\nX-Fixture: yes\r\n\r\n",
    ));
    let mut headers = http::HeaderMap::new();
    headers.insert("x-fixture", http::HeaderValue::from_static("yes"));
    let reply = send_request(
        format!("http://{address}/v1/messages").parse().unwrap(),
        "local-test",
        http::Method::POST,
        headers,
        extensions,
        b"submit-once".to_vec(),
        Duration::from_secs(2),
        None,
    )
    .await;
    assert!(reply.is_err());
    assert_eq!(
        service.await.unwrap(),
        1,
        "a lost response must never replay a POST"
    );
}

#[test]
fn connect_basic_auth_decodes_userinfo_once_and_preserves_literal_plus() {
    use base64::Engine;

    for (url, expected) in [
        ("http://user:pass@proxy.test", b"user:pass".as_slice()),
        (
            "http://u%40mail:p%25%23+%2540@proxy.test",
            b"u@mail:p%#+%40",
        ),
        ("http://u:%ff@proxy.test", b"u:\xff"),
    ] {
        let encoded = base64::engine::general_purpose::STANDARD.encode(expected);
        assert_eq!(
            proxy_basic_authorization(&url::Url::parse(url).unwrap()),
            Some(format!("Proxy-Authorization: Basic {encoded}\r\n"))
        );
    }
    assert!(proxy_basic_authorization(&url::Url::parse("http://proxy.test").unwrap()).is_none());
}

#[tokio::test]
async fn connect_response_accepts_header_limit_and_preserves_tunnel_bytes() {
    use tokio::io::AsyncReadExt;

    let reply = format!(
        "HTTP/1.1 200 OK\r\n{}\r\ntunnel",
        "X: y\r\n".repeat(MAX_CONNECT_HEADER_LINES)
    );
    let mut reader = tokio::io::BufReader::new(reply.as_bytes());
    read_connect_response(&mut reader).await.unwrap();
    let mut tunneled = String::new();
    reader.read_to_string(&mut tunneled).await.unwrap();
    assert_eq!(tunneled, "tunnel");
}

#[tokio::test]
async fn connect_response_rejects_unterminated_oversized_and_excess_headers() {
    let status = "HTTP/1.1 200 OK\r\n";
    let full_line = format!("X:{}\r\n", "a".repeat(MAX_CONNECT_LINE_BYTES - 4));
    for reply in [
        "x".repeat(MAX_CONNECT_LINE_BYTES + 1),
        format!(
            "{status}{full_line}{}",
            "x".repeat(MAX_CONNECT_LINE_BYTES + 1)
        ),
        format!(
            "{status}{}\r\n",
            full_line.repeat(MAX_CONNECT_HEAD_BYTES / MAX_CONNECT_LINE_BYTES)
        ),
        format!(
            "{status}{}\r\n",
            "X: y\r\n".repeat(MAX_CONNECT_HEADER_LINES + 1)
        ),
        format!("{status}X: y\r\n"),
    ] {
        assert!(matches!(
            read_connect_response(&mut reply.as_bytes()).await,
            Err(ProxyError::ForwardFailed(_))
        ));
    }
    assert!(matches!(
        read_connect_response(&mut b"HTTP/1.0 407 Proxy Authentication Required\r\n".as_slice())
            .await,
        Err(ProxyError::AuthError(_))
    ));
}

fn buffered_with_content_type(content_type: Option<&str>) -> ProxyResponse {
    let mut headers = http::HeaderMap::new();
    if let Some(content_type) = content_type {
        headers.insert(
            http::header::CONTENT_TYPE,
            http::HeaderValue::from_str(content_type).unwrap(),
        );
    }
    ProxyResponse::buffered(http::StatusCode::OK, headers, Bytes::new())
}

#[test]
fn json_content_type_detection_accepts_json_suffixes() {
    assert!(buffered_with_content_type(Some("application/json; charset=utf-8")).is_json());
    assert!(buffered_with_content_type(Some("application/problem+json")).is_json());
    assert!(!buffered_with_content_type(Some("text/event-stream")).is_json());
    assert!(!buffered_with_content_type(None).is_json());
}

#[tokio::test]
async fn bytes_with_limit_rejects_oversized_buffered_response() {
    let oversized = Bytes::from(vec![0u8; MAX_RESPONSE_BODY_BYTES + 1]);
    let response = ProxyResponse::buffered(http::StatusCode::OK, http::HeaderMap::new(), oversized);

    let result = response.bytes_with_limit(MAX_RESPONSE_BODY_BYTES).await;
    assert!(matches!(result, Err(ProxyError::ResponseBodyTooLarge(_))));
}

#[tokio::test]
async fn bytes_with_limit_rejects_oversized_streamed_response() {
    let (tx, rx) = tokio::sync::mpsc::channel::<Result<Bytes, std::io::Error>>(2);
    let stream = futures::stream::unfold(rx, |mut rx| async move {
        rx.recv().await.map(|item| (item, rx))
    });
    let response = ProxyResponse::streamed(http::StatusCode::OK, http::HeaderMap::new(), stream);

    tokio::spawn(async move {
        let _ = tx.send(Ok(Bytes::from(vec![0u8; 64 * 1024]))).await;
        let _ = tx
            .send(Ok(Bytes::from(vec![0u8; MAX_RESPONSE_BODY_BYTES])))
            .await;
    });

    let result = response.bytes_with_limit(MAX_RESPONSE_BODY_BYTES).await;
    assert!(matches!(result, Err(ProxyError::ResponseBodyTooLarge(_))));
}

/// 启动一个最小 HTTP/1.1 服务器：响应 `Content-Length: body_len` 的全零 body，
/// 分块写出并统计实际写成功的字节数（客户端断开后写入失败即停）。
async fn spawn_fixed_body_server(
    body_len: usize,
) -> (u16, std::sync::Arc<std::sync::atomic::AtomicUsize>) {
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Arc;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let written = Arc::new(AtomicUsize::new(0));
    let written_report = written.clone();

    tokio::spawn(async move {
        let Ok((mut socket, _)) = listener.accept().await else {
            return;
        };
        // 读完请求头（内容不重要）
        let mut buf = [0u8; 4096];
        let mut filled = 0;
        loop {
            if buf[..filled].windows(4).any(|w| w == b"\r\n\r\n") {
                break;
            }
            let Ok(n) = socket.read(&mut buf[filled..]).await else {
                return;
            };
            if n == 0 {
                return;
            }
            filled += n;
        }
        let header = format!(
                "HTTP/1.1 200 OK\r\ncontent-type: application/octet-stream\r\ncontent-length: {body_len}\r\nconnection: close\r\n\r\n"
            );
        if socket.write_all(header.as_bytes()).await.is_err() {
            return;
        }
        let chunk = [0u8; 16 * 1024];
        let mut remaining = body_len;
        while remaining > 0 {
            let n = remaining.min(chunk.len());
            if socket.write_all(&chunk[..n]).await.is_err() {
                break;
            }
            written.fetch_add(n, Ordering::SeqCst);
            remaining -= n;
        }
    });

    (port, written_report)
}

/// 客户端断开到服务器写入失败之间有时延（loopback 缓冲区会再吞一部分），
/// 稍等再读计数。只要客户端真的中途截停，服务器绝不可能写出大半个 body。
async fn assert_server_aborted_early(
    written: std::sync::Arc<std::sync::atomic::AtomicUsize>,
    body_len: usize,
) {
    use std::sync::atomic::Ordering;
    tokio::time::sleep(std::time::Duration::from_millis(300)).await;
    let written = written.load(Ordering::SeqCst);
    assert!(
            written < body_len / 2,
            "客户端应在预算耗尽后立即断开，服务器不应写出大部分 body（实际已写 {written}/{body_len} 字节）"
        );
}

#[tokio::test]
async fn bytes_with_limit_aborts_hyper_response_before_full_body_arrives() {
    const BODY_LEN: usize = 16 * 1024 * 1024;
    const LIMIT: usize = 64 * 1024;
    let (port, written) = spawn_fixed_body_server(BODY_LEN).await;

    // 构造真实的 hyper::Response<Incoming>：手工建立 http1 客户端连接
    let stream = tokio::net::TcpStream::connect(("127.0.0.1", port))
        .await
        .unwrap();
    let io = hyper_util::rt::TokioIo::new(stream);
    let (mut sender, conn) = hyper::client::conn::http1::handshake(io).await.unwrap();
    tokio::spawn(async move {
        let _ = conn.await;
    });
    let request = http::Request::builder()
        .uri(format!("http://127.0.0.1:{port}/"))
        .body(http_body_util::Empty::<Bytes>::new())
        .unwrap();
    let response = sender.send_request(request).await.unwrap();
    assert_eq!(response.status(), http::StatusCode::OK);

    let result = ProxyResponse::Hyper(response).bytes_with_limit(LIMIT).await;
    assert!(matches!(result, Err(ProxyError::ResponseBodyTooLarge(_))));

    // 关键断言：若退回"先 collect 收满再比较"，服务器会把 16 MiB 全部写完
    assert_server_aborted_early(written, BODY_LEN).await;
}

#[tokio::test]
async fn bytes_with_limit_aborts_reqwest_response_before_full_body_arrives() {
    const BODY_LEN: usize = 16 * 1024 * 1024;
    const LIMIT: usize = 64 * 1024;
    let (port, written) = spawn_fixed_body_server(BODY_LEN).await;

    let response = reqwest::Client::new()
        .get(format!("http://127.0.0.1:{port}/"))
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), reqwest::StatusCode::OK);

    let result = ProxyResponse::Reqwest(response)
        .bytes_with_limit(LIMIT)
        .await;
    assert!(matches!(result, Err(ProxyError::ResponseBodyTooLarge(_))));

    assert_server_aborted_early(written, BODY_LEN).await;
}

fn channel_stream() -> (
    tokio::sync::mpsc::Sender<Result<Bytes, std::io::Error>>,
    ProxyResponse,
) {
    let (tx, rx) = tokio::sync::mpsc::channel(2);
    let stream = futures::stream::unfold(rx, |mut rx| async move {
        rx.recv().await.map(|item| (item, rx))
    });
    let response = ProxyResponse::streamed(http::StatusCode::OK, http::HeaderMap::new(), stream);
    (tx, response)
}

#[tokio::test]
async fn limited_chunk_stream_yields_before_upstream_finishes() {
    let (tx, response) = channel_stream();
    let mut chunks = response.limited_chunk_stream(1024, Some(std::time::Duration::from_secs(2)));
    tx.send(Ok(Bytes::from_static(b"first"))).await.unwrap();
    let first = tokio::time::timeout(std::time::Duration::from_secs(1), chunks.next())
        .await
        .expect("first chunk should arrive before the upstream stream ends")
        .expect("chunk")
        .expect("ok");
    assert_eq!(first, Bytes::from_static(b"first"));
    tx.send(Ok(Bytes::from_static(b"second"))).await.unwrap();
    let second = chunks.next().await.expect("second").expect("ok");
    assert_eq!(second, Bytes::from_static(b"second"));
    drop(tx);
    assert!(chunks.next().await.is_none());
}

#[tokio::test]
async fn limited_chunk_stream_idle_timeout_when_upstream_stalls() {
    let (tx, response) = channel_stream();
    let mut chunks =
        response.limited_chunk_stream(1024, Some(std::time::Duration::from_millis(200)));
    let started = std::time::Instant::now();
    let item = chunks.next().await;
    assert!(
        started.elapsed() < std::time::Duration::from_secs(2),
        "idle timeout should end the read"
    );
    assert!(matches!(item, Some(Err(ProxyError::StreamIdleTimeout(_)))));
    drop(tx);
}

#[tokio::test]
async fn bytes_with_limit_idle_times_out_when_upstream_stalls() {
    let (tx, response) = channel_stream();
    let started = std::time::Instant::now();
    let result = response
        .bytes_with_limit_idle(1024, Some(std::time::Duration::from_millis(200)))
        .await;
    assert!(
        started.elapsed() < std::time::Duration::from_secs(2),
        "collecting the body should stop when the upstream stalls"
    );
    assert!(matches!(result, Err(ProxyError::StreamIdleTimeout(_))));
    drop(tx);
}
