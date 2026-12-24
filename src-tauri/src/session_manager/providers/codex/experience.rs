//! Native-only Codex adapter. The inbox cannot choose a tenant, revision,
//! file, command, or context string. A hook is never its own authority.
use super::{
    experience_cursor::{consume, Limits, LineVerdict},
    experience_hook, experience_scope,
    experience_source::{verify, Lines, PersonalInput, Skip},
};
use crate::session_manager::migrate::package::reject_duplicate_keys;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

pub use super::{
    experience_cursor::{Cursor, CursorStatus, Snapshot},
    experience_hook::Selection,
    experience_source::{MessageKey, Scope, Source},
};

/// Construct only from an independently authenticated, top-level desktop
/// submission. Neither a hook nor a rollout proves the author or account.
/// Do not construct this when disabled, on automation, pasted/quoted input,
/// unknown launches or ambiguous identity. Recheck the binding before use.
pub struct Submission<'a> {
    pub scope: Scope<'a>,
    pub current: Scope<'a>,
    pub tenant: &'a str,
    pub revision: &'a str,
    pub text_sha256: [u8; 32],
    /// Optional same-turn response, when already available. Never wait for
    /// a rollout flush on the submit path.
    pub incoming: Option<Incoming<'a>>,
}

/// The host verifies the file and grant before supplying this immutable
/// snapshot. The cursor must already point to the newly appended response.
/// Its retained revision is distinct from the workspace binding revision.
pub struct Incoming<'a> {
    pub cursor: &'a mut Cursor,
    pub snapshot: Snapshot<'a>,
    pub header: &'a [u8],
    pub start: &'a [u8],
    pub context: &'a [u8],
    pub message: &'a str,
    pub retained_revision: &'a str,
    pub response_ms: i64,
    pub recorded: &'a dyn Fn(&MessageKey<'_>) -> Option<bool>,
    /// Revalidate the active grant and commit this unique key and position
    /// together. Return true only after successful authoritative readback.
    pub commit: &'a mut dyn FnMut(&Source<'_>, &Cursor) -> bool,
}

impl Incoming<'_> {
    fn record(self, scope: Scope<'_>, text_sha256: [u8; 32]) -> bool {
        if self.cursor.generation != scope.grant_epoch {
            return false;
        }
        let limits = Limits {
            max_lines: Some(1),
            ..Limits::default()
        };
        let result = consume(self.cursor, self.snapshot, limits, |line| {
            if [self.header, self.start, self.context]
                .iter()
                .any(|v| v.len() > limits.max_line_bytes)
            {
                return LineVerdict::LimitExceeded;
            }
            let lines = Lines {
                header: self.header,
                start: self.start,
                context: self.context,
                response: line.raw_with_newline,
            };
            let input = PersonalInput {
                scope,
                message: self.message,
                revision: self.retained_revision,
                response_ms: self.response_ms,
                text_sha256,
            };
            let source = match verify(Some(scope), Some(input), lines, self.recorded) {
                Ok(source) => source,
                Err(Skip::Malformed) => return LineVerdict::Corrupt,
                Err(_) => return LineVerdict::Deferred,
            };
            let ordinal = source.ordinal;
            // Check ordering before calling a potentially durable sink.
            if line
                .previous_ordinal
                .is_some_and(|previous| ordinal <= previous)
            {
                return LineVerdict::OutOfOrder;
            }
            let next = Cursor {
                offset: line.end_offset,
                accepted_ordinal: Some(ordinal),
                ..self.cursor.clone()
            };
            if !(self.commit)(&source, &next) {
                return LineVerdict::Deferred;
            }
            LineVerdict::Accept { ordinal }
        });
        if result.accepted_lines != 1 {
            return false;
        }
        *self.cursor = result.cursor;
        true
    }
}

/// Only a verified native caller can resolve the active workspace. Read the
/// same tenant, revision, grant and current exceptions on both invocations.
/// Never send the prompt to another process or use it as hook output.
pub fn submit(
    raw: &[u8],
    proof: Option<Submission<'_>>,
    mut select: impl FnMut(&Scope<'_>, &str) -> Option<Selection>,
) -> Value {
    let Some(proof) = proof else { return json!({}) };
    if raw.len() > experience_hook::MAX_BYTES
        || std::str::from_utf8(raw)
            .ok()
            .is_none_or(|s| reject_duplicate_keys(s).is_err())
        || [proof.tenant, proof.revision]
            .into_iter()
            .any(|v| !experience_scope::valid_scope_id(v))
    {
        return json!({});
    }
    experience_hook::respond(raw, |event| {
        if !experience_scope::matches(proof.scope, proof.current, event)
            || <[u8; 32]>::from(Sha256::digest(event.prompt.as_bytes())) != proof.text_sha256
        {
            return None;
        }
        let first = select(&proof.scope, &event.prompt)?;
        if let Some(incoming) = proof.incoming {
            if !incoming.record(proof.scope, proof.text_sha256) {
                return None;
            }
        }
        let current = select(&proof.current, &event.prompt)?;
        (first == current).then_some(current)
    })
}
