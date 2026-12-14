#[path = "support/secret.rs"]
mod secret;

use std::collections::HashSet;

#[cfg(any(target_os = "macos", target_os = "windows"))]
use secret::NativeSecretBackend;
use secret::{
    DecodeSecret, MaterialMatches, MemoryFailureMode, MemorySecretBackend, SecretAvailability,
    SecretBackend, SecretErrorCode, SecretMaterial, SecretPresence, SecretPurpose, SecretRef,
    SecretService, UnavailableSecretBackend,
};
use serde_json::Value;
use uuid::Uuid;

fn material(value: &str) -> SecretMaterial {
    SecretMaterial::from_native_input(value.as_bytes().to_vec(), SecretPurpose::CodexApiKey)
        .expect("valid test material")
}

fn normalized_key(value: &str) -> String {
    value
        .chars()
        .filter(|character| character.is_ascii_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect()
}

fn collect_keys(value: &Value, keys: &mut Vec<String>) {
    match value {
        Value::Object(object) => {
            for (key, value) in object {
                keys.push(normalized_key(key));
                collect_keys(value, keys);
            }
        }
        Value::Array(values) => {
            for value in values {
                collect_keys(value, keys);
            }
        }
        _ => {}
    }
}

#[test]
fn generated_refs_are_unique_strict_uuid_v4_identities() {
    let reserved = SecretRef::authority(&[1; 32]);
    assert!(SecretRef::parse(reserved.as_str()).is_err());
    let mut refs = HashSet::new();
    for _ in 0..10_000 {
        let secret_ref = SecretRef::generate();
        let value = secret_ref.as_str();
        assert_eq!(value.len(), 36);
        assert!(value.starts_with("sec_"));
        assert_eq!(&value[16..17], "4");
        assert!(matches!(&value[20..21], "8" | "9" | "a" | "b"));
        assert!(refs.insert(value.to_owned()));
        assert_eq!(
            SecretRef::parse(value).expect("parse generated"),
            secret_ref
        );
    }

    for invalid in [
        "sec_",
        "sec_00000000000000000000000000000000",
        "sec_00000000000040007000000000000000",
        "sec_0000000000004000800000000000000G",
        "SEC_00000000000040008000000000000000",
        "provider_codex_primary",
    ] {
        assert!(SecretRef::parse(invalid).is_err(), "accepted {invalid}");
    }
}

#[test]
fn memory_backend_covers_crud_readback_and_version_rotation() {
    let backend = MemorySecretBackend::new();
    let service = SecretService::new(backend.clone());
    let canary_v1 = format!("fyagent-contract-canary-v1-{}", Uuid::new_v4());
    let canary_v2 = format!("fyagent-contract-canary-v2-{}", Uuid::new_v4());

    let created = service
        .create(material(&canary_v1), SecretPurpose::CodexApiKey)
        .expect("create");
    let first = created.handle();
    assert!(backend.contains(first.secret_ref()));
    assert_eq!(created.presence(), SecretPresence::Present);
    assert_eq!(created.availability(), SecretAvailability::Ready);
    assert!(service
        .with_material(
            &first,
            SecretPurpose::CodexApiKey,
            DecodeSecret::new({
                let expected = canary_v1.clone().into_bytes();
                move |bytes: &[u8]| bytes == expected.as_slice()
            }),
        )
        .expect("read"));

    let replaced = service
        .replace(&first, material(&canary_v2), SecretPurpose::CodexApiKey)
        .expect("replace");
    let second = replaced.handle();
    assert_eq!(first.secret_ref(), second.secret_ref());
    assert_ne!(first.version().as_str(), second.version().as_str());
    assert!(service
        .with_material(
            &second,
            SecretPurpose::CodexApiKey,
            MaterialMatches::new(canary_v2.as_bytes()),
        )
        .expect("read replacement"));

    let probed = service
        .probe(&second, SecretPurpose::CodexApiKey)
        .expect("probe");
    assert_eq!(probed.presence(), SecretPresence::Present);
    assert_eq!(probed.availability(), SecretAvailability::Ready);

    service.delete(&second).expect("delete");
    assert!(!backend.contains(second.secret_ref()));
    let missing = service
        .probe(&second, SecretPurpose::CodexApiKey)
        .expect("missing summary");
    assert_eq!(missing.presence(), SecretPresence::Missing);
    assert_eq!(missing.availability(), SecretAvailability::Missing);
    assert_eq!(
        service
            .with_material(
                &second,
                SecretPurpose::CodexApiKey,
                MaterialMatches::new(canary_v2.as_bytes()),
            )
            .expect_err("missing read")
            .code(),
        SecretErrorCode::Missing
    );
}

#[test]
fn unavailable_backend_is_fail_closed_for_every_operation() {
    let backend = UnavailableSecretBackend::new();
    let secret_ref = SecretRef::generate();
    let payload = material("unavailable-runtime-canary");
    assert_eq!(backend.kind(), secret::SecretBackendKind::OsKeyring);
    for code in [
        backend
            .create_new(&secret_ref, &payload)
            .expect_err("create")
            .code(),
        backend
            .replace(&secret_ref, &payload)
            .expect_err("replace")
            .code(),
        backend
            .read(&secret_ref, SecretPurpose::CodexApiKey)
            .expect_err("read")
            .code(),
        backend
            .probe(&secret_ref, SecretPurpose::CodexApiKey)
            .expect_err("probe")
            .code(),
        backend.delete(&secret_ref).expect_err("delete").code(),
    ] {
        assert_eq!(code, SecretErrorCode::BackendUnavailable);
    }
}

#[test]
fn create_is_not_upsert_and_replace_requires_an_existing_record() {
    let backend = MemorySecretBackend::new();
    let secret_ref = SecretRef::generate();
    backend
        .create_new(&secret_ref, &material("first-runtime-canary"))
        .expect("first create");
    assert_eq!(
        backend
            .create_new(&secret_ref, &material("second-runtime-canary"))
            .expect_err("duplicate create")
            .code(),
        SecretErrorCode::AlreadyExists
    );

    let missing_ref = SecretRef::generate();
    assert_eq!(
        backend
            .replace(&missing_ref, &material("replacement-runtime-canary"))
            .expect_err("missing replace")
            .code(),
        SecretErrorCode::Missing
    );
}

#[test]
fn locked_denied_and_unavailable_are_source_free_and_never_fallback() {
    let backend = MemorySecretBackend::new();
    let service = SecretService::new(backend.clone());
    let created = service
        .create(
            material("failure-mode-runtime-canary"),
            SecretPurpose::CodexApiKey,
        )
        .expect("create");
    let handle = created.handle();

    for (mode, availability, code) in [
        (
            MemoryFailureMode::Locked,
            SecretAvailability::Locked,
            SecretErrorCode::Locked,
        ),
        (
            MemoryFailureMode::Denied,
            SecretAvailability::Denied,
            SecretErrorCode::PermissionDenied,
        ),
        (
            MemoryFailureMode::Unavailable,
            SecretAvailability::Unavailable,
            SecretErrorCode::BackendUnavailable,
        ),
    ] {
        backend.set_mode(mode);
        let before = backend.operation_count();
        let summary = service
            .probe(&handle, SecretPurpose::CodexApiKey)
            .expect("stable failure summary");
        assert_eq!(summary.presence(), SecretPresence::Unknown);
        assert_eq!(summary.availability(), availability);
        assert_eq!(backend.operation_count(), before + 1);

        let before = backend.operation_count();
        let error = service
            .with_material(
                &handle,
                SecretPurpose::CodexApiKey,
                MaterialMatches::new(b"failure-mode-runtime-canary"),
            )
            .expect_err("fail closed read");
        assert_eq!(error.code(), code);
        assert_eq!(backend.operation_count(), before + 1);
    }
}

#[test]
fn public_dtos_errors_and_debug_output_are_material_free() {
    let backend = MemorySecretBackend::new();
    let service = SecretService::new(backend);
    let canary = format!("fyagent-dto-canary-{}", Uuid::new_v4());
    let material = material(&canary);
    assert!(!format!("{material:?}").contains(&canary));

    let summary = service
        .create(material, SecretPurpose::CodexApiKey)
        .expect("create");
    let serialized = serde_json::to_value(&summary).expect("serialize summary");
    let serialized_text = serialized.to_string();
    assert!(!serialized_text.contains(&canary));

    let mut keys = Vec::new();
    collect_keys(&serialized, &mut keys);
    let forbidden = [
        "secretvalue",
        "value",
        "apikey",
        "authorization",
        "credentialblob",
        "backendlocator",
        "rawerror",
        "rawmessage",
        "materialdigest",
        "providerSettings",
        "liveSettings",
    ]
    .into_iter()
    .map(normalized_key)
    .collect::<HashSet<_>>();
    assert!(keys.iter().all(|key| !forbidden.contains(key)), "{keys:?}");

    let error = secret::SecretServiceError::permission_denied();
    let error_text = serde_json::to_string(&error).expect("serialize error");
    assert_eq!(
        error_text,
        r#"{"code":"SECRET_PERMISSION_DENIED","retryable":true,"action":"reviewSystemPermissions"}"#
    );
    assert!(!error_text.contains(&canary));
    assert!(!format!("{error:?} {error}").contains(&canary));
}

#[test]
fn native_leaf_sources_keep_reviewed_store_and_cleanup_guards() {
    fn section<'a>(source: &'a str, start: &str, end: &str) -> &'a str {
        let start = source.find(start).expect("reviewed section start");
        let tail = &source[start..];
        let end = tail.find(end).expect("reviewed section end");
        &tail[..end]
    }

    let macos = include_str!("../src/services/secret/platform/macos.rs");
    assert!(macos.contains("static KEYCHAIN_LOCK: Mutex<()> = Mutex::new(())"));
    assert!(macos.contains("KEYCHAIN_LOCK\n            .lock()"));
    assert_eq!(
        macos
            .matches("kSecUseDataProtectionKeychain as CFTypeRef")
            .count(),
        4,
        "identity/read/probe/create sites must still be able to select DPK"
    );
    assert_eq!(
        macos.matches("kSecAttrSynchronizable as CFTypeRef").count(),
        4,
        "every macOS item-identity/read/probe/create query must stay non-sync"
    );
    assert!(macos.contains("kSecAttrAccessibleWhenUnlockedThisDeviceOnly as CFTypeRef"));
    assert!(
        macos.contains(".app/Contents/MacOS/"),
        "file-based login keychain residual is limited to signed app bundles"
    );
    assert!(
        macos.contains("ERR_MISSING_ENTITLEMENT"),
        "signed-app residual must detect DPK missing entitlement"
    );
    let macos_create = section(macos, "    fn create_new(", "    fn replace(");
    assert!(macos_create.contains("SecItemAdd("));
    assert!(macos_create.contains("self.verify_locked(secret_ref, material)"));
    assert!(
        !macos_create.contains("SecItemDelete("),
        "failed create readback must not delete an unproven raced value"
    );

    let windows = include_str!("../src/services/secret/platform/windows.rs");
    assert!(windows.contains("static CREDENTIAL_LOCK: Mutex<()> = Mutex::new(())"));
    assert!(windows.contains("CREDENTIAL_LOCK\n            .lock()"));
    let windows_write = section(windows, "    fn write_locked(", "\n}\n\nimpl SecretBackend");
    assert!(windows_write.contains("CredWriteW(&credential, 0)"));
    assert!(windows_write.contains("self.read_locked("));
    assert!(windows_write.contains("CredentialOperation::Read"));
    assert!(windows_write.contains("material.purpose()"));
    assert!(
        !windows_write.contains("CredDeleteW("),
        "failed Windows readback must not blindly delete an unproven value"
    );
}

