//! Pure local Chinese copy and actions for Windows desktop experience notifications.
//! Produces plain display text only: no I/O, no logging, no protocol framing, and no XML.

use super::super::privacy::sensitive;
use super::health::DeliveryHealth;

const MAX_PROJECT_CHARS: usize = 48;

const ACTION_ADOPT_LEAD: &str = "以后这样写";
const ACTION_ADOPT_CHECK: &str = "以后这样检查";
const ACTION_DECLINE: &str = "不用";
const ACTION_RECHECK: &str = "重新检查";

/// Closed notification card kind for FY-11 experience suggestions and M01 fault checks.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum CardKind {
    Lead,
    Check,
    Fault(DeliveryHealth),
}

/// Plain-text local notification content and static Chinese action labels.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Card {
    pub title: String,
    pub body: String,
    pub primary: &'static str,
    pub secondary: Option<&'static str>,
}

/// Renders a local desktop notification card for a short, safe project name.
/// Returns `None` for unsafe/sensitive project names or unverified/non-fault health states.
pub fn render(kind: CardKind, project: &str) -> Option<Card> {
    if !is_safe_project(project) {
        return None;
    }
    match kind {
        CardKind::Lead => Some(Card {
            title: format!("「{project}」写法建议"),
            body: "下次写招商方案时，开头先给出是否建议合作的判断。".to_owned(),
            primary: ACTION_ADOPT_LEAD,
            secondary: Some(ACTION_DECLINE),
        }),
        CardKind::Check => Some(Card {
            title: format!("「{project}」检查建议"),
            body: "下次写招商方案时，交稿前增加一步，单列没有官方依据的优惠。".to_owned(),
            primary: ACTION_ADOPT_CHECK,
            secondary: Some(ACTION_DECLINE),
        }),
        CardKind::Fault(health) => render_fault(health, project),
    }
}

fn render_fault(health: DeliveryHealth, project: &str) -> Option<Card> {
    if !health.is_proven_fault() {
        return None;
    }
    let (title, body) = match health {
        DeliveryHealth::Unauthorized => (
            format!("「{project}」经验带入受限"),
            "当前功能未开启、权限受限或账号不匹配，不影响正常使用 Codex。请先核对开关与权限，再点「重新检查」。",
        ),
        DeliveryHealth::TargetOffline => (
            format!("「{project}」暂未连上 Codex"),
            "当前未检测到该项目的 Codex 连接，原有设置已保留。请先打开 Codex 并进入此项目，再点「重新检查」。",
        ),
        DeliveryHealth::Undelivered => (
            format!("「{project}」经验未能带入"),
            "已采用的经验本次未能送达 Codex，可能尚未重新加载，不影响正常使用。点「重新检查」仅核对当前项目，不会改动设置。",
        ),
        DeliveryHealth::ManualOverride => (
            format!("「{project}」检测到手动修改"),
            "该项目的 Codex 设置已有手动改动，已为你保留，不会自动覆盖。确认设置后可点「重新检查」，不影响正常使用。",
        ),
        DeliveryHealth::Healthy
        | DeliveryHealth::Recovered
        | DeliveryHealth::NoMatch
        | DeliveryHealth::DeliveredUnfollowed
        | DeliveryHealth::InsufficientEvidence => return None,
    };
    Some(Card {
        title,
        body: body.to_owned(),
        primary: ACTION_RECHECK,
        secondary: None,
    })
}

fn is_safe_project(project: &str) -> bool {
    !project.is_empty()
        && project.trim() == project
        && project.chars().count() <= MAX_PROJECT_CHARS
        && project.chars().any(char::is_alphanumeric)
        && project.chars().all(is_safe_project_char)
        && !project.starts_with('.')
        && !project.ends_with('.')
        && !project.contains("..")
        && !project.contains("  ")
        && !sensitive(project)
}

