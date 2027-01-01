use super::*;

use super::catalog::{
    codex_model_catalog_from_settings, load_codex_model_catalog_template,
    load_codex_model_template_static, load_codex_native_responses_template,
};
use super::catalog_entries::{
    codex_catalog_model_entry, codex_catalog_model_specs, codex_official_vendor_catalog_models,
    codex_vendor_catalog_model_entry, extract_codex_top_level_u64, CodexCatalogModelSpec,
};
#[cfg(not(test))]
use once_cell::sync::OnceCell;

/// Codex 自带的 OpenAI 官方模型列表（`codex debug models --bundled`），给第三方的 GPT
/// 行按模型名找官方条目用。只缓存成功读到的列表：Codex 升级后要重启 CC Switch 才换新。
#[cfg(not(test))]
static CODEX_OPENAI_OFFICIAL_MODELS_CACHE: OnceCell<Vec<Value>> = OnceCell::new();

#[cfg(test)]
thread_local! {
    /// 测试里的官方列表（`None` 时只有编译期内置的 gpt-5.5），不跑本机的 `codex`。
    static CODEX_OPENAI_OFFICIAL_MODELS_OVERRIDE: std::cell::RefCell<Option<Vec<Value>>> =
        const { std::cell::RefCell::new(None) };
}

/// 编译期内置的 gpt-5.5：本机没有可用的 `codex` 时唯一的官方条目。
fn codex_static_official_models() -> Vec<Value> {
    load_codex_model_template_static()
        .and_then(|template| normalize_codex_native_rows(vec![template]))
        .unwrap_or_default()
}

/// 和账号无关的 OpenAI 官方模型列表。不用 `models_cache.json`：它是哪个账号、哪个版本
/// 写的证明不了（见 `codex_official_models`）。
#[cfg(not(test))]
pub(super) fn codex_openai_official_models() -> Vec<Value> {
    CODEX_OPENAI_OFFICIAL_MODELS_CACHE
        .get_or_try_init(|| {
            load_codex_bundled_models()
                .and_then(normalize_codex_native_rows)
                .ok_or(())
        })
        .cloned()
        .unwrap_or_else(|_| codex_static_official_models())
}

#[cfg(test)]
pub(super) fn codex_openai_official_models() -> Vec<Value> {
    CODEX_OPENAI_OFFICIAL_MODELS_OVERRIDE
        .with(|rows| rows.borrow().clone())
        .unwrap_or_else(codex_static_official_models)
}

/// 按 Codex 自己查模型信息的规则找官方条目（codex-rs `models-manager/src/manager.rs` 的
/// `construct_model_info_from_candidates`）：先按最长前缀，没有再去掉一层命名空间
/// （`openai/gpt-5.5`）重试；区分大小写。结果就是没有 CC Switch 的目录时 Codex 会用的那条。
pub(super) fn find_codex_official_model<'a>(
    model: &str,
    candidates: &'a [Value],
) -> Option<&'a Value> {
    fn longest_prefix<'a>(model: &str, candidates: &'a [Value]) -> Option<&'a Value> {
        candidates
            .iter()
            .filter_map(|candidate| {
                let slug = candidate.get("slug").and_then(Value::as_str)?;
                (!slug.is_empty() && model.starts_with(slug)).then_some((slug.len(), candidate))
            })
            .max_by_key(|(len, _)| *len)
            .map(|(_, candidate)| candidate)
    }

    longest_prefix(model, candidates).or_else(|| {
        let (namespace, suffix) = model.split_once('/')?;
        let simple_namespace = !namespace.is_empty()
            && namespace
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-');
        if suffix.contains('/') || !simple_namespace {
            return None;
        }
        longest_prefix(suffix, candidates)
    })
}

