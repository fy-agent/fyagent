use super::{UpdateChannel, UpdateSourceMode};
use reqwest::redirect::Policy;
use std::{net::IpAddr, time::Duration};
use url::{Host, Url};

pub(super) const GH_PROXY: &str = "https://gh-proxy.com/";

pub(crate) fn validate_custom_mirror_url(input: &str) -> Result<String, String> {
    let invalid = || "更新镜像必须使用不含凭据、查询参数或片段的公网 HTTPS 前缀".to_owned();
    if input.len() > 2048
        || input
            .chars()
            .any(|c| c.is_control() || c.is_whitespace() || c == '\\')
    {
        return Err(invalid());
    }
    let url = Url::parse(input).map_err(|_| invalid())?;
    let Some(Host::Domain(host)) = url.host() else {
        return Err(invalid());
    };
    let host = host.trim_end_matches('.');
    if url.scheme() != "https"
        || !input.to_ascii_lowercase().starts_with("https://")
        || !url.username().is_empty()
        || url.password().is_some()
        || input
            .split('/')
            .nth(2)
            .is_none_or(|s| s.is_empty() || s.contains('@'))
        || url.query().is_some()
        || url.fragment().is_some()
        || !host.contains('.')
        || [".localhost", ".internal", ".local", ".home.arpa", ".lan"]
            .iter()
            .any(|suffix| host.ends_with(suffix))
    {
        return Err(invalid());
    }
    Ok(format!("{}/", url.as_str().trim_end_matches('/')))
}

pub(super) fn rewrite_asset_url(
    official_url: &str,
    source_mode: UpdateSourceMode,
    custom_mirror_url: Option<&str>,
) -> Result<Vec<(UpdateChannel, String)>, String> {
    let mut urls = Vec::new();
    match source_mode {
        UpdateSourceMode::Auto => {
            urls.push((UpdateChannel::GhProxy, format!("{GH_PROXY}{official_url}")))
        }
        UpdateSourceMode::Custom => {
            let prefix =
                validate_custom_mirror_url(custom_mirror_url.ok_or("请先设置自定义镜像地址")?)?;
            urls.push((
                UpdateChannel::CustomMirror,
                format!("{prefix}{official_url}"),
            ));
        }
        UpdateSourceMode::Official => {}
    }
    urls.push((UpdateChannel::GithubOfficial, official_url.to_owned()));
    Ok(urls)
}

fn public_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v) => {
            let [a, b, ..] = v.octets();
            !v.is_private()
                && !v.is_loopback()
                && !v.is_link_local()
                && !v.is_documentation()
                && a != 0
                && a < 224
                && !(a == 100 && (64..128).contains(&b))
                && !(a == 198 && (18..=19).contains(&b))
                && !(a == 192 && b == 0)
        }
        IpAddr::V6(v) => {
            (v.segments()[0] & 0xe000) == 0x2000
                && !(v.segments()[0] == 0x2001
                    && (v.segments()[1] == 0xdb8 || v.segments()[1] == 0))
        }
    }
}

// Keep scoped clients on the installer proxy policy, including its self-loop guard.
// Only custom destinations need DNS admission. Pin their answer for direct requests.
pub(super) async fn client_for(
    channel: &UpdateChannel,
    target: &str,
) -> Result<reqwest::Client, String> {
    let url = Url::parse(target).map_err(|_| "更新地址无效")?;
    let host = url.host_str().ok_or("更新地址缺少主机")?.to_owned();
    let original_host = host.clone();
    let mut builder = reqwest::Client::builder()
        .user_agent(concat!("FyAgent-Updater/", env!("CARGO_PKG_VERSION")))
        .https_only(true)
        .connect_timeout(Duration::from_secs(8))
        .read_timeout(Duration::from_secs(20))
        .redirect(Policy::custom(move |attempt| {
            let url = attempt.url();
            let allowed = url.host_str().is_some_and(|host| {
                host == original_host
                    || host == "github.com"
                    || host.ends_with(".githubusercontent.com")
            });
            if attempt.previous().len() < 8
                && url.scheme() == "https"
                && allowed
                && url.username().is_empty()
                && url.password().is_none()
                && url.port().is_none_or(|p| {
                    p == 443
                        || (url.host_str() == Some(&original_host)
                            && Some(p) == attempt.previous().first().and_then(|u| u.port()))
                })
            {
                attempt.follow()
            } else {
                attempt.error("更新源重定向被拒绝")
            }
        }));
    if matches!(channel, UpdateChannel::CustomMirror) {
        let addresses: Vec<_> = tokio::time::timeout(
            Duration::from_secs(5),
            tokio::net::lookup_host((host.as_str(), url.port_or_known_default().unwrap_or(443))),
        )
        .await
        .map_err(|_| "镜像域名解析超时")?
        .map_err(|_| "镜像域名解析失败")?
        .collect();
        if addresses.is_empty() || addresses.iter().any(|a| !public_ip(a.ip())) {
            return Err("镜像域名解析到了非公网地址".to_owned());
        }
        builder = builder.resolve_to_addrs(&host, &addresses);
    }
    crate::proxy::http_client::apply_installer_proxy(builder)
        .map_err(|_| "更新代理配置无效")?
        .build()
        .map_err(|_| "无法初始化更新 HTTP 客户端".to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn custom_prefix_admission_and_asset_order() {
        for input in [
            "https:////mirror.example.com",
            "http://example.com",
            "javascript:alert(1)",
            "file:///tmp",
            "data:text/plain,abc",
            "https://127.0.0.1",
            "https://8.8.8.8",
            "https://[::1]",
            "https://localhost",
            "https://demo.localhost.",
            "https://a.internal",
            "https://user:pass@mirror.example.com",
            "https://mirror.example.com?q",
            "https://mirror.example.com/#f",
        ] {
            assert!(validate_custom_mirror_url(input).is_err(), "{input}");
        }
        let url =
            "https://github.com/fy-agent/fyagent/releases/download/v1.2.0/FyAgent-1.2.0-macOS.dmg";
        let custom = "https://mirror.example.com/proxy";
        assert_eq!(
            validate_custom_mirror_url(custom).unwrap(),
            format!("{custom}/")
        );
        let auto = rewrite_asset_url(url, UpdateSourceMode::Auto, None).unwrap();
        assert!(matches!(auto[0].0, UpdateChannel::GhProxy));
        assert_eq!(auto[0].1, format!("{GH_PROXY}{url}"));
        assert!(matches!(auto[1].0, UpdateChannel::GithubOfficial));
        assert_eq!(
            rewrite_asset_url(url, UpdateSourceMode::Custom, Some(custom)).unwrap()[0].1,
            format!("{custom}/{url}")
        );
        assert_eq!(
            rewrite_asset_url(url, UpdateSourceMode::Official, None)
                .unwrap()
                .len(),
            1
        );
    }
}
