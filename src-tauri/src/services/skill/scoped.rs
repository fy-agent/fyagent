//! A plan only describes one SKILL.md. The native writer re-opens the
//! selected installation, verifies identity and applies the claim once.
use super::{deepseek_harness as dsh, omp};
use crate::{
    scoped_assignment::{
        self as ledger, Entry, Intent, Kind, Observation, Preview, Product, Readback, Status,
    },
    AppError, Database,
};
use serde::Deserialize;

pub struct SkillFile<'a> {
    /// Current bytes and identity of the *personal* file only.
    pub current: Option<(&'a str, &'a str)>,
    pub source: &'a str,
    /// Supplied by the native directory reader after verifying that a
    /// withdrawal cannot remove any companion files.
    pub single_file: bool,
}

pub struct SkillPlan {
    pub preview: Preview,
    pub intent: Intent,
    pub name: String,
}

fn invalid() -> AppError {
    AppError::Config("无法核对技能和当前环境，请重新读取后再试。".into())
}

fn plan(
    db: &Database,
    native: &Observation<'_>,
    file: &SkillFile<'_>,
    readback: Readback,
    intent: Intent,
) -> Result<SkillPlan, AppError> {
    if native.kind != Kind::Skill
        || !file.single_file
        || file.source.len() > 1024 * 1024
        || file.source.contains('\0')
        || native.source_digest != omp::sha256_hex(file.source.as_bytes())
    {
        return Err(invalid());
    }
    let entry = match (file.current, readback) {
        (None, Readback::Absent) => Entry::Absent,
        (None, Readback::Shared) => Entry::Shared,
        (Some((bytes, identity)), Readback::Effective) if bytes == file.source => {
            Readback::Effective.entry(native.source_digest, Some(identity))
        }
        (_, Readback::Unknown) => Entry::Unknown,
        _ => Entry::Conflict,
    };
    if entry != native.entry {
        return Err(invalid());
    }
    Ok(SkillPlan {
        preview: ledger::preview(db, native, intent)?,
        intent,
        name: native.resource_id.to_owned(),
    })
}

impl SkillPlan {
    /// A plan with any other outcome must never schedule a write.
    pub fn ready(&self) -> bool {
        self.preview.status == Status::Ready
    }
}

pub fn plan_omp_skill(
    db: &Database,
    native: &Observation<'_>,
    file: &SkillFile<'_>,
    target: &omp::OmpTarget<'_>,
    observed: &omp::OmpSkillEffect,
    intent: Intent,
) -> Result<SkillPlan, AppError> {
    if native.product != Product::Omp
        || target.profile != native.environment
        || target.version != native.version
        || target.skill_dir != native.resource_id
    {
        return Err(invalid());
    }
    let path = omp::resolve_personal_path(target).map_err(|_| invalid())?;
    let (name, digest) =
        omp::parse_target_skill(target.skill_dir, file.source).map_err(|_| invalid())?;
    if name != target.skill_dir || digest != native.source_digest {
        return Err(invalid());
    }
    match observed {
        omp::OmpSkillEffect::Absent(p) if p != &path => return Err(invalid()),
        omp::OmpSkillEffect::EffectivePersonal(s)
            if s.name != name
                || s.file_path != path
                || s.source != "native:user"
                || s.digest != digest =>
        {
            return Err(invalid())
        }
        omp::OmpSkillEffect::AlreadyReadable(s) if s.digest != digest => return Err(invalid()),
        _ => (),
    }
    plan(db, native, file, observed.into(), intent)
}

#[derive(Deserialize)]
struct Frontmatter {
    name: String,
    description: String,
}

fn harness_document<'a>(source: &'a str, id: &str) -> Option<&'a str> {
    // DeepSeek Harness 0.3.0-rc.4, skills/name and the SKILL.md header.
    if id.is_empty()
        || id.len() > 255
        || id.starts_with('-')
        || id.ends_with('-')
        || id.contains("--")
        || !id
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        || !crate::omp_config::profile::is_valid_profile(id)
        || source.len() > 1024 * 1024
    {
        return None;
    }
    let open = source.split_once('\n')?;
    if open.0.trim_end_matches('\r') != "---" {
        return None;
    }
    let mut body = open.1;
    let mut len = 0;
    while let Some((line, rest)) = body.split_once('\n') {
        if line.trim_end_matches('\r') == "---" {
            let meta: Frontmatter = serde_yaml::from_str(&open.1[..len]).ok()?;
            return (meta.name == id
                && !meta.description.trim().is_empty()
                && !rest.trim().is_empty())
            .then_some(rest.trim());
        }
        len += line.len() + 1;
        body = rest;
    }
    None
}