/// 第三方供应商上命中官方的 GPT 行：官方条目整条照搬（提示词、工具、档位、窗口都以官方
/// 为准，不接受行里的覆盖值；窗口不同时在 `config.toml` 里设 `model_context_window`），
/// 只改掉属于官方账号或官方后端的字段。
fn codex_official_model_entry(
    official: &Value,
    model: &str,
    priority: usize,
    profile: CodexCatalogToolProfile,
) -> Value {
    let mut entry = official.clone();
    let Some(obj) = entry.as_object_mut() else {
        return json!({});
    };
    // 前缀、命名空间命中的别名（`gpt-5.5-high`）不冒用官方的显示名。
    if obj.get("slug").and_then(Value::as_str) != Some(model) {
        obj.insert("display_name".to_string(), json!(model));
    }
    obj.insert("slug".to_string(), json!(model));
    obj.insert("priority".to_string(), json!(1000 + priority));
    // 官方隐藏的条目用户明确写了，也要出现在选择器里。
    obj.insert("visibility".to_string(), json!("list"));
    // 速度档、升级提示归官方账号。
    obj.insert("service_tiers".to_string(), json!([]));
    obj.insert("additional_speed_tiers".to_string(), json!([]));
    obj.insert("availability_nux".to_string(), Value::Null);
    obj.insert("upgrade".to_string(), Value::Null);
    // 第三方不支持 Responses Lite 协议。
    obj.insert("use_responses_lite".to_string(), Value::Bool(false));
    if profile == CodexCatalogToolProfile::ProxyChat {
        // 同 `codex_catalog_model_entry`：严格的 Chat 网关拒收 `original` 精度的图片。
        obj.insert("supports_image_detail_original".to_string(), json!(false));
    }
    entry
}

/// 目录里的一行是不是按 `official` 原样镜像出来的：反向解析会保留的几项（显示名、窗口、
/// 模态、并行工具调用）都和重新镜像的结果相同，只还原模型名才不丢东西。
pub(super) fn is_codex_official_mirror(entry: &Value, model: &str, official: &Value) -> bool {
    let expected =
        codex_official_model_entry(official, model, 0, CodexCatalogToolProfile::NativeResponses);
    [
        "display_name",
        "context_window",
        "input_modalities",
        "supports_parallel_tool_calls",
    ]
    .iter()
    .all(|key| entry.get(*key) == expected.get(*key))
}

/// The catalog for one provider's models: its official vendor catalog when the
/// gateway ships one, otherwise the profile's template.
pub(super) fn codex_catalog_from_specs_for_row(
    specs: &[CodexCatalogModelSpec],
    config_text: &str,
    profile: CodexCatalogToolProfile,
) -> Result<Value, AppError> {
    // Vendors that publish an OFFICIAL Codex models.json for their native
    // `/responses` gateway get it mirrored verbatim instead of the neutral
    // template: its freeform apply_patch, vendor harness base_instructions and
    // reasoning levels are load-bearing (the harness tells the model to use
    // apply_patch, so catalog and harness must stay consistent).
    if let Some(vendor_models) = codex_official_vendor_catalog_models(config_text, profile) {
        let entries: Vec<Value> = specs
            .iter()
            .enumerate()
            .map(|(index, spec)| codex_vendor_catalog_model_entry(&vendor_models, spec, index))
            .collect();
        return Ok(json!({ "models": entries }));
    }

    let default_context_window =
        extract_codex_top_level_u64(config_text, "model_context_window").unwrap_or(128_000);

    // Native providers use the bundled clean template (no freeform apply_patch,
    // no cache dependency); proxy-chat providers keep cloning Codex's gpt-5.5
    // entry so the proxy can rewrite custom<->function tools as before.
    let template = match profile {
        CodexCatalogToolProfile::NativeResponses | CodexCatalogToolProfile::Anthropic => {
            load_codex_native_responses_template()
        }
        CodexCatalogToolProfile::ProxyChat => load_codex_model_catalog_template()?,
    };
    // 命中 OpenAI 官方条目的行照搬官方（写了目录之后 Codex 只认文件里的条目，通用模板
    // 会顶掉 GPT 自己的提示词），其余行照旧按模板生成。Responses→Anthropic 的转换会丢掉
    // 官方条目里的 custom 工具，这条路不照搬。
    let official = match profile {
        CodexCatalogToolProfile::Anthropic => Vec::new(),
        CodexCatalogToolProfile::NativeResponses | CodexCatalogToolProfile::ProxyChat => {
            codex_openai_official_models()
        }
    };
    let entries: Vec<Value> = specs
        .iter()
        .enumerate()
        .map(
            |(index, spec)| match find_codex_official_model(&spec.model, &official) {
                Some(found) => codex_official_model_entry(found, &spec.model, index, profile),
                None => codex_catalog_model_entry(
                    &template,
                    spec,
                    index,
                    profile,
                    default_context_window,
                ),
            },
        )
        .collect();
    Ok(json!({ "models": entries }))
}

/// 一个供应商的模型目录：没有配置模型时为 `None`，不生成、也不指向目录文件。
/// `web_search` 由 [`codex_disables_web_search`] 另算（切走时要按上一家算，不必生成目录）。
pub(crate) struct CodexCatalogPlan {
    pub catalog: Option<Value>,
}

