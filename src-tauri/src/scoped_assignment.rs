//! Native-only single-resource assignments. The trusted adapter obtains the
//! installation, account, directory identity and permissions. No IPC command
//! deserializes an observation, an operation, a file path or an approval.
pub use crate::services::external_agents::assignment::{
    apply, preview, reconcile, Authority, Entry, Intent, Kind, Observation, Preview, Product,
    Receipt, Status, WriteOutcome,
};

pub mod omp_skill {
    pub use crate::services::skill::omp::*;
    pub use crate::services::skill::scoped::{plan_omp_skill, SkillFile, SkillPlan};
}

pub mod omp_tool {
    pub use crate::mcp::omp::*;
    pub use crate::mcp::omp_edit::*;
    pub use crate::omp_config::assignment::{
        apply_current, preview_current, verify_current, CurrentOmp, PersonalPlan, PersonalUndo,
    };
}

pub mod harness_skill {
    pub use crate::services::skill::deepseek_harness::*;
    pub use crate::services::skill::scoped::{plan_harness_skill, SkillFile, SkillPlan};
}

pub mod harness_tool {
    pub use crate::mcp::deepseek_assignment::*;
    pub use crate::mcp::deepseek_edit::*;
    pub use crate::mcp::deepseek_harness::*;
}

/// Combine program readback with the identity of the file actually inspected.
/// Discovery, saved configuration, loading, and effective use are distinct.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Readback {
    Absent,
    Shared,
    Conflict,
    Unknown,
    Stored,
    Effective,
}

impl Readback {
    pub fn entry<'a>(self, digest: &'a str, identity: Option<&'a str>) -> Entry<'a> {
        match (self, identity) {
            (Self::Absent, None) => Entry::Absent,
            (Self::Shared, None) => Entry::Shared,
            (Self::Conflict, _) | (Self::Shared | Self::Absent, Some(_)) => Entry::Conflict,
            (Self::Effective | Self::Stored, Some(file))
                if !file.trim().is_empty() && !digest.trim().is_empty() =>
            {
                Entry::Personal {
                    digest,
                    identity: file,
                    effective: self == Self::Effective,
                }
            }
            _ => Entry::Unknown,
        }
    }
}

impl From<&omp_skill::OmpSkillEffect> for Readback {
    fn from(effect: &omp_skill::OmpSkillEffect) -> Self {
        use omp_skill::OmpSkillEffect::*;
        match effect {
            Absent(_) => Self::Absent,
            EffectivePersonal(_) => Self::Effective,
            AlreadyReadable(_) => Self::Shared,
            OccupiedByOther(_) | PersonalConflict(_) | Shadowed { .. } => Self::Conflict,
        }
    }
}

impl From<omp_tool::Stage> for Readback {
    fn from(stage: omp_tool::Stage) -> Self {
        match stage {
            omp_tool::Stage::Absent => Self::Absent,
            omp_tool::Stage::ConfigSaved | omp_tool::Stage::Loaded => Self::Stored,
            omp_tool::Stage::Queried => Self::Effective,
        }
    }
}

impl From<harness_skill::SkillCheck> for Readback {
    fn from(check: harness_skill::SkillCheck) -> Self {
        use harness_skill::{DesktopLocation, LoadStatus::*, VersionMatch};
        if check.desktop != DesktopLocation::Confirmed {
            return Self::Unknown;
        }
        match check.status {
            Applied if check.is_applied() => Self::Effective,
            NotFound => Self::Absent,
            CrossEnvShared(VersionMatch::Same)
            | Shadowed(VersionMatch::Same)
            | OtherSource(VersionMatch::Same) => Self::Shared,
            Applied | UnconfirmedDesktop | LookupFailed(_) => Self::Unknown,
            VersionMismatch | Shadowed(_) | OtherSource(_) | CrossEnvShared(_) => Self::Conflict,
        }
    }
}

impl From<harness_tool::Verdict> for Readback {
    fn from(verdict: harness_tool::Verdict) -> Self {
        use harness_tool::Verdict::*;
        match verdict {
            Receipt | Requeried => Self::Effective,
            Withdrawn => Self::Absent,
            PendingReopen => Self::Stored,
            Protected(_) | HandEdited => Self::Conflict,
            UnconfirmedDesktop | RequeryAfterDisconnect | WholeTableForbidden | Blocked => {
                Self::Unknown
            }
        }
    }
}
