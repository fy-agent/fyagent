//! Read-only transport for Skill preview resources identified by their source adapter.
use std::net::{IpAddr, SocketAddr};
use std::sync::Arc;
use std::time::Duration;

use reqwest::{header, Client, Response, StatusCode};
use url::Url;

pub(super) const PREVIEW_TIMEOUT: Duration = Duration::from_secs(8);
pub(super) const MAX_PREVIEW_BYTES: usize = 256 * 1024;
pub(super) const MAX_TREE_PREVIEW_BYTES: usize = 1024 * 1024;
pub(super) const MARKETPLACE_SEARCH_TIMEOUT: Duration = Duration::from_secs(10);
pub(super) const MAX_MARKETPLACE_SEARCH_BYTES: usize = 2 * 1024 * 1024;

pub(super) async fn fetch(url: Url) -> Result<Vec<u8>, String> {
    fetch_bounded(url, MAX_PREVIEW_BYTES, false).await
}

pub(super) async fn fetch_github_tree(url: Url) -> Result<Vec<u8>, String> {
    if !is_github_tree_request(&url) {
        return Err("Unsupported preview URL".into());
    }
    fetch_bounded(url, MAX_TREE_PREVIEW_BYTES, false).await
}

pub(super) async fn fetch_skillhub_file(url: Url) -> Result<Vec<u8>, String> {
    if !is_skillhub_file_request(&url) {
        return Err("Unsupported preview URL".into());
    }
    fetch_bounded(url, MAX_PREVIEW_BYTES, true).await
}

/// Hardened JSON search transport for Skill marketplace APIs (skills.sh, SkillHub).
/// Enforces HTTPS:443, public DNS validation (including explicit `socks5://`),
/// no redirects, and a bounded streaming byte read before JSON decoding.
pub(super) async fn fetch_marketplace_json(
    url: Url,
    expected_host: &str,
    max_bytes: usize,
    timeout: Duration,
) -> Result<Vec<u8>, String> {
    if !has_safe_https_origin(&url) || url.host_str() != Some(expected_host) {
        return Err("Unsupported marketplace URL".into());
    }
    tokio::time::timeout(timeout, async {
        let proxy_mode = current_preview_proxy_mode()?;
        let response =
            send_once_with_ua(url, expected_host, &proxy_mode, "FyAgent-Skill-Marketplace").await?;
        read_response(response, max_bytes).await
    })
    .await
    .map_err(|_| "Marketplace request timed out".to_string())?
}

/// Hardened archive download transport for SkillHub and GitHub ZIP downloads.
/// Enforces HTTPS:443, public DNS validation (including explicit `socks5://`),
/// no arbitrary redirects (at most one allowlisted HTTPS:443 hop with DNS
/// re-validation), and a bounded streaming byte read.
pub(super) async fn fetch_archive(
    url: Url,
    max_bytes: usize,
    timeout: Duration,
) -> Result<(StatusCode, Vec<u8>), String> {
    let initial_host = archive_initial_host(&url)?.to_owned();
    tokio::time::timeout(timeout, async {
        let proxy_mode = current_preview_proxy_mode()?;
        let response = send_once_with_ua(
            url.clone(),
            &initial_host,
            &proxy_mode,
            "FyAgent-Skill-Installer",
        )
        .await?;

        let final_response = if is_redirect_status(response.status()) {
            let redirect_url = resolve_archive_redirect(&url, &response)?;
            let redirect_host = redirect_url
                .host_str()
                .ok_or_else(|| "Unsupported archive redirect URL".to_string())?
                .to_owned();
            send_once_with_ua(
                redirect_url,
                &redirect_host,
                &proxy_mode,
                "FyAgent-Skill-Installer",
            )
            .await?
        } else {
            response
        };

        let status = final_response.status();
        if status != StatusCode::OK {
            return Ok((status, Vec::new()));
        }
        let bytes = read_response(final_response, max_bytes).await?;
        Ok((status, bytes))
    })
    .await
    .map_err(|_| "Archive download timed out".to_string())?
}

