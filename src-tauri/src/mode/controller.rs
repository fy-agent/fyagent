//! 双模式控制器：进入、退出、分离、接上代理，以及代理内换路由。
//!
//! 每个可代理的应用只有一个持久化的模式（`live-state.json`，设备本地）。所有操作都是
//! 「DB + 模式状态 → 客户端文件」的投影，可以重复执行，没有一个依赖快照：
//!
//! | 操作 | 客户端文件 | 模式状态 |
//! |---|---|---|
//! | 进入 | 写代理契约（路由供应商的） | proxy，接上，记下契约；路由没有值时用直连指针初始化 |
//! | 退出 | 写回直连指针的供应商 | direct；路由保留 |
//! | 分离（退出 CC Switch） | 同退出 | 模式、路由不变，未接上 |
//! | 接上（启动） | 按保存的路由写代理契约 | 接上 |
//! | 换路由 | 契约没变就不碰；变了先改写客户端 | 路由、契约 |
//!
//! 四个应用的客户端文件都经写入引擎写，只改关键字段（和独有字段），文件和模式状态在
//! 同一个操作里提交，崩溃后按 pending 前滚。进入代理前不回填：直连供应商的行不会因为
//! 进出代理而改变。
//!
//! 调用方持有这个应用的代理切换锁（`ProxyService::lock_switch_for_app`）；写引擎的应用
//! 写锁在更里面拿，两把锁不反向嵌套。

use serde_json::{json, Value};
use tokio::sync::OwnedMutexGuard;

use crate::app_config::AppType;
use crate::error::AppError;
use crate::live::engine::DeviceStore;
use crate::live::project::claude::{
    direct_patch, proxy_projection, ClaudeProjection, ProxyAuth, StackRoleModel,
    PROXY_TOKEN_PLACEHOLDER,
};
use crate::live::project::gemini::GeminiProjection;
use crate::live::project::grok::GrokProjection;
use crate::provider::Provider;
use crate::services::provider::codex_client_catalog;
use crate::services::provider::codex_direct::{self, Owner};
use crate::services::provider::codex_official_models;
use crate::services::provider::{claude_direct, gemini_direct, grok_direct};
use crate::store::AppState;

use super::contract;
use super::current::{self, Purpose};
use super::operation;
use super::stack::{self, StackModel, StackView};
use super::state::{op, Contract, Mode, ModeState, PendingTarget, StackState};

mod lifecycle;
mod projection;
mod stack_ops;

use lifecycle::{exit_locked, stop_server_if_unused, try_enter_with_route};
use projection::{write_direct, write_proxy, LiveNow};
use stack_ops::{add_default, published_members, refresh_codex_official_models};

/// 支持代理模式的应用。
pub const PROXY_APPS: [AppType; 4] = [
    AppType::Claude,
    AppType::Codex,
    AppType::Gemini,
    AppType::GrokBuild,
];

fn err(error: impl std::fmt::Display) -> String {
    error.to_string()
}

fn provider(state: &AppState, app: &AppType, id: &str) -> Result<Option<Provider>, String> {
    state
        .db
        .get_provider_by_id(id, app.as_str())
        .map_err(err)?
        .map(|provider| {
            crate::services::provider::ProviderCredentials::resolve(
                &state.db,
                app.as_str(),
                &provider,
            )
            .map_err(err)
        })
        .transpose()
}

fn direct_provider(state: &AppState, app: &AppType) -> Result<Option<Provider>, String> {
    current::direct_provider(&state.db, app)
        .map_err(err)?
        .map(|provider| {
            crate::services::provider::ProviderCredentials::resolve(
                &state.db,
                app.as_str(),
                &provider,
            )
            .map_err(err)
        })
        .transpose()
}

fn route_provider(
    state: &AppState,
    app: &AppType,
    mode: &ModeState,
) -> Result<Option<Provider>, String> {
    match mode.proxy_route.as_deref() {
        Some(id) => provider(state, app, id),
        None => Ok(None),
    }
}

/// 代理模式且已接上时的路由供应商和读到的模式状态；否则 `None`。
fn attached_route(
    state: &AppState,
    app: &AppType,
) -> Result<Option<(ModeState, Provider)>, String> {
    let mode = current::mode_state(app);
    if !mode.is_proxy() || !mode.attached {
        return Ok(None);
    }
    Ok(route_provider(state, app, &mode)?.map(|route| (mode, route)))
}

