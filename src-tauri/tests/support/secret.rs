// Exercise the actual backend and native adapters as a standalone crate.
// The desktop service also initializes the database, session and vault, which
// do not participate in this contract or in the CI keychain readback.
#[path = "../../src/services/secret/backend.rs"]
mod backend;
#[path = "../../src/services/secret/error.rs"]
mod error;
#[path = "../../src/services/secret/grant.rs"]
mod grant;
#[path = "../../src/services/secret/material.rs"]
mod material;
#[path = "../../src/services/secret/memory.rs"]
mod memory;
#[path = "../../src/services/secret/platform/mod.rs"]
mod platform;
#[path = "../../src/services/secret/types.rs"]
mod types;

pub(super) use backend::{DecodeSecret, MaterialMatches, SecretBackend, SecretService};
pub(super) use error::{SecretErrorCode, SecretServiceError};
pub(super) use material::{SecretMaterial, MAX_SECRET_BYTES};
pub(super) use memory::{MemoryFailureMode, MemorySecretBackend};
#[cfg(any(target_os = "macos", target_os = "windows"))]
pub(super) use platform::NativeSecretBackend;
pub(super) use platform::UnavailableSecretBackend;
pub(super) use types::{
    BackendProbe, SecretAvailability, SecretBackendKind, SecretDeleteReceiptDto, SecretHandle,
    SecretPresence, SecretPurpose, SecretRef, SecretSummaryDto, SecretVersion,
};
