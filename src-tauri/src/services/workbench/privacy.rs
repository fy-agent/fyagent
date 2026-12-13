//! A local veto, never a proof that arbitrary prose is public. Neither the
//! matched value nor the expression that matched it is returned to the UI.
use once_cell::sync::Lazy;
use regex::Regex;

static SECRETS: Lazy<Regex> = Lazy::new(|| {
    Regex::new(r#"(?ix)
    -----BEGIN[\x20\t]+(?:[A-Z0-9]+[\x20\t]+)*PRIVATE[\x20\t]+KEY-----
    |\b(?:authorization|proxy-authorization|x-api-key|cookie|set-cookie)\s*:
    |\b(?:bearer|basic)\s+[A-Za-z0-9_+/=.-]{8,}
    |(?:^|[^a-z0-9])(?:[a-z][a-z0-9._-]*[_-])?(?:api[\x20_-]?key|auth[\x20_-]?token|access[\x20_-]?token|refresh[\x20_-]?token|client[\x20_-]?secret|secret|password|passwd|pwd|token|private[\x20_-]?key|密钥|密码|口令|令牌)["']?\s*[:=：]\s*\S
    |\b(?:sk-(?:proj-|ant-)?|gh[pousr]_|github_pat_|xox[baprs]-)[a-z0-9._-]{12,}
    |\b(?:AKIA|ASIA)[A-Z0-9]{16}\b
    |\beyJ[A-Za-z0-9_-]{6,}\.[a-z0-9_-]+\.[a-z0-9_-]+
    |[a-z][a-z0-9+.-]*://[^\s/@]+:[^\s/@]+@
"#).expect("static private text detector")
});

pub(super) fn sensitive(text: &str) -> bool {
    SECRETS.is_match(text)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn memory513_private_content_stays_local() {
        for value in [
            "OPENAI_API_KEY=fake",
            "{\"client_secret\":\"dummy\"}",
            "密码：示例",
            "Authorization: sample",
            "https://visitor:example@local.invalid/",
            "-----BEGIN RSA PRIVATE KEY-----",
        ] {
            assert!(sensitive(value));
        }
        for value in [
            "请整理这份会议记录",
            "如何修改密码？",
            "请解释 API key 的作用。",
        ] {
            assert!(!sensitive(value))
        }
    }
}