/// 这个应用已落定的 Stack 名单。
fn settled_stack(app: &AppType) -> Result<StackState, String> {
    super::state::stack(&DeviceStore::for_device(), app.as_str()).map_err(err)
}

/// 日志里的模式名。
fn mode_label(proxy: bool, stack: bool) -> &'static str {
    match (proxy, stack) {
        (false, _) => "直连",
        (true, false) => "路由",
        (true, true) => "聚合",
    }
}

/// 日志里写没写客户端文件。
fn rewrite_label(rewritten: bool) -> &'static str {
    if rewritten {
        "已重写"
    } else {
        "没变，未重写"
    }
}

/// 只落定状态，不碰客户端文件（未接上时换路由、故障转移记下新路由等）。
fn commit_state(state: &AppState, app: &AppType, target: &PendingTarget) -> Result<(), String> {
    operation::commit_target(&state.db, &DeviceStore::for_device(), app.as_str(), target)
        .map_err(err)
}

fn require_proxy_app(app: &AppType) -> Result<(), String> {
    if app.supports_local_proxy() {
        Ok(())
    } else {
        Err(format!("{} 不支持本地路由", app.as_str()))
    }
}

/// 拿这个应用的代理切换锁，再补完它上一次没做完的写入。之后读到的模式、路由和直连
/// 指针都是落定过的。写入函数在写锁里发现还有没补完的操作会补完后拒绝这次写入（见
/// `operation::recover_before_write`），入口先补完，用户就不用重试一次。
///
/// 补不完（比如本机设置文件写不进去、改不了指针）就拒绝这次操作：这时读到的还是补完前的
/// 指针和模式，照着做下去（比如只存了一行、以为它不是当前供应商），等那次操作补完就和刚
/// 做的对不上了。
pub(crate) async fn lock_settled(
    state: &AppState,
    app: &AppType,
) -> Result<OwnedMutexGuard<()>, AppError> {
    let guard = state.proxy_service.lock_switch_for_app(app.as_str()).await;
    operation::settle(&state.db, app.as_str()).map_err(|error| {
        AppError::localized(
            "mode.unsettled",
            format!(
                "{} 上一次写配置文件的操作没做完，现在也补不完：{error}。本次什么都没做，请排查后重试",
                app.as_str()
            ),
            format!(
                "The previous write to {}'s config files is unfinished and cannot be completed now: {error}. Nothing was done; fix the cause and retry",
                app.as_str()
            ),
        )
    })?;
    Ok(guard)
}

/// 同步代码里用的 [`lock_settled`]。不支持代理的应用没有模式可以被并发改掉，不拿锁。
pub(crate) fn lock_settled_blocking(
    state: &AppState,
    app: &AppType,
) -> Result<Option<OwnedMutexGuard<()>>, AppError> {
    if !app.supports_local_proxy() {
        return Ok(None);
    }
    futures::executor::block_on(lock_settled(state, app)).map(Some)
}

/// 进入代理模式。`stack_mode` 为真是 Stack 模式（界面上和路由模式二选一，见
/// [`StackState::enabled`]）：默认那家（代理路由）随之加入名单，名单里其余各家的模型发布给
/// 客户端。已经在代理模式时按选的模式重写。
pub async fn enter(state: &AppState, app: &AppType, stack_mode: bool) -> Result<(), String> {
    enter_with_route(state, app, stack_mode, None).await
}

/// 同 [`enter`]，`route` 是确认框里选的路由目标（Stack 模式下是默认那家）；`None` 沿用上次
/// 的路由，没有就用直连那家。已经在代理模式时（路由 ↔ Stack）在同一把切换锁里按新模式和
/// 新目标重写，不经过直连。
pub async fn enter_with_route(
    state: &AppState,
    app: &AppType,
    stack_mode: bool,
    route: Option<&str>,
) -> Result<(), String> {
    let result = try_enter_with_route(state, app, stack_mode, route).await;
    if let Err(error) = &result {
        log::error!(
            "[MODE] {} 进入{}模式失败（路由目标 {}）: {}",
            app.as_str(),
            mode_label(true, stack_mode),
            route.unwrap_or("沿用上次"),
            crate::error_for_log(error)
        );
    }
    result
}

