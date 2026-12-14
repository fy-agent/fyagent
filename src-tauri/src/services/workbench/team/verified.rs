//! The signed bytes are the exact UTF-8 content prefixed by a fixed domain.
//! Never reserialize untrusted JSON to decide what a publisher signed.
use super::*;
use ring::signature::{UnparsedPublicKey, ED25519};
use sha2::{Digest, Sha256};
use std::collections::BTreeSet;

pub(super) const LIMIT: usize = 256 * 1024;
pub(super) const MAX_VERSION: u64 = (1 << 53) - 1;
pub(super) const DOMAIN: &[u8] = b"fyagent-team-v1\0";

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub(super) struct Envelope {
    pub public_key: String,
    pub signature: String,
    pub content: String,
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub(super) struct Package {
    pub schema: u8,
    pub organization_id: Uuid,
    pub generation: u64,
    pub issued_at_ms: u64,
    pub expires_at_ms: u64,
    pub revoked: bool,
    pub rules: Vec<Rule>,
    pub bans: Vec<Ban>,
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Rule {
    pub id: Uuid,
    pub key: String,
    pub text: String,
    pub required: bool,
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "lowercase")]
pub(super) enum Kind {
    All,
    App,
    Source,
    Tool,
    External,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Ban {
    pub kind: Kind,
    pub target: Option<String>,
    pub tool: Option<String>,
}

fn decode<const N: usize>(text: &str) -> Result<[u8; N]> {
    if text.len() != N * 2
        || !text
            .bytes()
            .all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c))
    {
        return Err(UnsafeInput);
    }
    let mut bytes = [0; N];
    for (i, out) in bytes.iter_mut().enumerate() {
        *out = u8::from_str_radix(&text[i * 2..i * 2 + 2], 16).map_err(|_| UnsafeInput)?;
    }
    Ok(bytes)
}
fn id(s: &str, limit: usize) -> bool {
    !s.is_empty()
        && s.len() <= limit
        && s.trim() == s
        && !s.contains('*')
        && !s.chars().any(char::is_control)
        && !privacy::sensitive(s)
}
impl Ban {
    fn valid(&self) -> bool {
        let target = self.target.as_deref();
        let tool = self.tool.as_deref();
        if target.into_iter().chain(tool).any(|s| !id(s, 256)) {
            return false;
        }
        match self.kind {
            Kind::All => target.is_none() && tool.is_none(),
            Kind::External => {
                tool.is_none()
                    && target.is_none_or(|s| {
                        crate::services::provider::headers::origin(s).is_ok_and(|v| v == s)
                    })
            }
            Kind::App | Kind::Source => target.is_some() && tool.is_none(),
            Kind::Tool => target.is_some() && tool.is_some(),
        }
    }
}
impl Envelope {
    pub fn fingerprint(&self) -> Result<String> {
        Ok(format!(
            "{:x}",
            Sha256::digest(decode::<32>(&self.public_key)?)
        ))
    }
    pub fn digest(&self) -> String {
        format!("{:x}", Sha256::digest(self.content.as_bytes()))
    }
    pub fn verify(&self) -> Result<Package> {
        if self.content.len() > LIMIT {
            return Err(TooLong);
        }
        let bytes = [DOMAIN, self.content.as_bytes()].concat();
        UnparsedPublicKey::new(&ED25519, decode::<32>(&self.public_key)?)
            .verify(&bytes, &decode::<64>(&self.signature)?)
            .map_err(|_| UnsafeInput)?;
        let p: Package = serde_json::from_str(&self.content).map_err(|_| UnsafeInput)?;
        let mut ids = BTreeSet::new();
        let mut keys = BTreeSet::new();
        if p.schema != 1
            || p.organization_id.is_nil()
            || !(1..MAX_VERSION).contains(&p.generation)
            || p.issued_at_ms < 1000
            || p.expires_at_ms <= p.issued_at_ms
            || p.expires_at_ms > MAX_VERSION
            || p.revoked && (!p.rules.is_empty() || !p.bans.is_empty())
            || p.bans.iter().any(|b| !b.valid())
            || p.rules.iter().any(|r| {
                r.id.is_nil()
                    || !ids.insert(r.id)
                    || !keys.insert(&r.key)
                    || !id(&r.key, 160)
                    || r.text.trim().is_empty()
                    || r.text.len() > 8000
                    || privacy::sensitive(&r.text)
                    || r.text
                        .chars()
                        .any(|c| c.is_control() && !matches!(c, '\t' | '\n' | '\r'))
            })
        {
            return Err(UnsafeInput);
        }
        Ok(p)
    }
}