/// 要不要关掉 web_search：Responses→Anthropic 的转换会丢掉这个内置工具，一律关；原生
/// Responses 网关按拒收名单判定（MiMo、LongCat、MiniMax 等按域名或模型品牌，Qwen3-Coder
/// 按模型）；其余保持 Codex 的默认。只在有模型目录时才看名单。
pub(crate) fn codex_disables_web_search(
    settings: &Value,
    config_text: &str,
    profile: CodexCatalogToolProfile,
) -> bool {
    match profile {
        CodexCatalogToolProfile::Anthropic => true,
        CodexCatalogToolProfile::NativeResponses => {
            !codex_catalog_model_specs(settings).is_empty()
                && codex_native_gateway_rejects_web_search(config_text)
        }
        CodexCatalogToolProfile::ProxyChat => false,
    }
}

/// 在内存里算出模型目录，不写盘。`config_text` 是归一化后的配置（选路、路由表地址、
/// 模型名、窗口），见 `CodexProjection::catalog_input_text`。
pub(crate) fn plan_codex_model_catalog(
    settings: &Value,
    config_text: &str,
    profile: CodexCatalogToolProfile,
) -> Result<CodexCatalogPlan, AppError> {
    Ok(CodexCatalogPlan {
        catalog: codex_model_catalog_from_settings(settings, config_text, profile)?,
    })
}

/// 一家第三方供应商发布的模型：行里的模型目录；没有配置目录时只有行的 `model`。
fn codex_published_specs(settings: &Value, config_text: &str) -> Vec<CodexCatalogModelSpec> {
    let specs = codex_catalog_model_specs(settings);
    if !specs.is_empty() {
        return specs;
    }
    codex_top_level_model(config_text)
        .map(|model| {
            vec![CodexCatalogModelSpec {
                model,
                ..CodexCatalogModelSpec::default()
            }]
        })
        .unwrap_or_default()
}

/// Stack 模型用：一家第三方供应商发布的模型名（按目录顺序）。`config_text` 是行里的
/// `config`（只读顶层 `model`）。
pub(crate) fn codex_published_models(settings: &Value, config_text: &str) -> Vec<String> {
    codex_published_specs(settings, config_text)
        .into_iter()
        .map(|spec| spec.model)
        .collect()
}

/// 合并目录里的一家第三方供应商。
pub(crate) struct CodexCatalogRow<'a> {
    pub settings: &'a Value,
    /// 这一家归一化后的配置（`CodexProjection::catalog_input_text`）：地址、模型名、窗口。
    pub config_text: &'a str,
    /// 这一家自己的工具 profile：各家的请求走各自的转换，目录要和转换对得上。
    pub profile: CodexCatalogToolProfile,
}

/// 合并目录里的一家 Stack 供应商。
pub(crate) struct CodexStackCatalogMember<'a> {
    pub key: &'a str,
    pub provider_name: &'a str,
    pub row: CodexCatalogRow<'a>,
}

/// 合并目录里路由那家的行。
pub(crate) enum CodexStackRoute<'a> {
    /// 第三方路由：按它的行生成。
    ThirdParty(CodexCatalogRow<'a>),
    /// 官方路由：官方模型列表的原生行（已补齐、已校验），原样保留；`config_text` 是
    /// 官方卡归一化后的配置，只取窗口键。
    Official {
        native: Vec<Value>,
        config_text: &'a str,
    },
}

/// 合并目录里 Stack 行统一的 `comp_hash`。Codex 在一个会话记下的值变了时会压缩一次；
/// 模板带来的值会随来源漂移（DeepSeek 官方目录是 "3000"，从 Codex 缓存克隆的 gpt-5.5
/// 跟着缓存变），固定值才稳定。路由那家的行不改：它的值要和名单为空时的目录一致，否则
/// 加进第一家、移除最后一家都会让路由上的会话恢复时被压缩一次。
const CODEX_STACK_COMP_HASH: &str = "fyagent";

