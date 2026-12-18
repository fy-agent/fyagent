//! Read-only DeepSeek Harness skill precedence and loaded-version verification adapter.
//! Upstream: `deepseek-ai/deepseek-harness` @ `9e7a0955611d0ce6ad198b8b750cbb90ee1d120b`
//! (`0.3.0-rc.4`, MIT, Copyright (c) 2026 DeepSeek): `SOURCE_RANKS` & `SkillErrorCode`.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DesktopLocation {
    Confirmed,
    NonDesktopRuntime,
    Unlocated,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
#[repr(u16)]
pub enum SkillSource {
    ProjectDsh = 100,
    ProjectAgents = 200,
    Custom = 300,
    UserDsh = 400,
    UserAgents = 500,
    Bundled = 600,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SharingScope {
    Project,
    DshProfiles,
    CrossEnv,
    Bundled,
}

impl SkillSource {
    pub fn parse(raw: &str) -> Option<Self> {
        match raw {
            "project-dsh" => Some(Self::ProjectDsh),
            "project-agents" => Some(Self::ProjectAgents),
            "custom" => Some(Self::Custom),
            "user-dsh" => Some(Self::UserDsh),
            "user-agents" => Some(Self::UserAgents),
            "bundled" => Some(Self::Bundled),
            _ => None,
        }
    }

    pub const fn rank(self) -> u16 {
        self as u16
    }

    pub const fn sharing(self) -> SharingScope {
        match self {
            Self::ProjectDsh => SharingScope::Project,
            Self::UserDsh => SharingScope::DshProfiles,
            Self::ProjectAgents | Self::UserAgents | Self::Custom => SharingScope::CrossEnv,
            Self::Bundled => SharingScope::Bundled,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VersionMatch {
    Same,
    Different,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LookupError {
    NotFound,
    NotModelInvocable,
    InvalidDefinition,
    ReadFailed,
    ProbeFailed,
}

impl LookupError {
    pub fn from_upstream_code(code: &str) -> Self {
        match code {
            "SKILL_NOT_FOUND" => Self::NotFound,
            "SKILL_NOT_MODEL_INVOCABLE" => Self::NotModelInvocable,
            "SKILL_INVALID_DEFINITION" => Self::InvalidDefinition,
            "SKILL_READ_FAILED" => Self::ReadFailed,
            _ => Self::ProbeFailed,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct UpstreamSkill<'a> {
    pub source: Option<&'a str>,
    pub content: Option<&'a str>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LoadStatus {
    Applied,
    UnconfirmedDesktop,
    Shadowed(VersionMatch),
    VersionMismatch,
    CrossEnvShared(VersionMatch),
    OtherSource(VersionMatch),
    NotFound,
    LookupFailed(LookupError),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SkillCheck {
    pub desktop: DesktopLocation,
    pub source: Option<SkillSource>,
    pub sharing: Option<SharingScope>,
    pub status: LoadStatus,
}

impl SkillCheck {
    pub fn is_applied(self) -> bool {
        self.desktop == DesktopLocation::Confirmed && self.status == LoadStatus::Applied
    }
}

pub fn verify_loaded_skill(
    desktop: DesktopLocation,
    expected: &str,
    lookup: Result<UpstreamSkill<'_>, LookupError>,
) -> SkillCheck {
    use {LoadStatus::*, SkillSource::*, VersionMatch::*};
    let (source, status) = match lookup {
        Err(LookupError::NotFound) => (None, NotFound),
        Err(err) => (None, LookupFailed(err)),
        Ok(s) => match (s.source, s.content) {
            (None, None) => (None, NotFound),
            (Some(raw), Some(body)) if !raw.is_empty() && raw.trim() == raw => {
                let src = SkillSource::parse(raw);
                let ok = !expected.trim().is_empty() && body == expected;
                let ver = if ok { Same } else { Different };
                let status = match src {
                    Some(ProjectDsh | ProjectAgents | Custom) => Shadowed(ver),
                    Some(UserDsh) if ver == Different => VersionMismatch,
                    Some(UserDsh) if desktop == DesktopLocation::Confirmed => Applied,
                    Some(UserDsh) => UnconfirmedDesktop,
                    Some(UserAgents) => CrossEnvShared(ver),
                    Some(Bundled) | None => OtherSource(ver),
                };
                (src, status)
            }
            _ => (None, LookupFailed(LookupError::InvalidDefinition)),
        },
    };
    SkillCheck {
        desktop,
        source,
        sharing: source.map(SkillSource::sharing),
        status,
    }
}
