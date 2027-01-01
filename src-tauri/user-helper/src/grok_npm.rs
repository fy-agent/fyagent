//! Closed Grok official-npm install plan.
//!
//! This module is the only owner of `@xai-official/grok` install argv,
//! registry allowlisting, and the bounded helper control payload. It is
//! pure: no process launch, filesystem, or network I/O.

use crate::grok::{
    NpmTargetBinding, GROK_NPM_PACKAGE, MAX_NORMALIZED_VERSION_BYTES, MAX_NPM_TARGET_BYTES,
};

pub const GROK_NPM_REGISTRY_ENV: &str = "GROK_NPM_REGISTRY";
pub const GROK_NPM_VERSION_ENV: &str = "GROK_NPM_VERSION";
pub const GROK_NPM_PACKAGE_INTEGRITY_ENV: &str = "GROK_NPM_PACKAGE_INTEGRITY";
pub const GROK_NPM_PLATFORM_PACKAGE_ENV: &str = "GROK_NPM_PLATFORM_PACKAGE";
pub const GROK_NPM_PLATFORM_INTEGRITY_ENV: &str = "GROK_NPM_PLATFORM_INTEGRITY";
pub const GROK_NPM_ALLOW_SCRIPTS_ENV: &str = "GROK_NPM_ALLOW_SCRIPTS";
pub const GROK_NPM_ALLOW_SCRIPTS_PACKAGE: &str = "@xai-official/grok";
pub const GROK_NPM_ALLOW_SCRIPTS_MAJOR: u32 = 12;
pub const GROK_NPM_PLAN_HEADER_BYTES: usize = 80;
pub const GROK_NPM_DEST_SLOT_BYTES: usize = 1 + MAX_NPM_TARGET_BYTES;
pub const GROK_NPM_PLAN_CONTROL_BYTES: usize =
    GROK_NPM_PLAN_HEADER_BYTES + 4 * GROK_NPM_DEST_SLOT_BYTES;
pub const GROK_NPM_PLAN_CONTROL_VERSION: u8 = 3;

pub const CLOSED_DEP_TAG_NONE: u8 = 0;
pub const CLOSED_DEP_TAG_IARNA_TOML: u8 = 1;
pub const CLOSED_DEP_IARNA_TOML_NAME: &str = "@iarna/toml";
pub const CLOSED_DEP_VERSION_MAX_BYTES: usize = 16;

const PLAN_MAGIC: [u8; 8] = *b"FYAGROKP";
const VERSION_FIELD_BYTES: usize = 32;

/// Package identity is selected by a code-owned product action, never by a URL
/// or package name from the renderer. Both products share registry/argv policy.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OfficialNpmTool {
    Grok,
    Claude,
}

