//! Resolve GitHub previews from repository coordinates without installing the Skill.
use super::preview::{is_hidden_control, ObservedFiles};
use super::preview_fetch::{fetch, fetch_github_tree, PREVIEW_TIMEOUT};
use super::SkillService;
use serde::Deserialize;
use std::collections::BTreeSet;
use std::future::Future;
use url::Url;

pub(super) struct GithubRepo {
    pub(super) owner: String,
    pub(super) name: String,
    pub(super) branch: String,
}

const DOCUMENT: &str = "SKILL.md";
const MAX_FILES: usize = 64;

fn safe_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 255
        && !matches!(name, "." | "..")
        && !name.contains(['/', '\\', '%', ':', '?', '#'])
        && !name.chars().any(is_hidden_control)
}

pub(super) fn is_allowed_skill_dot_dir(segment: &str) -> bool {
    matches!(
        segment,
        ".curated" | ".claude" | ".agents" | ".codex" | ".opencode" | ".cursor"
    )
}

fn has_dot_segment(path: &str) -> bool {
    path.split('/').any(|part| part.starts_with('.'))
}

fn has_only_allowed_dot_segments(path: &str) -> bool {
    path.split('/')
        .all(|part| !part.starts_with('.') || is_allowed_skill_dot_dir(part))
}

fn unique_leaf_match<'a>(
    directories: &BTreeSet<&'a str>,
    id: &str,
    allow_dot_dirs: bool,
) -> Result<Option<&'a str>, String> {
    let mut matches = directories.iter().copied().filter(|path| {
        if path.is_empty()
            || path.split('/').count() > SkillService::MAX_SKILL_DIRECTORY_COMPONENTS
            || !path
                .rsplit('/')
                .next()
                .is_some_and(|name| name.eq_ignore_ascii_case(id))
        {
            return false;
        }
        if allow_dot_dirs {
            has_dot_segment(path) && has_only_allowed_dot_segments(path)
        } else {
            !has_dot_segment(path)
        }
    });
    let first = matches.next();
    if matches.next().is_some() {
        return Err("Ambiguous Skill directory in repository tree".into());
    }
    Ok(first)
}

pub(super) fn validate_directory(directory: &str) -> Result<(), String> {
    if directory.is_empty() || (directory.len() <= 4096 && directory.split('/').all(safe_name)) {
        Ok(())
    } else {
        Err("Invalid Skill repository directory".into())
    }
}

#[derive(Deserialize)]
struct CommitEntry {
    sha: String,
    commit: CommitDetails,
}

#[derive(Deserialize)]
struct CommitDetails {
    tree: ObjectId,
}

#[derive(Deserialize)]
struct ObjectId {
    sha: String,
}

impl CommitEntry {
    fn parse_latest(bytes: &[u8]) -> Result<Self, String> {
        let [entry]: [Self; 1] =
            serde_json::from_slice(bytes).map_err(|_| "Missing GitHub commit")?;
        for sha in [&entry.sha, &entry.commit.tree.sha] {
            if sha.len() != 40 || !sha.bytes().all(|c| c.is_ascii_hexdigit()) {
                return Err("Invalid GitHub object ID".into());
            }
        }
        Ok(entry)
    }
}

#[derive(Deserialize)]
struct Tree {
    sha: String,
    truncated: bool,
    tree: Vec<TreeEntry>,
}

#[derive(Deserialize)]
struct TreeEntry {
    path: String,
    #[serde(default)]
    sha: String,
    mode: String,
    #[serde(rename = "type")]
    kind: String,
}

impl TreeEntry {
    fn is_file(&self) -> bool {
        self.kind == "blob" && matches!(self.mode.as_str(), "100644" | "100755")
    }

    fn parent_and_name(&self) -> (&str, &str) {
        self.path.rsplit_once('/').unwrap_or(("", &self.path))
    }
}

#[derive(Deserialize)]
struct ContentEntry {
    name: String,
    #[serde(rename = "type")]
    kind: String,
}