async fn fetch_bounded(
    url: Url,
    max_bytes: usize,
    allow_skillhub_cos_redirect: bool,
) -> Result<Vec<u8>, String> {
    tokio::time::timeout(PREVIEW_TIMEOUT, async {
        let host = preview_host(&url)?.to_owned();
        let proxy_mode = current_preview_proxy_mode()?;
        let response = send_once(url.clone(), &host, &proxy_mode).await?;

        if allow_skillhub_cos_redirect && is_redirect_status(response.status()) {
            let redirect_url = resolve_skillhub_file_redirect(&url, &response)?;
            let redirect_host = skillhub_cos_host(&redirect_url)?.to_owned();
            let redirected = send_once(redirect_url, &redirect_host, &proxy_mode).await?;
            return read_response(redirected, max_bytes).await;
        }

        read_response(response, max_bytes).await
    })
    .await
    .map_err(|_| "Preview request timed out".to_string())?
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum PreviewProxyMode {
    Explicit(String),
    System,
    Direct,
}

fn current_preview_proxy_mode() -> Result<PreviewProxyMode, String> {
    use crate::proxy::http_client::{installer_proxy_configuration, InstallerProxyConfiguration};
    match installer_proxy_configuration().map_err(|_| "Invalid preview proxy URL".to_string())? {
        InstallerProxyConfiguration::Explicit(url) => Ok(PreviewProxyMode::Explicit(url.into())),
        InstallerProxyConfiguration::System => Ok(PreviewProxyMode::System),
        InstallerProxyConfiguration::Direct => Ok(PreviewProxyMode::Direct),
    }
}

struct PreviewDnsResolver {
    target_host: String,
}

impl reqwest::dns::Resolve for PreviewDnsResolver {
    fn resolve(&self, name: reqwest::dns::Name) -> reqwest::dns::Resolving {
        let host = name.as_str().to_owned();
        let enforce_public = host.eq_ignore_ascii_case(&self.target_host);
        Box::pin(async move {
            let addresses = tokio::net::lookup_host((host.as_str(), 0))
                .await
                .map_err(|_| -> Box<dyn std::error::Error + Send + Sync> {
                    std::io::Error::other("Preview DNS resolution failed").into()
                })?
                .collect::<Vec<_>>();
            if enforce_public {
                approve_addresses(&addresses).map_err(
                    |msg| -> Box<dyn std::error::Error + Send + Sync> {
                        std::io::Error::other(msg).into()
                    },
                )?;
            }
            let addrs: reqwest::dns::Addrs = Box::new(addresses.into_iter());
            Ok(addrs)
        })
    }
}

async fn send_once(
    url: Url,
    host: &str,
    proxy_mode: &PreviewProxyMode,
) -> Result<Response, String> {
    send_once_with_ua(url, host, proxy_mode, "FyAgent-Skill-Preview").await
}

async fn send_once_with_ua(
    url: Url,
    host: &str,
    proxy_mode: &PreviewProxyMode,
    user_agent: &str,
) -> Result<Response, String> {
    let client = build_preview_client_with_ua(host, proxy_mode, user_agent)?;
    client
        .get(url)
        .header(header::ACCEPT_ENCODING, "identity")
        .send()
        .await
        .map_err(|_| "Preview request failed".to_string())
}

fn validated_proxy_url(raw: &str) -> Result<&str, &'static str> {
    let raw = raw.trim();
    if raw.is_empty() {
        return Err("Invalid preview proxy URL");
    }
    let parsed = Url::parse(raw).map_err(|_| "Invalid preview proxy URL")?;
    if !matches!(parsed.scheme(), "http" | "https" | "socks5" | "socks5h") {
        return Err("Invalid preview proxy URL");
    }
    Ok(raw)
}

#[cfg(test)]
fn build_preview_client(host: &str, proxy_mode: &PreviewProxyMode) -> Result<Client, String> {
    build_preview_client_with_ua(host, proxy_mode, "FyAgent-Skill-Preview")
}