/// 退出代理模式：客户端写回直连指针的供应商，路由保留。
pub async fn exit(state: &AppState, app: &AppType) -> Result<(), String> {
    require_proxy_app(app)?;
    {
        let _guard = lock_settled(state, app).await.map_err(|e| e.to_string())?;
        exit_locked(state, app, false)?;
    }
    if let Err(error) = state.db.clear_provider_health_for_app(app.as_str()).await {
        log::warn!("清除 {} 健康状态失败: {error}", app.as_str());
    }
    stop_server_if_unused(state).await;
    Ok(())
}

/// 设置里在路由和 Stack 之间换：处于另一种模式（`stack` 为真是 Stack 模式）的 Claude Code、
/// Codex 退回直连，名单留着。返回退回直连的应用。
pub async fn exit_apps_in_mode(state: &AppState, stack: bool) -> Result<Vec<String>, String> {
    let mut exited = Vec::new();
    for app in PROXY_APPS.into_iter().filter(stack::supports_stack) {
        {
            let _guard = lock_settled(state, &app).await.map_err(|e| e.to_string())?;
            if !current::is_proxy(&app) || settled_stack(&app)?.enabled != stack {
                continue;
            }
            exit_locked(state, &app, false)?;
        }
        if let Err(error) = state.db.clear_provider_health_for_app(app.as_str()).await {
            log::warn!("清除 {} 健康状态失败: {error}", app.as_str());
        }
        exited.push(app.as_str().to_string());
    }
    // 没有应用退出时服务不是这次用的：可能是用户手动开的，或者 Claude Desktop 的模型映射
    // 在用，别停。
    if !exited.is_empty() {
        stop_server_if_unused(state).await;
    }
    Ok(exited)
}

/// Claude Desktop 的当前供应商是模型映射卡、代理服务却没在跑时把它拉起来：启动、切到映射卡、
/// 应用项目之后各调一次。拉不起来只记日志，Desktop 页的状态横幅会提示服务没在运行。
pub async fn ensure_desktop_mapping_service(state: &AppState) {
    if !crate::claude_desktop_config::current_provider_uses_proxy(&state.db)
        || state.proxy_service.is_running().await
    {
        return;
    }
    if let Err(error) = state.proxy_service.start().await {
        log::error!("Claude Desktop 正在用模型映射，启动代理服务失败: {error}");
    }
}

/// Claude Desktop 换卡（切换、应用项目）之后对齐代理服务：从映射卡换走时，别人也不用就停掉；
/// 换上映射卡时拉起来。`was_mapping` 是换卡前的 `current_provider_uses_proxy`：只在映射卡
/// 被换走时才去停，别的换卡不碰服务，免得停掉用户在设置页手动开的服务。
pub async fn sync_desktop_mapping_service(state: &AppState, was_mapping: bool) {
    if was_mapping && !crate::claude_desktop_config::current_provider_uses_proxy(&state.db) {
        stop_server_if_unused(state).await;
    }
    ensure_desktop_mapping_service(state).await;
}

/// 「关闭本地路由」：全部退回直连，再停掉代理服务。
pub async fn exit_all(state: &AppState) -> Result<(), String> {
    let mut errors = Vec::new();
    for app in PROXY_APPS {
        let result = match lock_settled(state, &app).await {
            Ok(_guard) => exit_locked(state, &app, false),
            Err(error) => Err(error.to_string()),
        };
        if let Err(error) = result {
            errors.push(format!("{}: {error}", app.as_str()));
        }
    }
    if state.proxy_service.is_running().await {
        if let Err(error) = state.proxy_service.stop().await {
            log::warn!("停止代理服务失败: {error}");
        }
    }
    if let Err(error) = state.db.clear_all_provider_health().await {
        log::warn!("重置健康状态失败: {error}");
    }
    if errors.is_empty() {
        Ok(())
    } else {
        Err(errors.join("；"))
    }
}

/// 退出 CC Switch 时：把接上代理的客户端都指回直连（模式不变，下次启动再接上），再停掉
/// 代理服务。
pub async fn detach_all(state: &AppState) {
    for app in PROXY_APPS {
        let result = match lock_settled(state, &app).await {
            Ok(_guard) => exit_locked(state, &app, true),
            Err(error) => Err(error.to_string()),
        };
        if let Err(error) = result {
            log::error!("退出时把 {} 指回直连失败: {error}", app.as_str());
        }
    }
    if state.proxy_service.is_running().await {
        if let Err(error) = state.proxy_service.stop().await {
            log::warn!("退出时停止代理服务失败: {error}");
        }
    }
}

