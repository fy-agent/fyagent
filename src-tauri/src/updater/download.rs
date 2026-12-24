use super::{
    cache::Cache,
    manifest::Asset,
    mirror,
    verify::{verify_installer_file, CodeSignatureVerifier},
    UpdateChannel, UpdateSourceMode, UpdaterErrorStage,
};
use reqwest::{header, Client, StatusCode};
use std::{
    io::Write,
    sync::Arc,
    time::{Duration, Instant},
};
use tokio_util::sync::CancellationToken;

pub(super) enum DownloadEvent {
    Progress {
        channel: UpdateChannel,
        downloaded: u64,
        speed: u64,
    },
    Verifying(UpdateChannel),
}
pub(super) struct Target<'a> {
    pub asset: &'a Asset,
    pub version: &'a str,
}

type Failure = (UpdaterErrorStage, String);

pub(super) async fn download(
    cache: &Cache,
    target: Target<'_>,
    mode: UpdateSourceMode,
    custom: Option<&str>,
    cancel: &CancellationToken,
    verifier: Arc<dyn CodeSignatureVerifier>,
    progress: impl Fn(DownloadEvent),
) -> Result<UpdateChannel, Failure> {
    let urls =
        mirror::rewrite_asset_url(&target.asset.url, mode, custom).map_err(download_error)?;
    run(cache, target, urls, cancel, verifier, progress, None).await
}

fn download_error(message: impl Into<String>) -> Failure {
    (UpdaterErrorStage::Download, message.into())
}
fn verify_error(message: impl Into<String>) -> Failure {
    (UpdaterErrorStage::Verify, message.into())
}
fn cache_error(message: impl Into<String>) -> Failure {
    (UpdaterErrorStage::Cache, message.into())
}
fn write_chunk(writer: &mut impl Write, chunk: &[u8]) -> Result<(), Failure> {
    writer
        .write_all(chunk)
        .map_err(|e| cache_error(e.to_string()))
}

async fn run(
    cache: &Cache,
    target: Target<'_>,
    sources: Vec<(UpdateChannel, String)>,
    cancel: &CancellationToken,
    verifier: Arc<dyn CodeSignatureVerifier>,
    progress: impl Fn(DownloadEvent),
    test_client: Option<&Client>,
) -> Result<UpdateChannel, Failure> {
    let Target { asset, version } = target;
    let part = format!("{}.part", asset.name);
    let mut failures = Vec::new();
    let mut stage = UpdaterErrorStage::Download;
    let verify = async |channel| {
        progress(DownloadEvent::Verifying(channel));
        let cache = cache.clone();
        let asset = asset.clone();
        let part = part.clone();
        let version = version.to_owned();
        let verifier = Arc::clone(&verifier);
        // Hold the writer until the blocking verifier releases its file handles.
        tokio::task::spawn_blocking(move || {
            verify_installer_file(
                &cache,
                &part,
                asset.size_bytes,
                &asset.sha256,
                &version,
                verifier.as_ref(),
            )
            .map_err(|e| verify_error(e.to_string()))
        })
        .await
        .map_err(|_| verify_error("安装包核验任务已中断"))?
    };

    if cancel.is_cancelled() {
        return Err(download_error("下载已取消"));
    }
    let mut offset = cache
        .open_part(&part, true)
        .map_err(cache_error)?
        .metadata()
        .map_err(|e| cache_error(e.to_string()))?
        .len();
    if offset >= asset.size_bytes {
        let &(channel, _) = sources
            .first()
            .ok_or_else(|| download_error("缺少下载源"))?;
        if offset == asset.size_bytes && verify(channel).await.is_ok() {
            return Ok(channel);
        }
        // An invalid local candidate must not consume the first network attempt.
        cache.remove_download(&part).map_err(cache_error)?;
        offset = 0;
    }
    for (channel, url) in sources {
        let transfer = async {
            let client = match test_client {
                Some(client) => client.clone(),
                None => mirror::client_for(&channel, &url)
                    .await
                    .map_err(download_error)?,
            };
            transfer(
                cache,
                asset,
                &part,
                offset,
                &url,
                &client,
                &|downloaded, speed| {
                    progress(DownloadEvent::Progress {
                        channel,
                        downloaded,
                        speed,
                    })
                },
            )
            .await
        };
        let result = tokio::select! {
            biased;
            _=cancel.cancelled()=>return Err(download_error("下载已取消")),
            result=transfer=>result,
        };
        if cancel.is_cancelled() {
            return Err(download_error("下载已取消"));
        }
        let result = match result {
            Ok(()) => verify(channel).await,
            Err(error) => Err(error),
        };
        match result {
            Ok(()) => return Ok(channel),
            // Local cache/write errors are not mirror failures: abort immediately
            // without switching sources or discarding already flushed bytes.
            Err(error @ (UpdaterErrorStage::Cache, _)) => return Err(error),
            Err((failed_stage, reason)) => {
                // Never append bytes from a failed mirror to those from the fallback.
                cache.remove_download(&part).map_err(cache_error)?;
                offset = 0;
                stage = failed_stage;
                failures.push(format!("{}：{reason}", channel.display_label()));
            }
        }
    }
    Err((stage, failures.join("；")))
}