#[cfg(any(target_os = "macos", target_os = "windows"))]
#[test]
#[ignore = "requires explicit matching-host OS credential-store HIL"]
fn native_os_backend_crud_readback() {
    assert_eq!(
        std::env::var("FYAGENT_NATIVE_SECRET_TEST").as_deref(),
        Ok("1"),
        "set FYAGENT_NATIVE_SECRET_TEST=1 explicitly"
    );

    let service = SecretService::new(NativeSecretBackend::new());
    let first_canary = format!("fyagent-native-v1-{}", Uuid::new_v4());
    let second_canary = format!("fyagent-native-v2-{}", Uuid::new_v4());
    let created = service
        .create(material(&first_canary), SecretPurpose::CodexApiKey)
        .expect("native create/readback");
    let first = created.handle();

    let result = (|| {
        if !service.with_material(
            &first,
            SecretPurpose::CodexApiKey,
            MaterialMatches::new(first_canary.as_bytes()),
        )? {
            return Err(secret::SecretServiceError::verify_failed());
        }
        let replaced =
            service.replace(&first, material(&second_canary), SecretPurpose::CodexApiKey)?;
        let second = replaced.handle();
        if !service.with_material(
            &second,
            SecretPurpose::CodexApiKey,
            MaterialMatches::new(second_canary.as_bytes()),
        )? {
            return Err(secret::SecretServiceError::verify_failed());
        }
        Ok::<_, secret::SecretServiceError>(second)
    })();

    let cleanup = service.delete(&first);
    assert!(result.is_ok(), "native CRUD failed: {result:?}");
    cleanup.expect("native cleanup");
    let missing = service
        .probe(&first, SecretPurpose::CodexApiKey)
        .expect("native missing readback");
    assert_eq!(missing.availability(), SecretAvailability::Missing);
}
