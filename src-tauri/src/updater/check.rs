use super::*;
use semver::Version;

pub(super) fn eligible_pending(
    record: &PendingUpdate,
    current: &Version,
    skipped: Option<&str>,
) -> bool {
    skipped != Some(record.target_version.as_str())
        && Version::parse(&record.target_version)
            .is_ok_and(|target| target.cmp_precedence(current).is_gt())
}

impl AppUpdaterService {
    pub(super) async fn startup(&self) -> Result<(), String> {
        let writer = self.writer.lock().await;
        let (revision, current) = {
            let state = self.lock();
            if state.view.status != AppUpdateStatus::Idle || state.view.has_checked {
                return Ok(());
            }
            (
                state.view.request_revision,
                Version::parse(&state.view.current_version).map_err(|e| e.to_string())?,
            )
        };
        let cache = self.cache()?;
        let first_boot =
            cache.cleanup_installed(&current)? == cache::StartupCleanup::FirstBootAfterUpdate;
        if !first_boot {
            cache.cleanup_expired_parts()?;
        }
        let pending = {
            let mut state = self.lock();
            if state.view.request_revision != revision {
                return Ok(());
            }
            state.view.cache_info = cache.info()?;
            if first_boot || !state.view.startup_check_update {
                self.publish(&state);
                return Ok(());
            }
            cache.read_pending()?.filter(|record| {
                eligible_pending(record, &current, state.view.skipped_version.as_deref())
            })
        };
        if let Some(pending) = pending {
            let local_cache = cache.clone();
            let record = pending.clone();
            let verifier = Arc::clone(&self.verifier);
            let verified = tauri::async_runtime::spawn_blocking(move || {
                verify::verify_installer_file(
                    &local_cache,
                    &record.asset_name,
                    record.size_bytes,
                    &record.sha256,
                    &record.target_version,
                    verifier.as_ref(),
                )
            })
            .await
            .map_err(|e| e.to_string())?;
            let mut state = self.lock();
            if state.view.request_revision != revision {
                return Ok(());
            }
            match verified {
                Ok(()) => {
                    state.advance();
                    self.set_ready(&mut state, pending)?;
                    self.publish(&state);
                    return Ok(());
                }
                Err(error) => {
                    log::warn!("已缓存安装包未通过复核: {error}");
                    cache.remove_pending()?;
                    state.view.cache_info = cache.info()?;
                }
            }
        }
        drop(writer);
        self.check(CheckAppUpdateOptions {
            manual: Some(false),
            request_revision: Some(revision),
            ..Default::default()
        })
        .await?;
        Ok(())
    }

    pub(crate) async fn check(
        &self,
        options: CheckAppUpdateOptions,
    ) -> Result<AppUpdateStateSnapshot, String> {
        let manual = options.manual.unwrap_or(true);
        let (revision, source, platform, arch, cancel) = {
            let mut state = self.lock();
            state.check_revision(options.request_revision)?;
            if matches!(
                state.view.status,
                AppUpdateStatus::Downloading | AppUpdateStatus::Verifying
            ) {
                return Err("请先完成或取消当前下载".into());
            }
            if !manual && !state.view.startup_check_update {
                return Ok(state.view.clone());
            }
            let source = state.source(options.source_mode, options.custom_mirror_url)?;
            let revision = state.advance();
            state.forget_release();
            state.view.status = AppUpdateStatus::Checking;
            self.publish(&state);
            (
                revision,
                source,
                state.view.platform.clone(),
                state.view.architecture.clone(),
                state.cancel.clone(),
            )
        };
        let fetch = async {
            let cache = self.cache()?;
            #[cfg(test)]
            if let Some(url) = &self.manifest_url {
                return manifest::check_test(cache, url, &platform, &arch).await;
            }
            manifest::check(cache, source.0, source.1.as_deref(), &platform, &arch).await
        };
        let result = tokio::select! {
            biased;
            _ = cancel.cancelled() => return Ok(self.snapshot()),
            result = fetch => result,
        };
        let mut state = self.lock();
        if revision != state.view.request_revision {
            return Ok(state.view.clone());
        }
        state.view.has_checked = true;
        state.view.checked_at = Some(chrono::Utc::now().to_rfc3339());
        let result = result.and_then(|release| self.record_check(&mut state, release, manual));
        if let Err(error) = result {
            if manual {
                state.fail(UpdaterErrorStage::Check, "check_failed", error);
            } else {
                log::warn!("启动更新检查未完成: {error}");
                state.view.status = AppUpdateStatus::Idle;
            }
        }
        self.publish(&state);
        Ok(state.view.clone())
    }

    fn record_check(
        &self,
        state: &mut UpdateState,
        release: manifest::CheckedRelease,
        manual: bool,
    ) -> Result<(), String> {
        let remote = Version::parse(&release.version).map_err(|e| e.to_string())?;
        let current = Version::parse(&state.view.current_version).map_err(|e| e.to_string())?;
        let cache = self.cache()?;
        if !release.not_modified {
            cache.write_etag(&release.cache)?;
        }
        state.view.cache_info = cache.info()?;
        if remote.cmp_precedence(&current).is_le()
            || (!manual
                && (release.not_modified
                    || state.view.skipped_version.as_ref() == Some(&release.version)))
        {
            state.view.status = AppUpdateStatus::UpToDate;
            return Ok(());
        }
        state.channel(release.channel);
        let s = &mut state.view;
        s.status = AppUpdateStatus::Available;
        s.latest_version = Some(release.version);
        s.release_tag = Some(release.tag);
        s.published_at = Some(release.published_at);
        s.release_notes = release.notes;
        s.asset_name = Some(release.asset.name.clone());
        s.asset_size_bytes = Some(release.asset.size_bytes);
        s.asset_sha256 = Some(release.asset.sha256.clone());
        state.asset = Some(release.asset);
        Ok(())
    }
}
