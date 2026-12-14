//! Read SkillHub's public document, file manifest and publisher details in memory.
use super::marketplace::is_valid_skillhub_slug;
use super::preview::ObservedFiles;
use super::{preview_fetch, preview_repository};
use serde::Deserialize;
use sha2::{Digest, Sha256};
use url::Url;

const DOCUMENT: &str = "SKILL.md";
const MAX_FILES: usize = 64;

pub(super) fn validate_version(version: Option<&str>) -> Result<(), String> {
    if version.is_some_and(|v| {
        v.is_empty()
            || v.len() > 128
            || !v
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-' | b'+'))
    }) {
        return Err("无效的 SkillHub 版本".into());
    }
    Ok(())
}

fn resource_urls(slug: &str, version: Option<&str>) -> Result<(Url, Url, Url), String> {
    if !is_valid_skillhub_slug(slug) {
        return Err("无效的 SkillHub 条目标识".into());
    }
    validate_version(version)?;
    let base = Url::parse(&format!("https://api.skillhub.cn/api/v1/skills/{slug}/"))
        .map_err(|_| "Invalid SkillHub URL")?;
    let mut file = base.join("file").map_err(|_| "Invalid SkillHub URL")?;
    let mut files = base.join("files").map_err(|_| "Invalid SkillHub URL")?;
    file.query_pairs_mut().append_pair("path", DOCUMENT);
    if let Some(version) = version {
        file.query_pairs_mut().append_pair("version", version);
        files.query_pairs_mut().append_pair("version", version);
    }
    let mut detail = base;
    detail
        .path_segments_mut()
        .map_err(|_| "Invalid SkillHub URL")?
        .pop_if_empty();
    Ok((file, files, detail))
}

#[derive(Deserialize)]
struct Manifest {
    version: String,
    files: Vec<FileEntry>,
}

#[derive(Deserialize)]
struct FileEntry {
    path: String,
    sha256: String,
}

fn manifest_files(bytes: &[u8], document: &[u8], version: Option<&str>) -> Option<ObservedFiles> {
    let manifest: Manifest = serde_json::from_slice(bytes).ok()?;
    if version.is_some_and(|requested| requested != manifest.version) {
        return None;
    }
    // Without a pinned version two simultaneous requests can straddle an upstream update.
    let doc = manifest.files.iter().find(|f| f.path == DOCUMENT)?;
    if !doc
        .sha256
        .eq_ignore_ascii_case(&format!("{:x}", Sha256::digest(document)))
    {
        return None;
    }
    let mut paths: Vec<_> = manifest
        .files
        .into_iter()
        .map(|f| f.path)
        .filter(|p| {
            !p.is_empty() && p != DOCUMENT && preview_repository::validate_directory(p).is_ok()
        })
        .collect();
    paths.sort_unstable();
    paths.dedup();
    // The manifest does not attest that it contains the entire installed tree.
    let mut files = ObservedFiles::default();
    for path in &paths {
        files.observe(path, false);
    }
    files.names = std::iter::once(DOCUMENT.to_owned())
        .chain(paths)
        .take(MAX_FILES)
        .collect();
    Some(files)
}

pub(super) struct HubDocument {
    pub(super) bytes: Vec<u8>,
    pub(super) files: ObservedFiles,
    pub(super) author: Option<String>,
    pub(super) source_repo: Option<String>,
}

