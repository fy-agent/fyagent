//! Independent, read-only quota observations. The renderer supplies stored IDs, never credentials.
use super::{CredentialStatus, CreditBalance, SubscriptionQuota};
use crate::app_config::AppType;
use crate::database::Database;
use crate::provider::{Provider, UsageResult, UsageScript};
use crate::services::{balance, coding_plan, provider::ProviderCredentials};
use serde::{Deserialize, Serialize};
use std::{str::FromStr, sync::Arc, time::Duration};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum ChannelKind {
    OfficialSubscription,
    CodingPlan,
    Balance,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct Channel {
    kind: ChannelKind,
    app_type: String,
    provider_id: Option<String>,
}

#[derive(Serialize)]
pub(crate) struct Descriptor {
    #[serde(flatten)]
    channel: Channel,
    label: String,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Item {
    name: String,
    remaining: f64,
    unit: Option<String>,
    resets_at: Option<String>,
}

#[derive(Clone, Copy, Debug, Serialize)]
struct Reason {
    code: &'static str,
    message: &'static str,
}

const UNREPORTED: Reason = Reason {
    code: "quota_not_reported",
    message: "该渠道未提供可读取的额度数值",
};
const NETWORK: Reason = Reason {
    code: "network_unavailable",
    message: "暂时无法连接额度服务",
};
const SOURCE: Reason = Reason {
    code: "source_unavailable",
    message: "该额度渠道未配置、已停用或已变更",
};
const UNSUPPORTED: Reason = Reason {
    code: "provider_unsupported",
    message: "该渠道尚不支持此额度查询",
};
const CREDENTIALS: Reason = Reason {
    code: "credentials_unavailable",
    message: "该渠道的凭据缺失、过期或不可读取",
};
const REJECTED: Reason = Reason {
    code: "provider_response_unavailable",
    message: "服务商未返回可读取的额度响应",
};

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Snapshot {
    channel: Channel,
    availability: &'static str,
    queried_at: i64,
    reason: Option<Reason>,
    items: Vec<Item>,
}

// CLI quota is associated with the credential found by this CLI, never with a selected provider.
const OFFICIAL: [(AppType, &str); 4] = [
    (AppType::Claude, "Claude Code"),
    (AppType::Codex, "Codex"),
    (AppType::Gemini, "Gemini CLI"),
    (AppType::GrokBuild, "Grok Build"),
];

fn script(provider: &Provider) -> Option<&UsageScript> {
    provider.meta.as_ref()?.usage_script.as_ref()
}

fn configured_kind(
    provider: &Provider,
    app: &AppType,
    codex_snippet: Option<&str>,
) -> Option<ChannelKind> {
    if let Some(script) = script(provider) {
        if !script.enabled {
            return None;
        }
        return match script.template_type.as_deref() {
            Some("token_plan") => Some(ChannelKind::CodingPlan),
            Some("balance") => Some(ChannelKind::Balance),
            _ => None,
        };
    }
    let base_url = if *app == AppType::Codex {
        ProviderCredentials::codex_usage_endpoint(provider, codex_snippet)?
    } else {
        provider.resolve_usage_credentials(app).0
    };
    if coding_plan::supports_endpoint(&base_url) {
        Some(ChannelKind::CodingPlan)
    } else if balance::supports_endpoint(&base_url) {
        Some(ChannelKind::Balance)
    } else {
        None
    }
}

pub(crate) fn list(db: &Database) -> Result<Vec<Descriptor>, String> {
    let mut channels: Vec<_> = OFFICIAL
        .into_iter()
        .map(|(app_type, label)| Descriptor {
            channel: Channel {
                kind: ChannelKind::OfficialSubscription,
                app_type: app_type.as_str().to_owned(),
                provider_id: None,
            },
            label: label.to_owned(),
        })
        .collect();
    let codex_snippet = db
        .get_config_snippet("codex")
        .map_err(|_| "读取已配置额度渠道失败")?;
    for app in AppType::all() {
        for (_, provider) in db
            .get_all_providers(app.as_str())
            .map_err(|_| "读取已配置额度渠道失败")?
        {
            if let Some(kind) = configured_kind(&provider, &app, codex_snippet.as_deref()) {
                channels.push(Descriptor {
                    channel: Channel {
                        kind,
                        app_type: app.as_str().to_owned(),
                        provider_id: Some(provider.id),
                    },
                    label: provider.name,
                });
            }
        }
    }
    Ok(channels)
}

fn subscription_items(quota: SubscriptionQuota) -> Result<Vec<Item>, Reason> {
    if !quota.success {
        return Err(match quota.credential_status {
            CredentialStatus::Expired
            | CredentialStatus::RefreshPending
            | CredentialStatus::NotFound
            | CredentialStatus::ParseError => CREDENTIALS,
            _ => REJECTED,
        });
    }
    let mut items = Vec::new();
    for tier in quota.tiers {
        let resets_at = tier
            .resets_at
            .filter(|s| chrono::DateTime::parse_from_rfc3339(s).is_ok_and(|t| t.timestamp() > 0));
        if let Some(remaining) = remaining_amount(100.0, Some(tier.utilization)) {
            items.push(Item {
                name: tier.name.clone(),
                remaining,
                unit: Some("%".into()),
                resets_at: resets_at.clone(),
            });
        }
        if let Some(remaining) = tier
            .max_value_usd
            .and_then(|max| remaining_amount(max, tier.used_value_usd))
        {
            items.push(Item {
                name: format!("{}_amount", tier.name),
                remaining,
                unit: Some("USD".into()),
                resets_at,
            });
        }
    }
    if let Some(balance) = quota.credits_balance {
        let (name, remaining) = match balance {
            CreditBalance::Codex(value) => ("codex_credits", value),
            CreditBalance::CommandCode(value) => ("command_code_credits", value),
        };
        items.push(Item {
            name: name.into(),
            remaining,
            unit: Some("credits".into()),
            resets_at: None,
        });
    }
    if let Some(extra) = quota.extra_usage.filter(|e| e.is_enabled) {
        if let Some(remaining) = remaining_amount(100.0, extra.utilization) {
            items.push(Item {
                name: "extra_usage".into(),
                remaining,
                unit: Some("%".into()),
                resets_at: None,
            });
        }
        if let Some(cents) = extra
            .monthly_limit
            .and_then(|limit| remaining_amount(limit, extra.used_credits))
        {
            // The OAuth endpoint reports hundredths of a currency unit, including Enterprise spend caps.
            items.push(Item {
                name: "extra_usage_amount".into(),
                remaining: cents / 100.0,
                unit: extra.currency.filter(|s| !s.trim().is_empty()),
                resets_at: None,
            });
        }
    }
    Ok(items)
}

fn remaining_amount(limit: f64, used: Option<f64>) -> Option<f64> {
    let used = used.filter(|n| n.is_finite() && *n >= 0.0)?;
    (limit.is_finite() && limit >= 0.0).then(|| (limit - used).max(0.0))
}

fn balance_items(result: UsageResult) -> Result<Vec<Item>, Reason> {
    if !result.success {
        return Err(
            if result
                .data
                .as_deref()
                .unwrap_or_default()
                .iter()
                .any(|row| row.is_valid == Some(false))
            {
                CREDENTIALS
            } else {
                REJECTED
            },
        );
    }
    Ok(result
        .data
        .unwrap_or_default()
        .into_iter()
        .filter_map(|row| {
            Some(Item {
                remaining: row.remaining.filter(|n| n.is_finite())?,
                name: row.plan_name.unwrap_or_else(|| "账户余额".to_owned()),
                unit: row.unit,
                resets_at: None,
            })
        })
        .collect())
}

fn resolve(db: &Database, channel: &Channel, app_type: &AppType) -> Result<Provider, Reason> {
    let provider = db
        .get_provider_by_id(
            channel.provider_id.as_deref().ok_or(SOURCE)?,
            app_type.as_str(),
        )
        .map_err(|_| SOURCE)?
        .ok_or(SOURCE)?;
    let codex_snippet = if *app_type == AppType::Codex {
        db.get_config_snippet("codex").map_err(|_| SOURCE)?
    } else {
        None
    };
    match configured_kind(&provider, app_type, codex_snippet.as_deref()) {
        Some(kind) if kind == channel.kind => {}
        None if script(&provider).is_none() => return Err(UNSUPPORTED),
        _ => return Err(SOURCE),
    }
    ProviderCredentials::resolve(db, app_type.as_str(), &provider).map_err(|_| CREDENTIALS)
}

fn apply_zenmux_script_overrides(
    endpoint: &mut String,
    key: &mut String,
    vendor: Option<&str>,
    script: Option<&UsageScript>,
) -> Result<(), Reason> {
    if !vendor.is_some_and(|v| v.eq_ignore_ascii_case("zenmux")) {
        return Ok(());
    }
    let Some(script) = script else {
        return Ok(());
    };
    let custom_url = script
        .base_url
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let management_key = script
        .api_key
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    if let Some(url) = custom_url {
        if coding_plan::quota_endpoint(url)
            .as_ref()
            .and_then(url::Url::host_str)
            != Some("zenmux.ai")
        {
            return Err(UNSUPPORTED);
        }
        *endpoint = url.to_owned();
    }
    if let Some(management_key) = management_key {
        let effective_url = custom_url.unwrap_or(endpoint.as_str());
        if coding_plan::quota_endpoint(effective_url)
            .as_ref()
            .and_then(url::Url::host_str)
            != Some("zenmux.ai")
        {
            return Err(UNSUPPORTED);
        }
        *key = management_key.to_owned();
    }
    Ok(())
}

async fn read(db: Arc<Database>, channel: &Channel) -> Result<Vec<Item>, Reason> {
    let app_type = AppType::from_str(&channel.app_type).map_err(|_| UNSUPPORTED)?;
    if channel.kind == ChannelKind::OfficialSubscription {
        if !OFFICIAL.iter().any(|(app, _)| *app == app_type) {
            return Err(UNSUPPORTED);
        }
        if channel.provider_id.is_some() {
            return Err(SOURCE);
        }
        return subscription_items(
            super::get_subscription_quota(app_type.as_str())
                .await
                .map_err(|_| NETWORK)?,
        );
    }
    let source = channel.clone();
    let source_app = app_type.clone();
    let provider = tokio::task::spawn_blocking(move || resolve(&db, &source, &source_app))
        .await
        .map_err(|_| SOURCE)??;
    let (mut endpoint, mut key) = provider.resolve_usage_credentials(&app_type);
    if channel.kind == ChannelKind::Balance {
        if !balance::supports_endpoint(&endpoint) {
            return Err(UNSUPPORTED);
        }
        if key.trim().is_empty() {
            return Err(CREDENTIALS);
        }
        return balance_items(
            balance::get_balance(&endpoint, &key)
                .await
                .map_err(|_| NETWORK)?,
        );
    }
    let script = script(&provider);
    let vendor = script.and_then(|s| s.coding_plan_provider.as_deref());
    apply_zenmux_script_overrides(&mut endpoint, &mut key, vendor, script)?;
    if !coding_plan::supports_endpoint(&endpoint) {
        return Err(UNSUPPORTED);
    }
    subscription_items(
        coding_plan::get_coding_plan_quota(
            &endpoint,
            &key,
            script.and_then(|s| s.access_key_id.as_deref()),
            script.and_then(|s| s.secret_access_key.as_deref()),
            vendor,
            script.and_then(|s| s.team_organization_id.as_deref()),
            script.and_then(|s| s.team_project_id.as_deref()),
        )
        .await
        .map_err(|_| NETWORK)?,
    )
}

pub(crate) async fn observe(db: Arc<Database>, channel: Channel) -> Snapshot {
    // Each invocation bounds only this channel. No cache or global last-success fallback.
    let result = timed_read(Duration::from_secs(30), read(db, &channel)).await;
    snapshot(channel, result)
}

async fn timed_read(
    timeout: Duration,
    read: impl std::future::Future<Output = Result<Vec<Item>, Reason>>,
) -> Result<Vec<Item>, Reason> {
    tokio::time::timeout(timeout, read)
        .await
        .unwrap_or(Err(Reason {
            code: "quota_timeout",
            message: "额度查询超时",
        }))
}

fn snapshot(channel: Channel, result: Result<Vec<Item>, Reason>) -> Snapshot {
    let (items, reason) = match result {
        Ok(items) if !items.is_empty() => (items, None),
        Ok(_) => (vec![], Some(UNREPORTED)),
        Err(reason) => (vec![], Some(reason)),
    };
    Snapshot {
        channel,
        availability: if reason.is_some() {
            "unavailable"
        } else {
            "available"
        },
        queried_at: chrono::Utc::now().timestamp_millis(),
        reason,
        items,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn channel(kind: ChannelKind) -> Channel {
        Channel {
            kind,
            app_type: "claude".to_owned(),
            provider_id: Some("configured-id".to_owned()),
        }
    }

    #[test]
    fn unreported_remaining_is_distinct_from_exhausted_and_positive_balances() {
        let rows = |data| {
            balance_items(serde_json::from_value(json!({"success":true, "data":data})).unwrap())
        };
        let missing = snapshot(channel(ChannelKind::Balance), rows(json!([{"unit":"USD"}])));
        assert_eq!(missing.availability, "unavailable");
        assert_eq!(missing.reason.unwrap().code, UNREPORTED.code);
        assert!(missing.items.is_empty());
        let live = snapshot(
            channel(ChannelKind::Balance),
            rows(json!([{"remaining":0,"unit":"USD"},{"remaining":3.5,"unit":"CNY"}])),
        );
        assert_eq!(live.availability, "available");
        assert_eq!(live.items.len(), 2);
        assert_eq!(live.items[0].remaining, 0.0);
        assert_eq!(live.items[1].remaining, 3.5);
        assert_eq!(live.items[1].unit.as_deref(), Some("CNY"));
        assert!(live.items.iter().all(|i| i.resets_at.is_none()));
        assert!(live.queried_at > 0);
    }

    #[test]
    fn spend_only_accounts_report_measured_amounts_and_leave_reset_unknown() {
        let claude = crate::services::subscription::parse_claude_quota(&json!({"extra_usage":{
            "is_enabled":true,"monthly_limit":1000,"used_credits":550,"currency":"EUR"}}));
        let amounts = subscription_items(claude).unwrap();
        assert_eq!(amounts.len(), 1);
        assert_eq!(amounts[0].unit.as_deref(), Some("EUR"));
        assert_eq!(amounts[0].remaining, 4.5);
        assert!(amounts[0].resets_at.is_none());

        let mut codex = SubscriptionQuota::not_found("codex");
        codex.success = true;
        codex.credits_balance = super::super::parse_codex_credits_balance(
            &json!({"has_credits":true,"unlimited":false,"balance":"0"}),
        )
        .map(CreditBalance::Codex);
        assert!(serde_json::to_value(&codex)
            .unwrap()
            .get("creditsBalance")
            .is_none());
        let amounts = subscription_items(codex).unwrap();
        assert_eq!(amounts.len(), 1);
        assert_eq!(amounts[0].remaining, 0.0);
        assert_eq!(amounts[0].unit.as_deref(), Some("credits"));
        assert!(amounts[0].resets_at.is_none());

        let mut zen = SubscriptionQuota::not_found("coding_plan");
        zen.success = true;
        zen.tiers.push(super::super::QuotaTier {
            name: "five_hour".into(),
            utilization: 25.0,
            resets_at: None,
            used_value_usd: Some(2.5),
            max_value_usd: Some(10.0),
        });
        let amounts = subscription_items(zen).unwrap();
        assert_eq!(amounts.len(), 2);
        assert_eq!(amounts[0].remaining, 75.0);
        assert_eq!(amounts[1].remaining, 7.5);
        assert_eq!(amounts[1].unit.as_deref(), Some("USD"));
        assert!(amounts[1].resets_at.is_none());
    }

    #[test]
    fn command_code_credits_survive_missing_spend_and_an_empty_pool() {
        for (monthly, summary) in [(12.0, json!({})), (0.0, json!({"totalCost":0}))] {
            let quota = coding_plan::parse_command_code_quota(
                &json!({"credits":{"monthlyCredits":monthly,"purchasedCredits":0,"freeCredits":0}}),
                None,
                &summary,
            );
            assert!(serde_json::to_value(&quota)
                .unwrap()
                .get("creditsBalance")
                .is_none());
            let items = subscription_items(quota).unwrap();
            assert_eq!(items.len(), 1);
            assert_eq!(items[0].name, "command_code_credits");
            assert_eq!(items[0].remaining, monthly);
            assert_eq!(items[0].unit.as_deref(), Some("credits"));
            assert!(items[0].resets_at.is_none());
        }
    }

    #[tokio::test(start_paused = true)]
    async fn a_blocked_channel_does_not_delay_another_observation() {
        let slow = timed_read(Duration::from_millis(30), std::future::pending());
        tokio::pin!(slow);
        tokio::select! {
            biased;
            _ = slow.as_mut() => panic!("pending read should yield"),
            fast = timed_read(Duration::from_secs(1), async { Ok(vec![]) }) => assert!(fast.unwrap().is_empty()),
        }
        assert_eq!(slow.await.unwrap_err().code, "quota_timeout");
    }

    #[test]
    fn codex_snippet_channels_use_the_effective_endpoint_for_discovery_and_lookup() {
        let db = Database::memory().unwrap();
        let mut provider = Provider::with_id(
            "configured-id".into(),
            "Custom Codex".into(),
            json!({"config":"model_provider = 'custom'", "auth":{}}),
            None,
        );
        for (endpoint, kind) in [
            ("https://api.deepseek.com/v1", ChannelKind::Balance),
            ("https://api.z.ai/v1", ChannelKind::CodingPlan),
        ] {
            db.set_config_snippet(
                "codex",
                Some(format!("[model_providers.custom]\nbase_url = '{endpoint}'")),
            )
            .unwrap();
            for enabled in [true, false] {
                provider
                    .meta
                    .get_or_insert_with(Default::default)
                    .common_config_enabled = Some(enabled);
                db.save_provider("codex", &provider).unwrap();
                let found = list(&db).unwrap().into_iter().any(|entry| {
                    entry.channel.provider_id.as_deref() == Some(&provider.id)
                        && entry.channel.kind == kind
                });
                assert_eq!(found, enabled);
                let channel = Channel {
                    kind,
                    app_type: "codex".into(),
                    provider_id: Some(provider.id.clone()),
                };
                let resolved = resolve(&db, &channel, &AppType::Codex);
                if enabled {
                    assert_eq!(
                        resolved
                            .unwrap()
                            .resolve_usage_credentials(&AppType::Codex)
                            .0,
                        endpoint
                    );
                } else {
                    assert_eq!(resolved.unwrap_err().code, UNSUPPORTED.code);
                }
            }
        }
    }

    #[tokio::test]
    async fn unknown_provider_never_falls_back_to_cli_and_descriptor_contains_no_credentials() {
        let db = Arc::new(Database::memory().unwrap());
        let provider = Provider::with_id(
            "test-id".into(),
            "DeepSeek".into(),
            json!({"env":{"ANTHROPIC_BASE_URL":"https://api.deepseek.com/v1","ANTHROPIC_API_KEY":"test-secret"}}),
            None,
        );
        db.save_provider("claude", &provider).unwrap();
        let descriptors = serde_json::to_value(list(&db).unwrap()).unwrap();
        assert!(!descriptors.to_string().contains("test-secret"));
        assert!(descriptors.as_array().unwrap().contains(
            &json!({"kind":"balance","appType":"claude","providerId":"test-id","label":"DeepSeek"})
        ));
        for app in ["opencode", "workbuddy"] {
            let reading = observe(
                db.clone(),
                Channel {
                    kind: ChannelKind::OfficialSubscription,
                    app_type: app.into(),
                    provider_id: None,
                },
            )
            .await;
            assert_eq!(reading.reason.unwrap().code, UNSUPPORTED.code);
        }
        for kind in [ChannelKind::OfficialSubscription, ChannelKind::Balance] {
            let reading = observe(db.clone(), channel(kind)).await;
            assert_eq!(reading.availability, "unavailable");
            assert_eq!(reading.reason.unwrap().code, SOURCE.code);
            assert!(reading.items.is_empty());
        }
    }

    #[test]
    fn parse_error_credential_status_maps_to_credentials_unavailable() {
        let quota = SubscriptionQuota::error(
            "claude",
            CredentialStatus::ParseError,
            "invalid credentials json".to_owned(),
        );
        let err = subscription_items(quota).unwrap_err();
        assert_eq!(err.code, CREDENTIALS.code);
    }

    #[test]
    fn zenmux_script_api_key_falls_back_to_provider_base_url_and_blocks_non_zenmux_hosts() {
        let mut endpoint = "https://zenmux.ai/api/anthropic".to_owned();
        let mut key = "inference-key".to_owned();
        let script = UsageScript {
            enabled: true,
            language: "javascript".to_owned(),
            code: String::new(),
            timeout: None,
            api_key: Some("mgmt-key".to_owned()),
            base_url: None,
            access_token: None,
            user_id: None,
            template_type: Some("token_plan".to_owned()),
            auto_query_interval: None,
            access_key_id: None,
            secret_access_key: None,
            coding_plan_provider: Some("zenmux".to_owned()),
            team_organization_id: None,
            team_project_id: None,
        };
        apply_zenmux_script_overrides(&mut endpoint, &mut key, Some("zenmux"), Some(&script))
            .unwrap();
        assert_eq!(endpoint, "https://zenmux.ai/api/anthropic");
        assert_eq!(key, "mgmt-key");

        let mut evil_endpoint = "https://evil.example/v1".to_owned();
        let mut evil_key = "inference-key".to_owned();
        let err = apply_zenmux_script_overrides(
            &mut evil_endpoint,
            &mut evil_key,
            Some("zenmux"),
            Some(&script),
        )
        .unwrap_err();
        assert_eq!(err.code, UNSUPPORTED.code);
        assert_eq!(evil_key, "inference-key");
    }
}
