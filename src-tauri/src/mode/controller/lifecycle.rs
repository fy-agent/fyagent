use super::*;

pub(super) async fn try_enter_with_route(
    state: &AppState,
    app: &AppType,
    stack_mode: bool,
    route: Option<&str>,
) -> Result<(), String> {
    require_proxy_app(app)?;
    if stack_mode && !stack::supports_stack(app) {
        return Err(format!(
            "{} 不支持聚合模式 ({} does not support the Aggregation mode)",
            app.as_str(),
            app.as_str()
        ));
    }
    let explicit = match route {
        Some(id) => {
            let target = provider(state, app, id)?.ok_or_else(|| format!("供应商不存在: {id}"))?;
            reject_unsupported_official(app, &target)?;
            Some(target)
        }
        None => None,
    };
    let result = match lock_settled(state, app).await {
        Ok(_guard) => enter_locked(state, app, op::ENTER, Some(stack_mode), explicit).await,
        Err(error) => Err(error.to_string()),
    };
    if result.is_err() {
        stop_server_if_unused(state).await;
    }
    result
}

/// `stack_mode` 为 `None` 时沿用已落定的模式（启动时接上）。`explicit_route` 是指定的路由
/// 目标，`None` 沿用上次的路由。
pub(super) async fn enter_locked(
    state: &AppState,
    app: &AppType,
    op_name: &str,
    stack_mode: Option<bool>,
    explicit_route: Option<Provider>,
) -> Result<(), String> {
    if !state.proxy_service.is_running().await {
        state.proxy_service.start().await?;
    }
    let mode = current::mode_state(app);
    let saved_route = match explicit_route {
        Some(route) => Some(route),
        None => route_provider(state, app, &mode)?,
    };
    let route = match saved_route {
        Some(route) => route,
        None => direct_provider(state, app)?.ok_or_else(|| {
            format!(
                "{} 没有当前供应商，无法进入代理模式 (No current provider for {})",
                app.as_str(),
                app.as_str()
            )
        })?,
    };
    let next_stack = match stack_mode {
        Some(on) => {
            let current = settled_stack(app)?;
            let mut next = current.clone();
            next.enabled = on;
            if on {
                add_default(app, &mut next, &route);
            }
            (next != current).then_some(next)
        }
        None => None,
    };
    // 只给日志用，读不到不拦着进入。
    let was_stack = settled_stack(app).is_ok_and(|stack| stack.enabled);
    let stack_on = stack_mode.unwrap_or(was_stack);
    let live_now = LiveNow::of(state, app, &mode)?;
    let rewritten = write_proxy(
        state,
        app,
        op_name,
        &route,
        &live_now,
        ModeState {
            mode: Some(Mode::Proxy),
            attached: true,
            proxy_route: Some(route.id.clone()),
            contract: None,
        },
        next_stack,
    )
    .await?;
    log::info!(
        "[MODE] {} {op_name}：{} → {}，路由 {}，客户端配置{}",
        app.as_str(),
        mode_label(mode.is_proxy(), was_stack),
        mode_label(true, stack_on),
        route.id,
        rewrite_label(rewritten)
    );
    state.proxy_service.set_active_target(app, &route).await;
    warn_if_official_route(state, app, &route).await;
    Ok(())
}

async fn warn_if_official_route(state: &AppState, app: &AppType, route: &Provider) {
    if route.category.as_deref() == Some("official")
        && !crate::services::provider::official_provider_supports_proxy_takeover(app, route)
    {
        state
            .proxy_service
            .emit(
                "proxy-official-warning",
                json!({ "appType": app.as_str(), "providerName": route.name }),
            )
            .await;
    }
}

/// `keep_mode` 为真是分离（退出 CC Switch）：模式和路由不变，只把客户端指回直连。
pub(super) fn exit_locked(state: &AppState, app: &AppType, keep_mode: bool) -> Result<(), String> {
    let mode = current::mode_state(app);
    if keep_mode && !mode.attached {
        return Ok(());
    }
    if !keep_mode && !mode.is_proxy() && !mode.attached {
        log::debug!("[MODE] {} 已经是直连，不用退出", app.as_str());
        return Ok(());
    }
    let op_name = if keep_mode { op::DETACH } else { op::EXIT };
    let was_stack = settled_stack(app).is_ok_and(|stack| stack.enabled);
    let result = write_direct_for_exit(state, app, op_name, keep_mode, &mode);
    match &result {
        Ok(()) => log::info!(
            "[MODE] {} {op_name}：{} → {}，客户端配置写回直连供应商 {}",
            app.as_str(),
            mode_label(mode.is_proxy(), was_stack),
            if keep_mode {
                "客户端指回直连，模式保留"
            } else {
                "直连"
            },
            direct_provider(state, app)
                .ok()
                .flatten()
                .map_or_else(|| "（无）".to_string(), |provider| provider.id)
        ),
        Err(error) => log::error!(
            "[MODE] {} {op_name} 失败: {}",
            app.as_str(),
            crate::error_for_log(error)
        ),
    }
    result
}

