//! An assignment map can replace every stored flag. Never turn an unsupported
//! scope into an apparently valid, all-disabled replacement.
use super::{McpApps, SkillApps};
use serde::{
    de::{value::StrDeserializer, Error, MapAccess, Visitor},
    Deserialize, Deserializer,
};
use std::{collections::HashSet, fmt};

struct AssignmentFlags<Apps, Target>(fn(&mut Apps, &Target, bool));

impl<'de, Apps: Default, Target: Deserialize<'de>> Visitor<'de> for AssignmentFlags<Apps, Target> {
    type Value = Apps;

    fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("a map of assignment targets to booleans")
    }

    fn visit_map<M: MapAccess<'de>>(self, mut map: M) -> Result<Apps, M::Error> {
        let mut apps = Apps::default();
        let mut seen = HashSet::new();
        while let Some(key) = map.next_key::<String>()? {
            let enabled = map
                .next_value::<bool>()
                .map_err(|_| M::Error::custom("无法确认分配范围，请使用支持这份配置的版本。"))?;
            // Older renderers include these placeholders even when no app is selected.
            if !enabled
                && matches!(
                    key.as_str(),
                    "claude-desktop" | "claudeDesktop" | "claude_desktop" | "openclaw"
                )
            {
                continue;
            }
            let target = Target::deserialize(StrDeserializer::<M::Error>::new(&key))
                .map_err(|_| M::Error::custom("暂不支持这项分配，请使用支持这份配置的版本。"))?;
            if !seen.insert(key) {
                return Err(M::Error::custom("同一软件有多项分配设置，请先核对。"));
            }
            (self.0)(&mut apps, &target, enabled);
        }
        Ok(apps)
    }
}

impl<'de> Deserialize<'de> for McpApps {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        deserializer.deserialize_map(AssignmentFlags(Self::set_enabled_for_target))
    }
}

impl<'de> Deserialize<'de> for SkillApps {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        deserializer.deserialize_map(AssignmentFlags(Self::set_enabled_for_target))
    }
}