fn valid_range(response: &reqwest::Response, start: u64, total: u64) -> bool {
    let value = response
        .headers()
        .get(header::CONTENT_RANGE)
        .and_then(|h| h.to_str().ok());
    let expected = format!("bytes {start}-{}/{total}", total - 1);
    value == Some(expected.as_str())
}

async fn transfer(
    cache: &Cache,
    asset: &Asset,
    part: &str,
    mut offset: u64,
    url: &str,
    client: &Client,
    progress: &impl Fn(u64, u64),
) -> Result<(), Failure> {
    progress(offset, 0);
    let response = loop {
        let mut request = client.get(url).header(header::ACCEPT_ENCODING, "identity");
        if offset > 0 {
            request = request.header(header::RANGE, format!("bytes={offset}-"));
        }
        let response = tokio::time::timeout(Duration::from_secs(20), request.send())
            .await
            .map_err(|_| download_error("连接下载源超时"))?
            .map_err(|_| download_error("连接下载源失败"))?;
        match response.status() {
            StatusCode::OK => {
                offset = 0;
                break response;
            }
            StatusCode::PARTIAL_CONTENT if valid_range(&response, offset, asset.size_bytes) => {
                break response
            }
            StatusCode::RANGE_NOT_SATISFIABLE if offset > 0 => {
                cache.remove_download(part).map_err(cache_error)?;
                offset = 0;
            }
            status => return Err(download_error(format!("下载响应无效（HTTP {status}）"))),
        }
    };
    let mut file = cache.open_part(part, offset != 0).map_err(cache_error)?;
    if file
        .metadata()
        .map_err(|e| cache_error(e.to_string()))?
        .len()
        != offset
    {
        return Err(cache_error("续传分片大小已发生变化"));
    }
    if response
        .content_length()
        .is_some_and(|n| Some(asset.size_bytes) != n.checked_add(offset))
    {
        return Err(verify_error("下载响应大小与清单不符"));
    }
    let mut response = response;
    let mut count = offset;
    let started = Instant::now();
    let mut last = started;
    progress(count, 0);
    loop {
        let chunk = tokio::time::timeout(Duration::from_secs(20), response.chunk())
            .await
            .map_err(|_| download_error("下载数据等待超时"))?
            .map_err(|_| download_error("读取安装包数据失败"))?;
        let Some(chunk) = chunk else { break };
        let new_count = count
            .checked_add(chunk.len() as u64)
            .filter(|n| *n <= asset.size_bytes)
            .ok_or_else(|| verify_error("安装包超过清单指定大小"))?;
        write_chunk(&mut file, &chunk)?;
        count = new_count;
        if last.elapsed() >= Duration::from_millis(150) || count == asset.size_bytes {
            let seconds = started.elapsed().as_secs_f64().max(0.001);
            progress(count, ((count - offset) as f64 / seconds) as u64);
            last = Instant::now();
        }
    }
    if count != asset.size_bytes {
        return Err(verify_error("安装包大小与清单不符"));
    }
    file.sync_all().map_err(|e| cache_error(e.to_string()))?;
    Ok(())
}

#[cfg(test)]
pub(super) async fn download_test(
    cache: &Cache,
    target: Target<'_>,
    url: &str,
    cancel: &CancellationToken,
    verifier: Arc<dyn CodeSignatureVerifier>,
    progress: impl Fn(DownloadEvent),
) -> Result<UpdateChannel, Failure> {
    let client = Client::builder().no_proxy().build().unwrap();
    run(
        cache,
        target,
        vec![(UpdateChannel::GithubOfficial, url.to_owned())],
        cancel,
        verifier,
        progress,
        Some(&client),
    )
    .await
}

#[cfg(test)]
mod tests;
