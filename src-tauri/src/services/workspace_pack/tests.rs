#![cfg(test)]
use super::*;
use crate::services::workspace_pack::schema::{ProjectedDialogueTurn, ProjectedSessionEntry};

#[test]
fn a_partial_secret_entry_cannot_restore_other_redacted_fields() {
    let mut entry: McpSecretEntry = serde_json::from_value(serde_json::json!({
        "serverId": "fixture", "args": ["--token", "fixture"], "env": {"A": "B"}
    }))
    .unwrap();
    assert!(mcp_maps_restored(&["env".into()], Some(&entry)));
    assert!(!mcp_maps_restored(
        &["env".into(), "headers".into()],
        Some(&entry)
    ));
    assert!(!mcp_maps_restored(&["http_headers".into()], None));
    let mut spec = serde_json::json!({"args": ["••••••"], "url": "https://host/?token=[REDACTED]"});
    let original = spec.clone();
    assert!(!restore_mcp_fields(&mut spec, Some(&mut entry)));
    assert_eq!(spec, original);
    assert!(entry.args.is_some());

    let mut malformed = serde_json::json!({"command": "fixture", "args": "[REDACTED]"});
    assert!(!restore_mcp_fields(&mut malformed, None));
}

#[test]
fn container_roundtrips_with_zstd_sha256_and_encrypted_secrets() {
    let payload = WorkspacePackPayload {
        sessions: vec![ProjectedSessionEntry {
            content_digest: sha256_hex(b"hello"),
            provider_id: "claude".to_string(),
            session_id: "s-1".to_string(),
            title: Some("Refactor auth".to_string()),
            workspace_label: Some("fyagent".to_string()),
            created_at: Some(1763500000),
            last_active_at: Some(1763500100),
            kind: ProjectedSessionKind::PortableDialogue,
            omitted_tool_and_reasoning_blocks: 42,
            strict_session: None,
            turns: vec![
                ProjectedDialogueTurn {
                    role: "user".to_string(),
                    text: "Help me refactor auth".to_string(),
                    ts: Some(1763500000),
                },
                ProjectedDialogueTurn {
                    role: "assistant".to_string(),
                    text: "Done! Extracted auth service.".to_string(),
                    ts: Some(1763500100),
                },
            ],
        }],
        ..Default::default()
    };

    let (payload_json, payload_sha256) = serialize_payload_with_sha256(&payload).unwrap();
    let secrets_json = serde_json::to_vec(&WorkspacePackSecrets {
        models: vec![ModelSecretEntry {
            target: BatchSetupTargetId::Codex,
            api_key: "sk-portable-secret".to_string(),
        }],
        mcp_secrets: Vec::new(),
    })
    .unwrap();
    let envelope = encrypt_secrets_json(&secrets_json, "pack-pass-2026", &payload_sha256).unwrap();

    let mut manifest = WorkspacePackManifest {
        schema: PACK_SCHEMA.to_string(),
        pack_id: "fypk-test".to_string(),
        exported_at: 1763550000,
        app_version: "0.4.16".to_string(),
        platform: "macos".to_string(),
        has_encrypted_secrets: true,
        session_projection_mode: SessionProjectionMode::FullDialogue,
        payload_sha256: String::new(),
        uncompressed_bytes: 0,
        compressed_bytes: 0,
        budget_limit_bytes: HARD_LIMIT_BYTES,
        counts: PackSectionCounts {
            sessions_included: 1,
            ..Default::default()
        },
        warnings: Vec::new(),
    };

    let encoded = encode_pack_container_from_json(
        &mut manifest,
        &payload_json,
        &payload_sha256,
        Some(&envelope),
    )
    .unwrap();
    assert!(encoded.len() as u64 <= HARD_LIMIT_BYTES);
    assert!(!String::from_utf8_lossy(&encoded).contains("sk-portable-secret"));

    let decoded = decode_pack_container(&encoded).unwrap();
    assert_eq!(decoded.manifest.pack_id, "fypk-test");
    assert_eq!(decoded.payload.sessions.len(), 1);
    assert!(decoded.secrets.is_some());

    let decrypted = decrypt_secrets_json(
        decoded.secrets.as_ref().unwrap(),
        "pack-pass-2026",
        &decoded.manifest.payload_sha256,
    )
    .unwrap();
    let parsed: WorkspacePackSecrets = serde_json::from_slice(&decrypted).unwrap();
    assert_eq!(parsed.models[0].api_key, "sk-portable-secret");

    // Tampering with payload bytes must fail SHA-256 verification.
    let mut tampered = encoded.clone();
    let last_payload_idx = tampered.len() / 2;
    tampered[last_payload_idx] ^= 0x55;
    assert!(decode_pack_container(&tampered).is_err());

    // Re-signing a modified payload with a new SHA-256 MUST fail AAD decryption!
    let mut altered_payload = payload.clone();
    altered_payload.sessions[0].title = Some("Attacker Tampered".to_string());
    let (altered_json, altered_sha) = serialize_payload_with_sha256(&altered_payload).unwrap();
    let mut altered_manifest = manifest.clone();
    let re_signed = encode_pack_container_from_json(
        &mut altered_manifest,
        &altered_json,
        &altered_sha,
        Some(&envelope),
    )
    .unwrap();
    let decoded_altered = decode_pack_container(&re_signed).unwrap();
    assert!(decrypt_secrets_json(
        decoded_altered.secrets.as_ref().unwrap(),
        "pack-pass-2026",
        &decoded_altered.manifest.payload_sha256,
    )
    .is_err());
}