fn build_preview_client_with_ua(
    host: &str,
    proxy_mode: &PreviewProxyMode,
    user_agent: &str,
) -> Result<Client, String> {
    let mut builder = Client::builder()
        .https_only(true)
        .redirect(reqwest::redirect::Policy::none())
        .no_gzip()
        .no_brotli()
        .no_deflate()
        .no_zstd()
        .user_agent(user_agent)
        // Always mount PreviewDnsResolver so explicit `socks5://` (which resolves target
        // hostnames locally in reqwest via `set_socks_resolver`) cannot bypass
        // approve_addresses(). Proxy hostnames differ from `target_host`, so local
        // proxies remain reachable.
        .dns_resolver(Arc::new(PreviewDnsResolver {
            target_host: host.to_owned(),
        }));

    match proxy_mode {
        PreviewProxyMode::Explicit(raw_proxy) => {
            let proxy_url = validated_proxy_url(raw_proxy)?;
            let proxy = reqwest::Proxy::https(proxy_url)
                .map_err(|_| "Preview proxy configuration is invalid")?;
            builder = builder.no_proxy().proxy(proxy);
        }
        PreviewProxyMode::System => {
            // Honor OS/env system proxy (excluding FyAgent's own loopback port, filtered upstream
            // into Direct). Any direct connection (no system proxy or NO_PROXY/ProxyOverride bypass)
            // still resolves through PreviewDnsResolver so approve_addresses guards direct targets.
        }
        PreviewProxyMode::Direct => {
            builder = builder.no_proxy();
        }
    }

    builder
        .build()
        .map_err(|_| "Preview HTTP client unavailable".to_string())
}

fn has_safe_https_origin(url: &Url) -> bool {
    url.scheme() == "https"
        && url.port_or_known_default() == Some(443)
        && url.username().is_empty()
        && url.password().is_none()
        && url.fragment().is_none()
}

fn preview_host(url: &Url) -> Result<&str, &'static str> {
    let host = url.host_str().unwrap_or_default();
    if has_safe_https_origin(url)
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

pub(super) fn is_skillhub_file_request(url: &Url) -> bool {
    if !has_safe_https_origin(url) || url.host_str() != Some("api.skillhub.cn") {
        return false;
    }
    let Some(mut segments) = url.path_segments() else {
        return false;
    };
    matches!(
        (
            segments.next(),
            segments.next(),
            segments.next(),
            segments.next(),
            segments.next(),
            segments.next(),
        ),
        (
            Some("api"),
            Some("v1"),
            Some("skills"),
            Some(slug),
            Some("file"),
            None
        ) if !slug.is_empty()
    )
}

fn is_github_tree_request(url: &Url) -> bool {
    if !has_safe_https_origin(url) || url.host_str() != Some("api.github.com") {
        return false;
    }
    let Some(mut segments) = url.path_segments() else {
        return false;
    };
    matches!(
        (
            segments.next(),
            segments.next(),
            segments.next(),
            segments.next(),
            segments.next(),
            segments.next(),
            segments.next(),
        ),
        (
            Some("repos"),
            Some(owner),
            Some(repo),
            Some("git"),
            Some("trees"),
            Some(sha),
            None
        ) if !owner.is_empty() && !repo.is_empty() && !sha.is_empty()
    )
}

fn is_skillhub_cos_host(host: &str) -> bool {
    let Some(rest) = host.strip_prefix("skillhub-") else {
        return false;
    };
    let Some(prefix) = rest.strip_suffix(".myqcloud.com") else {
        return false;
    };
    let Some((bucket_suffix, cos_scope)) = prefix.split_once(".cos.") else {
        return false;
    };
    let is_valid_label = |label: &str| {
        !label.is_empty()
            && label.len() <= 63
            && !label.starts_with('-')
            && !label.ends_with('-')
            && label
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
    };
    is_valid_label(bucket_suffix) && (cos_scope == "accelerate" || is_valid_label(cos_scope))
}

pub(super) fn is_skillhub_download_request(url: &Url) -> bool {
    has_safe_https_origin(url)
        && url.host_str() == Some("api.skillhub.cn")
        && url.path() == "/api/v1/download"
}

fn is_github_archive_request(url: &Url) -> bool {
    if !has_safe_https_origin(url) || url.host_str() != Some("github.com") {
        return false;
    }
    let Some(mut segments) = url.path_segments() else {
        return false;
    };
    matches!(
        (segments.next(), segments.next(), segments.next()),
        (Some(owner), Some(repo), Some("archive")) if !owner.is_empty() && !repo.is_empty()
    )
}

fn archive_initial_host(url: &Url) -> Result<&str, &'static str> {
    if is_skillhub_download_request(url) {
        Ok("api.skillhub.cn")
    } else if is_github_archive_request(url) {
        Ok("github.com")
    } else {
        Err("Unsupported archive download URL")
    }
}

