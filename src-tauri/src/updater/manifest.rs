use super::{cache::Cache, mirror, UpdateChannel, UpdateSourceMode};
use reqwest::{header, Client, StatusCode};
use serde::{Deserialize, Serialize};
use std::time::Duration;

const OFFICIAL: &str =
    "https://github.com/fy-agent/fyagent/releases/latest/download/download-manifest.json";
const RELEASE_API: &str = "https://api.github.com/repos/fy-agent/fyagent/releases/tags";
const MANIFEST_LIMIT: usize = 128 * 1024;

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Asset {
    pub name: String,
    pub platform: String,
    pub architecture: String,
    pub size_bytes: u64,
    pub sha256: String,
    pub url: String,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
struct Manifest {
    schema: String,
    product: String,
    version: String,
    tag: String,
    published_at: String,
    assets: Vec<Asset>,
}

pub(super) fn installer_name(
    version: &str,
    platform: &str,
    architecture: &str,
) -> Result<String, String> {
    semver::Version::parse(version).map_err(|_| "发布版本号无效")?;
    let suffix = match (platform, architecture) {
        ("macos", "universal") => "-macOS.dmg",
        ("windows", "x64") => "-Windows-x64-setup.exe",
        ("windows", "arm64") => "-Windows-arm64-setup.exe",
        _ => return Err("发布清单包含未知架构".into()),
    };
    Ok(format!("FyAgent-{version}{suffix}"))
}

impl Manifest {
    fn select(&self, platform: &str, architecture: &str) -> Result<Asset, String> {
        if self.schema != "fyagent-download-manifest/v3"
            || self.product != "FyAgent"
            || semver::Version::parse(&self.version).is_err()
            || self.tag != format!("v{}", self.version)
        {
            return Err("发布清单格式、产品或版本标识无效".into());
        }
        let mut selected = None;
        for asset in &self.assets {
            let expected_name =
                installer_name(&self.version, &asset.platform, &asset.architecture)?;
            let release_dir = format!(
                "https://github.com/fy-agent/fyagent/releases/download/{}/",
                self.tag
            );
            // The release generator uses encodeURIComponent for the filename (including SemVer '+').
            let valid_url = asset.url.strip_prefix(&release_dir).is_some_and(|file| {
                file == expected_name || file == expected_name.replace('+', "%2B")
            });
            if asset.name != expected_name
                || !valid_url
                || asset.size_bytes == 0
                || asset.sha256.len() != 64
                || !asset
                    .sha256
                    .bytes()
                    .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
            {
                return Err("安装包名称、发布地址、大小或 SHA-256 无效".into());
            }
            if asset.platform == platform && asset.architecture == architecture {
                if selected.is_some() {
                    return Err("发布清单包含重复的平台安装包".into());
                }
                selected = Some(asset.clone());
            }
        }
        selected.ok_or_else(|| "此发布未包含当前平台的安装包".into())
    }
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct CachedManifest {
    etag: Option<String>,
    last_modified: Option<String>,
    cached_manifest: Manifest,
    cached_release_notes: Option<String>,
    source_url: String,
}

pub(super) struct CheckedRelease {
    pub version: String,
    pub tag: String,
    pub published_at: String,
    pub asset: Asset,
    pub notes: Option<String>,
    pub not_modified: bool,
    pub cache: CachedManifest,
    pub channel: UpdateChannel,
}

fn manifest_sources(
    mode: UpdateSourceMode,
    custom: Option<&str>,
) -> Result<Vec<(UpdateChannel, String)>, String> {
    let mut sources = mirror::rewrite_asset_url(OFFICIAL, mode, custom)?;
    // Asset transfers prefer the mirror. The small manifest has an official authority.
    sources.reverse();
    Ok(sources)
}

#[derive(Debug)]
enum ManifestError {
    Unavailable(String),
    Invalid(String),
}

pub(super) async fn check(
    cache: &Cache,
    mode: UpdateSourceMode,
    custom: Option<&str>,
    platform: &str,
    architecture: &str,
) -> Result<CheckedRelease, String> {
    let sources = manifest_sources(mode, custom)?;
    let cached = cache.read_etag::<CachedManifest>()?;
    let cached = cached.as_ref();
    check_sources(sources, |channel, url| async move {
        let client = mirror::client_for(&channel, &url)
            .await
            .map_err(ManifestError::Unavailable)?;
        fetch(
            &client,
            &url,
            RELEASE_API,
            channel,
            cached,
            platform,
            architecture,
        )
        .await
    })
    .await
}

async fn check_sources<F: std::future::Future<Output = Result<CheckedRelease, ManifestError>>>(
    sources: Vec<(UpdateChannel, String)>,
    mut read: impl FnMut(UpdateChannel, String) -> F,
) -> Result<CheckedRelease, String> {
    let mut failures = Vec::new();
    for (channel, url) in sources {
        match read(channel, url).await {
            Ok(release) => return Ok(release),
            Err(ManifestError::Unavailable(error)) => failures.push(error),
            Err(ManifestError::Invalid(error)) => return Err(error),
        }
    }
    Err(failures.join("；"))
}

async fn body(mut response: reqwest::Response, limit: usize) -> Result<Vec<u8>, ManifestError> {
    if response.content_length().is_some_and(|n| n > limit as u64) {
        return Err(ManifestError::Invalid("发布响应过大".into()));
    }
    let mut bytes = Vec::new();
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|_| ManifestError::Unavailable("读取发布信息失败".into()))?
    {
        if chunk.len() > limit - bytes.len() {
            return Err(ManifestError::Invalid("发布响应过大".into()));
        }
        bytes.extend_from_slice(&chunk);
    }
    Ok(bytes)
}

fn notes_text(text: &str) -> String {
    text.chars()
        .filter(|c| {
            let bidi_control = matches!(c, '\u{061c}' | '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}');
            (!c.is_control() || matches!(c, '\n' | '\t')) && !bidi_control
        })
        .take(8192)
        .collect()
}

async fn notes(client: &Client, api: &str, tag: &str) -> Option<String> {
    #[derive(Deserialize)]
    struct Release {
        body: String,
    }
    let response = client
        .get(format!("{api}/{tag}"))
        .timeout(Duration::from_secs(5))
        .send()
        .await
        .ok()?
        .error_for_status()
        .ok()?;
    let bytes = body(response, 256 * 1024).await.ok()?;
    let text = notes_text(&serde_json::from_slice::<Release>(&bytes).ok()?.body);
    (!text.trim().is_empty()).then_some(text)
}

async fn fetch(
    client: &Client,
    url: &str,
    api: &str,
    channel: UpdateChannel,
    cached: Option<&CachedManifest>,
    platform: &str,
    architecture: &str,
) -> Result<CheckedRelease, ManifestError> {
    let cached = cached.filter(|e| {
        e.source_url == url && e.cached_manifest.select(platform, architecture).is_ok()
    });
    let mut request = client.get(url).timeout(Duration::from_secs(12));
    if let Some(cache) = cached {
        if let Some(etag) = &cache.etag {
            request = request.header(header::IF_NONE_MATCH, etag);
        }
        if let Some(modified) = &cache.last_modified {
            request = request.header(header::IF_MODIFIED_SINCE, modified);
        }
    }
    let response = request.send().await.map_err(|e| {
        ManifestError::Unavailable(
            if e.is_timeout() {
                "清单请求超时"
            } else {
                "无法连接更新清单"
            }
            .into(),
        )
    })?;
    let not_modified = response.status() == StatusCode::NOT_MODIFIED;
    let cache = if not_modified {
        cached
            .filter(|c| c.etag.is_some() || c.last_modified.is_some())
            .cloned()
            .ok_or_else(|| ManifestError::Invalid("清单返回 304 但无可用的本地缓存".into()))?
    } else {
        if response.status() != StatusCode::OK {
            return Err(ManifestError::Unavailable(format!(
                "清单请求返回 HTTP {}",
                response.status()
            )));
        }
        let header_value = |key: header::HeaderName| {
            response
                .headers()
                .get(key)
                .and_then(|value| value.to_str().ok())
                .map(str::to_owned)
        };
        let etag = header_value(header::ETAG);
        let last_modified = header_value(header::LAST_MODIFIED);
        let manifest: Manifest = serde_json::from_slice(&body(response, MANIFEST_LIMIT).await?)
            .map_err(|_| ManifestError::Invalid("无法解析更新清单".into()))?;
        manifest
            .select(platform, architecture)
            .map_err(ManifestError::Invalid)?;
        let release_notes = notes(client, api, &manifest.tag).await;
        CachedManifest {
            etag,
            last_modified,
            cached_manifest: manifest,
            cached_release_notes: release_notes,
            source_url: url.to_owned(),
        }
    };
    let manifest = &cache.cached_manifest;
    Ok(CheckedRelease {
        version: manifest.version.clone(),
        tag: manifest.tag.clone(),
        published_at: manifest.published_at.clone(),
        asset: manifest
            .select(platform, architecture)
            .map_err(ManifestError::Invalid)?,
        notes: cache.cached_release_notes.as_deref().map(notes_text),
        not_modified,
        channel,
        cache,
    })
}

#[cfg(test)]
pub(super) async fn check_test(
    cache: &Cache,
    url: &str,
    platform: &str,
    architecture: &str,
) -> Result<CheckedRelease, String> {
    let cached = cache.read_etag::<CachedManifest>()?;
    let client = Client::builder().no_proxy().build().unwrap();
    fetch(
        &client,
        url,
        &format!("{url}/notes"),
        UpdateChannel::GithubOfficial,
        cached.as_ref(),
        platform,
        architecture,
    )
    .await
    .map_err(|error| match error {
        ManifestError::Unavailable(message) | ManifestError::Invalid(message) => message,
    })
}

#[cfg(test)]
mod tests;
