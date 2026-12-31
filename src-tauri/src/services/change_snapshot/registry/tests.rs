#![cfg(test)]
    use super::*;
    use std::collections::{BTreeMap, BTreeSet};

    fn is_ident_start(byte: u8) -> bool {
        byte.is_ascii_alphabetic() || byte == b'_'
    }

    fn is_ident_continue(byte: u8) -> bool {
        byte.is_ascii_alphanumeric() || byte == b'_'
    }

    fn matching_close(open: u8) -> Option<u8> {
        match open {
            b'[' => Some(b']'),
            b'(' => Some(b')'),
            b'{' => Some(b'}'),
            _ => None,
        }
    }

    fn raw_string_hashes(bytes: &[u8], pos: usize) -> Option<(usize, usize)> {
        let prefix_len = if bytes.get(pos) == Some(&b'r') {
            1
        } else if matches!(bytes.get(pos), Some(b'b' | b'c')) && bytes.get(pos + 1) == Some(&b'r') {
            2
        } else {
            return None;
        };
        let mut cursor = pos + prefix_len;
        let mut hashes = 0usize;
        while bytes.get(cursor) == Some(&b'#') {
            hashes += 1;
            cursor += 1;
        }
        if bytes.get(cursor) == Some(&b'"') {
            Some((cursor + 1, hashes))
        } else {
            None
        }
    }

    fn mask_comments_and_strings(source: &str) -> Result<String, String> {
        let bytes = source.as_bytes();
        let mut out = vec![b' '; bytes.len()];
        let mut i = 0usize;

        while i < bytes.len() {
            if bytes[i] == b'\n' {
                out[i] = b'\n';
                i += 1;
                continue;
            }
            if bytes[i] == b'/' && bytes.get(i + 1) == Some(&b'/') {
                i += 2;
                while i < bytes.len() && bytes[i] != b'\n' {
                    i += 1;
                }
                continue;
            }
            if bytes[i] == b'/' && bytes.get(i + 1) == Some(&b'*') {
                let mut depth = 1usize;
                i += 2;
                while i < bytes.len() && depth > 0 {
                    if bytes[i] == b'\n' {
                        out[i] = b'\n';
                        i += 1;
                    } else if bytes[i] == b'/' && bytes.get(i + 1) == Some(&b'*') {
                        depth += 1;
                        i += 2;
                    } else if bytes[i] == b'*' && bytes.get(i + 1) == Some(&b'/') {
                        depth -= 1;
                        i += 2;
                    } else {
                        i += 1;
                    }
                }
                if depth != 0 {
                    return Err("unterminated block comment in lib.rs".to_owned());
                }
                continue;
            }
            if let Some((body_start, hashes)) = raw_string_hashes(bytes, i) {
                i = body_start;
                let mut closed = false;
                while i < bytes.len() {
                    if bytes[i] == b'\n' {
                        out[i] = b'\n';
                        i += 1;
                    } else if bytes[i] == b'"'
                        && bytes
                            .get(i + 1..i + 1 + hashes)
                            .is_some_and(|tail| tail.iter().all(|b| *b == b'#'))
                    {
                        i += 1 + hashes;
                        closed = true;
                        break;
                    } else {
                        i += 1;
                    }
                }
                if !closed {
                    return Err("unterminated raw string in lib.rs".to_owned());
                }
                continue;
            }
            if bytes[i] == b'"'
                || (matches!(bytes[i], b'b' | b'c') && bytes.get(i + 1) == Some(&b'"'))
            {
                i += if bytes[i] == b'"' { 1 } else { 2 };
                let mut closed = false;
                while i < bytes.len() {
                    if bytes[i] == b'\n' {
                        out[i] = b'\n';
                        i += 1;
                    } else if bytes[i] == b'\\' {
                        if bytes.get(i + 1) == Some(&b'\n') {
                            out[i + 1] = b'\n';
                        }
                        i = (i + 2).min(bytes.len());
                    } else if bytes[i] == b'"' {
                        i += 1;
                        closed = true;
                        break;
                    } else {
                        i += 1;
                    }
                }
                if !closed {
                    return Err("unterminated string literal in lib.rs".to_owned());
                }
                continue;
            }
            if bytes[i] == b'\'' {
                let next = bytes.get(i + 1).copied();
                if next == Some(b'\\') {
                    let mut end = i + 2;
                    while end < bytes.len() && end <= i + 10 && bytes[end] != b'\'' {
                        end += 1;
                    }
                    if bytes.get(end) == Some(&b'\'') {
                        i = end + 1;
                        continue;
                    }
                } else if next.is_some_and(|ch| ch != b'\'' && ch != b'\n')
                    && bytes.get(i + 2) == Some(&b'\'')
                {
                    i += 3;
                    continue;
                }
            }

            out[i] = bytes[i];
            i += 1;
        }

        String::from_utf8(out).map_err(|err| err.to_string())
    }

    fn parse_command_path_leaf(entry: &str) -> Result<String, String> {
        let trimmed = entry.trim();
        let without_root = trimmed.strip_prefix("::").unwrap_or(trimmed).trim();
        if without_root.is_empty() {
            return Err(format!("empty generate_handler! entry: {entry:?}"));
        }
        let mut last_segment = None;
        for raw_segment in without_root.split("::") {
            let segment = raw_segment.trim();
            let ident = segment.strip_prefix("r#").unwrap_or(segment);
            let bytes = ident.as_bytes();
            let valid = !bytes.is_empty()
                && is_ident_start(bytes[0])
                && bytes[1..].iter().all(|b| is_ident_continue(*b));
            if !valid {
                return Err(format!(
                    "non-path or macro entry in generate_handler! rejected: {trimmed:?}"
                ));
            }
            last_segment = Some(ident.to_owned());
        }
        last_segment.ok_or_else(|| format!("empty path in generate_handler!: {trimmed:?}"))
    }

    fn extract_generate_handler_commands(lib_rs: &str) -> Result<Vec<String>, String> {
        let masked = mask_comments_and_strings(lib_rs)?;
        let bytes = masked.as_bytes();
        let needle = b"generate_handler";
        let mut commands = Vec::new();
        let mut invocations = 0usize;
        let mut cursor = 0usize;

        while cursor + needle.len() <= bytes.len() {
            let Some(rel) = masked[cursor..].find("generate_handler") else {
                break;
            };
            let start = cursor + rel;
            let before_ok = start == 0 || !is_ident_continue(bytes[start - 1]);
            let mut after = start + needle.len();
            let after_ident_ok = after >= bytes.len() || !is_ident_continue(bytes[after]);
            cursor = after;
            if !before_ok || !after_ident_ok {
                continue;
            }
            while after < bytes.len() && bytes[after].is_ascii_whitespace() {
                after += 1;
            }
            if bytes.get(after) != Some(&b'!') {
                continue;
            }
            after += 1;
            while after < bytes.len() && bytes[after].is_ascii_whitespace() {
                after += 1;
            }
            let Some(&open) = bytes.get(after) else {
                return Err("generate_handler! missing delimiter".to_owned());
            };
            let Some(close) = matching_close(open) else {
                return Err("generate_handler! has unexpected delimiter".to_owned());
            };

            invocations += 1;
            let mut depth = 1usize;
            let mut pos = after + 1;
            while pos < bytes.len() && depth > 0 {
                if bytes[pos] == open {
                    depth += 1;
                } else if bytes[pos] == close {
                    depth -= 1;
                }
                pos += 1;
            }
            if depth != 0 {
                return Err("unclosed generate_handler! delimiter".to_owned());
            }

            let body = &masked[after + 1..pos - 1];
            let mut item_start = 0usize;
            let mut nested = 0i32;
            for (idx, byte) in body.bytes().enumerate() {
                match byte {
                    b'(' | b'[' | b'{' => nested += 1,
                    b')' | b']' | b'}' => nested -= 1,
                    b',' if nested == 0 => {
                        let slice = body[item_start..idx].trim();
                        if !slice.is_empty() {
                            commands.push(parse_command_path_leaf(slice)?);
                        }
                        item_start = idx + 1;
                    }
                    _ => {}
                }
            }
            let tail = body[item_start..].trim();
            if !tail.is_empty() {
                commands.push(parse_command_path_leaf(tail)?);
            }
            cursor = pos;
        }

        if invocations == 0 {
            return Err("no generate_handler! invocation found".to_owned());
        }
        Ok(commands)
    }

    fn validate_registry(
        handler_commands: &[String],
        entries: &[CommandRegistryEntry],
    ) -> Vec<String> {
        let mut violations = Vec::new();
        let mut handler_seen = BTreeSet::new();
        for cmd in handler_commands {
            if !handler_seen.insert(cmd.as_str()) {
                violations.push(format!("duplicate generate_handler! command: {cmd}"));
            }
        }

        let mut registry_seen = BTreeSet::new();
        let mut domain_counts: BTreeMap<usize, usize> = BTreeMap::new();
        let mut tier_counts: BTreeMap<usize, usize> = BTreeMap::new();
        let mut read_only_count = 0usize;

        for entry in entries {
            if !registry_seen.insert(entry.command) {
                violations.push(format!("duplicate COMMAND_REGISTRY entry: {}", entry.command));
            }
            if !handler_seen.contains(entry.command) {
                violations.push(format!("stale COMMAND_REGISTRY entry: {}", entry.command));
            }
            match entry.policy {
                CommandPolicy::ReadOnly => {
                    read_only_count += 1;
                }
                CommandPolicy::Write(write_policy) => {
                    if !write_policy.domain.allows_tier(write_policy.tier) {
                        violations.push(format!(
                            "invalid (domain, tier) = ({:?}, {:?}) for {}",
                            write_policy.domain, write_policy.tier, entry.command
                        ));
                    }
                    let domain_idx = WriteDomain::ALL
                        .iter()
                        .position(|d| *d == write_policy.domain)
                        .expect("known domain");
                    *domain_counts.entry(domain_idx).or_default() += 1;

                    let tier_idx = UndoTier::ALL
                        .iter()
                        .position(|t| *t == write_policy.tier)
                        .expect("known tier");
                    *tier_counts.entry(tier_idx).or_default() += 1;
                }
            }
        }

        for cmd in &handler_seen {
            if !registry_seen.contains(cmd) {
                violations.push(format!("unregistered generate_handler! command: {cmd}"));
            }
        }

        if read_only_count == 0 {
            violations.push("missing ReadOnly coverage".to_owned());
        }
        for (idx, domain) in WriteDomain::ALL.iter().enumerate() {
            if domain_counts.get(&idx).copied().unwrap_or(0) == 0 {
                violations.push(format!("missing WriteDomain coverage: {domain:?}"));
            }
        }
        for (idx, tier) in UndoTier::ALL.iter().enumerate() {
            if tier_counts.get(&idx).copied().unwrap_or(0) == 0 {
                violations.push(format!("missing UndoTier coverage: {tier:?}"));
            }
        }

        violations
    }

    #[test]
    fn registry_covers_every_real_generate_handler_command() {
        let lib_rs = include_str!("../../../lib.rs");
        let commands = extract_generate_handler_commands(lib_rs)
            .expect("lib.rs generate_handler! must parse cleanly");
        let violations = validate_registry(&commands, COMMAND_REGISTRY);
        assert!(
            violations.is_empty(),
            "COMMAND_REGISTRY violations: {violations:#?}"
        );
        assert_eq!(commands.len(), COMMAND_REGISTRY.len());
        assert!(commands.len() >= 449);
    }

    #[test]
    fn policy_for_distinguishes_read_only_write_and_unregistered() {
        assert_eq!(policy_for("get_providers"), Some(CommandPolicy::ReadOnly));
        assert_eq!(
            policy_for("get_model_pricing"),
            Some(CommandPolicy::Write(WritePolicy {
                domain: WriteDomain::CredentialAuditAndUsage,
                tier: UndoTier::AuditOnly,
            }))
        );
        assert_eq!(
            policy_for("add_provider"),
            Some(CommandPolicy::Write(WritePolicy {
                domain: WriteDomain::ModelsAndProviders,
                tier: UndoTier::Guarded,
            }))
        );
        assert_eq!(
            policy_for("delete_provider"),
            Some(CommandPolicy::Write(WritePolicy {
                domain: WriteDomain::ModelsAndProviders,
                tier: UndoTier::AuditOnly,
            }))
        );
        assert_eq!(
            policy_for("update_tray_menu"),
            Some(CommandPolicy::Write(WritePolicy {
                domain: WriteDomain::SettingsPathsAndConnections,
                tier: UndoTier::AuditOnly,
            }))
        );
        assert_eq!(
            policy_for("queryProviderUsage"),
            Some(CommandPolicy::Write(WritePolicy {
                domain: WriteDomain::CredentialAuditAndUsage,
                tier: UndoTier::AuditOnly,
            }))
        );
        assert_eq!(policy_for("get_unregistered_future_command"), None);
        assert_eq!(policy_for("add_unregistered_future_command"), None);
        assert_eq!(policy_for(""), None);
    }

    #[test]
    fn validator_rejects_unregistered_duplicates_stale_rows_and_invalid_tiers() {
        let sample = concat!(
            "fn run() { ",
            "tauri::generate_handler![commands::a, bare_b, sub::CamelC, commands::r#type];",
            " }",
        );
        let extracted = extract_generate_handler_commands(sample).expect("valid sample");
        assert_eq!(extracted, vec!["a", "bare_b", "CamelC", "type"]);

        let macro_bypass = "fn run() { tauri::generate_handler![commands::a, hidden!()]; }";
        assert!(extract_generate_handler_commands(macro_bypass).is_err());

        let lib_rs = include_str!("../../../lib.rs");
        let mut commands = extract_generate_handler_commands(lib_rs).expect("real lib.rs");
        commands.push("get_sneaky_unregistered".to_owned());
        let missing = validate_registry(&commands, COMMAND_REGISTRY);
        assert!(missing.iter().any(|item| {
            item.contains("unregistered generate_handler! command: get_sneaky_unregistered")
        }));

        let real_commands = extract_generate_handler_commands(lib_rs).expect("real lib.rs");
        let mut dup_entries = COMMAND_REGISTRY.to_vec();
        dup_entries.push(read_only("get_providers"));
        let dup_violations = validate_registry(&real_commands, &dup_entries);
        assert!(dup_violations.iter().any(|item| {
            item.contains("duplicate COMMAND_REGISTRY entry: get_providers")
        }));

        let mut stale_entries = COMMAND_REGISTRY.to_vec();
        stale_entries.push(read_only("retired_command_xyz"));
        let stale_violations = validate_registry(&real_commands, &stale_entries);
        assert!(stale_violations.iter().any(|item| {
            item.contains("stale COMMAND_REGISTRY entry: retired_command_xyz")
        }));

        let mut invalid_tier_entries = COMMAND_REGISTRY.to_vec();
        invalid_tier_entries[0] = write(
            "list_config_pack_candidates",
            WriteDomain::CredentialAuditAndUsage,
            UndoTier::Guarded,
        );
        let invalid_violations = validate_registry(&real_commands, &invalid_tier_entries);
        assert!(invalid_violations
            .iter()
            .any(|item| item.contains("invalid (domain, tier)")));
    }