fn filenames<'a>(names: impl Iterator<Item = &'a str>) -> Vec<String> {
    let mut siblings: Vec<_> = names.filter(|&n| n != DOCUMENT && safe_name(n)).collect();
    siblings.sort_unstable();
    siblings.dedup();
    std::iter::once(DOCUMENT)
        .chain(siblings)
        .take(MAX_FILES)
        .map(str::to_owned)
        .collect()
}

impl GithubRepo {
    pub(super) fn parse(repo_url: &str, branch: Option<&str>) -> Result<Self, String> {
        if repo_url.len() > 256 || branch.is_some_and(|s| s.len() > 255) {
            return Err("Invalid GitHub repository coordinates".into());
        }
        // Parse raw coordinates before any URL normalization can remove dot segments.
        let (owner, name) = repo_url
            .strip_suffix('/')
            .unwrap_or(repo_url)
            .strip_prefix("https://github.com/")
            .and_then(|path| path.split_once('/'))
            .ok_or("Invalid GitHub repository URL")?;
        let name = name.strip_suffix(".git").unwrap_or(name);
        let branch = SkillService::repo_branch_or_head(branch.unwrap_or_default());
        if branch.chars().any(is_hidden_control) {
            return Err("Invalid GitHub branch".into());
        }
        SkillService::validate_repo_ref(owner, name, branch)
            .map_err(|_| "Invalid GitHub repository coordinates")?;
        Ok(Self {
            owner: owner.to_owned(),
            name: name.to_owned(),
            branch: branch.to_owned(),
        })
    }

    fn raw_url(&self, revision: &str, directory: &str) -> Url {
        let mut url = Url::parse("https://raw.githubusercontent.com").unwrap();
        url.path_segments_mut()
            .unwrap()
            .extend([self.owner.as_str(), &self.name, revision])
            .extend(directory.split('/').filter(|s| !s.is_empty()))
            .push(DOCUMENT);
        url
    }

    fn api_url(&self) -> Url {
        Url::parse(&format!(
            "https://api.github.com/repos/{}/{}",
            self.owner, self.name
        ))
        .unwrap()
    }

    async fn revision(&self) -> Result<CommitEntry, String> {
        let mut commits = self.api_url();
        commits.path_segments_mut().unwrap().push("commits");
        commits
            .query_pairs_mut()
            .append_pair("sha", &self.branch)
            .append_pair("per_page", "1");
        CommitEntry::parse_latest(&fetch(commits).await?)
    }

    async fn skills_sh_document<F, Fut>(
        &self,
        tree: &Tree,
        revision: &str,
        id: &str,
        mut read: F,
    ) -> Result<(Vec<u8>, ObservedFiles), String>
    where
        F: FnMut(Url) -> Fut,
        Fut: Future<Output = Result<Vec<u8>, String>>,
    {
        if tree.truncated {
            return Err("Incomplete GitHub repository tree".into());
        }
        let directories: BTreeSet<_> = tree
            .tree
            .iter()
            .filter(|entry| entry.is_file())
            .map(TreeEntry::parent_and_name)
            .filter_map(|(parent, name)| (name == DOCUMENT).then_some(parent))
            .collect();

        let selected = if directories.contains(id) {
            Some(id)
        } else if let Some(visible) = unique_leaf_match(&directories, id, false)? {
            Some(visible)
        } else if directories.contains("") {
            // The installer stops scanning metadata at the first SKILL.md in
            // each subtree. A root document is thus the only metadata candidate
            // and the installer's final fallback, including in mixed repositories.
            Some("")
        } else {
            unique_leaf_match(&directories, id, true)?
        };

        let (directory, bytes) = if let Some(path) = selected {
            validate_directory(path)?;
            (path, read(self.raw_url(revision, path)).await?)
        } else {
            let mut matched = None;
            for allow_dot_dirs in [false, true] {
                let candidates = directories.iter().copied().filter(|path| {
                    let dot_ok = if allow_dot_dirs {
                        has_dot_segment(path) && has_only_allowed_dot_segments(path)
                    } else {
                        !has_dot_segment(path)
                    };
                    dot_ok
                        && !path
                            .match_indices('/')
                            .any(|(i, _)| directories.contains(&path[..i]))
                });
                for path in candidates {
                    validate_directory(path)?;
                    let bytes = read(self.raw_url(revision, path)).await?;
                    let matches = std::str::from_utf8(&bytes)
                        .ok()
                        .and_then(|text| SkillService::parse_skill_metadata_content(text).name)
                        .is_some_and(|name| name.trim().eq_ignore_ascii_case(id));
                    if matches {
                        if matched.is_some() {
                            return Err("Ambiguous Skill metadata name in repository tree".into());
                        }
                        matched = Some((path, bytes));
                    }
                }
                if matched.is_some() {
                    break;
                }
            }
            matched.ok_or("Skill document missing from repository tree")?
        };
        let mut files = ObservedFiles::default();
        files.pin_tree(
            revision,
            directory,
            tree.tree.iter().filter_map(|entry| {
                let path = if directory.is_empty() {
                    &entry.path
                } else {
                    entry.path.strip_prefix(directory)?.strip_prefix('/')?
                };
                Some((
                    path,
                    entry.kind.as_str(),
                    entry.mode.as_str(),
                    entry.sha.as_str(),
                ))
            }),
        );
        files.names = filenames(tree.tree.iter().filter(|entry| entry.is_file()).filter_map(
            |entry| {
                let (parent, name) = entry.parent_and_name();
                (parent == directory).then_some(name)
            },
        ));
        Ok((bytes, files))
    }