pub fn plan_harness_skill(
    db: &Database,
    native: &Observation<'_>,
    file: &SkillFile<'_>,
    desktop: dsh::DesktopLocation,
    loaded: Result<dsh::UpstreamSkill<'_>, dsh::LookupError>,
    intent: Intent,
) -> Result<SkillPlan, AppError> {
    // UserDsh is shared by desktop profiles. It must not become a separate
    // write to each profile or an unconfirmed CLI installation.
    if native.product != Product::DeepSeekDesktop
        || desktop != dsh::DesktopLocation::Confirmed
        || native.environment != "user-dsh"
    {
        return Err(invalid());
    }
    let expected = harness_document(file.source, native.resource_id).ok_or_else(invalid)?;
    let check = dsh::verify_loaded_skill(desktop, expected, loaded);
    plan(db, native, file, check.into(), intent)
}

#[cfg(test)]
mod tests {
    use super::*;
    use ledger::{Authority, Status};

    #[test]
    fn scoped_assignment_skill_plans_require_an_exact_single_file_and_native_lookup() {
        let db = Database::memory().unwrap();
        db.ensure_route_incarnation().unwrap();
        let text = "---\nname: sample\ndescription: local\n---\nFirst.\n";
        let digest = omp::sha256_hex(text.as_bytes());
        let mut obs = Observation {
            product: Product::Omp,
            kind: Kind::Skill,
            version: "19.8.0",
            installation: "installation",
            account: "local",
            environment: "work",
            root_identity: "dir-1",
            resource_id: "sample",
            source_digest: &digest,
            revision: "missing",
            entry: Entry::Absent,
            authority: Authority {
                read: true,
                assign: true,
                withdraw: true,
            },
        };
        let file = SkillFile {
            current: None,
            source: text,
            single_file: true,
        };
        let target = omp::OmpTarget {
            version: "19.8.0",
            profile: "work",
            agent_dir: "/tmp/fixture/.omp/profiles/work/agent",
            skill_dir: "sample",
        };
        let effect =
            omp::evaluate_omp_skill(&target, text, None, r#"{"skills":[]}"#, &Default::default())
                .unwrap();
        assert!(
            plan_omp_skill(&db, &obs, &file, &target, &effect, Intent::Assign)
                .unwrap()
                .ready()
        );
        assert!(
            plan_omp_skill(&db, &obs, &file, &target, &effect, Intent::Withdraw)
                .unwrap()
                .preview
                .status
                == Status::Blocked
        );
        obs.environment = "other";
        assert!(plan_omp_skill(&db, &obs, &file, &target, &effect, Intent::Assign).is_err());
        obs.product = Product::DeepSeekDesktop;
        obs.version = "0.3.0-rc.4";
        obs.environment = "user-dsh";
        let missing = Err(dsh::LookupError::NotFound);
        assert!(plan_harness_skill(
            &db,
            &obs,
            &file,
            dsh::DesktopLocation::NonDesktopRuntime,
            missing,
            Intent::Assign
        )
        .is_err());
        assert!(plan_harness_skill(
            &db,
            &obs,
            &file,
            dsh::DesktopLocation::Confirmed,
            missing,
            Intent::Assign
        )
        .unwrap()
        .ready());
        let shared = Ok(dsh::UpstreamSkill {
            source: Some("project-dsh"),
            content: Some("First."),
        });
        obs.entry = Entry::Shared;
        let plan = plan_harness_skill(
            &db,
            &obs,
            &file,
            dsh::DesktopLocation::Confirmed,
            shared,
            Intent::Assign,
        )
        .unwrap();
        assert_eq!(plan.preview.status, Status::Shared);
    }
}