impl OfficialNpmTool {
    pub const fn package(self) -> &'static str {
        match self {
            Self::Grok => GROK_NPM_PACKAGE,
            Self::Claude => crate::claude::CLAUDE_NPM_PACKAGE,
        }
    }

    pub const fn executable(self) -> &'static str {
        match self {
            Self::Grok => "grok",
            Self::Claude => "claude",
        }
    }

    pub fn current_platform_package(self) -> Option<&'static str> {
        match self {
            Self::Grok => current_platform_package(),
            Self::Claude => {
                #[cfg(target_os = "macos")]
                match std::env::consts::ARCH {
                    "aarch64" => Some("@anthropic-ai/claude-code-darwin-arm64"),
                    "x86_64" => Some("@anthropic-ai/claude-code-darwin-x64"),
                    _ => None,
                }
                #[cfg(target_os = "windows")]
                match std::env::consts::ARCH {
                    "aarch64" => Some("@anthropic-ai/claude-code-win32-arm64"),
                    "x86_64" => Some("@anthropic-ai/claude-code-win32-x64"),
                    _ => None,
                }
            }
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GrokNpmRegistry {
    Tencent,
    Huawei,
    Npmmirror,
    Npmjs,
}

impl GrokNpmRegistry {
    pub const ALL: [Self; 4] = [Self::Tencent, Self::Huawei, Self::Npmmirror, Self::Npmjs];

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Tencent => "https://mirrors.tencent.com/npm/",
            Self::Huawei => "https://repo.huaweicloud.com/repository/npm/",
            Self::Npmmirror => "https://registry.npmmirror.com/",
            Self::Npmjs => "https://registry.npmjs.org/",
        }
    }

    pub const fn host(self) -> &'static str {
        match self {
            Self::Tencent => "mirrors.tencent.com",
            Self::Huawei => "repo.huaweicloud.com",
            Self::Npmmirror => "registry.npmmirror.com",
            Self::Npmjs => "registry.npmjs.org",
        }
    }

    pub const fn path_prefix(self) -> &'static str {
        match self {
            Self::Tencent => "/npm/",
            Self::Huawei => "/repository/npm/",
            Self::Npmmirror => "/",
            Self::Npmjs => "/",
        }
    }

    pub const fn index(self) -> u8 {
        match self {
            Self::Tencent => 0,
            Self::Huawei => 1,
            Self::Npmmirror => 2,
            Self::Npmjs => 3,
        }
    }

    pub const fn from_index(index: u8) -> Option<Self> {
        match index {
            0 => Some(Self::Tencent),
            1 => Some(Self::Huawei),
            2 => Some(Self::Npmmirror),
            3 => Some(Self::Npmjs),
            _ => None,
        }
    }

    pub fn parse_allowed(url: &str) -> Option<Self> {
        let parsed = parse_https_url(url)?;
        Self::ALL
            .iter()
            .copied()
            .find(|registry| registry.matches_parsed(&parsed))
    }

    fn matches_parsed(self, parsed: &ParsedHttpsUrl<'_>) -> bool {
        parsed.host == self.host() && parsed.path == self.path_prefix()
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GrokNpmInstallPlan {
    version: String,
    registry: GrokNpmRegistry,
    package_integrity: String,
    platform_package: String,
    platform_integrity: String,
    allow_install_scripts: bool,
    dependency_name: Option<String>,
    dependency_version: Option<String>,
    reserve_budget_bytes: Option<u64>,
    npm_target: Option<NpmTargetBinding>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GrokNpmPlanError {
    Missing,
    InvalidRegistry,
    InvalidVersion,
    InvalidIntegrity,
    InvalidPlatformPackage,
    LatestForbidden,
    InvalidSize,
    UnsupportedDependency,
    ArithmeticOverflow,
}

impl GrokNpmInstallPlan {
    pub fn new(
        version: impl Into<String>,
        registry: GrokNpmRegistry,
        package_integrity: impl Into<String>,
        platform_package: impl Into<String>,
        platform_integrity: impl Into<String>,
        allow_install_scripts: bool,
    ) -> Result<Self, GrokNpmPlanError> {
        let version = version.into();
        let package_integrity = package_integrity.into();
        let platform_package = platform_package.into();
        let platform_integrity = platform_integrity.into();
        validate_exact_version(&version)?;
        if !package_integrity.is_empty() {
            validate_integrity(&package_integrity)?;
        }
        if !platform_integrity.is_empty() {
            validate_integrity(&platform_integrity)?;
        }
        if !platform_package.is_empty() {
            validate_platform_package(&platform_package)?;
        }
        Ok(Self {
            version,
            registry,
            package_integrity,
            platform_package,
            platform_integrity,
            allow_install_scripts,
            dependency_name: None,
            dependency_version: None,
            reserve_budget_bytes: None,
            npm_target: None,
        })
    }

    pub fn for_execution(
        version: impl Into<String>,
        registry: GrokNpmRegistry,
        allow_install_scripts: bool,
    ) -> Result<Self, GrokNpmPlanError> {
        Self::new(version, registry, "", "", "", allow_install_scripts)
    }

    pub fn with_allow_install_scripts(mut self, allow: bool) -> Self {
        self.allow_install_scripts = allow;
        self
    }

    pub fn with_npm_major(self, major: u32) -> Self {
        self.with_allow_install_scripts(npm_major_allows_scripts(major))
    }

    pub fn with_dependency(
        mut self,
        name: impl Into<String>,
        version: impl Into<String>,
    ) -> Result<Self, GrokNpmPlanError> {
        let name = name.into();
        let version = version.into();
        if name != CLOSED_DEP_IARNA_TOML_NAME {
            return Err(GrokNpmPlanError::UnsupportedDependency);
        }
        validate_exact_version(&version)?;
        if version.len() > CLOSED_DEP_VERSION_MAX_BYTES {
            return Err(GrokNpmPlanError::InvalidVersion);
        }
        self.dependency_name = Some(name);
        self.dependency_version = Some(version);
        Ok(self)
    }

    pub fn with_reserve_budget_bytes(mut self, budget: u64) -> Result<Self, GrokNpmPlanError> {
        if budget == 0 || budget > 2 * 1024 * 1024 * 1024 * 3 {
            return Err(GrokNpmPlanError::InvalidSize);
        }
        self.reserve_budget_bytes = Some(budget);
        Ok(self)
    }

    pub fn dependency(&self) -> Option<(&str, &str)> {
        match (&self.dependency_name, &self.dependency_version) {
            (Some(name), Some(ver)) => Some((name.as_str(), ver.as_str())),
            _ => None,
        }
    }

    pub fn dependency_name(&self) -> Option<&str> {
        self.dependency_name.as_deref()
    }

    pub fn dependency_version(&self) -> Option<&str> {
        self.dependency_version.as_deref()
    }

    pub fn reserve_budget_bytes(&self) -> Option<u64> {
        self.reserve_budget_bytes
    }

    pub fn with_npm_target(mut self, target: NpmTargetBinding) -> Self {
        self.npm_target = Some(target);
        self
    }

    pub fn npm_target(&self) -> Option<&NpmTargetBinding> {
        self.npm_target.as_ref()
    }

    pub fn has_dependency(&self) -> bool {
        self.dependency_name.is_some()
    }

    pub fn validate_for_tool(&self, tool: OfficialNpmTool) -> Result<(), GrokNpmPlanError> {
        if tool == OfficialNpmTool::Claude && self.has_dependency() {
            return Err(GrokNpmPlanError::UnsupportedDependency);
        }
        match self.reserve_budget_bytes {
            Some(budget) if budget > 0 => Ok(()),
            _ => Err(GrokNpmPlanError::InvalidSize),
        }
    }

    pub fn version(&self) -> &str {
        &self.version
    }

    pub fn registry(&self) -> GrokNpmRegistry {
        self.registry
    }

    pub fn registry_url(&self) -> &'static str {
        self.registry.as_str()
    }

    pub fn package_integrity(&self) -> &str {
        &self.package_integrity
    }

    pub fn platform_package(&self) -> &str {
        &self.platform_package
    }

    pub fn platform_integrity(&self) -> &str {
        &self.platform_integrity
    }

    pub fn allow_install_scripts(&self) -> bool {
        self.allow_install_scripts
    }

    pub fn install_spec(&self) -> String {
        format!("{GROK_NPM_PACKAGE}@{}", self.version)
    }

    pub fn npm_argv(&self) -> Vec<String> {
        self.npm_argv_for(OfficialNpmTool::Grok)
    }

    pub fn npm_argv_for(&self, tool: OfficialNpmTool) -> Vec<String> {
        let mut argv = vec![
            "i".to_string(),
            "-g".to_string(),
            format!("{}@{}", tool.package(), self.version),
        ];
        if tool == OfficialNpmTool::Grok {
            if let (Some(name), Some(version)) = (&self.dependency_name, &self.dependency_version) {
                argv.push(format!("{name}@{version}"));
                argv.push(format!(
                    "--{}:registry={}",
                    name.split('/').next().expect("closed scoped dependency"),
                    self.registry.as_str()
                ));
            }
        }
        argv.push(format!("--registry={}", self.registry.as_str()));
        argv.push(format!(
            "--{}:registry={}",
            tool.package()
                .split('/')
                .next()
                .expect("closed scoped package"),
            self.registry.as_str()
        ));
        if tool == OfficialNpmTool::Claude {
            // The official launcher links its native optional package. Do not
            // let an ambient omit=optional setting trigger an external fallback.
            argv.push("--include=optional".to_string());
        }
        if self.allow_install_scripts {
            argv.push(format!("--allow-scripts={}", tool.package()));
        }
        argv
    }

    pub fn env_pairs(&self) -> Vec<(&'static str, String)> {
        let mut pairs = vec![
            (GROK_NPM_REGISTRY_ENV, self.registry.as_str().to_string()),
            (GROK_NPM_VERSION_ENV, self.version.clone()),
            (
                GROK_NPM_ALLOW_SCRIPTS_ENV,
                if self.allow_install_scripts {
                    "1".to_string()
                } else {
                    "0".to_string()
                },
            ),
        ];
        if !self.package_integrity.is_empty() {
            pairs.push((
                GROK_NPM_PACKAGE_INTEGRITY_ENV,
                self.package_integrity.clone(),
            ));
        }
        if !self.platform_package.is_empty() {
            pairs.push((GROK_NPM_PLATFORM_PACKAGE_ENV, self.platform_package.clone()));
        }
        if !self.platform_integrity.is_empty() {
            pairs.push((
                GROK_NPM_PLATFORM_INTEGRITY_ENV,
                self.platform_integrity.clone(),
            ));
        }
        pairs
    }

    pub fn encode_control(&self) -> [u8; GROK_NPM_PLAN_CONTROL_BYTES] {
        encode_plan_control(Some(self))
    }
}

pub fn npm_install_argv_or_reject(
    plan: Option<&GrokNpmInstallPlan>,
) -> Result<Vec<String>, GrokNpmPlanError> {
    npm_install_argv_or_reject_for(plan, OfficialNpmTool::Grok)
}

pub fn npm_install_argv_or_reject_for(
    plan: Option<&GrokNpmInstallPlan>,
    tool: OfficialNpmTool,
) -> Result<Vec<String>, GrokNpmPlanError> {
    let plan = plan.ok_or(GrokNpmPlanError::Missing)?;
    plan.validate_for_tool(tool)?;
    let argv = plan.npm_argv_for(tool);
    if argv
        .iter()
        .any(|arg| arg.contains("@latest") || arg.contains("config"))
    {
        return Err(GrokNpmPlanError::LatestForbidden);
    }
    Ok(argv)
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PinnedNpmInvocation {
    program: String,
    args: Vec<String>,
    prefix: String,
    cache: String,
    temp: String,
}

impl PinnedNpmInvocation {
    pub fn program(&self) -> &str {
        &self.program
    }

    pub fn args(&self) -> &[String] {
        &self.args
    }

    pub fn prefix(&self) -> &str {
        &self.prefix
    }

    pub fn cache(&self) -> &str {
        &self.cache
    }

    pub fn temp(&self) -> &str {
        &self.temp
    }
}

pub fn pinned_npm_install_invocation(
    plan: Option<&GrokNpmInstallPlan>,
    tool: OfficialNpmTool,
) -> Result<PinnedNpmInvocation, GrokNpmPlanError> {
    let mut args = npm_install_argv_or_reject_for(plan, tool)?;
    let dest = plan
        .and_then(GrokNpmInstallPlan::npm_target)
        .ok_or(GrokNpmPlanError::Missing)?;
    args.push(format!("--prefix={}", dest.prefix()));
    args.push(format!("--cache={}", dest.cache()));
    Ok(PinnedNpmInvocation {
        program: dest.npm_identity().to_string(),
        args,
        prefix: dest.prefix().to_string(),
        cache: dest.cache().to_string(),
        temp: dest.temp().to_string(),
    })
}

pub fn npm_major_allows_scripts(major: u32) -> bool {
    major >= GROK_NPM_ALLOW_SCRIPTS_MAJOR
}

pub fn parse_npm_major(output: &str) -> Option<u32> {
    let first = output.trim().lines().find(|line| !line.trim().is_empty())?;
    let major = first.trim().split('.').next()?;
    major.parse().ok()
}

pub fn version_is_at_least(local: &str, target: &str) -> bool {
    match (parse_release_tuple(local), parse_release_tuple(target)) {
        (Some(local), Some(target)) => local >= target,
        _ => false,
    }
}

fn parse_release_tuple(version: &str) -> Option<(u64, u64, u64)> {
    let core = version.split('-').next()?.split('+').next()?;
    let mut parts = core.split('.');
    let major = parts.next()?.parse().ok()?;
    let minor = parts.next()?.parse().ok()?;
    let patch = parts.next()?.parse().ok()?;
    if parts.next().is_some() {
        return None;
    }
    Some((major, minor, patch))
}

#[cfg(target_os = "macos")]
pub fn current_platform_package() -> Option<&'static str> {
    match std::env::consts::ARCH {
        "aarch64" => Some("@xai-official/grok-darwin-arm64"),
        "x86_64" => Some("@xai-official/grok-darwin-x64"),
        _ => None,
    }
}

#[cfg(target_os = "windows")]
pub fn current_platform_package() -> Option<&'static str> {
    match std::env::consts::ARCH {
        "x86_64" => Some("@xai-official/grok-win32-x64"),
        "aarch64" => Some("@xai-official/grok-win32-arm64"),
        _ => None,
    }
}

