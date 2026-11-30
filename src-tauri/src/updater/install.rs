use super::*;
use download::DownloadEvent;

impl AppUpdaterService {
    pub(crate) async fn download(
        &self,
        options: DownloadAppUpdateOptions,
    ) -> Result<AppUpdateStateSnapshot, String> {
        let cache = self.cache()?;
        let (asset, version, revision, source, cancel) = {
            let mut state = self.lock();
            state.check_revision(options.request_revision)?;
            if !matches!(
                state.view.status,
                AppUpdateStatus::Available | AppUpdateStatus::Error
            ) {
                return Err("请先检查可用更新".into());
            }
            let asset = state.asset.clone().ok_or("请先检查可用更新")?;
            let version = state.view.latest_version.clone().ok_or("缺少目标版本")?;
            let source = state.source(options.source_mode, options.custom_mirror_url)?;
            let revision = state.advance();
            state.clear_error();
            state.view.status = AppUpdateStatus::Downloading;
            state.view.downloaded_bytes = 0;
            state.view.progress_percent = Some(0.0);
            state.view.total_bytes = Some(asset.size_bytes);
            state.view.active_channel = None;
            state.view.active_channel_label = None;
            state.view.speed_bytes_per_sec = None;
            self.publish(&state);
            (asset, version, revision, source, state.cancel.clone())
        };
        let _writer = self.writer.lock().await;
        if cancel.is_cancelled() {
            return Ok(self.snapshot());
        }
        let progress = |event| {
            let mut state = self.lock();
            if state.view.request_revision != revision {
                return;
            }
            match event {
                DownloadEvent::Progress {
                    channel,
                    downloaded,
                    speed,
                } => {
                    state.channel(channel);
                    let s = &mut state.view;
                    s.status = AppUpdateStatus::Downloading;
                    s.downloaded_bytes = downloaded;
                    s.progress_percent = Some(100.0 * downloaded as f64 / asset.size_bytes as f64);
                    s.speed_bytes_per_sec = Some(speed);
                }
                DownloadEvent::Verifying(channel) => {
                    state.channel(channel);
                    state.view.status = AppUpdateStatus::Verifying;
                    state.view.speed_bytes_per_sec = None;
                }
            }
            self.publish(&state);
        };
        let fetch = async {
            let target = download::Target {
                asset: &asset,
                version: &version,
            };
            #[cfg(test)]
            if let Some(url) = &self.manifest_url {
                return download::download_test(
                    cache,
                    target,
                    &format!("{url}/asset"),
                    &cancel,
                    Arc::clone(&self.verifier),
                    progress,
                )
                .await;
            }
            download::download(
                cache,
                target,
                source.0,
                source.1.as_deref(),
                &cancel,
                Arc::clone(&self.verifier),
                progress,
            )
            .await
        };
        let result = fetch.await;
        let mut state = self.lock();
        if revision != state.view.request_revision {
            return Ok(state.view.clone());
        }
        let installed = result.and_then(|channel| {
            let pending = PendingUpdate {
                target_version: version,
                asset_name: asset.name.clone(),
                size_bytes: asset.size_bytes,
                sha256: asset.sha256,
                verified_at: chrono::Utc::now().to_rfc3339(),
                source_channel: channel,
            };
            self.commit_download(&mut state, pending)
                .map_err(|e| (UpdaterErrorStage::Cache, e))
        });
        if let Err((stage, error)) = installed {
            let code = match stage {
                UpdaterErrorStage::Verify => "verification_failed",
                UpdaterErrorStage::Cache => "cache_failed",
                _ => "download_failed",
            };
            state.fail(stage, code, error);
            if let Ok(info) = cache.info() {
                state.view.cache_info = info;
            }
        }
        self.publish(&state);
        Ok(state.view.clone())
    }

    fn commit_download(
        &self,
        state: &mut UpdateState,
        pending: PendingUpdate,
    ) -> Result<(), String> {
        let cache = self.cache()?;
        let name = &pending.asset_name;
        cache.promote(&format!("{name}.part"), name)?;
        if let Err(e) = cache.write_pending(&pending) {
            cache.remove_download(name)?;
            return Err(e);
        }
        self.set_ready(state, pending)
    }