fn is_safe_project_char(c: char) -> bool {
    c.is_alphanumeric() || matches!(c, ' ' | '-' | '_' | '.' | '·' | '(' | ')' | '（' | '）')
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn renders_experience_suggestions_with_project_change_and_actions() {
        let lead = render(CardKind::Lead, "园区招商").expect("lead card");
        assert!(lead.title.contains("园区招商"));
        assert!(lead.body.contains("下次"));
        assert!(lead.body.contains("是否建议合作"));
        assert_eq!(lead.primary, "以后这样写");
        assert_eq!(lead.secondary, Some("不用"));

        let check = render(CardKind::Check, "华东园区（一期）").expect("check card");
        assert!(check.title.contains("华东园区（一期）"));
        assert!(check.body.contains("下次"));
        assert!(check.body.contains("没有官方依据的优惠"));
        assert_eq!(check.primary, "以后这样检查");
        assert_eq!(check.secondary, Some("不用"));
    }

    #[test]
    fn renders_recheck_only_for_proven_faults_without_restore_entry() {
        for non_fault in [
            DeliveryHealth::Healthy,
            DeliveryHealth::Recovered,
            DeliveryHealth::NoMatch,
            DeliveryHealth::DeliveredUnfollowed,
            DeliveryHealth::InsufficientEvidence,
        ] {
            assert!(!non_fault.is_proven_fault());
            assert_eq!(render(CardKind::Fault(non_fault), "园区招商"), None);
        }

        let proven = [
            DeliveryHealth::Unauthorized,
            DeliveryHealth::TargetOffline,
            DeliveryHealth::Undelivered,
            DeliveryHealth::ManualOverride,
        ];
        let mut rendered = Vec::with_capacity(proven.len());
        for health in proven {
            assert!(health.is_proven_fault());
            let card = render(CardKind::Fault(health), "园区招商").expect("fault card");
            assert!(card.title.contains("园区招商"));
            assert_eq!(card.primary, "重新检查");
            assert_eq!(card.secondary, None);
            assert!(card.body.contains("重新检查"));
            assert!(!card.title.contains("恢复") && !card.body.contains("恢复"));
            assert!(!card.title.contains('<') && !card.body.contains('<'));
            rendered.push(card);
        }
        for (idx, card) in rendered.iter().enumerate() {
            for other in &rendered[..idx] {
                assert_ne!(card.title, other.title);
                assert_ne!(card.body, other.body);
            }
        }
    }

    #[test]
    fn rejects_unsafe_overlong_and_sensitive_project_names() {
        let max_valid = "园".repeat(MAX_PROJECT_CHARS);
        assert!(render(CardKind::Lead, &max_valid).is_some());
        assert!(render(CardKind::Lead, "NoticeCard-v2.1").is_some());

        let overlong = "园".repeat(MAX_PROJECT_CHARS + 1);
        let synthetic_sk = ["sk-proj-", "sample0123456789"].concat();
        let synthetic_gh = ["ghp_", "sample0123456789"].concat();
        let synthetic_aws = ["AKIA", "0000000000000000"].concat();
        let synthetic_bearer = ["Bearer ", "sampletoken1234"].concat();
        for bad in [
            "",
            "   ",
            " 园区招商",
            "园区招商 ",
            "园区  招商",
            "园区招商\n第二行",
            "\u{202E}园区招商",
            "<toast>园区</toast>",
            "C:\\Users\\alice\\repo",
            "/Users/alice/repo",
            "https://example.com",
            "../park",
            ".env",
            "---",
            "园区」伪造「",
            "密码：示例",
            synthetic_sk.as_str(),
            synthetic_gh.as_str(),
            synthetic_aws.as_str(),
            synthetic_bearer.as_str(),
            overlong.as_str(),
        ] {
            assert_eq!(render(CardKind::Lead, bad), None, "lead rejected: {bad:?}");
            assert_eq!(
                render(CardKind::Fault(DeliveryHealth::Undelivered), bad),
                None,
                "fault rejected: {bad:?}"
            );
        }
    }
}