pub fn plan_from_env<F>(get: F) -> Result<GrokNpmInstallPlan, GrokNpmPlanError>
where
    F: Fn(&str) -> Option<String>,
{
    let registry = get(GROK_NPM_REGISTRY_ENV)
        .ok_or(GrokNpmPlanError::Missing)
        .and_then(|url| {
            GrokNpmRegistry::parse_allowed(&url).ok_or(GrokNpmPlanError::InvalidRegistry)
        })?;
    let version = get(GROK_NPM_VERSION_ENV).ok_or(GrokNpmPlanError::Missing)?;
    let package_integrity = get(GROK_NPM_PACKAGE_INTEGRITY_ENV).unwrap_or_default();
    let platform_package = get(GROK_NPM_PLATFORM_PACKAGE_ENV).unwrap_or_default();
    let platform_integrity = get(GROK_NPM_PLATFORM_INTEGRITY_ENV).unwrap_or_default();
    let allow = match get(GROK_NPM_ALLOW_SCRIPTS_ENV).as_deref() {
        Some("1") => true,
        Some("0") | None => false,
        Some(_) => return Err(GrokNpmPlanError::InvalidVersion),
    };
    GrokNpmInstallPlan::new(
        version,
        registry,
        package_integrity,
        platform_package,
        platform_integrity,
        allow,
    )
}