/// 代理模式下手动换路由。调用方持有切换锁。直连指针不变。
pub async fn switch_route_locked(
    state: &AppState,
    app: &AppType,
    target: &Provider,
) -> Result<(), String> {
    let mode = current::mode_state(app);
    if !mode.is_proxy() {
        return Err(format!("{} 不在代理模式", app.as_str()));
    }
    let new_state = ModeState {
        proxy_route: Some(target.id.clone()),
        ..mode.clone()
    };
    // Stack 模式下默认那家也在名单里：设为默认的这家（比如托盘里点的）还没添加就一起加上。
    let current = settled_stack(app)?;
    let mut next = current.clone();
    if next.enabled {
        add_default(app, &mut next, target);
    }
    let next_stack = (next != current).then_some(next);
    let rewritten = if !mode.attached {
        commit_state(
            state,
            app,
            &PendingTarget {
                state: Some(new_state),
                stack: next_stack,
                ..PendingTarget::default()
            },
        )?;
        false
    } else {
        let live_now = LiveNow::of(state, app, &mode)?;
        write_proxy(
            state,
            app,
            op::ROUTE,
            target,
            &live_now,
            new_state,
            next_stack,
        )
        .await?
    };
    // 编辑路由那家之后也走这里重算契约：路由没换、文件也没动的不记。
    if rewritten || !mode.routes_to(&target.id) {
        log::info!(
            "[MODE] {} {}：{}模式路由 {} → {}，客户端配置{}",
            app.as_str(),
            op::ROUTE,
            mode_label(true, current.enabled),
            mode.proxy_route.as_deref().unwrap_or("（无）"),
            target.id,
            rewrite_label(rewritten)
        );
    }
    state.proxy_service.set_active_target(app, target).await;
    Ok(())
}

/// 代理模式下手动换路由（拿切换锁）。不支持代理的官方供应商拒绝切入。
pub async fn switch_route(
    state: &AppState,
    app: &AppType,
    provider_id: &str,
) -> Result<(), String> {
    switch_route_checked(state, app, provider_id, false).await
}

/// 开启故障转移时切到队列 P1（拿切换锁）。Stack 模式不做故障转移，拒绝：否则会换掉默认
/// 那家。要在锁内、补完上次没做完的操作之后再看模式，锁外读到的可能是旧的。
pub async fn switch_route_for_failover(
    state: &AppState,
    app: &AppType,
    provider_id: &str,
) -> Result<(), String> {
    switch_route_checked(state, app, provider_id, true).await
}

async fn switch_route_checked(
    state: &AppState,
    app: &AppType,
    provider_id: &str,
    reject_stacked: bool,
) -> Result<(), String> {
    require_proxy_app(app)?;
    let target =
        provider(state, app, provider_id)?.ok_or_else(|| format!("供应商不存在: {provider_id}"))?;
    reject_unsupported_official(app, &target)?;
    let _guard = lock_settled(state, app).await.map_err(|e| e.to_string())?;
    if reject_stacked && current::is_proxy(app) && settled_stack(app)?.enabled {
        return Err(
            "聚合模式不做故障转移，请先换回路由模式 (The Aggregation mode has no failover; switch back to the routing mode first)"
                .to_string(),
        );
    }
    switch_route_locked(state, app, &target).await
}

/// 指定代理路由（聚合模式下是默认那家），不管现在是什么模式。直连模式下只记下指针，下次进入
/// 路由 / 聚合模式时用它，客户端文件和模式都不动；已经在代理模式时就是换路由，当场生效。
pub async fn set_route(state: &AppState, app: &AppType, provider_id: &str) -> Result<(), String> {
    let _guard = lock_settled(state, app).await.map_err(|e| e.to_string())?;
    set_route_locked(state, app, provider_id).await
}

