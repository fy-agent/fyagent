//! The wire shape is intentionally separate from the local revision. No IDs,
//! runs, original tasks, input values, local references, or permissions.
use super::*;
use once_cell::sync::Lazy;
use regex::Regex;

const VERSION: &str = "fyagent-method-v1";

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Package {
    format: String,
    content: Shared,
}

#[derive(Serialize, Deserialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
enum Shared {
    Method {
        title: String,
        inputs: Vec<String>,
        steps: Vec<String>,
        checklist: Vec<String>,
        needs_context: bool,
        needs_capabilities: bool,
    },
    Instruction {
        title: String,
        inputs: Vec<String>,
        template: String,
        shortcut_tag: Option<String>,
    },
}

// A conservative veto on free text. The host must still obtain review of the
// exact export. A lexical test cannot prove that prose is safe to publish.
static PRIVATE: Lazy<Regex> = Lazy::new(|| {
    Regex::new(
        r#"(?imx)
    [a-z][a-z0-9+.-]*:// | [a-z]:[\\/] | \\\\ | (?:~|\.\.?|%[a-z_]+%)[\\/]
    | (?:^|[\s:=：《（("'])/[^\s/]+ | /[a-z_.-]+/
    | [^\s@]+@[^\s@]+
    | (?:account|user|session|project)[\x20_-]?(?:id|name|path|identifier|code)?["']?\s*[:=：]
    | (?:账号|账户|用户|会话|项目)\s*(?:名|名称|姓名|编号|id|路径|资料|文件|标识符?|代号|代码)?["']?\s*[:=：]
    | (?:密码|口令|密钥|秘钥|私钥|令牌|验证码|身份证|证件号|银行卡|信用卡|卡号)\s*(?:是|为|[:：=])
    | (?:身份证|证件号|银行卡|信用卡|卡号)\s*[0-9]
    | role["']?\s*[:：]\s*["']?(?:assistant|developer|user|system|tool)
    | ^\s*(?:assistant|user|system|developer|助手|用户)\s*[:：]
    | [0-9a-f]{8}-(?:[0-9a-f]{4}-){3}[0-9a-f]{12}
    | (?:^|[^0-9])1[3-9][0-9]{9}(?:[^0-9]|$)
"#,
    )
    .expect("static method share detector")
});

pub(super) fn check(s: &str) -> Result<()> {
    if sensitive(s) || PRIVATE.is_match(s) {
        Err(Unsafe)
    } else {
        Ok(())
    }
}

impl Shared {
    fn scan(&self) -> Result<()> {
        let (title, inputs) = match self {
            Self::Method {
                title,
                inputs,
                steps,
                checklist,
                ..
            } => {
                for line in steps.iter().chain(checklist) {
                    check(line)?;
                }
                (title, inputs)
            }
            Self::Instruction {
                title,
                inputs,
                template,
                shortcut_tag,
            } => {
                check(template)?;
                if let Some(tag) = shortcut_tag {
                    check(tag)?;
                }
                (title, inputs)
            }
        };
        check(title)?;
        for name in inputs {
            check(name)?;
        }
        Ok(())
    }
}

impl Book {
    /// Export only the explicitly selected revision. Nothing reads a file here.
    pub(crate) fn export(&self, id: Uuid, revision: u32) -> Result<Vec<u8>> {
        let row = self.get(id, revision)?;
        let needs = row.portable_needs();
        let content = match row.content.clone() {
            Content::Method {
                title,
                inputs,
                steps,
                checklist,
                ..
            } => Shared::Method {
                title,
                inputs,
                steps,
                checklist,
                needs_context: needs.context,
                needs_capabilities: needs.capabilities,
            },
            Content::Instruction {
                title,
                inputs,
                template,
                shortcut_tag,
            } => Shared::Instruction {
                title,
                inputs,
                template,
                shortcut_tag,
            },
        };
        content.scan()?;
        let bytes = serde_json::to_vec(&Package {
            format: VERSION.into(),
            content,
        })
        .map_err(|_| Invalid)?;
        if bytes.len() > MAX_PACKAGE_BYTES {
            return Err(TooLong);
        }
        Ok(bytes)
    }

    pub(crate) fn import(&mut self, bytes: &[u8], new_id: Uuid, now_ms: u64) -> Result<()> {
        if bytes.len() > MAX_PACKAGE_BYTES {
            return Err(TooLong);
        }
        let package: Package = serde_json::from_slice(bytes).map_err(|_| Invalid)?;
        if package.format != VERSION {
            return Err(Invalid);
        }
        package.content.scan()?;
        let (content, needs) = match package.content {
            Shared::Method {
                title,
                inputs,
                steps,
                checklist,
                needs_context,
                needs_capabilities,
            } => (
                Content::Method {
                    title,
                    inputs,
                    steps,
                    checklist,
                    context_refs: Vec::new(),
                    capability_lock_refs: Vec::new(),
                },
                Needs {
                    context: needs_context,
                    capabilities: needs_capabilities,
                },
            ),
            Shared::Instruction {
                title,
                inputs,
                template,
                shortcut_tag,
            } => (
                Content::Instruction {
                    title,
                    inputs,
                    template,
                    shortcut_tag,
                },
                Needs::default(),
            ),
        };
        self.append(
            new_id,
            0,
            Revision {
                binding: None,
                content,
                created_at_ms: now_ms,
                restored_from: None,
                needs,
            },
        )
    }
}