pub fn encode_plan_control(plan: Option<&GrokNpmInstallPlan>) -> [u8; GROK_NPM_PLAN_CONTROL_BYTES] {
    let mut bytes = [0_u8; GROK_NPM_PLAN_CONTROL_BYTES];
    bytes[..8].copy_from_slice(&PLAN_MAGIC);
    bytes[8] = GROK_NPM_PLAN_CONTROL_VERSION;
    let Some(plan) = plan else {
        return bytes;
    };
    bytes[9] = 1;
    bytes[10] = plan.registry.index();
    bytes[11] = u8::from(plan.allow_install_scripts);
    let version = plan.version.as_bytes();
    bytes[12] = version.len() as u8;
    bytes[13..13 + version.len()].copy_from_slice(version);
    if let (Some(name), Some(dep_version)) = (&plan.dependency_name, &plan.dependency_version) {
        if name == CLOSED_DEP_IARNA_TOML_NAME {
            bytes[45] = CLOSED_DEP_TAG_IARNA_TOML;
            let dep_bytes = dep_version.as_bytes();
            if dep_bytes.len() <= CLOSED_DEP_VERSION_MAX_BYTES {
                bytes[46] = dep_bytes.len() as u8;
                bytes[47..47 + dep_bytes.len()].copy_from_slice(dep_bytes);
            }
        }
    }
    if let Some(budget) = plan.reserve_budget_bytes {
        bytes[63..71].copy_from_slice(&budget.to_le_bytes());
    }
    if let Some(target) = plan.npm_target() {
        bytes[71] = 1;
        encode_dest_slot(
            &mut bytes[80..80 + GROK_NPM_DEST_SLOT_BYTES],
            target.prefix(),
        );
        encode_dest_slot(
            &mut bytes[80 + GROK_NPM_DEST_SLOT_BYTES..80 + 2 * GROK_NPM_DEST_SLOT_BYTES],
            target.cache(),
        );
        encode_dest_slot(
            &mut bytes[80 + 2 * GROK_NPM_DEST_SLOT_BYTES..80 + 3 * GROK_NPM_DEST_SLOT_BYTES],
            target.temp(),
        );
        encode_dest_slot(
            &mut bytes[80 + 3 * GROK_NPM_DEST_SLOT_BYTES..80 + 4 * GROK_NPM_DEST_SLOT_BYTES],
            target.npm_identity(),
        );
    }
    bytes
}

