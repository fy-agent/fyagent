use super::*;

/// 发布 Stack 模型的成员（见 [`stack::published_members`]）。
pub(super) fn published_members(
    state: &AppState,
    app: &AppType,
    stack: &StackState,
    route: &Provider,
) -> Result<Vec<stack::Member>, String> {
    let members =
        stack::published_members(&state.db, app, stack, Some(route.id.as_str())).map_err(err)?;
    // Catalog projection needs the native credential material; member-list getters stay read-only.
    Ok(members
        .into_iter()
        .filter_map(|mut member| {
            match crate::services::provider::ProviderCredentials::resolve(
                &state.db,
                app.as_str(),
                &member.provider,
            ) {
                Ok(provider) => {
                    member.provider = provider;
                    Some(member)
                }
                Err(error) => {
                    log::warn!(
                        "Stack 模型成员 {} 无法准备凭据，这次不发布它: {}",
                        member.provider.id,
                        crate::error_for_log(&error.to_string())
                    );
                    None
                }
            }
        })
        .collect())
}

/// 能不能加进 Stack。不能是官方账号：Claude 官方订阅本来就不进代理；Codex 官方可以做路由，
/// 但它靠客户端自己的登录做账号校验，不能当 Stack 目标。Codex 的行还要能解析：它的模型要
/// 写进目录。
fn check_stack_member(app: &AppType, provider: &Provider) -> Result<(), String> {
    let official = match app {
        AppType::Codex => codex_direct::is_official(provider),
        _ => provider.category.as_deref() == Some("official"),
    };
    if official {
        return Err(
            "官方账号不能加入聚合 (An official account cannot join the aggregation)".to_string(),
        );
    }
    if matches!(app, AppType::Codex) {
        codex_direct::check_stack_member(provider).map_err(err)?;
    }
    Ok(())
}

/// Stack 模式下默认那家也在名单里（界面上是「已添加」）。官方账号只能做默认、不能加进 Stack，
/// 配置解析不了的 Codex 行也不加（它做默认时写入本来就会失败）。
pub(super) fn add_default(app: &AppType, stack: &mut StackState, route: &Provider) {
    if check_stack_member(app, route).is_err() {
        return;
    }
    stack::allocate_key(stack, route);
    if !stack.is_member(&route.id) {
        stack.members.push(route.id.clone());
    }
}

pub(super) async fn set_stack_member(
    state: &AppState,
    app: &AppType,
    provider_id: &str,
    enabled: bool,
) -> Result<Option<&'static str>, StackWriteError> {
    if !stack::supports_stack(app) {
        return Err(StackWriteError::unchanged(format!(
            "{} 不支持聚合的模型 ({} does not support aggregated models)",
            app.as_str(),
            app.as_str()
        )));
    }
    let _guard = lock_settled(state, app)
        .await
        .map_err(|error| StackWriteError::unchanged(error.to_string()))?;
    if let Err(message) = set_stack_member_locked(state, app, provider_id, enabled).await {
        let partial = operation::pending_published(&DeviceStore::for_device(), app.as_str())
            .unwrap_or_else(|error| {
                log::warn!("读取 {} 的写前意图失败: {error}", app.as_str());
                None
            })
            == Some(true);
        return Err(StackWriteError { partial, message });
    }
    // 名单已经落定：读不出提示也不能报成保存失败（界面会以为什么都没改）。
    Ok(match app {
        AppType::Codex => codex_stack_notice_after_write(state),
        _ => None,
    })
}

pub(super) async fn set_stack_member_locked(
    state: &AppState,
    app: &AppType,
    provider_id: &str,
    enabled: bool,
) -> Result<(), String> {
    let current = settled_stack(app)?;
    let mut next = current.clone();
    if enabled {
        let target = provider(state, app, provider_id)?
            .ok_or_else(|| format!("供应商不存在: {provider_id}"))?;
        check_stack_member(app, &target)?;
        stack::allocate_key(&mut next, &target);
        if !next.is_member(provider_id) {
            next.members.push(provider_id.to_string());
        }
    } else {
        let mode = current::mode_state(app);
        if current.enabled && mode.routes_to(provider_id) {
            return Err(
                "默认供应商不能移除，请先把别的供应商设为默认 (The default provider cannot be removed; set another provider as the default first)"
                    .to_string(),
            );
        }
        next.members.retain(|id| id != provider_id);
    }
    if next == current {
        return Ok(());
    }

    match attached_route(state, app)? {
        Some((mode, route)) => {
            let live_now = LiveNow::of(state, app, &mode)?;
            write_proxy(state, app, op::STACK, &route, &live_now, mode, Some(next))
                .await
                .map(|_| ())
        }
        None => commit_state(
            state,
            app,
            &PendingTarget {
                stack: Some(next),
                ..PendingTarget::default()
            },
        ),
    }
}

pub(super) fn stack_views(state: &AppState, app: &AppType) -> Result<StackView, String> {
    if !stack::supports_stack(app) {
        return Ok(StackView::default());
    }
    let stack = settled_stack(app)?;
    let mode = current::mode_state(app);
    let route = mode.proxy_route.as_deref().filter(|_| mode.is_proxy());
    let members = stack::members(&state.db, app, &stack, route).map_err(err)?;
    let notice = match app {
        AppType::Codex => codex_stack_notice(state, &stack)?,
        _ => None,
    };
    Ok(StackView {
        active: mode.is_proxy() && stack.enabled,
        members: stack::member_views(&members),
        notice,
        stale_clients: None,
    })
}

