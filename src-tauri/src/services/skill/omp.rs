//! Read-only OMP 19.8.0 (`can1357/oh-my-pi` `v19.8.0`, MIT) skill adapter.
//! Pure core: zero command execution, zero filesystem writes, zero UI wiring.

use crate::omp_config::profile::is_valid_profile;
use serde::Deserialize;
use serde_yaml::{Mapping, Value as Yaml};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Deserialize)]
struct SkillList {
    skills: Vec<ListedSkill>,
}
#[derive(Deserialize)]
struct ListedSkill {
    name: String,
    description: String,
    #[serde(rename = "filePath")]
    file_path: String,
    source: String,
    hide: bool,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OmpResolvedSkill {
    pub name: String,
    pub source: String,
    pub file_path: String,
    pub digest: String,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OmpSkillStop {
    UnsupportedVersion,
    InvalidTarget,
    InvalidSkill,
    MalformedInput,
    SourceDisabled,
    MissingFileEvidence,
    ReadbackMismatch,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OmpSkillEffect {
    Absent(String),
    EffectivePersonal(OmpResolvedSkill),
    Shadowed {
        winner: OmpResolvedSkill,
        alias: Option<String>,
    },
    AlreadyReadable(OmpResolvedSkill),
    OccupiedByOther(OmpResolvedSkill),
    PersonalConflict(OmpResolvedSkill),
}
#[derive(Debug, Clone, Copy)]
pub struct OmpTarget<'a> {
    pub version: &'a str,
    pub profile: &'a str,
    pub agent_dir: &'a str,
    pub skill_dir: &'a str,
}

pub fn sha256_hex(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}
pub fn parse_omp_read_path(stdout: &str) -> Option<&str> {
    stdout
        .lines()
        .next()?
        .trim()
        .strip_prefix("[Skill file:")?
        .strip_suffix(']')
        .map(str::trim)
        .filter(|p| !p.is_empty())
}
fn norm(p: &str) -> String {
    let path = if p.as_bytes().get(1) == Some(&b':') {
        p.replace('\\', "/")
    } else {
        p.to_owned()
    };
    path.trim_end_matches('/').to_string()
}
fn parse_list(list_json: &str) -> Result<Vec<ListedSkill>, OmpSkillStop> {
    let list: SkillList =
        serde_json::from_str(list_json).map_err(|_| OmpSkillStop::MalformedInput)?;
    let mut seen = BTreeSet::new();
    if list.skills.iter().any(|s| {
        s.name.trim().is_empty()
            || s.file_path.is_empty()
            || s.source.trim().is_empty()
            || !seen.insert(&s.name)
            || (matches!(
                s.source.as_str(),
                "native:user" | "native:project" | "custom:user"
            ) && s.description.trim().is_empty())
    }) {
        return Err(OmpSkillStop::MalformedInput);
    }
    Ok(list.skills)
}
pub fn canonical_skill_count(list_json: &str) -> Result<usize, OmpSkillStop> {
    Ok(parse_list(list_json)?
        .iter()
        .filter(|s| !s.name.contains('/'))
        .count())
}
pub fn resolve_personal_path(t: &OmpTarget<'_>) -> Result<String, OmpSkillStop> {
    if !matches!(t.version.trim(), "19.8.0" | "omp/19.8.0") {
        return Err(OmpSkillStop::UnsupportedVersion);
    }
    let root = norm(t.agent_dir);
    let abs = (root.starts_with('/') && !root.starts_with("//"))
        || matches!(root.as_bytes(), [b'A'..=b'Z' | b'a'..=b'z', b':', b'/', ..]);

    let segs: Vec<&str> = root.split('/').filter(|s| !s.is_empty()).collect();
    let tail = segs.len().checked_sub(3).map(|i| &segs[i..]);
    let prof_ok = if t.profile == "default" {
        !matches!(tail, Some(["profiles", _, "agent"]))
    } else {
        tail == Some(&["profiles", t.profile, "agent"])
    };
    let dir_ok = is_valid_profile(t.skill_dir);
    if root.contains("//")
        || t.agent_dir.contains("//")
        || root.contains('\\')
        || !is_valid_profile(t.profile)
        || !abs
        || !prof_ok
        || !dir_ok
        || segs.iter().any(|s| {
            matches!(*s, "." | "..")
                || [".pi", ".agents", ".agent"]
                    .iter()
                    .any(|x| s.eq_ignore_ascii_case(x))
        })
        || matches!(
            segs.last().copied(),
            None | Some("skills" | "managed-skills")
        )
    {
        return Err(OmpSkillStop::InvalidTarget);
    }
    Ok(format!("{root}/skills/{}/SKILL.md", t.skill_dir))
}
pub fn parse_target_skill(skill_dir: &str, md: &str) -> Result<(String, String), OmpSkillStop> {
    let rest = md.strip_prefix('\u{feff}').unwrap_or(md);
    let rest = rest
        .strip_prefix("---\n")
        .or_else(|| rest.strip_prefix("---\r\n"))
        .ok_or(OmpSkillStop::InvalidSkill)?;
    let (mut off, mut yaml) = (0, None);
    for line in rest.split('\n') {
        if line.trim_end_matches('\r') == "---" {
            yaml = Some(&rest[..off]);
            break;
        }
        off += line.len() + 1;
    }
    let map: Mapping = serde_yaml::from_str(yaml.ok_or(OmpSkillStop::InvalidSkill)?)
        .map_err(|_| OmpSkillStop::InvalidSkill)?;
    if map.get("enabled").and_then(Yaml::as_bool) == Some(false)
        || map
            .get("description")
            .and_then(Yaml::as_str)
            .is_none_or(|d| d.trim().is_empty())
    {
        return Err(OmpSkillStop::InvalidSkill);
    }
    let bare = match map.get("name") {
        None | Some(Yaml::Null) => skill_dir.to_string(),
        Some(Yaml::String(s)) if s.trim().is_empty() => skill_dir.to_string(),
        Some(Yaml::String(s)) if !s.contains(['/', '\\']) => s.trim().to_string(),
        _ => return Err(OmpSkillStop::InvalidSkill),
    };
    if !is_valid_profile(&bare) {
        return Err(OmpSkillStop::InvalidSkill);
    }
    Ok((bare, sha256_hex(md.as_bytes())))
}
pub fn evaluate_omp_skill(
    target: &OmpTarget<'_>,
    target_md: &str,
    read_result: Option<&str>,
    list_json: &str,
    files: &BTreeMap<String, Vec<u8>>,
) -> Result<OmpSkillEffect, OmpSkillStop> {
    let (expected_path, (bare, expected_digest), skills) = (
        resolve_personal_path(target)?,
        parse_target_skill(target.skill_dir, target_md)?,
        parse_list(list_json)?,
    );
    // Let OMP evaluate its own source settings and precedence. Never infer
    // an active skill from a file alone or enable a source during readback.
    if skills
        .iter()
        .filter(|s| norm(&s.file_path) == expected_path)
        .count()
        > 1
    {
        return Err(OmpSkillStop::MalformedInput);
    }
    let mut normalized = BTreeMap::new();
    for (path, bytes) in files {
        if normalized.insert(norm(path), bytes).is_some() {
            return Err(OmpSkillStop::MalformedInput);
        }
    }
    let bytes_of = |p: &str| normalized.get(&norm(p)).copied();
    let hit = |s: &ListedSkill| {
        bytes_of(&s.file_path)
            .ok_or(OmpSkillStop::MissingFileEvidence)
            .map(|b| OmpResolvedSkill {
                name: s.name.clone(),
                source: s.source.clone(),
                file_path: s.file_path.clone(),
                digest: sha256_hex(b),
            })
    };
    let (personal, winner) = (
        skills.iter().find(|s| norm(&s.file_path) == expected_path),
        skills.iter().find(|s| s.name == bare),
    );
    if let Some(selected) = winner {
        if selected.hide {
            return Err(OmpSkillStop::SourceDisabled);
        }
        let bytes = bytes_of(&selected.file_path).ok_or(OmpSkillStop::MissingFileEvidence)?;
        let read = read_result.ok_or(OmpSkillStop::MissingFileEvidence)?;
        let path = parse_omp_read_path(read).ok_or(OmpSkillStop::ReadbackMismatch)?;
        let (_, body) = read
            .split_once('\n')
            .ok_or(OmpSkillStop::ReadbackMismatch)?;
        if norm(path) != norm(&selected.file_path) || body.as_bytes() != bytes {
            return Err(OmpSkillStop::ReadbackMismatch);
        }
    } else if read_result.is_some() {
        return Err(OmpSkillStop::ReadbackMismatch);
    }
    if let Some(p) = personal {
        let p = hit(p)?;
        if p.digest != expected_digest {
            return Ok(OmpSkillEffect::PersonalConflict(p));
        }
        if p.name == bare && p.source == "native:user" {
            return Ok(OmpSkillEffect::EffectivePersonal(p));
        }
        if p.name != bare {
            return Ok(OmpSkillEffect::Shadowed {
                winner: hit(winner.ok_or(OmpSkillStop::SourceDisabled)?)?,
                alias: Some(p.name),
            });
        }
        return Ok(OmpSkillEffect::AlreadyReadable(p));
    }
    let disk = bytes_of(&expected_path).map(|b| sha256_hex(b));
    if let Some(d) = disk.as_ref().filter(|d| *d != &expected_digest) {
        return Ok(OmpSkillEffect::PersonalConflict(OmpResolvedSkill {
            name: bare,
            source: "native:user".into(),
            file_path: expected_path,
            digest: d.clone(),
        }));
    }
    if let Some(w) = winner {
        let w = hit(w)?;
        if w.source == "native:user" {
            return Ok(OmpSkillEffect::PersonalConflict(w));
        }
        if disk.is_some() {
            return Ok(OmpSkillEffect::Shadowed {
                winner: w,
                alias: None,
            });
        }
        return Ok(if w.digest == expected_digest {
            OmpSkillEffect::AlreadyReadable(w)
        } else {
            OmpSkillEffect::OccupiedByOther(w)
        });
    }
    disk.is_none()
        .then_some(OmpSkillEffect::Absent(expected_path))
        .ok_or(OmpSkillStop::SourceDisabled)
}