#[derive(Deserialize)]
struct Detail {
    owner: Option<Publisher>,
    skill: Option<Upstream>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Publisher {
    display_name: Option<String>,
    handle: Option<String>,
}

#[derive(Deserialize)]
struct Upstream {
    upstream_url: Option<String>,
    #[serde(rename = "sourceUrl")]
    source_url: Option<String>,
}

// Only consume publisher labels and repository coordinates. No metadata URL is fetched.
fn publisher(bytes: &[u8]) -> Option<(Option<String>, Option<String>)> {
    let detail: Detail = serde_json::from_slice(bytes).ok()?;
    let author = detail.owner.and_then(|owner| {
        [owner.display_name, owner.handle]
            .into_iter()
            .flatten()
            .find(|label| !label.trim().is_empty() && label.len() <= 4096)
    });
    let repo = detail
        .skill
        .and_then(|skill| {
            [skill.upstream_url, skill.source_url]
                .into_iter()
                .flatten()
                .find_map(|url| preview_repository::GithubRepo::parse(&url, None).ok())
        })
        .map(|repo| format!("{}/{}", repo.owner, repo.name));
    Some((author, repo))
}

async fn optional_metadata(url: Url) -> Option<Vec<u8>> {
    tokio::time::timeout(std::time::Duration::from_secs(2), preview_fetch::fetch(url))
        .await
        .ok()?
        .ok()
}

pub(super) async fn document(slug: &str, version: Option<&str>) -> Result<HubDocument, String> {
    let (file, files, detail) = resource_urls(slug, version)?;
    let (document, manifest, detail) = tokio::join!(
        preview_fetch::fetch_skillhub_file(file),
        optional_metadata(files),
        optional_metadata(detail)
    );
    let bytes = document?;
    let files = manifest
        .and_then(|manifest| manifest_files(&manifest, &bytes, version))
        .unwrap_or_else(ObservedFiles::document_only);
    let (author, source_repo) = detail.as_deref().and_then(publisher).unwrap_or_default();
    Ok(HubDocument {
        bytes,
        files,
        author,
        source_repo,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn skillhub_preview_binds_slug_path_and_version() {
        let (file, files, detail) = resource_urls("frontend-design", Some("1.1.0+build")).unwrap();
        assert_eq!(
            detail.as_str(),
            "https://api.skillhub.cn/api/v1/skills/frontend-design"
        );
        assert_eq!(file.as_str(), "https://api.skillhub.cn/api/v1/skills/frontend-design/file?path=SKILL.md&version=1.1.0%2Bbuild");
        assert_eq!(
            files.as_str(),
            "https://api.skillhub.cn/api/v1/skills/frontend-design/files?version=1.1.0%2Bbuild"
        );
        assert!(preview_fetch::is_skillhub_file_request(&file));
        assert!(!preview_fetch::is_skillhub_file_request(&files));
        assert!(!preview_fetch::is_skillhub_file_request(&detail));
        assert_eq!(resource_urls("xlsx", None).unwrap().1.query(), None);
        for slug in ["", "../admin", "%2e%2e", "foo?path=other"] {
            assert!(resource_urls(slug, None).is_err());
        }
        assert!(resource_urls("xlsx", Some("1&path=other")).is_err());
    }

    #[test]
    fn publisher_preserves_bounded_labels_and_accepts_only_valid_github_coordinates() {
        let metadata = serde_json::json!({
            "owner": {"displayName": "\u{202e} Example  Publisher ", "handle": "example"},
            "skill": {
                "upstream_url": "https://clawhub.ai/example/demo",
                "sourceUrl": "https://github.com/example/demo.git"
            },
            "latestVersion": {"version": "9.9.9"}
        });
        let actual = publisher(&serde_json::to_vec(&metadata).unwrap()).unwrap();
        assert_eq!(
            actual,
            (
                Some("\u{202e} Example  Publisher ".into()),
                Some("example/demo".into())
            )
        );
        let metadata = br#"{"owner":{"displayName":"","handle":"example"},"skill":{"sourceUrl":"https://github.com.example.org/example/demo"}}"#;
        assert_eq!(publisher(metadata).unwrap(), (Some("example".into()), None));
        assert_eq!(publisher(b"{}").unwrap(), (None, None));
        let long =
            serde_json::json!({"owner": {"displayName": "x".repeat(4097), "handle": "short"}});
        assert_eq!(
            publisher(&serde_json::to_vec(&long).unwrap())
                .unwrap()
                .0
                .as_deref(),
            Some("short")
        );
    }

    #[test]
    fn safety_manifest_does_not_prove_absence_but_checks_beyond_the_display_cap() {
        let document = b"example";
        let mut paths = vec![
            serde_json::json!({"path":DOCUMENT,"sha256":format!("{:x}",Sha256::digest(document))}),
        ];
        paths.extend(
            (0..70).map(|i| serde_json::json!({"path":format!("{i}.md"),"sha256":"1".repeat(64)})),
        );
        paths.extend(
            ["z/run.py", "z/SKILL.md"]
                .iter()
                .map(|path| serde_json::json!({"path":path,"sha256":"2".repeat(64)})),
        );
        let manifest =
            serde_json::to_vec(&serde_json::json!({"files":paths,"version":"1"})).unwrap();
        let evidence = manifest_files(&manifest, document, Some("1")).unwrap();
        assert_eq!(evidence.names.len(), MAX_FILES);
        assert!(!evidence.names.contains(&"z/run.py".to_string()));
        let (scripts, nested) = evidence.findings("example");
        assert_eq!(scripts.detected(), Some(true));
        assert_eq!(nested.detected(), Some(true));
    }

    #[test]
    fn manifest_requires_matching_version_and_document_before_listing_safe_paths() {
        let document = b"sample";
        let manifest = serde_json::json!({
            "version": "1.1.0",
            "files": [
                {"path": DOCUMENT, "sha256": format!("{:x}", Sha256::digest(document))},
                {"path": "example/input.csv", "sha256": "1"},
                {"path": "../sibling.md", "sha256": "2"},
                {"path": "bad\u{202e}name", "sha256": "3"},
                {"path": "example/input.csv", "sha256": "1"}
            ]
        });
        let bytes = serde_json::to_vec(&manifest).unwrap();
        let files = manifest_files(&bytes, document, None).unwrap();
        assert_eq!(files.names, [DOCUMENT, "example/input.csv"]);
        let (scripts, nested) = files.findings("example");
        assert_eq!(scripts.detected(), None);
        assert_eq!(nested.detected(), None);
        assert!(manifest_files(&bytes, document, Some("2.0.0")).is_none());
        assert!(manifest_files(&bytes, b"different", None).is_none());
        assert!(manifest_files(b"{}", document, None).is_none());
    }
}
