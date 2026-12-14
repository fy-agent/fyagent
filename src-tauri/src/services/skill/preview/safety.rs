//! Evidence for a read-only preview. Never a substitute for inspecting the installed files.
//! SHA-256 v1 uses length-prefixed fields and lowercase hex for nested digests. Source
//! coordinates include the adapter and requested version, then the resolved Git commit
//! and directory for a pinned tree. Content binds the raw SKILL.md digest to the
//! byte-sorted relative paths, Git modes and object IDs of that tree. No file is run.
use super::{display_label, validate_directory};
use regex::Regex;
use serde::Serialize;
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::{collections::BTreeMap, sync::LazyLock};

#[derive(Debug, Default)]
pub(crate) struct Finding(Option<bool>);

impl Finding {
    fn from_index(detected: bool, complete: bool) -> Self {
        Self((detected || complete).then_some(detected))
    }

    /// Some(false) only covers filenames and explicit references in the root document.
    pub(crate) fn detected(&self) -> Option<bool> {
        self.0
    }
}

impl Serialize for Finding {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(match self.detected() {
            Some(true) => "detected",
            Some(false) => "not_listed",
            None => "unknown",
        })
    }
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Safety {
    pub(crate) source_digest: String,
    pub(crate) content_digest: Option<String>,
    pub(crate) document_digest: Option<String>,
    pub(crate) scripts: Finding,
    pub(crate) nested_skills: Finding,
    coverage: &'static str,
    declared_data: Option<String>,
}

// Each string is its u64 big-endian UTF-8 byte length followed by the exact bytes.
// Keep slash-separated path case and Unicode unchanged; never use display labels.
fn fields(hash: &mut Sha256, values: &[&str]) {
    for value in values {
        hash.update((value.len() as u64).to_be_bytes());
        hash.update(value.as_bytes());
    }
}

fn digest(values: &[&str]) -> String {
    let mut hash = Sha256::new();
    fields(&mut hash, values);
    format!("{:x}", hash.finalize())
}

#[derive(Debug, Default)]
pub(crate) struct ObservedFiles {
    pub(crate) names: Vec<String>,
    scripts: bool,
    nested: bool,
    tree: Option<(String, String, String)>,
}

impl ObservedFiles {
    pub(crate) fn document_only() -> Self {
        Self {
            names: vec!["SKILL.md".into()],
            ..Self::default()
        }
    }

    pub(crate) fn observe(&mut self, path: &str, executable: bool) {
        self.scripts |= executable
            || path.rsplit_once('.').is_some_and(|(_, extension)| {
                matches!(
                    extension.to_ascii_lowercase().as_str(),
                    "sh" | "py" | "js" | "mjs" | "cjs" | "ps1" | "bat" | "cmd" | "bash"
                )
            });
        self.nested |= path.contains('/')
            && path
                .rsplit('/')
                .next()
                .is_some_and(|s| s.eq_ignore_ascii_case("SKILL.md"));
    }

    pub(crate) fn findings(&self, text: &str) -> (Finding, Finding) {
        static REFERENCES: LazyLock<Regex> = LazyLock::new(|| {
            // Markdown emphasis and Chinese prose may touch a command name.
            // Do not treat a hyphenated word such as "add-on" as a subcommand.
            Regex::new(concat!(
                r"(?im)(?:[/\\]skill\.md\b|skills?://",
                r"|(?:^|[^\w.-]|\p{Han})_*npx\s+skills\s+(?:add|install)(?:$|[^\w.-])",
                r"|^\s*(?:skills|nested[-_]?skills|required[-_]?skills)\s*:)",
            ))
            .unwrap()
        });
        (
            Finding::from_index(self.scripts, self.tree.is_some()),
            Finding::from_index(
                self.nested || REFERENCES.is_match(text),
                self.tree.is_some(),
            ),
        )
    }

