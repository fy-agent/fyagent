mod backend;
mod error;
mod grant;
pub(crate) use grant::MAX_GRANT_BYTES;
pub(crate) mod local_vault;
mod material;
mod memory;
mod platform;
pub(crate) mod session;
mod types;
#[cfg(any(test, target_os = "macos"))]
pub(crate) mod wrap;

pub(crate) use backend::DecodeSecret;
#[cfg(test)]
#[allow(unused_imports)]
pub(crate) use backend::MaterialMatches;
pub(crate) use backend::{SecretBackend, SecretService};
pub(crate) use error::{SecretErrorCode, SecretServiceError};
pub(crate) use material::SecretMaterial;
#[allow(unused_imports)]
pub(crate) use material::MAX_SECRET_BYTES;
#[cfg(test)]
#[allow(unused_imports)]
pub(crate) use memory::MemoryFailureMode;
pub(crate) use memory::MemorySecretBackend;
pub(crate) use platform::NativeSecretBackend;
#[cfg(any(test, not(any(target_os = "macos", target_os = "windows"))))]
pub(crate) use platform::UnavailableSecretBackend;
pub(crate) use types::{
    BackendProbe, SecretAvailability, SecretBackendKind, SecretDeleteReceiptDto, SecretHandle,
    SecretPresence, SecretPurpose, SecretRef, SecretSummaryDto, SecretVersion,
};
