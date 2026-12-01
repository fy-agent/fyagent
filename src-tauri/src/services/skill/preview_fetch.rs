//! Read-only transport for Skill preview resources identified by their source adapter.
use std::net::{IpAddr, SocketAddr};
use std::time::Duration;

use reqwest::{header, Client, Response, StatusCode};
use url::Url;

pub(super) const PREVIEW_TIMEOUT: Duration = Duration::from_secs(8);
pub(super) const MAX_PREVIEW_BYTES: usize = 256 * 1024;

pub(super) async fn fetch(url: Url) -> Result<Vec<u8>, String> {
    tokio::time::timeout(PREVIEW_TIMEOUT, async {
        let host = preview_host(&url)?;
        let addresses = tokio::net::lookup_host((host, 443))
            .await
            .map_err(|_| "Preview DNS resolution failed")?
            .collect::<Vec<_>>();
        approve_addresses(&addresses)?;

        // Preserve the URL host for TLS and pin the connection to exactly the checked answers.
        let client = Client::builder()
            .https_only(true)
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .no_gzip()
            .no_brotli()
            .no_deflate()
            .no_zstd()
            .resolve_to_addrs(host, &addresses)
            .user_agent("FyAgent-Skill-Preview")
            .build()
            .map_err(|_| "Preview HTTP client unavailable")?;
        let response = client
            .get(url)
            .header(header::ACCEPT_ENCODING, "identity")
            .send()
            .await
            .map_err(|_| "Preview request failed")?;
        read_response(response).await
    })
    .await
    .map_err(|_| "Preview request timed out")?
}

fn preview_host(url: &Url) -> Result<&str, &'static str> {
    let host = url.host_str().unwrap_or_default();
    if url.scheme() == "https"
        && url.port_or_known_default() == Some(443)
        && url.username().is_empty()
        && url.password().is_none()
        && url.fragment().is_none()
        && matches!(
            host,
            "raw.githubusercontent.com" | "api.github.com" | "api.skillhub.cn"
        )
    {
        Ok(host)
    } else {
        Err("Unsupported preview URL")
    }
}

fn approve_addresses(addresses: &[SocketAddr]) -> Result<(), &'static str> {
    if addresses.is_empty() || !addresses.iter().all(|address| is_public(address.ip())) {
        return Err("Preview DNS returned an unsupported address");
    }
    Ok(())
}

fn is_public(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(ip) => {
            let [a, b, c, _] = ip.octets();
            !ip.is_private()
                && !ip.is_loopback()
                && !ip.is_link_local()
                && !ip.is_documentation()
                && a != 0
                && a < 224
                && !(a == 100 && (64..128).contains(&b))
                && !matches!((a, b, c), (192, 0, 0) | (192, 88, 99) | (198, 18..=19, _))
        }
        IpAddr::V6(ip) => {
            // Only native global unicast. Exclude protocol assignments, documentation and
            // 6to4 transition addresses even when they share the global-unicast prefix.
            let [a, b, ..] = ip.segments();
            (0x2000..0x4000).contains(&a)
                && !(a == 0x2001 && (b < 0x200 || b == 0xdb8))
                && a != 0x2002
                && !(a == 0x3fff && b < 0x1000)
        }
    }
}