    pub(super) async fn document(
        &self,
        directory: &str,
        skills_sh: bool,
    ) -> Result<(Vec<u8>, ObservedFiles), String> {
        validate_directory(directory)?;
        if skills_sh {
            if !safe_name(directory) {
                return Err("Invalid skills.sh Skill ID".into());
            }
            // The tree API returns a tree SHA, not a commit SHA accepted by raw.
            let revision = self.revision().await?;
            let mut tree_url = self.api_url();
            tree_url.path_segments_mut().unwrap().extend([
                "git",
                "trees",
                &revision.commit.tree.sha,
            ]);
            tree_url.query_pairs_mut().append_pair("recursive", "1");
            let tree: Tree = serde_json::from_slice(&fetch_github_tree(tree_url).await?)
                .map_err(|_| "Invalid GitHub repository tree")?;
            if tree.sha != revision.commit.tree.sha {
                return Err("Unexpected GitHub repository tree".into());
            }
            return self
                .skills_sh_document(&tree, &revision.sha, directory, fetch)
                .await;
        }

        let revision = if self.branch.contains('/') {
            self.revision().await?.sha
        } else {
            self.branch.clone()
        };
        let mut contents = self.api_url();
        contents
            .path_segments_mut()
            .unwrap()
            .push("contents")
            .extend(directory.split('/').filter(|s| !s.is_empty()));
        contents.query_pairs_mut().append_pair("ref", &revision);
        // An optional listing must not consume the document's remaining deadline.
        let (document, listing) = tokio::join!(
            fetch(self.raw_url(&revision, directory)),
            tokio::time::timeout(PREVIEW_TIMEOUT / 4, fetch(contents)),
        );
        let document = document?;
        let entries = listing
            .ok()
            .and_then(Result::ok)
            .and_then(|bytes| serde_json::from_slice::<Vec<ContentEntry>>(&bytes).ok())
            .unwrap_or_default();
        let mut files = ObservedFiles::default();
        files.names = filenames(
            entries
                .iter()
                .filter(|entry| entry.kind == "file" && safe_name(&entry.name))
                .map(|entry| {
                    files.observe(&entry.name, false);
                    entry.name.as_str()
                }),
        );
        Ok((document, files))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    impl GithubRepo {
        pub(crate) async fn inspect_fixture_tree(
            &self,
        ) -> Result<(Vec<u8>, ObservedFiles), String> {
            let file = |path: &str| serde_json::json!({"type":"blob","mode":"100644","path":path,"sha":"a".repeat(40)});
            let mut entries: Vec<_> = (0..70).map(|n| file(&format!("tool/{n}.md"))).collect();
            entries.push(serde_json::json!({"type":"tree","mode":"040000","path":"tool/sub","sha":"f".repeat(40)}));
            entries.extend([
                file("tool/SKILL.md"),
                file("tool/sub/late.PY"),
                file("tool/sub/SKILL.md"),
            ]);
            let tree = serde_json::from_value(
                serde_json::json!({"sha":"b".repeat(40),"truncated":false,"tree":entries}),
            )
            .unwrap();
            self.skills_sh_document(&tree, &"c".repeat(40), "tool", |_| {
                std::future::ready(Ok(b"hello".to_vec()))
            })
            .await
        }
    }

    #[test]
    fn validates_raw_coordinates_before_url_normalization() {
        let repo = GithubRepo::parse("https://github.com/org/tool.git", None).unwrap();
        assert_eq!(
            (&*repo.owner, &*repo.name, &*repo.branch),
            ("org", "tool", "HEAD")
        );
        for branch in ["", "HEAD", "head"] {
            let repo = GithubRepo::parse("https://github.com/org/tool", Some(branch)).unwrap();
            assert_eq!(repo.branch, "HEAD");
        }
        for url in [
            "http://github.com/org/tool",
            "https://git@github.com/org/tool",
            "https://github.com:443/org/tool",
            "https://github.com/org/tool?q",
            "https://github.com/org/tool#f",
            "https://github.com/org/./tool",
            "https://github.com/org/%74ool",
            "https://github.com/org/tool//",
        ] {
            assert!(GithubRepo::parse(url, None).is_err(), "{url}");
        }
        assert!(GithubRepo::parse("https://github.com/org/tool", Some("../bad")).is_err());
        assert!(GithubRepo::parse("https://github.com/org/tool.git/", None).is_ok());
        assert!(
            GithubRepo::parse("https://github.com/org/tool", Some("release\u{202e}abc")).is_err()
        );
    }

    #[test]
    fn paths_preserve_safe_segments_and_reject_unsafe_inputs() {
        let repo = GithubRepo::parse("https://github.com/org/tool", Some("feature/docs")).unwrap();
        assert!(validate_directory("").is_ok());
        assert!(validate_directory(".agents/my skill").is_ok());
        assert_eq!(
            repo.raw_url(&repo.branch, ".agents/my skill").as_str(),
            "https://raw.githubusercontent.com/org/tool/feature%2Fdocs/.agents/my%20skill/SKILL.md"
        );
        for path in [
            "/tmp",
            "C:/a",
            "../a",
            "a/./b",
            "a//b",
            "a/",
            "a%2fb",
            "a\\b",
            "a\nb",
            "a\u{2066}b",
        ] {
            assert!(validate_directory(path).is_err(), "{path}");
        }
    }

    fn file(path: &str) -> TreeEntry {
        TreeEntry {
            path: path.into(),
            sha: "d".repeat(40),
            mode: "100644".into(),
            kind: "blob".into(),
        }
    }

    #[tokio::test]
    async fn preview_reads_the_skill_selected_by_installation_on_the_same_revision() {
        let repo = GithubRepo::parse("https://github.com/org/tool", Some("feature/docs")).unwrap();
        let revision = "a".repeat(40);
        for (id, documents, expected) in [
            (
                "weread-skills",
                vec![
                    ("skills", " Weread-Skills "),
                    (".agents/copy", "weread-skills"),
                    ("skills/sub", "weread-skills"),
                ],
                "skills",
            ),
            (
                "example",
                vec![
                    (".agents/example", "hidden"),
                    ("multi/example", "visible"),
                    ("", "root"),
                ],
                "multi/example",
            ),
            (
                "example",
                vec![("example", "direct"), ("multi/example", "nested")],
                "example",
            ),
            (
                "example",
                vec![("", "root"), (".agents/example", "example")],
                "",
            ),
            ("unknown", vec![("", "root"), ("multi", "unknown")], ""),
            ("deep", vec![("a/b/c/d/deep", "other"), ("", "root")], ""),
        ] {
            let root = tempfile::tempdir().unwrap();
            let mut tree = Tree {
                sha: "b".repeat(40),
                truncated: false,
                tree: vec![],
            };
            for (dir, name) in documents {
                let path = root.path().join(dir);
                std::fs::create_dir_all(&path).unwrap();
                let prefix = if dir.is_empty() {
                    String::new()
                } else {
                    format!("{dir}/")
                };
                std::fs::write(
                    path.join(DOCUMENT),
                    format!("---\nname: '{name}'\n---\n{dir}"),
                )
                .unwrap();
                tree.tree.extend([
                    file(&format!("{prefix}{DOCUMENT}")),
                    file(&format!("{prefix}source.txt")),
                    file(&format!("{prefix}sub/nested")),
                    file(&format!("{prefix}bad\nfile")),
                    TreeEntry {
                        mode: "120000".into(),
                        ..file(&format!("{prefix}alias"))
                    },
                ]);
            }
            let installed = SkillService::resolve_skill_source_dir(root.path(), id).unwrap();
            assert_eq!(installed, root.path().join(expected));
            let (preview, files) = repo
                .skills_sh_document(&tree, &revision, id, |url| {
                    let path = url
                        .path()
                        .strip_prefix(&format!("/org/tool/{revision}/"))
                        .expect("reads use the pinned commit");
                    std::future::ready(
                        std::fs::read(root.path().join(path)).map_err(|e| e.to_string()),
                    )
                })
                .await
                .unwrap();
            assert_eq!(preview, std::fs::read(installed.join(DOCUMENT)).unwrap());
            assert_eq!(files.names, [DOCUMENT, "source.txt"]);
        }
    }

    #[tokio::test]
    async fn safety_ignores_neighboring_skill_scripts_and_references() {
        let repo = GithubRepo::parse("https://github.com/org/tool", None).unwrap();
        let tree = Tree {
            sha: "b".repeat(40),
            truncated: false,
            tree: vec![
                file("one/SKILL.md"),
                file("one-more/SKILL.md"),
                file("one-more/setup.js"),
            ],
        };
        let (_, files) = repo
            .skills_sh_document(&tree, &"a".repeat(40), "one", |_| {
                std::future::ready(Ok(b"doc".to_vec()))
            })
            .await
            .unwrap();
        let (scripts, nested) = files.findings("doc");
        assert_eq!(scripts.detected(), Some(false));
        assert_eq!(nested.detected(), Some(false));
    }

    #[tokio::test]
    async fn refuses_ambiguous_or_incomplete_resolutions() {
        let repo = GithubRepo::parse("https://github.com/org/tool", None).unwrap();
        let mut tree = Tree {
            sha: "a".repeat(40),
            truncated: false,
            tree: vec![file("one/example/SKILL.md"), file("two/example/SKILL.md")],
        };
        let read = |_| std::future::ready(Ok(b"---\nname: alias\n---\n".to_vec()));
        for id in ["example", "alias"] {
            assert!(repo
                .skills_sh_document(&tree, "main", id, read)
                .await
                .unwrap_err()
                .contains("Ambiguous"));
        }
        tree.truncated = true;
        assert!(repo
            .skills_sh_document(&tree, "main", "alias", read)
            .await
            .unwrap_err()
            .contains("Incomplete"));
    }

    #[tokio::test]
    async fn resolves_unique_metadata_in_a_large_catalog() {
        let repo = GithubRepo::parse("https://github.com/org/tool", None).unwrap();
        let tree = Tree {
            sha: "a".repeat(40),
            truncated: false,
            tree: (0..17)
                .map(|n| file(&format!("d{n:02}/SKILL.md")))
                .collect(),
        };
        let expected = b"---\nname: alias\n---\n";
        let mut visited = 0;
        let (bytes, _) = repo
            .skills_sh_document(&tree, "main", "alias", |url| {
                visited += 1;
                let bytes = if url.path().ends_with("/d16/SKILL.md") {
                    expected.to_vec()
                } else {
                    b"---\nname: other\n---\n".to_vec()
                };
                std::future::ready(Ok(bytes))
            })
            .await
            .unwrap();
        assert_eq!(bytes, expected);
        assert_eq!(visited, 17);
    }

    #[test]
    fn pins_distinct_commit_and_tree_object_ids() {
        let commit = "3".repeat(40);
        let tree = "f".repeat(40);
        let entry = |c: &str, t: &str| {
            serde_json::json!([{"sha": c, "commit": {"tree": {"sha": t}}}]).to_string()
        };
        let revision = CommitEntry::parse_latest(entry(&commit, &tree).as_bytes()).unwrap();
        assert_eq!(revision.sha, commit);
        assert_eq!(revision.commit.tree.sha, tree);
        for bytes in [
            entry("HEAD", &tree),
            entry(&commit, &"z".repeat(40)),
            "[]".into(),
        ] {
            assert!(CommitEntry::parse_latest(bytes.as_bytes()).is_err());
        }
    }

    #[test]
    fn filename_budget_preserves_the_read_document() {
        let names: Vec<_> = (0..100).map(|n| format!("{n}.txt")).collect();
        let files = filenames(names.iter().map(String::as_str));
        assert_eq!(files.len(), MAX_FILES);
        assert_eq!(files[0], DOCUMENT);
    }

    #[tokio::test]
    async fn resolves_well_known_dot_container_skills_while_blocking_git_and_traversal() {
        let repo = GithubRepo::parse("https://github.com/openai/skills", None).unwrap();
        let revision = "c".repeat(40);

        for container in [
            "skills/.curated/gh-fix-ci",
            ".claude/skills/gh-fix-ci",
            ".agents/skills/gh-fix-ci",
            ".codex/skills/gh-fix-ci",
            ".opencode/skills/gh-fix-ci",
            ".cursor/skills/gh-fix-ci",
        ] {
            let tree = Tree {
                sha: "d".repeat(40),
                truncated: false,
                tree: vec![
                    file("skills/unrelated/SKILL.md"),
                    file(&format!("{container}/SKILL.md")),
                    file(&format!("{container}/guide.md")),
                ],
            };
            let mut requested_paths = Vec::new();
            let (bytes, files) = repo
                .skills_sh_document(&tree, &revision, "gh-fix-ci", |url| {
                    requested_paths.push(url.path().to_owned());
                    std::future::ready(Ok(format!("# {container}").into_bytes()))
                })
                .await
                .unwrap();
            assert_eq!(bytes, format!("# {container}").as_bytes());
            assert_eq!(files.names, [DOCUMENT, "guide.md"]);
            assert_eq!(
                requested_paths,
                [format!("/openai/skills/{revision}/{container}/SKILL.md")]
            );
        }

        // Metadata fallback also finds a unique skill inside a well-known dot container.
        let alias_tree = Tree {
            sha: "d".repeat(40),
            truncated: false,
            tree: vec![file("skills/.curated/folder-name/SKILL.md")],
        };
        let (bytes, _) = repo
            .skills_sh_document(&alias_tree, &revision, "my-alias", |_| {
                std::future::ready(Ok(b"---\nname: my-alias\n---\n# Alias".to_vec()))
            })
            .await
            .unwrap();
        assert_eq!(bytes, b"---\nname: my-alias\n---\n# Alias");

        // .git, unknown dot-dirs, and traversal segments remain strictly blocked.
        for blocked in [
            ".git/gh-fix-ci/SKILL.md",
            ".hidden/gh-fix-ci/SKILL.md",
            "skills/../gh-fix-ci/SKILL.md",
        ] {
            let blocked_tree = Tree {
                sha: "d".repeat(40),
                truncated: false,
                tree: vec![file(blocked)],
            };
            assert!(
                repo.skills_sh_document(&blocked_tree, &revision, "gh-fix-ci", |_| {
                    std::future::ready(Ok(b"---\nname: gh-fix-ci\n---\n".to_vec()))
                })
                .await
                .is_err(),
                "{blocked}"
            );
        }

        // Duplicate matches across well-known dot containers still fail as ambiguous.
        let ambiguous_tree = Tree {
            sha: "d".repeat(40),
            truncated: false,
            tree: vec![
                file(".claude/skills/dup/SKILL.md"),
                file(".agents/skills/dup/SKILL.md"),
            ],
        };
        assert!(repo
            .skills_sh_document(&ambiguous_tree, &revision, "dup", |_| {
                std::future::ready(Ok(b"# dup".to_vec()))
            })
            .await
            .unwrap_err()
            .contains("Ambiguous"));
    }
}
