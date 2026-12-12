use crate::database::{lock_conn, Database};
use crate::error::AppError;
use crate::services::secret::{SecretHandle, SecretRef, SecretVersion};
use rusqlite::{params, OptionalExtension};

#[derive(Clone, Debug, Eq, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) enum CredentialStorage {
    Local(crate::services::secret::local_vault::VaultBinding),
    #[cfg(any(test, target_os = "macos"))]
    Wrapped(crate::services::secret::wrap::WrappedBinding),
}

impl CredentialStorage {
    pub(crate) fn validated_handle(&self) -> Option<SecretHandle> {
        let (handle, purpose) = match self {
            Self::Local(v) => (v.handle(), v.purpose()),
            #[cfg(any(test, target_os = "macos"))]
            Self::Wrapped(v) => (v.handle(), v.purpose()),
        };
        (purpose == crate::services::secret::SecretPurpose::CodexApiKey).then_some(handle)
    }
}

#[derive(Clone, Debug)]
pub(crate) struct ProviderCredentialRecord {
    pub(crate) id: String,
    pub(crate) provider_id: String,
    pub(crate) handle: SecretHandle,
    pub(crate) status: String,
    pub(crate) storage: Option<CredentialStorage>,
}

fn decode(row: &rusqlite::Row<'_>) -> rusqlite::Result<ProviderCredentialRecord> {
    let invalid = || rusqlite::Error::InvalidQuery;
    let storage: Option<CredentialStorage> = row
        .get::<_, Option<String>>(5)?
        .map(|raw| serde_json::from_str(&raw))
        .transpose()
        .map_err(|_| invalid())?;
    let record = ProviderCredentialRecord {
        storage,
        id: row.get(0)?,
        provider_id: row.get(1)?,
        handle: SecretHandle::new(
            SecretRef::parse(row.get::<_, String>(2)?).map_err(|_| invalid())?,
            SecretVersion::parse(row.get::<_, String>(3)?).map_err(|_| invalid())?,
        ),
        status: row.get(4)?,
    };
    if record
        .storage
        .as_ref()
        .is_some_and(|value| value.validated_handle().as_ref() != Some(&record.handle))
    {
        return Err(invalid());
    }
    Ok(record)
}

impl Database {
    pub(crate) fn admit_provider_credential(
        &self,
        record: &ProviderCredentialRecord,
    ) -> Result<(), AppError> {
        if record
            .storage
            .as_ref()
            .is_some_and(|v| v.validated_handle().as_ref() != Some(&record.handle))
        {
            return Err(AppError::Database("provider_binding_invalid".into()));
        }
        let storage = record
            .storage
            .as_ref()
            .map(serde_json::to_string)
            .transpose()
            .map_err(|_| AppError::Database("provider_binding_invalid".into()))?;
        let conn = lock_conn!(self.conn);
        conn.execute(
            "INSERT INTO provider_credentials (credential_id, provider_id, secret_ref, secret_version, status,storage_binding) VALUES (?1, ?2, ?3, ?4, 'pending',?5)",
            params![record.id, record.provider_id, record.handle.secret_ref().as_str(), record.handle.version().as_str(),storage],
        ).map_err(|_| AppError::Database("provider_credential_admission_failed".into()))?;
        Ok(())
    }

    pub(crate) fn provider_credential(
        &self,
        id: &str,
        provider_id: &str,
    ) -> Result<Option<ProviderCredentialRecord>, AppError> {
        let conn = lock_conn!(self.conn);
        conn.query_row(
            "SELECT credential_id, provider_id, secret_ref, secret_version, status, storage_binding FROM provider_credentials WHERE credential_id = ?1 AND provider_id = ?2",
            params![id, provider_id], decode,
        ).optional().map_err(|_| AppError::Database("provider_credential_read_failed".into()))
    }

    pub(crate) fn provider_credential_records(
        &self,
    ) -> Result<Vec<ProviderCredentialRecord>, AppError> {
        let conn = lock_conn!(self.conn);
        let mut stmt = conn.prepare("SELECT credential_id, provider_id, secret_ref, secret_version, status, storage_binding FROM provider_credentials")
            .map_err(|_| AppError::Database("provider_credential_read_failed".into()))?;
        let records = stmt
            .query_map([], decode)
            .map_err(|_| AppError::Database("provider_credential_read_failed".into()))?
            .collect::<rusqlite::Result<Vec<_>>>()
            .map_err(|_| AppError::Database("provider_credential_read_failed".into()))?;
        Ok(records)
    }

    pub(crate) fn switch_provider_to_native(
        &self,
        expected: &ProviderCredentialRecord,
        target: &SecretHandle,
    ) -> Result<bool, AppError> {
        let Some(CredentialStorage::Local(_)) = &expected.storage else {
            return Ok(false);
        };
        let binding = serde_json::to_string(&expected.storage)
            .map_err(|_| AppError::Database("provider_binding_invalid".into()))?;
        let conn = lock_conn!(self.conn);
        Ok(conn.execute("UPDATE provider_credentials SET secret_ref=?1,secret_version=?2,storage_binding=NULL WHERE credential_id=?3 AND provider_id=?4 AND status='ready' AND secret_ref=?5 AND secret_version=?6 AND storage_binding=?7", params![target.secret_ref().as_str(),target.version().as_str(),expected.id,expected.provider_id,expected.handle.secret_ref().as_str(),expected.handle.version().as_str(),binding])?==1)
    }
    pub(crate) fn set_provider_credential_status(
        &self,
        id: &str,
        status: &str,
    ) -> Result<(), AppError> {
        let conn = lock_conn!(self.conn);
        let changed = conn
            .execute(
                "UPDATE provider_credentials SET status = ?2 WHERE credential_id = ?1",
                params![id, status],
            )
            .map_err(|_| AppError::Database("provider_credential_write_failed".into()))?;
        if changed != 1 {
            return Err(AppError::Database("provider_credential_missing".into()));
        }
        Ok(())
    }
}
