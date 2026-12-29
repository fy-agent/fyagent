//! Strict canonical codec for Windows notification activation arguments.
//!
//! Format: `fyagent-experience:v1/<lowercase UUID v4>/<adopt|dismiss|recheck>`.
//!
//! A parsed [`Activation`] carries only an opaque receipt identifier and the
//! requested notification action; it is never authority or proof of consent.
//! The host must independently re-verify the active user, receipt state, and
//! intent before performing any state change.

use uuid::{Variant, Version};

const PREFIX: &str = "fyagent-experience:v1/";
const CANONICAL_UUID_LEN: usize = 36;
const MIN_ACTIVATION_LEN: usize = PREFIX.len() + CANONICAL_UUID_LEN + 1 + "adopt".len();
const MAX_ACTIVATION_LEN: usize = PREFIX.len() + CANONICAL_UUID_LEN + 1 + "dismiss".len();

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    Adopt,
    Dismiss,
    Recheck,
}

impl Action {
    const fn as_str(self) -> &'static str {
        match self {
            Self::Adopt => "adopt",
            Self::Dismiss => "dismiss",
            Self::Recheck => "recheck",
        }
    }

    fn parse_token(raw: &str) -> Option<Self> {
        match raw {
            "adopt" => Some(Self::Adopt),
            "dismiss" => Some(Self::Dismiss),
            "recheck" => Some(Self::Recheck),
            _ => None,
        }
    }
}

/// Canonical Windows notification activation payload.
///
/// Never treat `receipt` as authority; the host must re-verify user, scope,
/// and intent after parsing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Activation {
    pub receipt: uuid::Uuid,
    pub action: Action,
}

impl Activation {
    /// Encodes a valid RFC 4122 UUID v4 receipt and action into the canonical
    /// Windows notification activation argument string.
    pub fn encode(self) -> Option<String> {
        if !is_valid_v4_receipt(self.receipt) {
            return None;
        }
        let mut uuid_buf = uuid::Uuid::encode_buffer();
        let receipt = self.receipt.hyphenated().encode_lower(&mut uuid_buf);
        let action = self.action.as_str();
        let mut encoded = String::with_capacity(PREFIX.len() + receipt.len() + 1 + action.len());
        encoded.push_str(PREFIX);
        encoded.push_str(receipt);
        encoded.push('/');
        encoded.push_str(action);
        Some(encoded)
    }

    /// Parses a strictly canonical Windows notification activation argument.
    ///
    /// Rejects non-canonical casing, whitespace, percent-encoding, extra flags,
    /// multiple arguments, query/fragment components, extra path segments, and
    /// nil or non-v4 UUIDs.
    pub fn parse(raw: &str) -> Option<Self> {
        if !(MIN_ACTIVATION_LEN..=MAX_ACTIVATION_LEN).contains(&raw.len()) {
            return None;
        }
        let rest = raw.strip_prefix(PREFIX)?;
        let (receipt_raw, action_raw) = rest.split_once('/')?;
        if !is_canonical_lowercase_hyphenated_uuid(receipt_raw) {
            return None;
        }
        let receipt = uuid::Uuid::try_parse_ascii(receipt_raw.as_bytes()).ok()?;
        if !is_valid_v4_receipt(receipt) {
            return None;
        }
        let action = Action::parse_token(action_raw)?;
        Some(Self { receipt, action })
    }
}

fn is_valid_v4_receipt(receipt: uuid::Uuid) -> bool {
    !receipt.is_nil()
        && receipt.get_variant() == Variant::RFC4122
        && receipt.get_version() == Some(Version::Random)
}

fn is_canonical_lowercase_hyphenated_uuid(raw: &str) -> bool {
    let bytes = raw.as_bytes();
    if bytes.len() != CANONICAL_UUID_LEN {
        return false;
    }
    bytes.iter().enumerate().all(|(idx, &byte)| match idx {
        8 | 13 | 18 | 23 => byte == b'-',
        _ => matches!(byte, b'0'..=b'9' | b'a'..=b'f'),
    })
}

#[cfg(test)]
mod tests {
    use super::{Action, Activation};
    use uuid::Uuid;

