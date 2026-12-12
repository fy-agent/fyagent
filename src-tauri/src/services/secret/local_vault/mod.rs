//! The local and session stores intentionally do not implement SecretBackend.
//! They require an explicit route and cannot be selected by native-auth callers.
use super::{SecretErrorCode, SecretPurpose, SecretServiceError};
use serde::{Deserialize, Serialize};

#[derive(Debug, Copy, Clone, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum VaultError {
    InvalidInput,
    ForbiddenPurpose,
    ConfirmationRequired,
    PassphraseTooShort,
    WrongPassphrase,
    Cooldown,
    Locked,
    AlreadyExists,
    Missing,
    Stale,
    Integrity,
    Storage,
    Busy,
    NativeLocked,
    NativeDenied,
    NativeMissing,
    NativeUnavailable,
    SessionDiskForbidden,
    WrapKeyMissing,
    MigrationPending,
}

impl From<SecretServiceError> for VaultError {
    fn from(error: SecretServiceError) -> Self {
        match error.code() {
            SecretErrorCode::Locked => Self::NativeLocked,
            SecretErrorCode::PermissionDenied => Self::NativeDenied,
            SecretErrorCode::Missing => Self::NativeMissing,
            SecretErrorCode::BackendUnavailable => Self::NativeUnavailable,
            SecretErrorCode::AlreadyExists => Self::AlreadyExists,
            SecretErrorCode::VerifyFailed => Self::Integrity,
            SecretErrorCode::InputInvalid | SecretErrorCode::RefInvalid => Self::InvalidInput,
            _ => Self::Storage,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) enum AllowedPurpose {
    ApiKey,
    CustomHeaderSecret,
}

impl TryFrom<SecretPurpose> for AllowedPurpose {
    type Error = VaultError;
    fn try_from(purpose: SecretPurpose) -> Result<Self, Self::Error> {
        match purpose {
            SecretPurpose::CodexApiKey => Ok(Self::ApiKey),
            SecretPurpose::CustomHeaderSecret => Ok(Self::CustomHeaderSecret),
            _ => Err(VaultError::ForbiddenPurpose),
        }
    }
}

impl From<AllowedPurpose> for SecretPurpose {
    fn from(value: AllowedPurpose) -> Self {
        match value {
            AllowedPurpose::ApiKey => Self::CodexApiKey,
            AllowedPurpose::CustomHeaderSecret => Self::CustomHeaderSecret,
        }
    }
}