pub(super) async fn stack_view_with_clients(
    state: &AppState,
    app: &AppType,
) -> Result<StackView, String> {
    let mut view = stack_views(state, app)?;
    if matches!(app, AppType::Codex)
        && view.active
        && view.notice != Some("routeOwnsCatalog")
        && codex_publishes_stack_models(state, &settled_stack(app)?)?
    {
        view.stale_clients = codex_direct::off_runtime(|| {
            codex_client_catalog::stale_clients(&DeviceStore::for_device())
        })
        .await
        .map_err(err)?;
    }
    Ok(view)
}

/// Codex 接着代理，名单里有要发布的 Stack 模型。
pub(super) fn codex_publishes_stack_models(
    state: &AppState,
    stack: &StackState,
) -> Result<bool, String> {
    let Some((_, route)) = attached_route(state, &AppType::Codex)? else {
        return Ok(false);
    };
    let published = stack::published_members(&state.db, &AppType::Codex, stack, Some(&route.id))
        .map_err(err)?;
    Ok(!published.is_empty())
}

/// Codex 在 Stack 模式下有要发布的 Stack 模型，客户端却看不到或看不全：路由那家自己管理模型
/// 目录文件（Stack 模型不发布）；或者官方做默认、最近一次写目录时没拿到官方列表。
pub(super) fn codex_stack_notice(
    state: &AppState,
    stack: &StackState,
) -> Result<Option<&'static str>, String> {
    let Some((_, route)) = attached_route(state, &AppType::Codex)? else {
        return Ok(None);
    };
    let published = stack::published_members(&state.db, &AppType::Codex, stack, Some(&route.id))
        .map_err(err)?;
    if published.is_empty() {
        return Ok(None);
    }
    if codex_direct::route_owns_catalog(&route) {
        return Ok(Some("routeOwnsCatalog"));
    }
    if !codex_direct::is_official(&route) {
        return Ok(None);
    }
    Ok(match codex_official_models::last_source() {
        Some(codex_official_models::NativeSource::Bundled) => Some("officialModelsBundled"),
        Some(codex_official_models::NativeSource::Unavailable) => Some("officialModelsUnavailable"),
        Some(codex_official_models::NativeSource::Fetched) | None => None,
    })
}

/// A committed write must not become a save failure because the notice read failed.
/// Subsequent Stack reads still propagate the error to the caller.
fn codex_stack_notice_after_write(state: &AppState) -> Option<&'static str> {
    settled_stack(&AppType::Codex)
        .and_then(|stack| codex_stack_notice(state, &stack))
        .unwrap_or_else(|error| {
            log::warn!("读取已保存的 Codex Stack 提示失败: {error}");
            None
        })
}

pub(super) async fn adopt_codex_stack_catalog(
    state: &AppState,
) -> Result<Option<&'static str>, String> {
    let app = AppType::Codex;
    let _guard = lock_settled(state, &app).await.map_err(err)?;
    let Some((mode, mut route)) = attached_route(state, &app)? else {
        return Ok(None);
    };
    if let Some(settings) = codex_direct::settings_without_row_catalog(&route) {
        state
            .db
            .update_provider_settings_config(app.as_str(), &route.id, &settings)
            .map_err(err)?;
        route.settings_config = settings;
    }
    let live_now = LiveNow::of(state, &app, &mode)?;
    write_proxy(state, &app, op::CATALOG, &route, &live_now, mode, None).await?;
    Ok(codex_stack_notice_after_write(state))
}

/// 预测登录可能读钥匙串、刷新要跑子进程和联网：整个放到阻塞线程池里。
pub(super) async fn refresh_codex_official_models(state: &AppState) {
    let state = state.clone();
    let _ = codex_direct::off_runtime(move || {
        let login = match codex_official_login_now(&state, &AppType::Codex) {
            Ok(Some(login)) => login,
            Ok(None) => return,
            Err(error) => {
                log::debug!("检查 Codex 官方模型列表时预测登录失败: {error}");
                return;
            }
        };
        let Some(version) = codex_official_models::needs_refresh(&login) else {
            return;
        };
        if let Err(error) = codex_official_models::refresh(&login, &version) {
            log::warn!("刷新 Codex 官方模型列表失败: {error}");
        }
    })
    .await;
}

/// 现在（代理模式、接着、官方做路由、发布了 Stack 模型时）Codex 会用的登录。
fn codex_official_login_now(
    state: &AppState,
    app: &AppType,
) -> Result<Option<codex_official_models::OfficialLogin>, String> {
    let Some((mode, route)) = attached_route(state, app)? else {
        return Ok(None);
    };
    let members = published_members(state, app, &settled_stack(app)?, &route)?;
    if !codex_direct::needs_official_rows(&route, &members) {
        return Ok(None);
    }
    let live_now = LiveNow::of(state, app, &mode)?;
    let owner = live_now.codex_owner();
    let base_url = codex_direct::configured_proxy_base_url(&state.db);
    let spec = codex_direct::Target::Proxy {
        route: &route,
        base_url: &base_url,
        stack: &members,
    };
    let prepared = codex_direct::Prepared::default();
    codex_direct::predicted_official_login(&state.db, &owner, &spec, &prepared).map_err(err)
}