    #[test]
    fn encodes_and_parses_canonical_v4_activations() {
        let cases = [
            (
                Uuid::from_bytes([
                    0x55, 0x0e, 0x84, 0x00, 0xe2, 0x9b, 0x41, 0xd4, 0xa7, 0x16, 0x44, 0x66, 0x55,
                    0x44, 0x00, 0x00,
                ]),
                Action::Adopt,
                "fyagent-experience:v1/550e8400-e29b-41d4-a716-446655440000/adopt",
            ),
            (
                Uuid::from_bytes([
                    0x12, 0x34, 0x56, 0x78, 0x9a, 0xbc, 0x4d, 0xef, 0x8a, 0xbc, 0xde, 0xf0, 0x12,
                    0x34, 0x56, 0x78,
                ]),
                Action::Dismiss,
                "fyagent-experience:v1/12345678-9abc-4def-8abc-def012345678/dismiss",
            ),
            (
                Uuid::from_bytes([
                    0x9f, 0x8e, 0x7d, 0x6c, 0x5b, 0x4a, 0x49, 0x38, 0xbf, 0x27, 0x16, 0x05, 0xaa,
                    0xbb, 0xcc, 0xdd,
                ]),
                Action::Recheck,
                "fyagent-experience:v1/9f8e7d6c-5b4a-4938-bf27-1605aabbccdd/recheck",
            ),
        ];

        for (receipt, action, expected) in cases {
            let activation = Activation { receipt, action };
            assert_eq!(activation.encode().as_deref(), Some(expected));
            assert_eq!(Activation::parse(expected), Some(activation));
        }

        let non_v4_receipts = [
            Uuid::nil(),
            Uuid::max(),
            Uuid::from_bytes([
                0x01, 0x90, 0x00, 0x00, 0x00, 0x00, 0x70, 0x00, 0x80, 0x00, 0x00, 0x00, 0x00, 0x00,
                0x00, 0x01,
            ]),
            Uuid::from_bytes([
                0x12, 0x34, 0x56, 0x78, 0x9a, 0xbc, 0x4d, 0xef, 0x0a, 0xbc, 0xde, 0xf0, 0x12, 0x34,
                0x56, 0x78,
            ]),
            Uuid::from_bytes([
                0x12, 0x34, 0x56, 0x78, 0x9a, 0xbc, 0x4d, 0xef, 0xca, 0xbc, 0xde, 0xf0, 0x12, 0x34,
                0x56, 0x78,
            ]),
        ];

        for receipt in non_v4_receipts {
            assert_eq!(
                Activation {
                    receipt,
                    action: Action::Adopt,
                }
                .encode(),
                None
            );
        }
    }

    #[test]
    fn rejects_non_canonical_and_malformed_arguments() {
        let invalid = [
            "",
            "fyagent-experience:v2/550e8400-e29b-41d4-a716-446655440000/adopt",
            "FYAGENT-EXPERIENCE:v1/550e8400-e29b-41d4-a716-446655440000/adopt",
            "fyagent-experience:v1/550E8400-E29B-41D4-A716-446655440000/adopt",
            "fyagent-experience:v1/550e8400-e29b-41d4-a716-446655440000/Adopt",
            "fyagent-experience:v1/00000000-0000-0000-0000-000000000000/adopt",
            "fyagent-experience:v1/01900000-0000-7000-8000-000000000001/adopt",
            "fyagent-experience:v1/12345678-9abc-4def-0abc-def012345678/adopt",
            "fyagent-experience:v1/550e8400e29b41d4a716446655440000/adopt",
            "fyagent-experience:v1/{550e8400-e29b-41d4-a716-446655440000}/adopt",
            " fyagent-experience:v1/550e8400-e29b-41d4-a716-446655440000/adopt",
            "fyagent-experience:v1/550e8400-e29b-41d4-a716-446655440000/adopt ",
            "fyagent-experience:v1/550e8400-e29b-41d4-a716-446655440000/adopt\n",
            "fyagent-experience:v1/550e8400-e29b-41d4-a716-446655440000/adopt a",
            "fyagent-experience:v1/550e8400-e29b-41d4-a716-446655440000/adopt dismiss",
            "fyagent-experience:v1/550e8400-e29b-41d4-a716-446655440000/adopt&1",
            "action=adopt&receipt=550e8400-e29b-41d4-a716-446655440000",
            "fyagent-experience:v1/550e8400-e29b-41d4-a716-446655440000/adopt?1",
            "fyagent-experience:v1/550e8400-e29b-41d4-a716-446655440000/adopt?from=toast",
            "fyagent-experience:v1/550e8400-e29b-41d4-a716-446655440000/adopt#1",
            "fyagent-experience:v1/550e8400-e29b-41d4-a716-446655440000/adopt/",
            "fyagent-experience:v1/550e8400-e29b-41d4-a716-446655440000/adopt/1",
            "fyagent-experience://v1/550e8400-e29b-41d4-a716-446655440000/adopt",
            "fyagent-experience:v1/550e8400-e29b-41d4-a716-446655440000/../adopt",
            "fyagent-experience:v1/550e8400-e29b-41d4-a716-446655440000/%61dopt",
            "fyagent-experience:v1%2f550e8400-e29b-41d4-a716-446655440000%2fadopt",
            "-ToastActivated fyagent-experience:v1/550e8400-e29b-41d4-a716-446655440000/adopt",
            "fyagent-experience:v1/550e8400-e29b-41d4-a716-446655440000/adopt -f",
            "fyagent-experience:v1/550e8400-e29b-41d4-a716-446655440000/adopt --force",
            "fyagent-experience:v1/550e8400-e29b-41d4-a716-446655440000/approve",
            "fyagent-experience:v1/550e8400-e29b-41d4-a716-446655440000/adopt\0",
        ];

        for raw in invalid {
            assert_eq!(Activation::parse(raw), None, "must reject: {raw:?}");
        }
    }
}
