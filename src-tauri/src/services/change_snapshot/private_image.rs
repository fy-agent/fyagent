//! Versioned, device-local recovery material. Never persist rotating
//! authorization, even as ciphertext. Ordinary credentials are partitioned
//! from document fragments and authenticated separately. A row cannot be
//! moved to a different snapshot, path or position within the document.
use super::*;
use crate::services::secret::{
    DecodeSecret, SecretBackend, SecretHandle, SecretMaterial, SecretPurpose, SecretService,
};
use base64::{engine::general_purpose::STANDARD as BASE64, Engine};
use regex::bytes::Regex;
use ring::{
    aead::{Aad, LessSafeKey, Nonce, UnboundKey, AES_256_GCM, NONCE_LEN},
    rand::{SecureRandom, SystemRandom},
};
use serde::Deserialize;
use std::sync::LazyLock;

const PURPOSE: SecretPurpose = SecretPurpose::SnapshotEncryptionKey;
const KEY_PREFIX: &[u8] = b"snapshot-v2:";
const VERSION: u8 = 2;
const MAX_PARTS: usize = 8192;

type LocalSecrets = SecretService<Box<dyn SecretBackend>>;
static SECRETS: LazyLock<LocalSecrets> = LazyLock::new(|| {
    #[cfg(test)]
    let backend = crate::services::secret::MemorySecretBackend::new();
    #[cfg(not(test))]
    let backend = crate::services::secret::NativeSecretBackend::new();
    SecretService::new(Box::new(backend))
});

// Integration test crates do not compile this library with cfg(test).
// Select the ephemeral backend only for the harness-registered temporary
// home, before any native secret operation. Never fall back on store errors.
fn secrets() -> &'static LocalSecrets {
    #[cfg(all(not(test), feature = "test-hooks", debug_assertions))]
    if super::registered_test_home() {
        static FIXTURE: LazyLock<LocalSecrets> = LazyLock::new(|| {
            SecretService::new(Box::new(crate::services::secret::MemorySecretBackend::new()))
        });
        return &FIXTURE;
    }
    &SECRETS
}

fn unavailable() -> AppError {
    error("snapshot_key_unavailable")
}
fn invalid() -> AppError {
    error("snapshot_image_invalid")
}
fn quarantined() -> AppError {
    error("snapshot_quarantined")
}

pub(super) struct Cipher(LessSafeKey, ring::hmac::Key);
impl Cipher {
    pub(super) fn create_or_load(db: &rusqlite::Connection) -> Result<Self, AppError> {
        db.execute_batch("CREATE TABLE IF NOT EXISTS image_key(slot INTEGER PRIMARY KEY CHECK(slot=1),handle TEXT NOT NULL)")?;
        let handle: Option<String> = db
            .query_row("SELECT handle FROM image_key WHERE slot=1", [], |row| {
                row.get(0)
            })
            .optional()?;
        if let Some(value) = handle {
            let handle: SecretHandle = serde_json::from_str(&value).map_err(|_| unavailable())?;
            return Self::read(&handle);
        }
        let mut key = Zeroizing::new([0u8; 32]);
        SystemRandom::new()
            .fill(key.as_mut())
            .map_err(|_| unavailable())?;
        let encoded = Zeroizing::new(BASE64.encode(key.as_slice()));
        let material =
            SecretMaterial::from_native_input([KEY_PREFIX, encoded.as_bytes()].concat(), PURPOSE)
                .map_err(|_| unavailable())?;
        let handle = secrets().reserve();
        let serialized = serde_json::to_string(&handle).map_err(|_| invalid())?;
        secrets()
            .create_reserved(&handle, material, PURPOSE)
            .map_err(|_| unavailable())?;
        if let Err(e) = db.execute("INSERT INTO image_key VALUES(1,?)", [serialized]) {
            let _ = secrets().delete(&handle);
            return Err(e.into());
        }
        Self::read(&handle).inspect_err(|_| {
            let _ = db.execute("DELETE FROM image_key WHERE slot=1", []);
            let _ = secrets().delete(&handle);
        })
    }

    pub(super) fn operation_binding(&self, digest: &[u8; 32]) -> Vec<u8> {
        ring::hmac::sign(&self.1, digest).as_ref().to_vec()
    }

    pub(super) fn load(db: &rusqlite::Connection) -> Result<Self, AppError> {
        let value: String = db
            .query_row("SELECT handle FROM image_key WHERE slot=1", [], |row| {
                row.get(0)
            })
            .map_err(|_| unavailable())?;
        Self::read(&serde_json::from_str(&value).map_err(|_| unavailable())?)
    }