fn encode_dest_slot(slot: &mut [u8], value: &str) {
    let bytes = value.as_bytes();
    slot[0] = bytes.len() as u8;
    slot[1..1 + bytes.len()].copy_from_slice(bytes);
}

fn decode_dest_slot(slot: &[u8]) -> Result<String, GrokNpmPlanError> {
    if slot.len() != GROK_NPM_DEST_SLOT_BYTES {
        return Err(GrokNpmPlanError::Missing);
    }
    let length = usize::from(slot[0]);
    if length == 0 || length > MAX_NPM_TARGET_BYTES {
        return Err(GrokNpmPlanError::Missing);
    }
    let text = std::str::from_utf8(&slot[1..1 + length]).map_err(|_| GrokNpmPlanError::Missing)?;
    if text.chars().any(char::is_control) {
        return Err(GrokNpmPlanError::Missing);
    }
    if slot[1 + length..].iter().any(|byte| *byte != 0) {
        return Err(GrokNpmPlanError::Missing);
    }
    Ok(text.to_owned())
}

pub fn decode_plan_control(bytes: &[u8]) -> Result<Option<GrokNpmInstallPlan>, GrokNpmPlanError> {
    if bytes.len() != GROK_NPM_PLAN_CONTROL_BYTES {
        return Err(GrokNpmPlanError::Missing);
    }
    if bytes[..8] != PLAN_MAGIC {
        return Err(GrokNpmPlanError::Missing);
    }
    if bytes[8] != GROK_NPM_PLAN_CONTROL_VERSION {
        return Err(GrokNpmPlanError::Missing);
    }
    match bytes[9] {
        0 => {
            if bytes[10..].iter().any(|byte| *byte != 0) {
                return Err(GrokNpmPlanError::Missing);
            }
            Ok(None)
        }
        1 => {
            let registry =
                GrokNpmRegistry::from_index(bytes[10]).ok_or(GrokNpmPlanError::InvalidRegistry)?;
            let allow = match bytes[11] {
                0 => false,
                1 => true,
                _ => return Err(GrokNpmPlanError::InvalidVersion),
            };
            let version_len = usize::from(bytes[12]);
            if version_len == 0 || version_len > VERSION_FIELD_BYTES {
                return Err(GrokNpmPlanError::InvalidVersion);
            }
            let version = std::str::from_utf8(&bytes[13..13 + version_len])
                .map_err(|_| GrokNpmPlanError::InvalidVersion)?;
            validate_exact_version(version)?;
            if bytes[13 + version_len..45].iter().any(|byte| *byte != 0) {
                return Err(GrokNpmPlanError::InvalidVersion);
            }
            let dep_tag = bytes[45];
            let dep_version_len = usize::from(bytes[46]);
            let dep_info = match dep_tag {
                CLOSED_DEP_TAG_NONE => {
                    if dep_version_len != 0 || bytes[47..63].iter().any(|byte| *byte != 0) {
                        return Err(GrokNpmPlanError::Missing);
                    }
                    None
                }
                CLOSED_DEP_TAG_IARNA_TOML => {
                    if dep_version_len == 0 || dep_version_len > CLOSED_DEP_VERSION_MAX_BYTES {
                        return Err(GrokNpmPlanError::InvalidVersion);
                    }
                    let dep_version = std::str::from_utf8(&bytes[47..47 + dep_version_len])
                        .map_err(|_| GrokNpmPlanError::InvalidVersion)?;
                    validate_exact_version(dep_version)?;
                    if bytes[47 + dep_version_len..63]
                        .iter()
                        .any(|byte| *byte != 0)
                    {
                        return Err(GrokNpmPlanError::InvalidVersion);
                    }
                    Some((CLOSED_DEP_IARNA_TOML_NAME, dep_version))
                }
                _ => return Err(GrokNpmPlanError::UnsupportedDependency),
            };
            let raw_budget = u64::from_le_bytes(
                bytes[63..71]
                    .try_into()
                    .map_err(|_| GrokNpmPlanError::InvalidSize)?,
            );
            if raw_budget == 0 || raw_budget > 2 * 1024 * 1024 * 1024 * 3 {
                return Err(GrokNpmPlanError::InvalidSize);
            }
            if bytes[72..80].iter().any(|byte| *byte != 0) {
                return Err(GrokNpmPlanError::Missing);
            }
            let dest_present = bytes[71];
            let dest = match dest_present {
                0 => {
                    if bytes[80..].iter().any(|byte| *byte != 0) {
                        return Err(GrokNpmPlanError::Missing);
                    }
                    None
                }
                1 => Some(
                    NpmTargetBinding::new(
                        decode_dest_slot(&bytes[80..80 + GROK_NPM_DEST_SLOT_BYTES])?,
                        decode_dest_slot(
                            &bytes
                                [80 + GROK_NPM_DEST_SLOT_BYTES..80 + 2 * GROK_NPM_DEST_SLOT_BYTES],
                        )?,
                        decode_dest_slot(
                            &bytes[80 + 2 * GROK_NPM_DEST_SLOT_BYTES
                                ..80 + 3 * GROK_NPM_DEST_SLOT_BYTES],
                        )?,
                        decode_dest_slot(
                            &bytes[80 + 3 * GROK_NPM_DEST_SLOT_BYTES
                                ..80 + 4 * GROK_NPM_DEST_SLOT_BYTES],
                        )?,
                    )
                    .map_err(|_| GrokNpmPlanError::Missing)?,
                ),
                _ => return Err(GrokNpmPlanError::Missing),
            };
            let mut plan = GrokNpmInstallPlan::for_execution(version, registry, allow)?;
            plan = plan.with_reserve_budget_bytes(raw_budget)?;
            if let Some((dep_name, dep_version)) = dep_info {
                plan = plan.with_dependency(dep_name, dep_version)?;
            }
            if let Some(dest) = dest {
                plan = plan.with_npm_target(dest);
            }
            Ok(Some(plan))
        }
        _ => Err(GrokNpmPlanError::Missing),
    }
}