pub(crate) async fn set_route_locked(
    state: &AppState,
    app: &AppType,
    provider_id: &str,
) -> Result<(), String> {
    require_proxy_app(app)?;
    let target =
        provider(state, app, provider_id)?.ok_or_else(|| format!("供应商不存在: {provider_id}"))?;
    reject_unsupported_official(app, &target)?;
    let mode = current::mode_state(app);
    if mode.is_proxy() {
        return switch_route_locked(state, app, &target).await;
    }
    if mode.proxy_route.as_deref() == Some(provider_id) {
        return Ok(());
    }
    let previous = mode.proxy_route.clone();
    commit_state(
        state,
        app,
        &PendingTarget {
            state: Some(ModeState {
                proxy_route: Some(target.id),
                ..mode
            }),
            ..PendingTarget::default()
        },
    )?;
    log::info!(
        "[MODE] {} 直连模式下记下路由 {} → {}，下次进入路由 / 聚合模式时用",
        app.as_str(),
        previous.as_deref().unwrap_or("（无）"),
        provider_id
    );
    Ok(())
}

/// 代理模式下不能切到不支持代理的官方供应商（Codex 官方账号走客户端自己的登录，除外）。
pub fn reject_unsupported_official(app: &AppType, provider: &Provider) -> Result<(), String> {
    if provider.category.as_deref() == Some("official")
        && !crate::services::provider::official_provider_supports_proxy_takeover(app, provider)
    {
        return Err(
            "代理模式下不能切换到官方供应商 (Cannot switch to an official provider in proxy mode)"
                .to_string(),
        );
    }
    Ok(())
}

/// 增删 Stack 模型失败。
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StackWriteError {
    /// 已部分写入：客户端文件可能一半新一半旧，下次操作这个应用或重启 CC Switch 时按
    /// pending 补完，最终是新名单。为假时什么都没改。
    pub partial: bool,
    pub message: String,
}

impl StackWriteError {
    pub(crate) fn unchanged(message: impl Into<String>) -> Self {
        Self {
            partial: false,
            message: message.into(),
        }
    }
}

/// 增删一家 Stack 供应商。`enabled` 是目标值，不是「切换一下」：以为失败又点一次时，先补完
/// 上一次的操作再应用同一个目标值，结果是空操作，不会反过来撤销。
///
/// 代理模式且已接上时，新名单参与契约计算，和客户端文件在同一个操作里提交（契约没变就
/// 只落定名单）；否则只落定名单，下次进入代理模式时生效。移除时 key 留在登记簿里。
///
/// 成功时返回客户端看不到或看不全 Stack 模型的提示（见 [`StackView::notice`]）。失败分两种
/// （见 [`StackWriteError::partial`]）：操作还没开始发布就失败，什么都没改；已经开始发布，
/// pending 留着等前滚。
pub async fn set_stack_member(
    state: &AppState,
    app: &AppType,
    provider_id: &str,
    enabled: bool,
) -> Result<Option<&'static str>, StackWriteError> {
    stack_ops::set_stack_member(state, app, provider_id, enabled).await
}

/// 调用方必须持有应用切换锁并已补完 pending；删除供应商时沿用外层锁，不能重入。
pub(crate) async fn set_stack_member_locked(
    state: &AppState,
    app: &AppType,
    provider_id: &str,
    enabled: bool,
) -> Result<(), String> {
    stack_ops::set_stack_member_locked(state, app, provider_id, enabled).await
}

/// Stack 模式的状态、名单里的每一家和它发布的模型 id（给前端）。
pub fn stack_views(state: &AppState, app: &AppType) -> Result<StackView, String> {
    stack_ops::stack_views(state, app)
}

/// [`stack_views`] 再加上 Codex 客户端是不是还在用旧的模型列表（要读进程表，放到阻塞线程池
/// 里）。路由那家自己管理目录时，Stack 模型本来就不发布，重启也看不到，已经有 `notice` 说明，
/// 不再查。
pub async fn stack_view_with_clients(state: &AppState, app: &AppType) -> Result<StackView, String> {
    stack_ops::stack_view_with_clients(state, app).await
}

/// Codex Stack 模式下聚合的模型被路由那家自己的模型目录挡住（`routeOwnsCatalog`，用户在提示
/// 上点了才调）：去掉它行里指向别的文件的 `model_catalog_json`，按当前路由重写，改用 CC Switch
/// 生成的目录。返回之后还剩的提示。
///
/// 先改行再写客户端：写失败时下一次重写按新的行投影，指针照样清掉。
pub async fn adopt_codex_stack_catalog(state: &AppState) -> Result<Option<&'static str>, String> {
    stack_ops::adopt_codex_stack_catalog(state).await
}