fn write_direct_for_exit(
    state: &AppState,
    app: &AppType,
    op_name: &str,
    keep_mode: bool,
    mode: &ModeState,
) -> Result<(), String> {
    let live_now = LiveNow::of(state, app, mode)?;
    write_direct(
        state,
        app,
        op_name,
        &live_now,
        ModeState {
            mode: Some(if keep_mode && mode.is_proxy() {
                Mode::Proxy
            } else {
                Mode::Direct
            }),
            attached: false,
            proxy_route: mode.proxy_route.clone(),
            contract: None,
        },
    )
}

/// 没有应用在代理模式、Claude Desktop 也没在用模型映射时，停掉代理服务。
pub(super) async fn stop_server_if_unused(state: &AppState) {
    // Direct-mode exits must not interrupt consumers outside the mode panel.
    // If the database cannot tell us who still owns the listener, leave it up.
    if current::proxy_flags(PROXY_APPS).contains(&true)
        || state.db.is_live_takeover_active().await.unwrap_or(true)
        || crate::services::workbuddy::subscription::needs_listener(&state.db)
        || crate::claude_desktop_config::current_provider_uses_proxy(&state.db)
    {
        return;
    }
    if state.proxy_service.is_running().await {
        if let Err(error) = state.proxy_service.stop().await {
            log::warn!("停止代理服务失败: {error}");
        }
    }
}

pub(super) async fn startup_app(state: &AppState, app: &AppType) -> Result<(), String> {
    let had_backup = drain_legacy_backup(state, app).await;
    let mut mode = current::mode_state(app);
    // 新版自己接上时写的占位符不算遗留物（比如重启更新时没来得及分离）。
    let placeholder = !mode.attached && state.proxy_service.live_has_proxy_placeholder(app);
    let legacy = had_backup || placeholder;
    let (enabled, _) = state.db.get_proxy_flags_sync(app.as_str());
    let want_proxy = if legacy {
        enabled
    } else {
        mode.mode.map_or(enabled, |mode| mode == Mode::Proxy)
    };

    if placeholder {
        // 旧版留下的接管态：客户端里是旧契约。按「已接上」处理，下面的投影会整体换掉它。
        mode.attached = true;
    }

    if want_proxy {
        let mode = ModeState {
            mode: Some(Mode::Proxy),
            ..mode
        };
        commit_state(state, app, &PendingTarget::mode(mode))?;
        match enter_locked(state, app, op::ATTACH, None, None).await {
            Ok(()) => return Ok(()),
            Err(error) => {
                log::error!("启动时接上 {} 的代理失败，退回直连: {error}", app.as_str());
                let stack = stack::supports_stack(app)
                    && settled_stack(app)
                        .map(|stack| stack.enabled)
                        .unwrap_or(false);
                startup_attach_failures()
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .push(StartupAttachFailure {
                        app_type: app.as_str().to_string(),
                        stack,
                        error: error.clone(),
                    });
                exit_locked(state, app, false)?;
                return Err(error);
            }
        }
    }

    if mode.attached || mode.mode != Some(Mode::Direct) {
        if placeholder {
            log::warn!(
                "{} 的客户端配置里有旧版接管留下的代理占位符，已写回直连配置",
                app.as_str()
            );
        }
        let live_now = if mode.attached {
            LiveNow::Proxy {
                contract: mode.contract.clone(),
                route: route_provider(state, app, &mode)?,
            }
        } else {
            LiveNow::Direct(direct_provider(state, app)?)
        };
        write_direct(
            state,
            app,
            op::EXIT,
            &live_now,
            ModeState {
                mode: Some(Mode::Direct),
                attached: false,
                proxy_route: mode.proxy_route,
                contract: None,
            },
        )?;
    }
    Ok(())
}

/// 旧版的接管备份行：不回放，转存到本机文件后删除。留着的话，降级后旧版启动时会把这份
/// 陈旧的快照写回客户端。
async fn drain_legacy_backup(state: &AppState, app: &AppType) -> bool {
    let backup = match state.db.get_live_backup(app.as_str()).await {
        Ok(Some(backup)) => backup,
        Ok(None) => return false,
        Err(error) => {
            log::warn!("读取 {} 的旧接管备份失败: {error}", app.as_str());
            return false;
        }
    };
    let dir = crate::config::get_home_dir()
        .join(".fyagent")
        .join("backups")
        .join("proxy-live-backup");
    let stamp = chrono::Utc::now().format("%Y%m%dT%H%M%SZ");
    let path = dir.join(format!("{}-{stamp}.json", app.as_str()));
    let saved = serde_json::to_vec_pretty(&json!({
        "app": app.as_str(),
        "backedUpAt": backup.backed_up_at,
        "originalConfig": serde_json::from_str::<Value>(&backup.original_config)
            .unwrap_or(Value::String(backup.original_config.clone())),
    }))
    .map_err(err)
    .and_then(|bytes| {
        std::fs::create_dir_all(&dir).map_err(err)?;
        crate::config::atomic_write_private(&path, &bytes).map_err(err)
    });
    match saved {
        Ok(()) => {
            if let Err(error) = state.db.delete_live_backup(app.as_str()).await {
                log::warn!("删除 {} 的旧接管备份失败: {error}", app.as_str());
            } else {
                log::info!(
                    "{} 的旧接管备份已转存到 {} 并从数据库删除",
                    app.as_str(),
                    path.display()
                );
            }
        }
        Err(error) => log::warn!(
            "转存 {} 的旧接管备份失败，保留数据库里的备份行: {error}",
            app.as_str()
        ),
    }
    true
}