fn resolve_archive_redirect(request_url: &Url, response: &Response) -> Result<Url, String> {
    let location = response
        .headers()
        .get(header::LOCATION)
        .and_then(|value| value.to_str().ok())
        .ok_or_else(|| "Missing archive redirect location".to_string())?;
    let redirect_url = Url::parse(location).map_err(|_| "Unsupported archive redirect URL")?;
    if !has_safe_https_origin(&redirect_url) {
        return Err("Unsupported archive redirect URL".to_string());
    }
    if is_skillhub_download_request(request_url) {
        skillhub_cos_host(&redirect_url)?;
        return Ok(redirect_url);
    }
    if is_github_archive_request(request_url)
        && redirect_url.host_str() == Some("codeload.github.com")
    {
        return Ok(redirect_url);
    }
    Err("Unsupported archive redirect URL".to_string())
}

fn skillhub_cos_host(url: &Url) -> Result<&str, &'static str> {
    let host = url.host_str().unwrap_or_default();
    if has_safe_https_origin(url) && is_skillhub_cos_host(host) {
        Ok(host)
    } else {
        Err("Unsupported preview redirect URL")
    }
}

fn is_redirect_status(status: StatusCode) -> bool {
    matches!(
        status,
        StatusCode::MOVED_PERMANENTLY
            | StatusCode::FOUND
            | StatusCode::SEE_OTHER
            | StatusCode::TEMPORARY_REDIRECT
            | StatusCode::PERMANENT_REDIRECT
    )
}