    // The caller has checked the commit's recursive tree ID and truncated=false.
    // Git supplies object IDs, not file bytes. This hash commits to the index only.
    pub(crate) fn pin_tree<'a>(
        &mut self,
        revision: &str,
        directory: &str,
        entries: impl Iterator<Item = (&'a str, &'a str, &'a str, &'a str)>,
    ) {
        let object_id = |id: &str| {
            id.len() == 40
                && id.bytes().all(|b| b.is_ascii_hexdigit())
                && id.bytes().any(|c| c != b'0')
        };
        let mut valid = object_id(revision);
        let mut sorted = BTreeMap::new();
        let mut folded = std::collections::BTreeSet::new();
        for (path, kind, mode, sha) in entries {
            if path.is_empty() || validate_directory(path).is_err() {
                valid = false;
                continue;
            }
            if kind == "blob" {
                self.observe(path, mode == "100755");
            }
            valid &= matches!(
                (kind, mode),
                ("blob", "100644" | "100755") | ("tree", "040000")
            ) && object_id(sha)
                && !path.split('/').any(|s| s.ends_with([' ', '.']))
                && folded.insert(path.to_lowercase());
            sorted.insert(path, (mode, sha));
        }
        if !valid || !matches!(sorted.get("SKILL.md"), Some(("100644" | "100755", _))) {
            return;
        }
        let mut hash = Sha256::new();
        fields(&mut hash, &["fyagent.skill.git-index.v1"]);
        let mut directories = std::collections::BTreeSet::new();
        for (path, (mode, sha)) in &sorted {
            if let Some((parent, _)) = path.rsplit_once('/') {
                if !matches!(sorted.get(parent), Some(("040000", _))) {
                    return;
                }
                directories.remove(parent);
            }
            if *mode == "040000" {
                directories.insert(*path);
            }
            fields(&mut hash, &[path, mode, &sha.to_ascii_lowercase()]);
        }
        if directories.is_empty() {
            self.tree = Some((
                revision.to_ascii_lowercase(),
                directory.to_string(),
                format!("{:x}", hash.finalize()),
            ));
        }
    }
}

impl Safety {
    pub(super) fn source(kind: &str, coordinates: &[&str]) -> Self {
        let mut hash = Sha256::new();
        fields(&mut hash, &["fyagent.skill.source.v1", kind]);
        fields(&mut hash, coordinates);
        Self {
            source_digest: format!("{:x}", hash.finalize()),
            coverage: "summary",
            document_digest: None,
            content_digest: None,
            scripts: Finding::default(),
            nested_skills: Finding::default(),
            declared_data: None,
        }
    }

    pub(super) fn header(&mut self, header: &Value) {
        for section in [header, &header["metadata"]] {
            for key in ["data-access", "data_access", "dataAccess"] {
                let claim = &section[key];
                let text = if let Some(list) = claim.as_array() {
                    list.iter()
                        .map(Value::as_str)
                        .collect::<Option<Vec<_>>>()
                        .map(|items| items.join("、"))
                } else {
                    claim.as_str().map(str::to_owned)
                };
                if let Some(text) = display_label(text.as_deref()) {
                    self.declared_data = Some(text);
                    return;
                }
            }
        }
    }