/// 路由供应商的行或代理地址变了：按新契约重写客户端（契约没变就什么都不做）。调用方
/// 持有切换锁。
pub async fn resync_route_locked(state: &AppState, app: &AppType) -> Result<(), String> {
    let Some((_, route)) = attached_route(state, app)? else {
        return Ok(());
    };
    switch_route_locked(state, app, &route).await
}

/// 代理模式下存好了 `provider` 的行：它是代理路由时按新行重写代理契约；在 Stack 名单里时，
/// 它发布的模型、窗口在契约里，按当前路由重算。契约没变就不碰客户端文件，其余情况什么
/// 都不做。调用方持有切换锁。
pub async fn resync_saved_row_locked(
    state: &AppState,
    app: &AppType,
    provider: &Provider,
) -> Result<(), String> {
    let mode = current::mode_state(app);
    if !mode.is_proxy() {
        return Ok(());
    }
    if mode.routes_to(&provider.id) {
        return switch_route_locked(state, app, provider).await;
    }
    let in_stack = stack::is_member(app, &provider.id).unwrap_or_else(|error| {
        log::warn!("读取 {} 的 Stack 模型失败: {error}", app.as_str());
        false
    });
    if in_stack {
        return resync_route_locked(state, app).await;
    }
    Ok(())
}

pub async fn resync_route(state: &AppState, app: &AppType) -> Result<(), String> {
    let _guard = lock_settled(state, app).await.map_err(|e| e.to_string())?;
    resync_route_locked(state, app).await
}

/// 后台检查（CC Switch 启动时和之后每 15 分钟）：Codex 官方做路由、发布了 Stack 模型时，
/// 目标登录的官方模型缓存没有或过期了就刷新（一定联网）；客户端落后于缓存（列表刚变，
/// 或者之前重写失败了）就重写客户端文件。
pub async fn check_codex_official_models(state: &AppState) {
    refresh_codex_official_models(state).await;
    resync_codex_if_behind(state).await;
}

/// 缓存里的官方列表比客户端文件新：按当前路由重写（契约没变就什么都不做）。失败时标记
/// 放回去，下一个检查点再试。
pub async fn resync_codex_if_behind(state: &AppState) {
    if !codex_official_models::take_client_behind() {
        return;
    }
    if let Err(error) = resync_route(state, &AppType::Codex).await {
        codex_official_models::mark_client_behind();
        log::warn!("Codex 官方模型列表更新后重写客户端文件失败，下次检查再试: {error}");
    }
}

/// 代理换了地址之后，按新地址重写每个接上代理的应用。一个应用失败（比如配置文件解析
/// 不了）不影响其余应用：旧地址已经没人监听，跳过的应用会一直连不上。失败的汇总报错。
pub async fn resync_routes(state: &AppState) -> Result<(), String> {
    let mut failures = Vec::new();
    for app in PROXY_APPS {
        if let Err(error) = resync_route(state, &app).await {
            log::warn!("按新的代理地址重写 {} 失败: {error}", app.as_str());
            failures.push(format!("{}: {error}", app.as_str()));
        }
    }
    if failures.is_empty() {
        Ok(())
    } else {
        Err(failures.join("; "))
    }
}

/// 故障转移成功后记下新路由：只换代理的上游，不写客户端文件（契约兼容性本轮不检查）。
/// 返回路由是否真的变了。
///
/// Stack 模式不做故障转移：这时到达的是进入 Stack 模式之前发出的请求的结果，已经过期，丢掉。
/// 记下它会换掉默认那家，却不把它加进名单、也不重写发布给客户端的模型。
pub async fn record_failover_route(
    state: &AppState,
    app: &AppType,
    provider_id: &str,
) -> Result<bool, String> {
    let _guard = lock_settled(state, app).await.map_err(|e| e.to_string())?;
    let mode = current::mode_state(app);
    if !mode.is_proxy() || mode.proxy_route.as_deref() == Some(provider_id) {
        return Ok(false);
    }
    if settled_stack(app)?.enabled {
        log::info!(
            "[Failover] {} 在 Stack 模式，忽略进入之前的请求转移到 {provider_id} 的结果",
            app.as_str()
        );
        return Ok(false);
    }
    let Some(target) = provider(state, app, provider_id)? else {
        return Err(format!("供应商不存在: {provider_id}"));
    };
    commit_state(
        state,
        app,
        &PendingTarget {
            state: Some(ModeState {
                proxy_route: Some(provider_id.to_string()),
                ..mode
            }),
            ..PendingTarget::default()
        },
    )?;
    state.proxy_service.set_active_target(app, &target).await;
    Ok(true)
}

