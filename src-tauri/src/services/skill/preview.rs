//! Read-only discovery previews. Only curated IDs select native editorial metadata.
use super::curated::get_curated_skill_scenes;
use super::marketplace::skillhub_homepage_url;
use super::preview_fetch::{MAX_PREVIEW_BYTES, PREVIEW_TIMEOUT};
use super::preview_repository::{validate_directory, GithubRepo};
use super::preview_skillhub;
use crate::app_config::SkillTargetId;
use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::sync::LazyLock;

mod safety;
pub(super) use safety::ObservedFiles;
use safety::Safety;

const SUMMARY_NOTICE: &str = "未能拉取完整 SKILL.md，仅展示摘要";
const UNAVAILABLE: &str = "未能读取完整 SKILL.md，且此条目没有可展示的摘要。";

#[derive(Deserialize)]
#[serde(
    tag = "sourceType",
    rename_all = "snake_case",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum PreviewSkillRequest {
    Curated {
        id: String,
    },
    Skillhub {
        slug: String,
        compatible_apps: Option<Vec<SkillTargetId>>,
        name: Option<String>,
        summary: Option<String>,
        author: Option<String>,
        version: Option<String>,
    },
    SkillsSh {
        repo_url: String,
        compatible_apps: Option<Vec<SkillTargetId>>,
        directory: String,
        branch: Option<String>,
        name: Option<String>,
        summary: Option<String>,
    },
    Github {
        repo_url: String,
        directory: Option<String>,
        branch: Option<String>,
        name: Option<String>,
        summary: Option<String>,
    },
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SkillPreview {
    pub(crate) safety: Safety,
    name: String,
    summary: String,
    source_type: &'static str,
    source_repo: Option<String>,
    source_url: String,
    author: Option<String>,
    version: Option<String>,
    trust_level: &'static str,
    compatible_apps: Vec<SkillTargetId>,
    preview_markdown: String,
    files: Vec<String>,
    content_status: &'static str,
    notice: Option<&'static str>,
}

enum Document {
    Github {
        repo: GithubRepo,
        directory: String,
        skills_sh: bool,
    },
    Skillhub {
        slug: String,
        version: Option<String>,
    },
}

impl Document {
    async fn read(&self, preview: &mut SkillPreview) -> Result<(Vec<u8>, ObservedFiles), String> {
        match self {
            Self::Github {
                repo,
                directory,
                skills_sh,
            } => repo.document(directory, *skills_sh).await,
            Self::Skillhub { slug, version } => {
                let document = preview_skillhub::document(slug, version.as_deref()).await?;
                if let Some(author) = display_label(document.author.as_deref()) {
                    preview.author = Some(author);
                }
                preview.source_repo = document.source_repo;
                Ok((document.bytes, document.files))
            }
        }
    }
}

pub(super) fn is_hidden_control(c: char) -> bool {
    // Cc also includes layout characters. Only a Markdown line break is retained below.
    static FORMAT: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^\p{Cf}$").unwrap());
    c.is_control() || (!c.is_ascii() && FORMAT.is_match(c.encode_utf8(&mut [0; 4])))
}

fn clean_text(value: &str) -> String {
    value
        .replace("\r\n", "\n")
        .replace('\r', "\n")
        .chars()
        .filter_map(|c| match c {
            '\n' => Some('\n'),
            '\t' => Some(' '),
            _ if is_hidden_control(c) => None,
            _ => Some(c),
        })
        .collect()
}

fn display_label(value: Option<&str>) -> Option<String> {
    let value = value?;
    if value.len() > MAX_PREVIEW_BYTES {
        return None;
    }
    let label: String = clean_text(value)
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .take(4096)
        .collect();
    (!label.is_empty()).then_some(label)
}

/// Search APIs report lists of target IDs. Ignore missing, malformed and unrecognized claims.
pub(super) fn compatible_apps(value: &Value) -> Vec<SkillTargetId> {
    let Some(list) = value.as_array() else {
        return Vec::new();
    };
    SkillTargetId::all()
        .filter(|app| list.iter().any(|v| v.as_str() == Some(app.as_str())))
        .collect()
}

fn listing_targets(ids: Option<Vec<SkillTargetId>>) -> Result<Vec<SkillTargetId>, String> {
    let ids = ids.unwrap_or_default();
    if ids.len() > SkillTargetId::all().count() {
        return Err("适用 Agent 列表过长".into());
    }
    Ok(SkillTargetId::all()
        .filter(|app| ids.contains(app))
        .collect())
}

fn github_target(
    repo: &GithubRepo,
    directory: &str,
    skills_sh: bool,
    name: Option<String>,
    summary: Option<String>,
) -> Result<SkillPreview, String> {
    validate_directory(directory)?;
    if skills_sh && !super::marketplace::is_valid_skillhub_slug(directory) {
        return Err("无效的 skills.sh Skill ID".into());
    }
    let slug = format!("{}/{}", repo.owner, repo.name);
    let source_type = if skills_sh { "skills_sh" } else { "github" };
    let source_url = if skills_sh {
        format!("https://skills.sh/{slug}/{directory}")
    } else {
        format!("https://github.com/{slug}")
    };
    let name = display_label(name.as_deref()).unwrap_or_else(|| {
        directory
            .rsplit('/')
            .next()
            .filter(|s| !s.is_empty())
            .unwrap_or(&repo.name)
            .into()
    });
    Ok(SkillPreview {
        name,
        summary: display_label(summary.as_deref()).unwrap_or_default(),
        source_type,
        safety: Safety::source(source_type, &[&slug, &repo.branch, directory]),
        source_repo: Some(slug),
        source_url,
        author: Some(repo.owner.clone()),
        version: Some(repo.branch.clone()),
        trust_level: "community",
        compatible_apps: path_targets(directory),
        preview_markdown: String::new(),
        files: vec![],
        content_status: "summary",
        notice: None,
    })
}

fn path_targets(directory: &str) -> Vec<SkillTargetId> {
    // Repository hints use standard vendor layouts, independent of this machine's overrides.
    let directory = format!("/{directory}/");
    SkillTargetId::all()
        .filter(|app| match app {
            SkillTargetId::Claude => directory.contains("/.claude/skills/"),
            SkillTargetId::Codex => directory.contains("/.codex/skills/"),
            SkillTargetId::Gemini => directory.contains("/.gemini/skills/"),
            SkillTargetId::GrokBuild => directory.contains("/.grok/skills/"),
            SkillTargetId::OpenCode => {
                directory.contains("/.config/opencode/skills/")
                    || directory.contains("/.opencode/skills/")
            }
            SkillTargetId::Hermes => {
                directory.contains("/.hermes/skills/")
                    || directory.contains("/AppData/Local/hermes/skills/")
            }
            SkillTargetId::QoderWork => directory.contains("/.qoderworkcn/skills/"),
            SkillTargetId::TraeWork => directory.contains("/.trae-cn/skills/"),
            SkillTargetId::WorkBuddy => directory.contains("/.workbuddy/skills/"),
        })
        .collect()
}

fn github_request(
    repo_url: String,
    branch: Option<String>,
    directory: String,
    skills_sh: bool,
    name: Option<String>,
    summary: Option<String>,
) -> Result<(SkillPreview, Document), String> {
    let repo = GithubRepo::parse(&repo_url, branch.as_deref())
        .map_err(|_| "仅支持有效的 HTTPS GitHub 仓库地址与分支")?;
    let preview = github_target(&repo, &directory, skills_sh, name, summary)?;
    Ok((
        preview,
        Document::Github {
            repo,
            directory,
            skills_sh,
        },
    ))
}

impl PreviewSkillRequest {
    fn prepare(self) -> Result<(SkillPreview, Document), String> {
        match self {
            Self::Curated { id } => {
                let scene = get_curated_skill_scenes()
                    .into_iter()
                    .find(|s| s.id == id)
                    .ok_or("未找到此精选条目")?;
                let repo = GithubRepo::parse(
                    &format!("https://github.com/{}", scene.source_repo),
                    Some(&scene.install_spec.repo_branch),
                )?;
                Ok((
                    SkillPreview {
                        name: scene.name,
                        summary: scene.summary,
                        source_type: "curated",
                        safety: Safety::source(
                            "curated",
                            &[
                                &scene.id,
                                &scene.source_repo,
                                &repo.branch,
                                &scene.install_spec.directory,
                            ],
                        ),
                        source_repo: Some(scene.source_repo),
                        source_url: scene.source_url,
                        author: Some(scene.author),
                        version: Some(repo.branch.clone()),
                        trust_level: "curated",
                        compatible_apps: scene
                            .compatible_apps
                            .iter()
                            .filter_map(|s| s.parse().ok())
                            .collect(),
                        preview_markdown: scene.preview_markdown,
                        files: vec![],
                        content_status: "summary",
                        notice: None,
                    },
                    Document::Github {
                        repo,
                        directory: scene.install_spec.directory,
                        skills_sh: false,
                    },
                ))
            }
            Self::Skillhub {
                slug,
                compatible_apps,
                name,
                summary,
                author,
                version,
            } => {
                let url = skillhub_homepage_url(&slug).ok_or("无效的 SkillHub 条目标识")?;
                preview_skillhub::validate_version(version.as_deref())?;
                Ok((
                    SkillPreview {
                        name: display_label(name.as_deref()).unwrap_or_else(|| slug.clone()),
                        summary: display_label(summary.as_deref()).unwrap_or_default(),
                        source_type: "skillhub",
                        safety: Safety::source(
                            "skillhub",
                            &[&slug, version.as_deref().unwrap_or_default()],
                        ),
                        source_repo: None,
                        source_url: url,
                        author: display_label(author.as_deref()),
                        version: version.clone(),
                        trust_level: "community",
                        compatible_apps: listing_targets(compatible_apps)?,
                        preview_markdown: String::new(),
                        files: vec![],
                        content_status: "summary",
                        notice: None,
                    },
                    Document::Skillhub { slug, version },
                ))
            }
            Self::SkillsSh {
                repo_url,
                compatible_apps,
                directory,
                branch,
                name,
                summary,
            } => {
                let (mut preview, document) =
                    github_request(repo_url, branch, directory, true, name, summary)?;
                preview.compatible_apps = listing_targets(compatible_apps)?;
                Ok((preview, document))
            }
            Self::Github {
                repo_url,
                directory,
                branch,
                name,
                summary,
            } => github_request(
                repo_url,
                branch,
                directory.unwrap_or_default(),
                false,
                name,
                summary,
            ),
        }
    }
}

// An unclosed, oversized or invalid header stays visible as ordinary Markdown.
fn split_frontmatter(markdown: &str) -> Option<(Value, &str)> {
    let rest = markdown.strip_prefix("---\n")?;
    let mut offset = 0;
    for line in rest.split_inclusive('\n') {
        if offset > 16 * 1024 {
            break;
        }
        if line.trim_end() == "---" {
            let yaml = &rest[..offset];
            // Keep potentially alias-expanding headers as text, bounding allocations before parsing.
            if yaml.contains('&') && yaml.contains('*') {
                return None;
            }
            let meta = serde_yaml::from_str::<Value>(yaml).ok()?;
            return Some((meta, &rest[offset + line.len()..]));
        }
        offset += line.len();
    }
    None
}

fn target_label(label: &str) -> Option<SkillTargetId> {
    match label.trim().to_ascii_lowercase().as_str() {
        "claude code" => Some(SkillTargetId::Claude),
        "codex cli" | "openai codex" => Some(SkillTargetId::Codex),
        "gemini cli" => Some(SkillTargetId::Gemini),
        id => id.parse().ok(),
    }
}

fn declared_targets(header: &Value) -> Vec<SkillTargetId> {
    let mut targets = Vec::new();
    for fields in [header, &header["metadata"]] {
        for key in [
            "compatibleApps",
            "compatible_apps",
            "compatible-apps",
            "agents",
            "compatibility",
        ] {
            match &fields[key] {
                Value::Array(ids) => targets.extend(
                    ids.iter()
                        .filter_map(Value::as_str)
                        .filter_map(target_label),
                ),
                Value::String(list) => {
                    // Only interpret a string when every token is a known label.
                    // Free-form requirements and exclusions are not compatibility declarations.
                    if let Some(ids) = list
                        .split([',', '，', '、', ';', '/'])
                        .map(target_label)
                        .collect::<Option<Vec<_>>>()
                    {
                        targets.extend(ids);
                    }
                }
                _ => {}
            }
        }
    }
    SkillTargetId::all()
        .filter(|app| targets.contains(app))
        .collect()
}

impl SkillPreview {
    fn apply_frontmatter(&mut self, header: &Value) {
        self.safety.header(header);
        let metadata = &header["metadata"];
        // Published targets override path hints. Editorial labels remain the catalog's decision.
        if self.source_type != "curated" {
            if let Some(name) = display_label(header["name"].as_str()) {
                self.name = name;
            }
            if let Some(author) = display_label(
                header["author"]
                    .as_str()
                    .or_else(|| metadata["author"].as_str()),
            ) {
                self.author = Some(author);
            }
            if let Some(summary) = display_label(header["description"].as_str()) {
                self.summary = summary;
            }
        }
        let apps = declared_targets(header);
        if !apps.is_empty() {
            self.compatible_apps = apps;
        }
        if self.version.is_none() {
            self.version = display_label(
                header["version"]
                    .as_str()
                    .or_else(|| metadata["version"].as_str()),
            );
        }
    }

    fn finish(
        mut self,
        document: Result<(Vec<u8>, ObservedFiles), String>,
    ) -> Result<Self, String> {
        if let Ok((bytes, files)) = document {
            if let Ok(raw) = std::str::from_utf8(&bytes) {
                let markdown = clean_text(raw);
                if !markdown.trim().is_empty() {
                    self.safety.document(&bytes, &markdown, &files);
                    let body = if let Some((header, body)) = split_frontmatter(&markdown) {
                        self.apply_frontmatter(&header);
                        if body.trim().is_empty() {
                            markdown.as_str()
                        } else {
                            body
                        }
                    } else {
                        &markdown
                    };
                    self.preview_markdown = body.into();
                    self.files = files.names;
                    self.content_status = "full";
                    return Ok(self);
                }
            }
        }
        if self.preview_markdown.is_empty() {
            self.preview_markdown.clone_from(&self.summary);
        }
        if self.preview_markdown.is_empty() {
            return Err(UNAVAILABLE.into());
        }
        self.notice = Some(SUMMARY_NOTICE);
        Ok(self)
    }
}

pub async fn preview_discoverable_skill(
    request: PreviewSkillRequest,
) -> Result<SkillPreview, String> {
    let (mut preview, document) = request.prepare()?;
    let result = tokio::time::timeout(PREVIEW_TIMEOUT, document.read(&mut preview))
        .await
        .unwrap_or_else(|_| Err("预览请求超时".into()));
    preview.finish(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn request(json: Value) -> PreviewSkillRequest {
        serde_json::from_value(json).unwrap()
    }

    #[test]
    fn safety_partial_docs_never_prove_absence_and_raw_bytes_are_bound() {
        use sha2::{Digest, Sha256};
        let inspect = |directory: &str, bytes: &[u8]| {
            let (preview, _) = request(json!({
                "sourceType":"github", "repoUrl":"https://github.com/org/repo",
                "directory": directory, "summary":"示例"
            }))
            .prepare()
            .unwrap();
            let result = preview
                .finish(Ok((bytes.to_vec(), ObservedFiles::default())))
                .unwrap();
            serde_json::to_value(result).unwrap()["safety"].clone()
        };
        let doc = b"---\r\ndata-access: [reports, notes]\r\n---\r\n# Task";
        let partial = inspect("one", doc);
        assert_eq!(partial["coverage"], "document");
        assert_eq!(
            partial["documentDigest"],
            format!("{:x}", Sha256::digest(doc))
        );
        assert_eq!(partial["declaredData"], "reports、notes");
        assert_eq!(partial["scripts"], "unknown");
        assert_eq!(partial["nestedSkills"], "unknown");
        assert!(partial["contentDigest"].is_null());
        assert_ne!(partial["sourceDigest"], inspect("two", doc)["sourceDigest"]);
        assert_eq!(
            partial["sourceDigest"],
            inspect("one", b"different")["sourceDigest"]
        );
        assert_eq!(
            inspect("one", b"Use [helper](../other/SKILL.md)")["nestedSkills"],
            "detected"
        );
        assert_eq!(inspect("one", &[255])["coverage"], "summary");
    }

    #[tokio::test]
    async fn safety_pinned_tree_uses_subtree_before_the_display_limit() {
        let (preview, document) = request(json!({"sourceType":"skills_sh","repoUrl":"https://github.com/org/repo","directory":"tool"})).prepare().unwrap();
        let Document::Github { repo, .. } = document else {
            unreachable!()
        };
        let result = repo.inspect_fixture_tree().await;
        let preview = preview.finish(result).unwrap();
        let summary = serde_json::to_value(preview).unwrap();
        assert_eq!(summary["safety"]["coverage"], "tree");
        assert_eq!(summary["safety"]["scripts"], "detected");
        assert_eq!(summary["safety"]["nestedSkills"], "detected");
    }

    // Run explicitly when checking upstream API contracts. The normal suite is offline.
    #[tokio::test]
    #[ignore = "live public registries; set FYAGENT_PREVIEW_EXPECT_SUMMARY=1 to verify a restricted network"]
    async fn live_readonly_skill_preview_sources() {
        let summary_only = std::env::var("FYAGENT_PREVIEW_EXPECT_SUMMARY").as_deref() == Ok("1");
        let requests = [
            json!({"sourceType":"curated","id":"internal-comms"}),
            json!({"sourceType":"skillhub","slug":"frontend-design","version":"1.1.0","summary":"前端设计"}),
            json!({"sourceType":"skills_sh","repoUrl":"https://github.com/vercel-labs/skills","directory":"find-skills","summary":"查找技能"}),
            json!({"sourceType":"github","repoUrl":"https://github.com/anthropics/skills","directory":"skills/xlsx","summary":"处理工作簿"}),
        ];
        for input in requests {
            let preview = preview_discoverable_skill(request(input)).await.unwrap();
            if summary_only {
                assert_eq!(preview.content_status, "summary", "{}", preview.source_url);
                assert_eq!(preview.notice, Some(SUMMARY_NOTICE));
                assert!(preview.files.is_empty());
            } else {
                assert_eq!(preview.content_status, "full", "{}", preview.source_url);
                assert!(preview.files.iter().any(|file| file == "SKILL.md"));
            }
            assert!(!preview.preview_markdown.is_empty());
        }
    }

    #[test]
    fn only_native_ids_can_select_editorial_provenance() {
        for json in [
            json!({"sourceType":"curated","id":"xlsx","repoUrl":"https://github.com/org/repo"}),
            json!({"sourceType":"github","repoUrl":"https://github.com/org/repo","trustLevel":"curated"}),
            json!({"sourceType":"unknown","id":"xlsx"}),
        ] {
            assert!(serde_json::from_value::<PreviewSkillRequest>(json).is_err());
        }
        assert!(request(json!({"sourceType":"curated","id":"unknown"}))
            .prepare()
            .is_err());
        for url in [
            "file:///tmp/skill",
            "http://github.com/org/repo",
            "https://localhost/a/b",
            "https://[::1]/a/b",
        ] {
            assert!(
                request(json!({"sourceType":"github","repoUrl":url,"summary":"text"}))
                    .prepare()
                    .is_err()
            );
        }
        assert!(request(
            json!({"sourceType":"skillhub","slug":"tool","version":"a?b","summary":"text"})
        )
        .prepare()
        .is_err());
    }

    #[test]
    fn offline_curated_preview_uses_editorial_text_and_has_no_observed_files() {
        let scene = get_curated_skill_scenes().remove(0);
        let (preview, _) = request(json!({"sourceType":"curated","id":scene.id}))
            .prepare()
            .unwrap();
        let result = preview.finish(Err("offline".into())).unwrap();
        assert_eq!(result.notice, Some(SUMMARY_NOTICE));
        assert_eq!(result.content_status, "summary");
        assert_eq!(result.preview_markdown, scene.preview_markdown);
        assert_eq!(result.source_url, scene.source_url);
        assert!(result.files.is_empty());
    }

    #[test]
    fn incomplete_or_invalid_utf8_response_never_claims_full_content() {
        for document in [
            Err("too large".into()),
            Ok((vec![0xff], ObservedFiles::default())),
            Ok((vec![0], ObservedFiles::default())),
        ] {
            let (preview, _) = request(
                json!({"sourceType":"skillhub","slug":"tool","summary":"目录摘要\u{0}\u{202e}"}),
            )
            .prepare()
            .unwrap();
            let result = preview.finish(document).unwrap();
            assert_eq!(result.notice, Some(SUMMARY_NOTICE));
            assert_eq!(result.preview_markdown, "目录摘要");
            assert_eq!(result.source_url, "https://skillhub.cn/skills/tool");
            assert_eq!(result.source_repo, None);
            assert!(result.compatible_apps.is_empty());
        }
        let (preview, _) =
            request(json!({"sourceType":"github","repoUrl":"https://github.com/org/repo"}))
                .prepare()
                .unwrap();
        assert_eq!(
            preview.finish(Err("offline".into())).unwrap_err(),
            UNAVAILABLE
        );
    }

    #[test]
    fn github_preview_infers_targets_from_vendor_skill_roots() {
        use SkillTargetId::*;
        for (root, expected) in [
            (".claude/skills", Claude),
            (".codex/skills", Codex),
            (".gemini/skills", Gemini),
            (".grok/skills", GrokBuild),
            (".config/opencode/skills", OpenCode),
            (".opencode/skills", OpenCode),
            (".hermes/skills", Hermes),
            ("AppData/Local/hermes/skills", Hermes),
            (".qoderworkcn/skills", QoderWork),
            (".trae-cn/skills", TraeWork),
            (".workbuddy/skills", WorkBuddy),
        ] {
            for directory in [format!("{root}/demo"), format!("packages/{root}/demo")] {
                let (preview, _) = request(json!({
                    "sourceType":"github", "repoUrl":"https://github.com/org/repo",
                    "directory":directory
                }))
                .prepare()
                .unwrap();
                assert_eq!(preview.compatible_apps, [expected], "{directory}");
            }
        }
        for directory in [
            "skills/demo",
            ".agents/skills/demo",
            ".qoderwork/skills/demo",
            ".trae-work/skills/demo",
            ".grokbuild/skills/demo",
            "old.grok/skills/demo",
            ".grok/skills-old/demo",
            "config/opencode/skills/demo",
        ] {
            assert!(path_targets(directory).is_empty(), "{directory}");
        }
    }

    #[test]
    fn parses_only_an_initial_header_and_scrubs_all_display_text() {
        let text = "\u{feff}---\r\nname: 教程\r\ndescription: 一段说明\r\nmetadata:\r\n  author: \"A\\u001bB\"\r\n  compatibleApps: [codex, gemini, unsupported, codex]\r\n---\r\n# 使用\u{202e}\n读取\u{7}说明。\n";
        let (preview, _) = request(json!({"sourceType":"github","repoUrl":"https://github.com/org/repo","directory":".claude/skills/demo"})).prepare().unwrap();
        assert_eq!(preview.compatible_apps, [SkillTargetId::Claude]);
        let result = preview
            .finish(Ok((text.as_bytes().into(), ObservedFiles::document_only())))
            .unwrap();
        assert_eq!(result.preview_markdown, "# 使用\n读取说明。\n");
        assert_eq!(
            result.compatible_apps,
            [SkillTargetId::Codex, SkillTargetId::Gemini]
        );
        assert_eq!(result.name, "教程");
        assert_eq!(result.author.as_deref(), Some("AB"));
        assert_eq!(result.summary, "一段说明");
        assert_eq!(result.trust_level, "community");
        assert_eq!(result.content_status, "full");
        assert_eq!(result.files, ["SKILL.md"]);
        assert!(result.notice.is_none());
        for markdown in [
            "readme\n---\nagents: [codex]\n---",
            "---\na: unclosed",
            "---\na: &array [codex]\nagents: *array\n---\ntext",
        ] {
            assert!(split_frontmatter(markdown).is_none());
        }
    }

    #[test]
    fn marketplace_rows_and_repository_urls_select_their_own_origins() {
        let (preview, _) = request(json!({"sourceType":"skills_sh","directory":"tool","repoUrl":"https://github.com/org/repo"})).prepare().unwrap();
        assert_eq!(preview.source_type, "skills_sh");
        assert_eq!(preview.source_url, "https://skills.sh/org/repo/tool");
        assert_eq!(preview.source_repo.as_deref(), Some("org/repo"));
        assert!(preview.compatible_apps.is_empty());
        let (preview, _) = request(json!({"sourceType":"skillhub","slug":"tool","summary":"目录摘要","compatibleApps":["workbuddy","codex","codex"]})).prepare().unwrap();
        let offline = preview.finish(Err("offline".into())).unwrap();
        assert_eq!(
            offline.compatible_apps,
            [SkillTargetId::Codex, SkillTargetId::WorkBuddy]
        );
        let (preview, _) =
            request(json!({"sourceType":"github","repoUrl":"https://github.com/org/repo"}))
                .prepare()
                .unwrap();
        let body = b"---\ncompatibility: Not compatible with Claude\n---\n# Any skill";
        let result = preview
            .finish(Ok((body.to_vec(), ObservedFiles::document_only())))
            .unwrap();
        assert!(result.compatible_apps.is_empty());
        assert_eq!(
            declared_targets(&json!({"compatibility":"Claude Code, Gemini CLI"})),
            [SkillTargetId::Claude, SkillTargetId::Gemini]
        );
        assert!(declared_targets(&json!({"compatibility":"Except Claude, Codex"})).is_empty());
    }
}
