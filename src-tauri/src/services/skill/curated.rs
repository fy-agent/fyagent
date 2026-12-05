//! Offline editorial previews. A scene points to the same repository path used by unified install.
use super::{DiscoverableSkill, SkillService};
use serde::Serialize;

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CuratedSkillScene {
    pub id: String,
    pub name: String,
    pub scene_tag: String,
    pub summary: String,
    pub source_type: String,
    pub source_repo: String,
    pub source_url: String,
    pub author: String,
    pub trust_level: String,
    pub preview_markdown: String,
    pub compatible_apps: Vec<String>,
    pub install_spec: DiscoverableSkill,
}

struct Source {
    owner: &'static str,
    repo: &'static str,
    branch: &'static str,
    author: &'static str,
    // Targets documented by the publisher and offered in the FyAgent catalog.
    apps: &'static [&'static str],
}

const ANTHROPIC: Source = Source {
    owner: "anthropics",
    repo: "skills",
    branch: "main",
    author: "Anthropic",
    apps: &["claude"],
};

impl Source {
    fn scene(
        &self,
        directory: &str,
        name: &str,
        scene_tag: &str,
        summary: &str,
        preview: &str,
    ) -> CuratedSkillScene {
        let source_repo = format!("{}/{}", self.owner, self.repo);
        let doc_path = format!("{directory}/SKILL.md");
        let source_url =
            SkillService::build_skill_doc_url(self.owner, self.repo, self.branch, &doc_path)
                .expect("curated repository coordinates must be valid");
        let slug = directory
            .rsplit('/')
            .next()
            .expect("curated directory has a name");
        CuratedSkillScene {
            id: slug.into(),
            name: name.into(),
            scene_tag: scene_tag.into(),
            summary: summary.into(),
            source_type: "curated".into(),
            trust_level: "curated".into(),
            author: self.author.into(),
            preview_markdown: preview.into(),
            compatible_apps: self.apps.iter().map(|app| (*app).into()).collect(),
            install_spec: DiscoverableSkill {
                key: format!("{source_repo}:{directory}"),
                name: slug.into(),
                description: summary.into(),
                directory: directory.into(),
                readme_url: Some(source_url.clone()),
                repo_owner: self.owner.into(),
                repo_name: self.repo.into(),
                repo_branch: self.branch.into(),
            },
            source_repo,
            source_url,
        }
    }
}

pub fn get_curated_skill_scenes() -> Vec<CuratedSkillScene> {
    let superpowers = Source {
        owner: "obra",
        repo: "superpowers",
        branch: "main",
        author: "obra",
        apps: &["claude", "codex", "grokbuild", "opencode"],
    };
    let openai = Source {
        owner: "openai",
        repo: "skills",
        branch: "main",
        author: "OpenAI",
        apps: &["codex"],
    };
    vec![
        superpowers.scene(
            "skills/receiving-code-review", "核对代码审查意见", "代码审查",
            "收到 PR 审查意见后，逐条核对代码和调用方，判断哪些修改有依据。",
            "1. 读完整组意见，先澄清含糊的要求。\n2. 回到当前代码库，检查建议是否适用。\n3. 对成立的问题逐项修改并测试，对有分歧的建议给出技术依据。",
        ),
        ANTHROPIC.scene(
            "skills/internal-comms", "团队周报与项目简报", "文档与周报",
            "把零散的项目更新写成团队周报，也可按读者需要整理公告和常见问题。",
            "先确定文稿类型，再选用技能随附的写作示例。写团队周报时，按本期进展、下期计划和遇到的问题组织材料。",
        ),
        ANTHROPIC.scene(
            "skills/frontend-design", "设计前端原型", "前端原型",
            "根据产品内容与受众设计界面，确定版式、字体、色彩和视觉重心。",
            "从用户要完成的任务和真实内容出发，让页面第一眼就呈现产品特点。设计时一起考虑字体层级、正文行宽、色彩和留白。",
        ),
        ANTHROPIC.scene(
            "skills/xlsx", "清洗与分析电子表格", "数据分析",
            "把杂乱的表格整理成可用的工作簿，添加计算公式、图表和格式。",
            "以电子表格作为输入或交付物。批量处理数据可用 pandas，编辑公式和格式可用 openpyxl。交付前检查公式错误；本地需要相应的 Python 工具。",
        ),
        openai.scene(
            "skills/.curated/notion-research-documentation", "整理 Notion 调研资料", "调研整理",
            "连接 Notion 后，汇集多个页面的资料，写成附有来源链接的简报或比较报告。",
            "1. 在已授权的 Notion 工作区搜索相关页面，记录证据和链接。\n2. 按问题选择简报、对照分析或详细报告。\n3. 在 Notion 中整理结论，为关键判断附上出处。需要可用的 Notion MCP 连接。",
        ),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app_config::SkillTargetId;
    use std::collections::HashSet;

    #[test]
    fn curated_catalog_covers_five_scenes_with_distinct_installable_entries() {
        let scenes = get_curated_skill_scenes();
        let tags: HashSet<_> = scenes
            .iter()
            .map(|scene| scene.scene_tag.as_str())
            .collect();
        assert_eq!(
            tags,
            HashSet::from(["代码审查", "文档与周报", "前端原型", "数据分析", "调研整理"])
        );
        let mut ids = HashSet::new();
        for scene in &scenes {
            assert!(ids.insert(&scene.id));
            assert!(!scene.compatible_apps.is_empty());
            assert!(scene
                .compatible_apps
                .iter()
                .all(|app| app.parse::<SkillTargetId>().is_ok()));
            let spec = &scene.install_spec;
            let source_path = SkillService::sanitize_skill_source_path(&spec.directory).unwrap();
            assert_eq!(
                source_path.file_name().unwrap().to_str(),
                Some(spec.name.as_str())
            );
            let doc_path = format!("{}/SKILL.md", spec.directory);
            assert_eq!(
                SkillService::extract_doc_path_from_url(&scene.source_url),
                Some(doc_path)
            );
            assert_eq!(spec.readme_url.as_deref(), Some(scene.source_url.as_str()));
        }
    }

    #[test]
    fn curated_json_exposes_the_unified_install_payload() {
        for scene in get_curated_skill_scenes() {
            let json = serde_json::to_value(scene).unwrap();
            assert_eq!(json["trustLevel"], "curated");
            assert_eq!(json["sourceType"], "curated");
            for field in [
                "id",
                "name",
                "author",
                "sceneTag",
                "summary",
                "sourceRepo",
                "sourceUrl",
                "previewMarkdown",
            ] {
                assert!(!json[field].as_str().unwrap().is_empty(), "{field}");
            }
            assert!(!json["compatibleApps"].as_array().unwrap().is_empty());
            let spec: DiscoverableSkill =
                serde_json::from_value(json["installSpec"].clone()).unwrap();
            assert_eq!(
                spec.key,
                format!("{}/{}:{}", spec.repo_owner, spec.repo_name, spec.directory)
            );
            SkillService::validate_repo_ref(&spec.repo_owner, &spec.repo_name, &spec.repo_branch)
                .unwrap();
        }
    }
}