    pub(super) fn document(&mut self, bytes: &[u8], text: &str, files: &ObservedFiles) {
        let doc = format!("{:x}", Sha256::digest(bytes));
        if let Some((revision, directory, index)) = &files.tree {
            self.source_digest = digest(&[
                "fyagent.skill.pinned.v1",
                &self.source_digest,
                revision,
                directory,
            ]);
            self.content_digest = Some(digest(&["fyagent.skill.content.v1", index, &doc]));
            self.coverage = "tree";
        } else {
            self.coverage = "document";
        }
        self.document_digest = Some(doc);
        (self.scripts, self.nested_skills) = files.findings(text);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const REV: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
    const DOC: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
    const OTHER: &str = "cccccccccccccccccccccccccccccccccccccccc";
    type Entry<'a> = (&'a str, &'a str, &'a str, &'a str);
    const ROOT: Entry = ("SKILL.md", "blob", "100644", DOC);
    const EXTRA: Entry = ("run.sh", "blob", "100644", OTHER);

    fn inspect(entries: &[Entry], revision: &str, directory: &str, body: &str) -> Safety {
        let mut files = ObservedFiles::default();
        files.pin_tree(revision, directory, entries.iter().copied());
        let mut summary = Safety::source("skills_sh", &["org/repo", "main", "tool"]);
        summary.document(body.as_bytes(), body, &files);
        summary
    }

    #[test]
    fn safety_digest_binds_resolved_origin_mode_path_object_and_raw_document() {
        let base = inspect(&[ROOT, EXTRA], REV, "a", "doc");
        // Independent vectors fix the framing, domains and sorting across versions.
        assert_eq!(
            base.source_digest,
            "d6e46d34543303a048d34a92811ce1f67b1d592534ca61930b855cc6a54ee52d"
        );
        assert_eq!(
            base.content_digest.as_deref(),
            Some("87cb100e6b52012b6fc4778e75b4f1c6e22383d5b7d958418834e14995f9b2c4")
        );
        assert_eq!(base.scripts.detected(), Some(true));
        assert_eq!(base.nested_skills.detected(), Some(false));
        let reordered = inspect(&[EXTRA, ROOT], REV, "a", "doc");
        assert_eq!(base.source_digest, reordered.source_digest);
        assert_eq!(base.content_digest, reordered.content_digest);
        for changed in [
            inspect(&[ROOT, EXTRA], OTHER, "a", "doc"),
            inspect(&[ROOT, EXTRA], REV, "b", "doc"),
        ] {
            assert_ne!(base.source_digest, changed.source_digest);
            assert_eq!(base.content_digest, changed.content_digest);
        }
        for changed in [
            inspect(&[ROOT, ("run.sh", "blob", "100644", REV)], REV, "a", "doc"),
            inspect(
                &[ROOT, ("run.sh", "blob", "100755", OTHER)],
                REV,
                "a",
                "doc",
            ),
            inspect(
                &[ROOT, ("new.sh", "blob", "100644", OTHER)],
                REV,
                "a",
                "doc",
            ),
            inspect(&[ROOT, EXTRA], REV, "a", "doc\r\n"),
        ] {
            assert_eq!(base.source_digest, changed.source_digest);
            assert_ne!(base.content_digest, changed.content_digest);
            assert!(changed.content_digest.is_some());
        }
    }

    #[test]
    fn safety_ambiguous_or_unresolved_entries_never_claim_coverage() {
        for row in [
            ROOT,
            ("skill.md", "blob", "100644", DOC),
            ("missing/tag", "blob", "100644", DOC),
            ("unread", "tree", "040000", DOC),
            ("bad", "blob", "100644", ""),
            ("redirect", "blob", "120000", DOC),
            ("module", "commit", "160000", DOC),
            ("../outside", "blob", "100644", DOC),
            ("name\u{202e}", "blob", "100644", DOC),
        ] {
            let result = inspect(&[ROOT, row], REV, "a", "doc");
            assert_eq!(result.coverage, "document", "{row:?}");
            assert!(result.content_digest.is_none());
            assert!(result.scripts.detected().is_none());
            assert!(result.nested_skills.detected().is_none());
        }
        assert!(inspect(&[ROOT], "main", "a", "doc")
            .content_digest
            .is_none());
    }

    #[test]
    fn safety_inline_skill_commands_are_references_not_local_scripts() {
        for text in [
            "请先执行 `npx skills add example`。",
            "`npx skills install example`",
            "**npx skills add example**",
            "_npx skills add example_",
            "执行npx skills install example",
        ] {
            let summary = inspect(&[ROOT], REV, "a", text);
            assert_eq!(summary.nested_skills.detected(), Some(true), "{text}");
            assert_eq!(summary.scripts.detected(), Some(false));
        }
        for text in [
            "npx skills add-on",
            "npx skills install-helper",
            "my_npx skills add example",
            "other-npx skills install example",
        ] {
            let summary = inspect(&[ROOT], REV, "a", text);
            assert_eq!(summary.nested_skills.detected(), Some(false), "{text}");
        }
        let notes = inspect(
            &[ROOT, ("deploy.sh.md", "blob", "100644", OTHER)],
            REV,
            "a",
            "Read about run.py, run.ps1, mynpx skills add and npx skills address.",
        );
        assert_eq!(notes.scripts.detected(), Some(false));
        assert_eq!(notes.nested_skills.detected(), Some(false));
    }

    #[test]
    fn safety_nested_tree_retains_positive_findings_even_when_incomplete() {
        let dir = ("tools", "tree", "040000", OTHER);
        let child = ("tools/Skill.md", "blob", "100644", DOC);
        for name in ["tools/run.PS1", "tools/do.CmD", "tools/run.mJS"] {
            let script = (name, "blob", "100644", OTHER);
            let complete = inspect(&[ROOT, dir, script, child], REV, "a", "doc");
            assert_eq!(complete.scripts.detected(), Some(true));
            assert_eq!(complete.nested_skills.detected(), Some(true));
            assert!(complete.content_digest.is_some());
            let partial = inspect(&[ROOT, script], REV, "a", "doc");
            assert!(partial.content_digest.is_none());
            assert_eq!(partial.scripts.detected(), Some(true));
            assert_eq!(partial.nested_skills.detected(), None);
        }
        let partial = inspect(&[ROOT, child], REV, "a", "doc");
        assert_eq!(partial.scripts.detected(), None);
        assert_eq!(partial.nested_skills.detected(), Some(true));
    }

    #[test]
    fn safety_detects_executable_modes_and_explicit_nested_references() {
        for (name, mode) in [
            ("run", "100755"),
            ("run.PY", "100644"),
            ("run.js", "100644"),
            ("run.sh", "100644"),
        ] {
            let result = inspect(&[ROOT, (name, "blob", mode, OTHER)], REV, "a", "doc");
            assert_eq!(result.scripts.detected(), Some(true));
        }
        for body in [
            "Use skill://other",
            "npx skills add example",
            "nested_skills: [other]",
            "read ../helper/SKILL.md",
        ] {
            let result = inspect(&[ROOT], REV, "a", body);
            assert_eq!(result.nested_skills.detected(), Some(true));
            assert_eq!(result.scripts.detected(), Some(false));
        }
    }
}