/// Stack 名单非空时的模型目录：路由那家的行在前，各 Stack 供应商的行按名单顺序在后，
/// `priority` 统一重新编号。
///
/// 窗口类全局键（`model_context_window`、`model_auto_compact_token_limit`）这时不写进
/// `config.toml`（Codex 会拿它覆盖所有行），改由各家写进自己的行，见 [`sink_row_windows`]。
pub(crate) fn plan_codex_stack_catalog(
    route: CodexStackRoute<'_>,
    stack: &[CodexStackCatalogMember<'_>],
) -> Result<Value, AppError> {
    let mut entries = match route {
        CodexStackRoute::ThirdParty(row) => codex_stack_third_party_rows(&row)?,
        CodexStackRoute::Official {
            mut native,
            config_text,
        } => {
            // 按官方的 priority 排好再重新编号，模型选择器里的顺序和默认模型都不变。
            native.sort_by_key(|entry| {
                entry
                    .get("priority")
                    .and_then(Value::as_i64)
                    .unwrap_or(i64::MAX)
            });
            let windows = RowWindows::of(config_text);
            for entry in &mut native {
                sink_row_windows(entry, &windows, false);
            }
            native
        }
    };
    for member in stack {
        for mut entry in codex_stack_third_party_rows(&member.row)? {
            let Some(obj) = entry.as_object_mut() else {
                continue;
            };
            obj.insert("comp_hash".to_string(), json!(CODEX_STACK_COMP_HASH));
            let Some(model) = obj.get("slug").and_then(Value::as_str).map(str::to_string) else {
                continue;
            };
            let display = obj
                .get("display_name")
                .and_then(Value::as_str)
                .map(str::to_string)
                .unwrap_or_else(|| model.clone());
            obj.insert(
                "slug".to_string(),
                json!(crate::mode::stack::encode(
                    &crate::app_config::AppType::Codex,
                    member.key,
                    &model,
                    false,
                )),
            );
            obj.insert(
                "display_name".to_string(),
                json!(crate::mode::stack::display_name(
                    &display,
                    member.provider_name
                )),
            );
            let window = obj
                .get("context_window")
                .and_then(Value::as_u64)
                .unwrap_or(0);
            obj.insert(
                "description".to_string(),
                json!(crate::mode::stack::model_description(&model, window)),
            );
            // 第三方不支持 Responses Lite 协议。
            if obj.get("use_responses_lite") == Some(&Value::Bool(true)) {
                obj.insert("use_responses_lite".to_string(), Value::Bool(false));
            }
            entries.push(entry);
        }
    }
    for (index, entry) in entries.iter_mut().enumerate() {
        if let Some(obj) = entry.as_object_mut() {
            obj.insert("priority".to_string(), json!(index + 1));
        }
    }
    Ok(json!({ "models": entries }))
}

/// 一家第三方供应商在合并目录里的行（`comp_hash` 保持模板的值）。
fn codex_stack_third_party_rows(row: &CodexCatalogRow<'_>) -> Result<Vec<Value>, AppError> {
    let specs = codex_published_specs(row.settings, row.config_text);
    if specs.is_empty() {
        return Ok(Vec::new());
    }
    let catalog = codex_catalog_from_specs_for_row(&specs, row.config_text, row.profile)?;
    let mut entries = match catalog {
        Value::Object(mut obj) => match obj.remove("models") {
            Some(Value::Array(entries)) => entries,
            _ => Vec::new(),
        },
        _ => Vec::new(),
    };
    let windows = RowWindows::of(row.config_text);
    for entry in &mut entries {
        sink_row_windows(entry, &windows, true);
    }
    Ok(entries)
}

/// 一家行里配置的窗口类全局键（见 [`sink_row_windows`]）。
struct RowWindows {
    window: Option<u64>,
    limit: Option<u64>,
}

impl RowWindows {
    fn of(config_text: &str) -> Self {
        Self {
            window: extract_codex_top_level_u64(config_text, "model_context_window"),
            limit: extract_codex_top_level_u64(config_text, "model_auto_compact_token_limit"),
        }
    }
}

/// 把一家行里的窗口类全局键写进它自己的行：`model_context_window` 写成行的窗口，
/// `model_auto_compact_token_limit` 写成行的压缩点。第三方行没有压缩点时写窗口的 90%
/// （Codex 自己的默认也是 90%，写出来是为了不受别的来源影响）；官方原生行只写行里
/// 明确配置的值，其余保持原样。
fn sink_row_windows(entry: &mut Value, windows: &RowWindows, third_party: bool) {
    let Some(obj) = entry.as_object_mut() else {
        return;
    };
    if let Some(window) = windows.window {
        obj.insert("context_window".to_string(), json!(window));
        obj.insert("max_context_window".to_string(), json!(window));
    }
    let limit = windows.limit.or_else(|| {
        third_party
            .then(|| obj.get("context_window").and_then(Value::as_u64))
            .flatten()
            .filter(|window| *window > 0)
            .map(|window| window * 9 / 10)
    });
    if let Some(limit) = limit {
        obj.insert("auto_compact_token_limit".to_string(), json!(limit));
    }
}