    pub(super) fn set_ready(
        &self,
        state: &mut UpdateState,
        pending: PendingUpdate,
    ) -> Result<(), String> {
        let cache = self.cache()?;
        let path = cache.download_path(&pending.asset_name)?;
        let info = cache.info()?;
        state.channel(pending.source_channel);
        let s = &mut state.view;
        s.status = AppUpdateStatus::ReadyToInstall;
        s.verified_file_path = Some(path.to_string_lossy().into_owned());
        s.release_tag = Some(format!("v{}", pending.target_version));
        s.latest_version = Some(pending.target_version.clone());
        s.asset_name = Some(pending.asset_name.clone());
        s.asset_size_bytes = Some(pending.size_bytes);
        s.asset_sha256 = Some(pending.sha256.clone());
        s.downloaded_bytes = pending.size_bytes;
        s.total_bytes = Some(pending.size_bytes);
        s.progress_percent = Some(100.0);
        s.speed_bytes_per_sec = None;
        s.cache_info = info;
        state.pending = Some(pending);
        Ok(())
    }

    pub(crate) fn cancel(&self) -> Result<AppUpdateStateSnapshot, String> {
        let mut state = self.lock();
        if state.view.status != AppUpdateStatus::Downloading {
            return Err("当前没有可取消的下载".into());
        }
        state.advance();
        state.view.status = AppUpdateStatus::Available;
        state.view.speed_bytes_per_sec = None;
        if let Ok(info) = self.cache()?.info() {
            state.view.cache_info = info;
        }
        self.publish(&state);
        Ok(state.view.clone())
    }

    pub(crate) fn apply(
        &self,
        app: &tauri::AppHandle,
        state: &crate::AppState,
        options: &ApplyAppUpdateOptions,
    ) -> Result<ApplyAppUpdateResult, String> {
        self.apply_with(options, |cache, pending, confirmation, verifier| {
            handoff::apply(app, state, cache, pending, options, confirmation, verifier)
        })
    }

    pub(super) fn apply_with(
        &self,
        options: &ApplyAppUpdateOptions,
        action: impl FnOnce(
            &Cache,
            &PendingUpdate,
            Option<&ApplyAppUpdateConfirmation>,
            &dyn verify::CodeSignatureVerifier,
        ) -> Result<ApplyAppUpdateResult, handoff::ApplyError>,
    ) -> Result<ApplyAppUpdateResult, String> {
        let cache = self.cache()?;
        let _writer = self.writer.blocking_lock();
        let (pending, confirmation) = {
            let mut state = self.lock();
            if state.applying || state.view.status != AppUpdateStatus::ReadyToInstall {
                return Err("当前没有已核验的安装包".into());
            }
            let pending = state.pending.clone().ok_or("缺少待安装记录")?;
            let confirmation = match (options.confirmation_token, state.confirmation.take()) {
                (Some(token), Some((issued, binding))) if token == issued => Some(binding),
                _ => None,
            };
            state.applying = true;
            (pending, confirmation)
        };
        let result = action(
            cache,
            &pending,
            confirmation.as_ref(),
            self.verifier.as_ref(),
        );
        let mut state = self.lock();
        state.applying = false;
        match result {
            Ok(mut result) => {
                if result.outcome == ApplyAppUpdateOutcome::ConfirmationRequired {
                    state.confirmation = options.request_id.zip(result.confirmation.take());
                }
                state.applying = result.outcome == ApplyAppUpdateOutcome::HandoffScheduled;
                if state.view.error_stage.is_some() {
                    state.clear_error();
                    self.publish(&state);
                }
                Ok(result)
            }
            Err(error) => {
                let code = error.code();
                let mut message = error.to_string();
                if code == "toctou_mismatch" {
                    state.pending = None;
                    state.view.verified_file_path = None;
                    if let Err(e) = cache.remove_pending() {
                        message.push_str(&format!("；{e}"));
                    }
                }
                if let Ok(info) = cache.info() {
                    state.view.cache_info = info;
                }
                state.fail(UpdaterErrorStage::Apply, code, message.clone());
                if code == "handoff_failed" {
                    // The cache and pending record survived. Allow a new, fully verified apply.
                    state.view.status = AppUpdateStatus::ReadyToInstall;
                }
                self.publish(&state);
                Err(format!("{code}: {message}"))
            }
        }
    }
}
