//! A command hook carries untrusted JSON, not proof of the account or author.
//! No field from stdin is ever used as a path, command, identifier or response.
use serde::{Deserialize, Deserializer, Serialize};
use std::io::Read;

use super::experience_hook::{self, MAX_BYTES};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum Observation {
    NotRead,
    #[cfg(any(target_os = "windows", test))]
    Discarded,
    InputUnavailable,
    TooLarge,
    InvalidEnvelope,
    SubagentMarker,
    ContinuedStop,
    UnverifiedSubmit,
    UnverifiedStop,
}

#[derive(Deserialize)]
enum Event {
    UserPromptSubmit,
    Stop,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
enum PermissionMode {
    Default,
    AcceptEdits,
    Plan,
    DontAsk,
    BypassPermissions,
}

// Missing and JSON null differ. For example, last_assistant_message is
// required on Stop, even if null. Optional agent markers cannot be null.
fn present<'de, T: Deserialize<'de>, D: Deserializer<'de>>(d: D) -> Result<Option<T>, D::Error> {
    T::deserialize(d).map(Some)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Envelope {
    hook_event_name: Event,
    session_id: String,
    turn_id: String,
    cwd: String,
    model: String,
    #[serde(rename = "permission_mode")]
    _permission_mode: PermissionMode,
    #[serde(
        rename = "transcript_path",
        deserialize_with = "Deserialize::deserialize"
    )]
    _transcript_path: Option<String>,
    #[serde(default, deserialize_with = "present")]
    prompt: Option<String>,
    #[serde(default, deserialize_with = "present")]
    agent_id: Option<String>,
    #[serde(default, deserialize_with = "present")]
    agent_type: Option<String>,
    #[serde(default, deserialize_with = "present")]
    workspace_roots: Option<Vec<String>>,
    #[serde(default, deserialize_with = "present")]
    stop_hook_active: Option<bool>,
    #[serde(default, deserialize_with = "present")]
    last_assistant_message: Option<Option<String>>,
}

impl Envelope {
    fn classify(self) -> Observation {
        use Observation::*;
        if [&self.session_id, &self.turn_id, &self.cwd, &self.model]
            .iter()
            .any(|s| s.trim().is_empty())
        {
            return InvalidEnvelope;
        }
        let agent_marker = self.agent_id.is_some() || self.agent_type.is_some();
        match self.hook_event_name {
            Event::UserPromptSubmit => {
                if self.stop_hook_active.is_some()
                    || self.last_assistant_message.is_some()
                    || self.workspace_roots.is_some()
                    || self.prompt.is_none_or(|p| p.trim().is_empty())
                {
                    InvalidEnvelope
                } else if agent_marker {
                    SubagentMarker
                } else {
                    UnverifiedSubmit
                }
            }
            Event::Stop => {
                if self.prompt.is_some() || agent_marker || self.last_assistant_message.is_none() {
                    return InvalidEnvelope;
                }
                match self.stop_hook_active {
                    Some(true) => ContinuedStop,
                    Some(false) => UnverifiedStop,
                    None => InvalidEnvelope,
                }
            }
        }
    }
}

fn read(source: impl Read) -> Result<Vec<u8>, Observation> {
    let mut bytes = Vec::new();
    if source
        .take(MAX_BYTES as u64 + 1)
        .read_to_end(&mut bytes)
        .is_err()
    {
        return Err(Observation::InputUnavailable);
    }
    if bytes.len() > MAX_BYTES {
        return Err(Observation::TooLarge);
    }
    Ok(bytes)
}

pub(super) fn submit(source: impl Read) -> (Observation, serde_json::Value) {
    let bytes = match read(source) {
        Ok(bytes) => bytes,
        Err(reason) => return (reason, serde_json::json!({})),
    };
    let mut status = Observation::InvalidEnvelope;
    let response = experience_hook::respond(&bytes, |_| {
        // Neither stdin nor an unelevated shell is a desktop account receipt.
        // The authenticated in-process adapter supplies the real selector.
        status = Observation::UnverifiedSubmit;
        None
    });
    (status, response)
}

pub(super) fn inspect(source: impl Read) -> Observation {
    let bytes = match read(source) {
        Ok(bytes) => bytes,
        Err(reason) => return reason,
    };
    // Deserialize directly into a struct, so duplicate keys are rejected.
    serde_json::from_slice::<Envelope>(&bytes)
        .map(Envelope::classify)
        .unwrap_or(Observation::InvalidEnvelope)
}