fn validate_exact_version(version: &str) -> Result<(), GrokNpmPlanError> {
    if version.eq_ignore_ascii_case("latest") || version.contains('@') || version.contains('/') {
        return Err(GrokNpmPlanError::LatestForbidden);
    }
    if version.is_empty() || version.len() > MAX_NORMALIZED_VERSION_BYTES {
        return Err(GrokNpmPlanError::InvalidVersion);
    }
    if !version
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_'))
        || !version.chars().next().is_some_and(|c| c.is_ascii_digit())
    {
        return Err(GrokNpmPlanError::InvalidVersion);
    }
    Ok(())
}

fn validate_integrity(value: &str) -> Result<(), GrokNpmPlanError> {
    let digest = value
        .strip_prefix("sha512-")
        .ok_or(GrokNpmPlanError::InvalidIntegrity)?;
    if digest.is_empty()
        || digest.len() > 128
        || !digest
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '/' | '='))
    {
        return Err(GrokNpmPlanError::InvalidIntegrity);
    }
    Ok(())
}

fn validate_platform_package(package: &str) -> Result<(), GrokNpmPlanError> {
    let Some(suffix) = package.strip_prefix("@xai-official/grok-") else {
        return Err(GrokNpmPlanError::InvalidPlatformPackage);
    };
    if suffix.is_empty() || suffix.contains('@') || package.contains("latest") {
        return Err(GrokNpmPlanError::InvalidPlatformPackage);
    }
    Ok(())
}

struct ParsedHttpsUrl<'a> {
    host: &'a str,
    path: &'a str,
}

fn parse_https_url(url: &str) -> Option<ParsedHttpsUrl<'_>> {
    let without_scheme = url.strip_prefix("https://")?;
    if without_scheme.contains('@') {
        return None;
    }
    let slash = without_scheme.find('/')?;
    let host = &without_scheme[..slash];
    if host.is_empty() || host.contains(':') || host.contains('@') {
        return None;
    }
    let path = &without_scheme[slash..];
    if path.contains('?') || path.contains('#') || path.contains('\\') {
        return None;
    }
    Some(ParsedHttpsUrl { host, path })
}

#[cfg(test)]
mod tests;
