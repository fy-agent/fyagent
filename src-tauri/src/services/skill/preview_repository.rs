//! Resolve GitHub previews from repository coordinates without installing the Skill.
use super::preview::is_hidden_control;
use super::preview_fetch::{fetch, PREVIEW_TIMEOUT};
use super::SkillService;
use serde::Deserialize;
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
        let branch = branch.filter(|value| !value.is_empty()).unwrap_or("HEAD");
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

    fn locate_skill(&self, tree: &Tree, id: &str) -> Result<(String, Vec<String>), String> {
        if tree.truncated {
            return Err("Incomplete GitHub repository tree".into());
        }
        let directories: Vec<_> = tree
            .tree
            .iter()
            .filter(|entry| entry.is_file())
            .map(TreeEntry::parent_and_name)
            .filter_map(|(parent, name)| (name == DOCUMENT).then_some(parent))
            .collect();
        // Unified installation checks the explicit directory first. Only show a
        // fallback when the index identifies a single unambiguous document.
        let directory = if directories.contains(&id) {
            id
        } else if directories.as_slice() == [""] {
            ""
        } else {
            let mut matches = directories.into_iter().filter(|parent| {
                let name = if parent.is_empty() {
                    &self.name
                } else {
                    parent.rsplit('/').next().unwrap_or(parent)
                };
                name.eq_ignore_ascii_case(id)
            });
            let matched = matches
                .next()
                .ok_or("Skill document missing from repository tree")?;
            if matches.next().is_some() {
                return Err("Ambiguous Skill directory in repository tree".into());
            }
            matched
        };
        validate_directory(directory)?;
        let files = filenames(tree.tree.iter().filter(|entry| entry.is_file()).filter_map(
            |entry| {
                let (parent, name) = entry.parent_and_name();
                (parent == directory).then_some(name)
            },
        ));
        Ok((directory.to_owned(), files))
    }

    pub(super) async fn document(
        &self,
        directory: &str,
        skills_sh: bool,
    ) -> Result<(Vec<u8>, Vec<String>), String> {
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
            let tree: Tree = serde_json::from_slice(&fetch(tree_url).await?)
                .map_err(|_| "Invalid GitHub repository tree")?;
            if tree.sha != revision.commit.tree.sha {
                return Err("Unexpected GitHub repository tree".into());
            }
            let (directory, files) = self.locate_skill(&tree, directory)?;
            return Ok((fetch(self.raw_url(&revision.sha, &directory)).await?, files));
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
        let files = filenames(
            entries
                .iter()
                .filter(|entry| entry.kind == "file")
                .map(|entry| entry.name.as_str()),
        );
        Ok((document, files))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_raw_coordinates_before_url_normalization() {
        let repo = GithubRepo::parse("https://github.com/org/tool.git", None).unwrap();
        assert_eq!(
            (&*repo.owner, &*repo.name, &*repo.branch),
            ("org", "tool", "HEAD")
        );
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
            mode: "100644".into(),
            kind: "blob".into(),
        }
    }

    #[test]
    fn finds_unique_skill_and_lists_only_direct_regular_files() {
        let repo = GithubRepo::parse("https://github.com/org/tool", None).unwrap();
        let mut tree = Tree {
            sha: "a".repeat(40),
            truncated: false,
            tree: vec![
                file("SKILL.md"),
                file("multi/example/SKILL.md"),
                file("multi/example/source.txt"),
                file("multi/example/sub/nested"),
                file("multi/example/bad\nfile"),
                TreeEntry {
                    mode: "120000".into(),
                    ..file("multi/example/alias")
                },
            ],
        };
        assert_eq!(
            repo.locate_skill(&tree, "example").unwrap(),
            (
                "multi/example".into(),
                vec!["SKILL.md".into(), "source.txt".into()]
            )
        );
        assert_eq!(repo.locate_skill(&tree, "tool").unwrap().0, "");
        assert!(repo.locate_skill(&tree, "missing").is_err());
        tree.tree.push(file("another/example/SKILL.md"));
        assert!(repo.locate_skill(&tree, "example").is_err());
        tree.tree.push(file("another/tool/SKILL.md"));
        assert!(repo.locate_skill(&tree, "tool").is_err());
        tree.truncated = true;
        assert!(repo
            .locate_skill(&tree, "example")
            .unwrap_err()
            .contains("Incomplete"));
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
}
