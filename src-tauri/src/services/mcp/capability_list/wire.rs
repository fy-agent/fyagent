use super::*;
use bytes::Bytes;
use http::{
    header::{ACCEPT, CONTENT_TYPE, HOST},
    HeaderValue, Request, StatusCode,
};
use http_body_util::{BodyExt, Full};
use hyper::client::conn::http1::{Builder, SendRequest};
use hyper_util::rt::TokioIo;
use serde::{
    de::{self, MapAccess, SeqAccess, Visitor},
    Deserialize, Deserializer,
};

const SESSION: &str = "mcp-session-id";

pub(super) struct Channel {
    sender: SendRequest<Full<Bytes>>,
    host: String,
    end: tokio::time::Instant,
    session: Option<HeaderValue>,
    remaining: usize,
}

pub(super) async fn run<S: AsyncRead + AsyncWrite + Unpin + Send + 'static>(
    host: String,
    io: S,
    end: tokio::time::Instant,
) -> Result<Catalog> {
    let (sender, driver) = Builder::new()
        .max_buf_size(16 * 1024)
        .max_headers(32)
        .handshake(TokioIo::new(io))
        .await
        .map_err(|_| Unavailable)?;
    let work = collect(Channel {
        sender,
        host,
        end,
        session: None,
        remaining: TOTAL_LIMIT,
    });
    tokio::pin!(work);
    // Drive the socket in the caller's future. Dropping it on timeout also
    // drops the driver, so no background task can issue a late write.
    tokio::select! {
        result=&mut work=>result,
        _=driver=>work.await,
    }
}

impl Channel {
    pub(super) async fn request(&mut self, id: u32, params: Value) -> Result<Value> {
        let method = if id == 1 { "initialize" } else { "tools/list" };
        let payload = json!({"jsonrpc":"2.0","id":id,"method":method,"params":params});
        self.send(payload, Some(id)).await
    }
    pub(super) async fn initialized(&mut self) -> Result<()> {
        self.send(
            json!({"jsonrpc":"2.0","method":"notifications/initialized"}),
            None,
        )
        .await?;
        Ok(())
    }
    async fn send(&mut self, payload: Value, id: Option<u32>) -> Result<Value> {
        before(self.end)?;
        let mut request = Request::post("/mcp")
            .header(HOST, &self.host)
            .header(CONTENT_TYPE, "application/json")
            .header(ACCEPT, "application/json, text/event-stream");
        if id != Some(1) {
            request = request.header("mcp-protocol-version", VERSION);
            if let Some(session) = &self.session {
                request = request.header(SESSION, session);
            }
        }
        let body = Full::new(Bytes::from(payload.to_string()));
        let response = self
            .sender
            .send_request(request.body(body).map_err(|_| InvalidResponse)?)
            .await
            .map_err(|_| Unavailable)?;
        let status = if id.is_some() {
            StatusCode::OK
        } else {
            StatusCode::ACCEPTED
        };
        let headers = response.headers();
        if response.status() != status
            || headers.contains_key("content-encoding")
            || headers.get_all(SESSION).iter().count() > 1
        {
            return Err(InvalidResponse);
        }
        if let Some(session) = headers.get(SESSION) {
            if id == Some(1) {
                let bytes = session.as_bytes();
                if bytes.is_empty() || bytes.len() > 256 || !bytes.iter().all(u8::is_ascii_graphic)
                {
                    return Err(InvalidResponse);
                }
                let mut value = session.clone();
                value.set_sensitive(true);
                self.session = Some(value);
            } else if self.session.as_ref() != Some(session) {
                return Err(InvalidResponse);
            }
        }
        let mime = headers
            .get(CONTENT_TYPE)
            .and_then(|h| h.to_str().ok())
            .and_then(|s| s.split(';').next())
            .unwrap_or("")
            .trim();
        let sse = mime.eq_ignore_ascii_case("text/event-stream");
        if id.is_some()
            && ((!sse && !mime.eq_ignore_ascii_case("application/json"))
                || headers.get_all(CONTENT_TYPE).iter().count() != 1)
        {
            return Err(InvalidResponse);
        }
        let max = self.remaining.min(BODY_LIMIT);
        if headers
            .get("content-length")
            .and_then(|h| h.to_str().ok()?.parse::<usize>().ok())
            .is_some_and(|n| n > max)
        {
            return Err(LimitExceeded);
        }
        let mut body = response.into_body();
        let mut bytes = Vec::new();
        while let Some(chunk) = body.frame().await {
            let data = chunk
                .map_err(|_| InvalidResponse)?
                .into_data()
                .map_err(|_| InvalidResponse)?;
            if data.len() > max - bytes.len() {
                return Err(LimitExceeded);
            }
            bytes.extend_from_slice(&data);
        }
        self.remaining -= bytes.len();
        let Some(id) = id else {
            return if bytes.is_empty() {
                Ok(Value::Null)
            } else {
                Err(InvalidResponse)
            };
        };
        if sse {
            bytes = event(&bytes)?;
        }
        let Strict(mut response) = serde_json::from_slice(&bytes).map_err(|_| InvalidResponse)?;
        if response["jsonrpc"] != "2.0"
            || response["id"].as_u64() != Some(id.into())
            || response.get("method").is_some()
            || response.get("error").is_some()
            || !response["result"].is_object()
        {
            return Err(InvalidResponse);
        }
        Ok(response["result"].take())
    }
}

