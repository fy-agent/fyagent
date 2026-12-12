#[cfg(test)]
use subtle::ConstantTimeEq;

use super::{
    BackendProbe, SecretBackendKind, SecretDeleteReceiptDto, SecretHandle, SecretMaterial,
    SecretPurpose, SecretRef, SecretServiceError, SecretSummaryDto, SecretVersion,
};

pub(crate) trait SecretBackend: Send + Sync {
    fn kind(&self) -> SecretBackendKind;
    fn create_new(
        &self,
        secret_ref: &SecretRef,
        material: &SecretMaterial,
    ) -> Result<(), SecretServiceError>;
    fn replace(
        &self,
        secret_ref: &SecretRef,
        material: &SecretMaterial,
    ) -> Result<(), SecretServiceError>;
    fn read(
        &self,
        secret_ref: &SecretRef,
        purpose: SecretPurpose,
    ) -> Result<SecretMaterial, SecretServiceError>;
    fn probe(
        &self,
        secret_ref: &SecretRef,
        purpose: SecretPurpose,
    ) -> Result<BackendProbe, SecretServiceError>;
    fn delete(&self, secret_ref: &SecretRef) -> Result<(), SecretServiceError>;
}

// A consumer may inject an explicit fixture backend without teaching the
// platform implementation about tests or introducing a runtime fallback.
impl SecretBackend for Box<dyn SecretBackend> {
    fn kind(&self) -> SecretBackendKind {
        (**self).kind()
    }
    fn create_new(
        &self,
        key: &SecretRef,
        material: &SecretMaterial,
    ) -> Result<(), SecretServiceError> {
        (**self).create_new(key, material)
    }
    fn replace(
        &self,
        key: &SecretRef,
        material: &SecretMaterial,
    ) -> Result<(), SecretServiceError> {
        (**self).replace(key, material)
    }
    fn read(
        &self,
        key: &SecretRef,
        purpose: SecretPurpose,
    ) -> Result<SecretMaterial, SecretServiceError> {
        (**self).read(key, purpose)
    }
    fn probe(
        &self,
        key: &SecretRef,
        purpose: SecretPurpose,
    ) -> Result<BackendProbe, SecretServiceError> {
        (**self).probe(key, purpose)
    }
    fn delete(&self, key: &SecretRef) -> Result<(), SecretServiceError> {
        (**self).delete(key)
    }
}

mod callback_sealed {
    pub(crate) trait Sealed {}
}

pub(crate) trait SecretMaterialCallback: callback_sealed::Sealed {
    type Output;
    fn consume(self, material: &[u8]) -> Self::Output;
}

/// Runs one typed decoder while the secret material is borrowed. The raw
/// bytes cannot be returned by `SecretService`; callers receive only the
/// decoder output and the backing buffer is zeroized immediately afterwards.
pub(crate) struct DecodeSecret<F>(F);

impl<F> DecodeSecret<F> {
    pub(crate) fn new(callback: F) -> Self {
        Self(callback)
    }
}

impl<F> callback_sealed::Sealed for DecodeSecret<F> {}

impl<F, O> SecretMaterialCallback for DecodeSecret<F>
where
    F: FnOnce(&[u8]) -> O,
{
    type Output = O;

    fn consume(self, material: &[u8]) -> Self::Output {
        (self.0)(material)
    }
}

pub(crate) struct SecretService<B> {
    backend: B,
}

impl<B> SecretService<B>
where
    B: SecretBackend,
{
    pub(crate) fn new(backend: B) -> Self {
        Self { backend }
    }

    pub(crate) fn native_backend(&self) -> &B {
        &self.backend
    }

    pub(crate) fn reserve(&self) -> SecretHandle {
        SecretHandle::new(SecretRef::generate(), SecretVersion::generate())
    }

    pub(crate) fn create_reserved(
        &self,
        handle: &SecretHandle,
        material: SecretMaterial,
        purpose: SecretPurpose,
    ) -> Result<SecretSummaryDto, SecretServiceError> {
        self.backend.create_new(handle.secret_ref(), &material)?;
        Ok(SecretSummaryDto::from_probe(
            handle,
            purpose,
            self.backend.kind(),
            BackendProbe::ready(),
        ))
    }

    #[cfg(test)]
    pub(crate) fn create(
        &self,
        material: SecretMaterial,
        purpose: SecretPurpose,
    ) -> Result<SecretSummaryDto, SecretServiceError> {
        let handle = self.reserve();
        self.create_reserved(&handle, material, purpose)
    }

    #[cfg(test)]
    #[allow(dead_code)]
    pub(crate) fn replace(
        &self,
        handle: &SecretHandle,
        material: SecretMaterial,
        purpose: SecretPurpose,
    ) -> Result<SecretSummaryDto, SecretServiceError> {
        let next = handle.rotate();
        self.replace_reserved(handle, &next, material, purpose)
    }

    pub(crate) fn replace_reserved(
        &self,
        current: &SecretHandle,
        next: &SecretHandle,
        material: SecretMaterial,
        purpose: SecretPurpose,
    ) -> Result<SecretSummaryDto, SecretServiceError> {
        if current.secret_ref() != next.secret_ref() || current.version() == next.version() {
            return Err(SecretServiceError::invalid_input());
        }
        self.backend.replace(current.secret_ref(), &material)?;
        Ok(SecretSummaryDto::from_probe(
            next,
            purpose,
            self.backend.kind(),
            BackendProbe::ready(),
        ))
    }

    pub(crate) fn probe(
        &self,
        handle: &SecretHandle,
        purpose: SecretPurpose,
    ) -> Result<SecretSummaryDto, SecretServiceError> {
        let probe = match self.backend.probe(handle.secret_ref(), purpose) {
            Ok(probe) => probe,
            Err(error) => error.as_probe().ok_or(error)?,
        };
        Ok(SecretSummaryDto::from_probe(
            handle,
            purpose,
            self.backend.kind(),
            probe,
        ))
    }

    pub(crate) fn with_material<C>(
        &self,
        handle: &SecretHandle,
        purpose: SecretPurpose,
        callback: C,
    ) -> Result<C::Output, SecretServiceError>
    where
        C: SecretMaterialCallback,
    {
        let material = self.backend.read(handle.secret_ref(), purpose)?;
        if purpose == SecretPurpose::ManagedOAuthCredential {
            if let Some(grant) =
                super::grant::open(&self.backend, handle.secret_ref(), material.as_bytes())?
            {
                return Ok(callback.consume(&grant));
            }
        }
        Ok(callback.consume(material.as_bytes()))
    }

    pub(crate) fn delete(
        &self,
        handle: &SecretHandle,
    ) -> Result<SecretDeleteReceiptDto, SecretServiceError> {
        self.backend.delete(handle.secret_ref())?;
        Ok(SecretDeleteReceiptDto::deleted(handle.secret_ref().clone()))
    }
}

#[cfg(test)]
#[allow(dead_code)]
pub(crate) struct MaterialMatches<'a> {
    expected: &'a [u8],
}

#[cfg(test)]
#[allow(dead_code)]
impl<'a> MaterialMatches<'a> {
    pub(crate) fn new(expected: &'a [u8]) -> Self {
        Self { expected }
    }
}

#[cfg(test)]
impl callback_sealed::Sealed for MaterialMatches<'_> {}

#[cfg(test)]
impl SecretMaterialCallback for MaterialMatches<'_> {
    type Output = bool;

    fn consume(self, material: &[u8]) -> Self::Output {
        bool::from(material.ct_eq(self.expected))
    }
}