async fn read_response(mut response: Response) -> Result<Vec<u8>, String> {
    if response.status() != StatusCode::OK || response.headers().contains_key(header::CONTENT_RANGE)
    {
        return Err(format!(
            "Preview resource unavailable (HTTP {})",
            response.status().as_u16()
        ));
    }

    if response
        .headers()
        .get_all(header::CONTENT_ENCODING)
        .iter()
        .any(|value| !value.as_bytes().eq_ignore_ascii_case(b"identity"))
    {
        return Err("Unsupported preview content encoding".into());
    }
    let expected = response
        .headers()
        .get(header::CONTENT_LENGTH)
        .map(|value| {
            value
                .to_str()
                .ok()
                .and_then(|s| s.parse::<u64>().ok())
                .ok_or("Invalid preview content length")
        })
        .transpose()?;
    if expected.is_some_and(|n| n > MAX_PREVIEW_BYTES as u64) {
        return Err("Preview resource too large".into());
    }
    let mut bytes = Vec::new();
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|_| "Incomplete preview response")?
    {
        if chunk.len() > MAX_PREVIEW_BYTES - bytes.len() {
            return Err("Preview resource too large".into());
        }
        bytes.extend_from_slice(&chunk);
    }
    if expected.is_some_and(|n| n != bytes.len() as u64) {
        return Err("Incomplete preview response".into());
    }
    if bytes.is_empty() {
        return Err("Empty preview response".into());
    }
    Ok(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_approved_https_origins_are_accepted() {
        for url in [
            "https://api.github.com:443/repos/a/b",
            "https://raw.githubusercontent.com/a/b/c/SKILL.md",
            "https://api.skillhub.cn/skills/test",
        ] {
            assert!(preview_host(&Url::parse(url).unwrap()).is_ok(), "{url}");
        }
        for url in [
            "http://api.github.com",
            "https://api.github.com:8443",
            "https://api.github.com.example.org",
            "https://api.github.com.",
            "https://user@api.github.com",
            "https://:password@api.github.com",
            "https://api.github.com/#fragment",
            "https://127.0.0.1/",
        ] {
            assert!(preview_host(&Url::parse(url).unwrap()).is_err(), "{url}");
        }
    }

    #[test]
    fn requires_all_dns_answers_to_be_public() {
        let public = SocketAddr::from(([8, 8, 8, 8], 443));
        let public_v6 = "[2606:4700:4700::1111]:443".parse().unwrap();
        assert!(approve_addresses(&[public, public_v6]).is_ok());
        assert!(approve_addresses(&[]).is_err());
        for ip in [
            "0.0.0.0",
            "10.0.0.1",
            "127.0.0.1",
            "169.254.169.254",
            "100.64.0.1",
            "192.0.0.1",
            "203.0.113.1",
            "224.0.0.1",
            "255.255.255.255",
            "::1",
            "::ffff:127.0.0.1",
            "64:ff9b::1",
            "fe80::1",
            "fc00::1",
            "2001:db8::1",
            "2001::1",
            "2002::1",
            "3fff::1",
        ] {
            let rejected = SocketAddr::new(ip.parse().unwrap(), 443);
            assert!(approve_addresses(&[public, rejected]).is_err(), "{ip}");
        }
    }

    #[tokio::test]
    async fn reads_to_eof_and_enforces_stream_limit() {
        let chunks = |last: usize| {
            let items =
                [vec![1; MAX_PREVIEW_BYTES - 1], vec![2; last]].map(Ok::<_, std::io::Error>);
            http::Response::new(reqwest::Body::wrap_stream(futures::stream::iter(items))).into()
        };
        assert_eq!(
            read_response(chunks(1)).await.unwrap().len(),
            MAX_PREVIEW_BYTES
        );
        assert!(read_response(chunks(2)).await.is_err());
        let items = [
            Ok(vec![7; MAX_PREVIEW_BYTES]),
            Err(std::io::Error::other("incomplete")),
        ];
        let response =
            http::Response::new(reqwest::Body::wrap_stream(futures::stream::iter(items)));
        assert!(read_response(response.into()).await.is_err());
    }

    #[tokio::test]
    async fn requires_a_nonempty_unencoded_body() {
        let empty = http::Response::new(reqwest::Body::from(""));
        assert!(read_response(empty.into()).await.is_err());
        let valid = http::Response::builder()
            .header(header::CONTENT_ENCODING, "Identity")
            .body(reqwest::Body::from("x"))
            .unwrap();
        assert_eq!(read_response(valid.into()).await.unwrap(), b"x");
    }

    #[tokio::test]
    async fn refuses_incomplete_responses_and_redirects() {
        for response in [
            http::Response::builder().status(302),
            http::Response::builder().status(404),
            http::Response::builder().header(header::CONTENT_ENCODING, "gzip"),
            http::Response::builder().status(206),
            http::Response::builder().header(header::CONTENT_RANGE, "bytes 0-0/2"),
            http::Response::builder().header(header::CONTENT_LENGTH, "2"),
            http::Response::builder().header(header::CONTENT_LENGTH, MAX_PREVIEW_BYTES + 1),
        ] {
            assert!(
                read_response(response.body(reqwest::Body::from("x")).unwrap().into())
                    .await
                    .is_err()
            );
        }
    }
}