// A finite Streamable HTTP response may contain one SSE message. Reject
// multiple data-bearing events or unexpected fields, never dispatch server RPC.
fn event(bytes: &[u8]) -> Result<Vec<u8>> {
    let mut lines = Vec::new();
    let mut ended = false;
    for line in std::str::from_utf8(bytes)
        .map_err(|_| InvalidResponse)?
        .lines()
    {
        if line.is_empty() {
            ended |= !lines.is_empty();
        } else if let Some(data) = line.strip_prefix("data:") {
            if ended {
                return Err(InvalidResponse);
            }
            lines.push(data.trim_start());
        } else if !line.starts_with(':') && !line.starts_with("id:") && line != "event: message" {
            return Err(InvalidResponse);
        }
    }
    if !ended {
        return Err(InvalidResponse);
    }
    Ok(lines.join("\n").into_bytes())
}

// serde_json::Value normally collapses duplicate keys. Reject them at every
// depth, including in input schemas, before deriving a permission digest.
struct Strict(Value);
impl<'de> Deserialize<'de> for Strict {
    fn deserialize<D: Deserializer<'de>>(d: D) -> std::result::Result<Self, D::Error> {
        d.deserialize_any(StrictVisitor).map(Self)
    }
}
struct StrictVisitor;
impl<'de> Visitor<'de> for StrictVisitor {
    type Value = Value;
    fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str("unambiguous JSON")
    }
    fn visit_unit<E>(self) -> std::result::Result<Value, E> {
        Ok(Value::Null)
    }
    fn visit_bool<E>(self, v: bool) -> std::result::Result<Value, E> {
        Ok(v.into())
    }
    fn visit_str<E>(self, v: &str) -> std::result::Result<Value, E> {
        Ok(v.into())
    }
    fn visit_i64<E>(self, v: i64) -> std::result::Result<Value, E> {
        Ok(v.into())
    }
    fn visit_u64<E>(self, v: u64) -> std::result::Result<Value, E> {
        Ok(v.into())
    }
    fn visit_f64<E>(self, v: f64) -> std::result::Result<Value, E> {
        Ok(v.into())
    }
    fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> std::result::Result<Value, A::Error> {
        let mut array = Vec::new();
        while let Some(Strict(entry)) = seq.next_element()? {
            array.push(entry);
        }
        Ok(Value::Array(array))
    }
    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> std::result::Result<Value, A::Error> {
        let mut out = serde_json::Map::new();
        while let Some(key) = map.next_key::<String>()? {
            if out.contains_key(&key) {
                return Err(de::Error::custom("duplicate member"));
            }
            out.insert(key, map.next_value::<Strict>()?.0);
        }
        Ok(Value::Object(out))
    }
}