/// 启动时：先按旧版遗留的接管状态定下每个应用的模式（首次运行新版、降级后再升级），
/// 再把代理模式的应用接上。要在补完上次未完成的写入之后、自动提取通用配置片段之后。
///
/// | `proxy_config.enabled` | 备份行或占位符 | 处理 |
/// |---|---|---|
/// | 1 | 无 | 代理模式，接上 |
/// | 1 | 有 | 不回放备份，直接写代理契约；备份行转存到本机文件后删除 |
/// | 0 | 有 | 写回直连投影 |
/// | 0 | 无 | 直连 |
///
/// 有遗留物时以 `enabled` 为准（旧版是最后一个写入者）；没有时以 `live-state.json`
/// 为准，它还没有值就按 `enabled` 定。
pub async fn startup(state: &AppState) {
    for app in PROXY_APPS {
        let result = match lock_settled(state, &app).await {
            Ok(_guard) => startup_app(state, &app).await,
            Err(error) => Err(error.to_string()),
        };
        if let Err(error) = result {
            log::error!("启动时恢复 {} 的模式失败: {error}", app.as_str());
        }
    }
    // 接上失败退回直连的应用可能已经把代理拉起来了。
    stop_server_if_unused(state).await;
    ensure_desktop_mapping_service(state).await;
    // 记一次新启动的 Codex 会读到的目录：兜住启动时补完的操作和 CC Switch 没开时的外部修改。
    codex_client_catalog::observe(&DeviceStore::for_device());
}

pub(crate) async fn startup_app(state: &AppState, app: &AppType) -> Result<(), String> {
    lifecycle::startup_app(state, app).await
}

/// 给前端：直连指针（代理模式下退出代理时写回的那家）。
pub fn direct_provider_id(state: &AppState, app: &AppType) -> Result<Option<String>, AppError> {
    current::provider_for(&state.db, app, Purpose::Direct)
}

/// 应用页的模式行：现在生效的是哪种模式、路由到谁（直连模式下是上次路由的那家）、直连那家。
#[derive(Debug, Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AppModeView {
    /// `direct` / `route` / `stack`
    pub mode: &'static str,
    /// 客户端文件指着代理（CC Switch 运行时为真；退出时分离）
    pub attached: bool,
    pub route_provider_id: Option<String>,
    pub direct_provider_id: Option<String>,
}

pub fn app_mode_view(state: &AppState, app: &AppType) -> Result<AppModeView, String> {
    require_proxy_app(app)?;
    let mode = current::mode_state(app);
    let name = if !mode.is_proxy() {
        "direct"
    } else if stack::supports_stack(app) && settled_stack(app)?.enabled {
        "stack"
    } else {
        "route"
    };
    Ok(AppModeView {
        mode: name,
        attached: mode.attached,
        route_provider_id: mode.proxy_route,
        direct_provider_id: direct_provider_id(state, app).map_err(err)?,
    })
}

/// 启动时没能接上代理、退回直连的应用。界面打开时取走一次，在应用页提示并给「重试」。
#[derive(Debug, Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StartupAttachFailure {
    pub app_type: String,
    pub stack: bool,
    pub error: String,
}

fn startup_attach_failures() -> &'static std::sync::Mutex<Vec<StartupAttachFailure>> {
    static FAILURES: std::sync::OnceLock<std::sync::Mutex<Vec<StartupAttachFailure>>> =
        std::sync::OnceLock::new();
    FAILURES.get_or_init(|| std::sync::Mutex::new(Vec::new()))
}

/// 看一眼启动时记下的接上失败（不清空）：托盘的问题区自己留一份，界面照样取走。
pub fn startup_attach_failures_snapshot() -> Vec<StartupAttachFailure> {
    startup_attach_failures()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .clone()
}

/// 取走启动时记下的接上失败（取一次就清空）。
pub fn take_startup_attach_failures() -> Vec<StartupAttachFailure> {
    std::mem::take(
        &mut *startup_attach_failures()
            .lock()
            .unwrap_or_else(|e| e.into_inner()),
    )
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod mode_tests;