    fn read(handle: &SecretHandle) -> Result<Self, AppError> {
        #[cfg(test)]
        if let Some(home) = ASSIGNMENT_TEST_HOME.get() {
            // A synthetic key scoped to the fixture and its randomly allocated
            // handle. No external keystore or persisted test key is involved.
            let input = serde_json::to_vec(&("test-only", home, handle)).map_err(|_| invalid())?;
            let raw = Sha256::digest(input);
            let binding = ring::hmac::Key::new(ring::hmac::HMAC_SHA256, &raw);
            return UnboundKey::new(&AES_256_GCM, &raw)
                .map(|key| Self(LessSafeKey::new(key), binding))
                .map_err(|_| invalid());
        }
        secrets()
            .with_material(
                handle,
                PURPOSE,
                DecodeSecret::new(|value: &[u8]| {
                    let raw = Zeroizing::new(
                        BASE64
                            .decode(value.strip_prefix(KEY_PREFIX).ok_or_else(unavailable)?)
                            .map_err(|_| unavailable())?,
                    );
                    let master = ring::hmac::Key::new(ring::hmac::HMAC_SHA256, &raw);
                    let key = ring::hmac::sign(&master, b"fyagent-snapshot-v2/operation-binding");
                    let operation_key = ring::hmac::Key::new(ring::hmac::HMAC_SHA256, key.as_ref());
                    UnboundKey::new(&AES_256_GCM, &raw)
                        .map(LessSafeKey::new)
                        .map(|cipher| Self(cipher, operation_key))
                        .map_err(|_| unavailable())
                }),
            )
            .map_err(|_| unavailable())?
    }
}

#[derive(Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
enum ImageState {
    Available,
    AuthorizationExcluded,
}

#[derive(Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
enum FieldKind {
    Document,
    StaticCredential,
    Missing,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ProtectedField {
    kind: FieldKind,
    nonce: [u8; NONCE_LEN],
    sealed: String,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct SnapshotV2 {
    snapshot_version: u8,
    state: ImageState,
    credential_pins: Vec<String>,
    fields: Vec<ProtectedField>,
}

static ROTATING: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
    r#"(?i-u)(?:refresh[-_ ]?token|access[-_ ]?token|id[-_ ]?token|session[-_ ]?(?:token|id|key|cookie)|oauth[-_ ]?(?:token|credential|session)|authorization["'\s]*[:=]\s*["']?bearer|\beyJ[a-z0-9_-]{8,}\.[a-z0-9_-]+\.[a-z0-9_-]+)"#
).expect("static authorization marker")
});
static STATIC_CREDENTIAL: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
    r#"(?i-u)(?:api[-_ ]?key|auth[-_ ]?token|password|passwd|secret|bearer|credential)["'\s]*[:=]\s*["']?([^\s"',}\]]+)"#
).expect("static credential field")
});

/// Never create an undo capsule for an authorization record. Check decoded
/// JSON keys as well as raw bytes so escaped spellings do not bypass this.
pub(crate) fn rotating(bytes: &[u8]) -> bool {
    if ROTATING.is_match(bytes) {
        return true;
    }
    if bytes.windows(2).any(|pair| pair == b"\\u") {
        if let Ok(value) = serde_json::from_slice::<Value>(bytes) {
            let normalized = Zeroizing::new(value.to_string());
            return ROTATING.is_match(normalized.as_bytes());
        }
    }
    false
}

fn split_fields(bytes: Option<&[u8]>) -> Result<Vec<(FieldKind, &[u8])>, AppError> {
    let Some(bytes) = bytes else {
        return Ok(vec![(FieldKind::Missing, &[])]);
    };
    let mut fields = Vec::new();
    let mut start = 0;
    for captures in STATIC_CREDENTIAL.captures_iter(bytes) {
        let secret = captures.get(1).ok_or_else(invalid)?;
        fields.push((FieldKind::Document, &bytes[start..secret.start()]));
        fields.push((FieldKind::StaticCredential, secret.as_bytes()));
        start = secret.end();
        if fields.len() >= MAX_PARTS {
            return Err(invalid());
        }
    }
    fields.push((FieldKind::Document, &bytes[start..]));
    Ok(fields)
}

pub(super) fn available(document: &str) -> bool {
    serde_json::from_str::<SnapshotV2>(document).is_ok_and(|image| {
        image.snapshot_version == VERSION
            && image.state == ImageState::Available
            && !image.fields.is_empty()
    })
}