fn resolve_skillhub_file_redirect(request_url: &Url, response: &Response) -> Result<Url, String> {
    if !is_skillhub_file_request(request_url) {
        return Err(format!(
            "Preview resource unavailable (HTTP {})",
            response.status().as_u16()
        ));
    }
    let location = response
        .headers()
        .get(header::LOCATION)
        .and_then(|value| value.to_str().ok())
        .ok_or_else(|| "Missing preview redirect location".to_string())?;
    let redirect_url = Url::parse(location).map_err(|_| "Unsupported preview redirect URL")?;
    skillhub_cos_host(&redirect_url)?;
    Ok(redirect_url)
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
            // Permit RFC 2544 198.18.0.0/15 used by local TUN fake-IP resolvers (e.g. Clash/mihomo)
            // while keeping loopback, RFC 1918 private, link-local/cloud metadata, CGNAT,
            // documentation, multicast, and reserved ranges strictly blocked. TLS hostname
            // validation against the allowlisted domain still prevents spoofing.
            !ip.is_private()
                && !ip.is_loopback()
                && !ip.is_link_local()
                && !ip.is_documentation()
                && a != 0
                && a < 224
                && !(a == 100 && (64..128).contains(&b))
                && !matches!((a, b, c), (192, 0, 0) | (192, 88, 99))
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

async fn read_response(mut response: Response, max_bytes: usize) -> Result<Vec<u8>, String> {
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
    if expected.is_some_and(|n| n > max_bytes as u64) {
        return Err("Preview resource too large".into());
    }
    let mut bytes = Vec::new();
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|_| "Incomplete preview response")?
    {
        if chunk.len() > max_bytes - bytes.len() {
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
            "https://skillhub-1388575217.cos.accelerate.myqcloud.com/skills/demo/SKILL.md",
        ] {
            assert!(preview_host(&Url::parse(url).unwrap()).is_err(), "{url}");
        }
    }

    #[test]
    fn skillhub_cos_redirect_only_allows_file_endpoint_and_verified_cos_hosts() {
        let file_url =
            Url::parse("https://api.skillhub.cn/api/v1/skills/frontend-design/file?path=SKILL.md")
                .unwrap();
        for (status, location) in [
            (
                302,
                "https://skillhub-1388575217.cos.accelerate.myqcloud.com/skills/frontend-design/SKILL.md?sign=abc",
            ),
            (
                301,
                "https://skillhub-1388575217.cos.ap-guangzhou.myqcloud.com/skills/frontend-design/SKILL.md",
            ),
            (
                307,
                "https://skillhub-prod-1388575217.cos.ap-shanghai.myqcloud.com:443/skills/a/SKILL.md",
            ),
            (
                308,
                "https://skillhub-1388575217.cos.accelerate.myqcloud.com/a",
            ),
            (
                303,
                "https://skillhub-1388575217.cos.accelerate.myqcloud.com/b",
            ),
        ] {
            assert!(is_redirect_status(StatusCode::from_u16(status).unwrap()));
            let response: Response = http::Response::builder()
                .status(status)
                .header(header::LOCATION, location)
                .body(reqwest::Body::from(""))
                .unwrap()
                .into();
            let target = resolve_skillhub_file_redirect(&file_url, &response).unwrap();
            assert_eq!(target.as_str(), Url::parse(location).unwrap().as_str());
        }

        // Non-/file requests must never follow redirects.
        for non_file in [
            "https://api.skillhub.cn/api/v1/skills/frontend-design/files",
            "https://api.skillhub.cn/api/v1/skills/frontend-design",
            "https://api.github.com/repos/openai/skills/commits",
            "https://raw.githubusercontent.com/openai/skills/main/SKILL.md",
        ] {
            let response: Response = http::Response::builder()
                .status(302)
                .header(
                    header::LOCATION,
                    "https://skillhub-1388575217.cos.accelerate.myqcloud.com/SKILL.md",
                )
                .body(reqwest::Body::from(""))
                .unwrap()
                .into();
            assert!(
                resolve_skillhub_file_redirect(&Url::parse(non_file).unwrap(), &response).is_err(),
                "{non_file}"
            );
        }

        // Unsafe or non-SkillHub-COS redirect locations must be rejected.
        for bad_location in [
            "/relative/SKILL.md",
            "http://skillhub-1388575217.cos.accelerate.myqcloud.com/SKILL.md",
            "https://skillhub-1388575217.cos.accelerate.myqcloud.com:8443/SKILL.md",
            "https://user@skillhub-1388575217.cos.accelerate.myqcloud.com/SKILL.md",
            "https://skillhub-1388575217.cos.accelerate.myqcloud.com/SKILL.md#frag",
            "https://other-1388575217.cos.accelerate.myqcloud.com/SKILL.md",
            "https://skillhub-.cos.accelerate.myqcloud.com/SKILL.md",
            "https://skillhub-1.evil.cos.accelerate.myqcloud.com/SKILL.md",
            "https://skillhub-1.cos.ap.guangzhou.myqcloud.com/SKILL.md",
            "https://skillhub-1388575217.cos.accelerate.myqcloud.com.evil.com/SKILL.md",
            "https://skillhub-1388575217.cos.accelerate.myqcloud.com./SKILL.md",
            "https://127.0.0.1/SKILL.md",
        ] {
            let response: Response = http::Response::builder()
                .status(302)
                .header(header::LOCATION, bad_location)
                .body(reqwest::Body::from(""))
                .unwrap()
                .into();
            assert!(
                resolve_skillhub_file_redirect(&file_url, &response).is_err(),
                "{bad_location}"
            );
        }

        let missing_location: Response = http::Response::builder()
            .status(302)
            .body(reqwest::Body::from(""))
            .unwrap()
            .into();
        assert!(resolve_skillhub_file_redirect(&file_url, &missing_location).is_err());
    }

    #[test]
    fn requires_all_dns_answers_to_be_public_or_tun_fake_ip() {
        let public = SocketAddr::from(([8, 8, 8, 8], 443));
        let public_v6 = "[2606:4700:4700::1111]:443".parse().unwrap();
        let tun_fake_ip_start = SocketAddr::from(([198, 18, 0, 1], 443));
        let tun_fake_ip_end = SocketAddr::from(([198, 19, 255, 254], 443));
        assert!(approve_addresses(&[public, public_v6]).is_ok());
        assert!(approve_addresses(&[tun_fake_ip_start, tun_fake_ip_end]).is_ok());
        assert!(approve_addresses(&[]).is_err());
        for ip in [
            "0.0.0.0",
            "10.0.0.1",
            "172.16.0.1",
            "192.168.1.1",
            "127.0.0.1",
            "169.254.169.254",
            "100.64.0.1",
            "192.0.0.1",
            "192.88.99.1",
            "203.0.113.1",
            "224.0.0.1",
            "255.255.255.255",
            "::1",
            "::ffff:127.0.0.1",
            "::ffff:198.18.0.1",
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

    #[test]
    fn archive_redirect_allows_only_documented_single_https_hop() {
        let skillhub_url =
            Url::parse("https://api.skillhub.cn/api/v1/download?slug=frontend-design").unwrap();
        let github_url =
            Url::parse("https://github.com/acme/demo/archive/refs/heads/main.zip").unwrap();

        assert_eq!(
            archive_initial_host(&skillhub_url).unwrap(),
            "api.skillhub.cn"
        );
        assert_eq!(archive_initial_host(&github_url).unwrap(), "github.com");

        for bad_initial in [
            "http://api.skillhub.cn/api/v1/download?slug=demo",
            "https://api.skillhub.cn:8443/api/v1/download?slug=demo",
            "https://api.skillhub.cn/api/skills",
            "http://github.com/acme/demo/archive/main.zip",
            "https://127.0.0.1/archive.zip",
            "https://evil.example.com/archive.zip",
        ] {
            assert!(
                archive_initial_host(&Url::parse(bad_initial).unwrap()).is_err(),
                "{bad_initial}"
            );
        }

        // Valid SkillHub COS redirect.
        let ok_cos: Response = http::Response::builder()
            .status(302)
            .header(
                header::LOCATION,
                "https://skillhub-1388575217.cos.accelerate.myqcloud.com/skills/frontend-design.zip?sign=abc",
            )
            .body(reqwest::Body::from(""))
            .unwrap()
            .into();
        assert!(resolve_archive_redirect(&skillhub_url, &ok_cos).is_ok());

        // Valid GitHub codeload redirect.
        let ok_codeload: Response = http::Response::builder()
            .status(302)
            .header(
                header::LOCATION,
                "https://codeload.github.com/acme/demo/zip/refs/heads/main",
            )
            .body(reqwest::Body::from(""))
            .unwrap()
            .into();
        assert!(resolve_archive_redirect(&github_url, &ok_codeload).is_ok());

        // Reject HTTP downgrade, loopback/private, wrong-host, non-443, and cross-allowlist redirects.
        for bad_loc in [
            "http://skillhub-1388575217.cos.accelerate.myqcloud.com/skills/demo.zip",
            "http://codeload.github.com/acme/demo/zip/refs/heads/main",
            "https://127.0.0.1/demo.zip",
            "https://[::1]/demo.zip",
            "https://169.254.169.254/latest/meta-data",
            "https://evil.example.com/demo.zip",
            "https://skillhub-1388575217.cos.accelerate.myqcloud.com:8443/demo.zip",
            "https://codeload.github.com/acme/demo/zip/refs/heads/main",
        ] {
            let resp: Response = http::Response::builder()
                .status(302)
                .header(header::LOCATION, bad_loc)
                .body(reqwest::Body::from(""))
                .unwrap()
                .into();
            assert!(
                resolve_archive_redirect(&skillhub_url, &resp).is_err(),
                "skillhub must reject {bad_loc}"
            );
        }

        let cross_resp: Response = http::Response::builder()
            .status(302)
            .header(
                header::LOCATION,
                "https://skillhub-1388575217.cos.accelerate.myqcloud.com/demo.zip",
            )
            .body(reqwest::Body::from(""))
            .unwrap()
            .into();
        assert!(resolve_archive_redirect(&github_url, &cross_resp).is_err());
    }

    #[tokio::test]
    async fn explicit_socks5_proxy_cannot_bypass_public_dns_validation() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let proxy_url = format!("socks5://{addr}");
        let client = build_preview_client("localhost", &PreviewProxyMode::Explicit(proxy_url))
            .expect("client builds");
        let accept = tokio::spawn(async move {
            tokio::time::timeout(Duration::from_millis(250), listener.accept()).await
        });

        let err = client
            .get("https://localhost/api/skills")
            .send()
            .await
            .expect_err("explicit socks5 must fail closed on loopback target DNS");
        assert!(err.is_connect(), "expected DNS connect failure, got {err}");
        assert!(
            accept.await.unwrap().is_err(),
            "SOCKS5 listener must never receive a handshake for blocked loopback target"
        );
    }

    #[tokio::test]
    async fn marketplace_json_enforces_origin_redirect_and_size_caps() {
        assert!(fetch_marketplace_json(
            Url::parse("http://skills.sh/api/search?q=test").unwrap(),
            "skills.sh",
            MAX_MARKETPLACE_SEARCH_BYTES,
            MARKETPLACE_SEARCH_TIMEOUT,
        )
        .await
        .is_err());
        assert!(fetch_marketplace_json(
            Url::parse("https://evil.example.com/api/search?q=test").unwrap(),
            "skills.sh",
            MAX_MARKETPLACE_SEARCH_BYTES,
            MARKETPLACE_SEARCH_TIMEOUT,
        )
        .await
        .is_err());
        let oversized = http::Response::new(reqwest::Body::from(vec![
            b' ';
            MAX_MARKETPLACE_SEARCH_BYTES
                + 1
        ]));
        assert!(
            read_response(oversized.into(), MAX_MARKETPLACE_SEARCH_BYTES)
                .await
                .is_err()
        );
    }

    #[test]
    fn builds_preview_client_for_explicit_system_and_direct_modes() {
        for proxy in [
            "http://127.0.0.1:7890",
            "https://proxy.example.com:8443",
            "socks5://127.0.0.1:1080",
            "socks5h://127.0.0.1:1080",
        ] {
            assert!(
                build_preview_client("api.github.com", &PreviewProxyMode::Explicit(proxy.into()))
                    .is_ok(),
                "{proxy}"
            );
        }
        for bad_proxy in [
            "",
            "   ",
            "file:///etc/passwd",
            "ftp://127.0.0.1:21",
            "not a url",
        ] {
            assert!(
                build_preview_client(
                    "api.github.com",
                    &PreviewProxyMode::Explicit(bad_proxy.into())
                )
                .is_err(),
                "{bad_proxy}"
            );
        }
        assert!(build_preview_client("api.github.com", &PreviewProxyMode::System).is_ok());
        assert!(build_preview_client("api.github.com", &PreviewProxyMode::Direct).is_ok());
    }

    #[test]
    fn github_tree_request_guard_matches_only_git_trees_api() {
        assert!(is_github_tree_request(
            &Url::parse(
                "https://api.github.com/repos/openai/skills/git/trees/0123456789abcdef0123456789abcdef01234567?recursive=1"
            )
            .unwrap()
        ));
        for url in [
            "https://api.github.com/repos/openai/skills/commits?sha=main",
            "https://api.github.com/repos/openai/skills/contents/skills",
            "https://raw.githubusercontent.com/openai/skills/main/SKILL.md",
            "https://api.skillhub.cn/api/v1/skills/demo/file?path=SKILL.md",
        ] {
            assert!(!is_github_tree_request(&Url::parse(url).unwrap()), "{url}");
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
            read_response(chunks(1), MAX_PREVIEW_BYTES)
                .await
                .unwrap()
                .len(),
            MAX_PREVIEW_BYTES
        );
        assert!(read_response(chunks(2), MAX_PREVIEW_BYTES).await.is_err());
        // Larger GitHub tree budget accepts >256 KiB trees while still enforcing the 1 MiB cap.
        let large_tree = http::Response::new(reqwest::Body::from(vec![b'a'; 300 * 1024]));
        assert_eq!(
            read_response(large_tree.into(), MAX_TREE_PREVIEW_BYTES)
                .await
                .unwrap()
                .len(),
            300 * 1024
        );
        let oversized_tree =
            http::Response::new(reqwest::Body::from(vec![b'a'; MAX_TREE_PREVIEW_BYTES + 1]));
        assert!(read_response(oversized_tree.into(), MAX_TREE_PREVIEW_BYTES)
            .await
            .is_err());
        let items = [
            Ok(vec![7; MAX_PREVIEW_BYTES]),
            Err(std::io::Error::other("incomplete")),
        ];
        let response =
            http::Response::new(reqwest::Body::wrap_stream(futures::stream::iter(items)));
        assert!(read_response(response.into(), MAX_PREVIEW_BYTES)
            .await
            .is_err());
    }

    #[tokio::test]
    async fn requires_a_nonempty_unencoded_body() {
        let empty = http::Response::new(reqwest::Body::from(""));
        assert!(read_response(empty.into(), MAX_PREVIEW_BYTES)
            .await
            .is_err());
        let valid = http::Response::builder()
            .header(header::CONTENT_ENCODING, "Identity")
            .body(reqwest::Body::from("x"))
            .unwrap();
        assert_eq!(
            read_response(valid.into(), MAX_PREVIEW_BYTES)
                .await
                .unwrap(),
            b"x"
        );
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
            assert!(read_response(
                response.body(reqwest::Body::from("x")).unwrap().into(),
                MAX_PREVIEW_BYTES
            )
            .await
            .is_err());
        }
    }
}
