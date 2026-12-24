//! Authority is supplied by a native, action-specific adapter. None of these
//! types deserialize from command input or infer a desktop from an installed CLI.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Product {
    Omp,
    DeepSeekDesktop,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Skill,
    Mcp,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Authority {
    pub read: bool,
    pub assign: bool,
    pub withdraw: bool,
}

impl Product {
    pub(super) fn reviewed(self, version: &str) -> bool {
        matches!(
            (self, version),
            (Self::Omp, "19.8.0") | (Self::DeepSeekDesktop, "0.3.0-rc.4")
        )
    }
}