fn aad(
    id: &str,
    scope: &str,
    n: usize,
    index: usize,
    kind: FieldKind,
) -> Result<Vec<u8>, AppError> {
    serde_json::to_vec(&("fyagent-snapshot", VERSION, id, scope, n, index, kind))
        .map_err(|_| invalid())
}

impl Cipher {
    fn protect(
        &self,
        id: &str,
        scope: &str,
        bytes: Option<&[u8]>,
        excluded: bool,
        pins: Vec<String>,
    ) -> Result<SnapshotV2, AppError> {
        if excluded || bytes.is_some_and(rotating) {
            return Ok(SnapshotV2 {
                snapshot_version: VERSION,
                state: ImageState::AuthorizationExcluded,
                credential_pins: pins,
                fields: Vec::new(),
            });
        }
        let parts = split_fields(bytes)?;
        let mut fields = Vec::with_capacity(parts.len());
        let count = parts.len();
        for (index, (kind, part)) in parts.into_iter().enumerate() {
            let mut nonce = [0u8; NONCE_LEN];
            SystemRandom::new()
                .fill(&mut nonce)
                .map_err(|_| unavailable())?;
            let mut data = Zeroizing::new(part.to_vec());
            self.0
                .seal_in_place_append_tag(
                    Nonce::assume_unique_for_key(nonce),
                    Aad::from(aad(id, scope, count, index, kind)?),
                    &mut *data,
                )
                .map_err(|_| invalid())?;
            fields.push(ProtectedField {
                kind,
                nonce,
                sealed: BASE64.encode(data.as_slice()),
            });
        }
        Ok(SnapshotV2 {
            snapshot_version: VERSION,
            state: ImageState::Available,
            credential_pins: pins,
            fields,
        })
    }

    fn reveal(
        &self,
        id: &str,
        scope: &str,
        encoded: &[u8],
    ) -> Result<Zeroizing<Option<Vec<u8>>>, AppError> {
        let image: SnapshotV2 = serde_json::from_slice(encoded).map_err(|_| quarantined())?;
        let count = image.fields.len();
        if image.snapshot_version != VERSION
            || image.state != ImageState::Available
            || count == 0
            || count > MAX_PARTS
        {
            return Err(quarantined());
        }
        let mut restored = Zeroizing::new(Vec::new());
        for (index, field) in image.fields.into_iter().enumerate() {
            let mut data = Zeroizing::new(BASE64.decode(field.sealed).map_err(|_| invalid())?);
            let part = self
                .0
                .open_in_place(
                    Nonce::assume_unique_for_key(field.nonce),
                    Aad::from(aad(id, scope, count, index, field.kind)?),
                    &mut data,
                )
                .map_err(|_| invalid())?;
            if field.kind == FieldKind::Missing {
                if count != 1 || !part.is_empty() {
                    return Err(invalid());
                }
                return Ok(Zeroizing::new(None));
            }
            restored.extend_from_slice(part);
        }
        if rotating(&restored) {
            return Err(quarantined());
        }
        Ok(Zeroizing::new(Some(std::mem::take(&mut *restored))))
    }

    pub(super) fn file(
        &self,
        id: &str,
        path: &str,
        bytes: Option<&[u8]>,
    ) -> Result<Vec<u8>, AppError> {
        let image = self.protect(id, path, bytes, false, Vec::new())?;
        serde_json::to_vec(&image).map_err(|_| invalid())
    }

    pub(super) fn open_file(
        &self,
        id: &str,
        path: &str,
        bytes: &[u8],
    ) -> Result<Zeroizing<Option<Vec<u8>>>, AppError> {
        self.reveal(id, path, bytes)
    }

    pub(super) fn domain(
        &self,
        id: &str,
        domain: &Value,
        allowed: bool,
    ) -> Result<String, AppError> {
        let pins = domain
            .get("credentialPins")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .filter_map(|pin| digest(Some(pin.as_bytes())))
            .collect();
        let raw = Zeroizing::new(serde_json::to_vec(domain).map_err(|_| invalid())?);
        let image = self.protect(id, "domain", Some(&raw), !allowed, pins)?;
        serde_json::to_string(&image).map_err(|_| invalid())
    }

    pub(super) fn open_domain(&self, id: &str, encoded: &str) -> Result<Value, AppError> {
        let raw = self.reveal(id, "domain", encoded.as_bytes())?;
        serde_json::from_slice(raw.as_deref().ok_or_else(invalid)?).map_err(|_| invalid())
    }
}
