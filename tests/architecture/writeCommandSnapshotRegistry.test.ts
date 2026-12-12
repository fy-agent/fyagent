import fs from "node:fs";
import path from "node:path";
import { describe, expect, it } from "vitest";
import {
  collectRustFunctionSpans,
  maskRustCommentsAndStrings,
  skipBalancedRustDelimiter,
  skipRustToken,
  skipRustWhitespaceAndComments,
  stripRustTestItems,
} from "./support/rustSource";

const repositoryRoot = path.resolve(process.cwd());

const EXPECTED_UNDO_TIERS = [
  "Guarded",
  "Retain",
  "AuditOnly",
  "Dedicated",
  "Inherit",
] as const;

type UndoTierName = (typeof EXPECTED_UNDO_TIERS)[number];

const EXPECTED_WRITE_DOMAINS = [
  "ModelsAndProviders",
  "Mcp",
  "Skills",
  "Prompts",
  "ProjectAndClientRules",
  "SettingsPathsAndConnections",
  "SubscriptionAndAuth",
  "DatabaseAndConfigPack",
  "BatchSyncAndUndo",
  "CredentialAuditAndUsage",
] as const;

type WriteDomainName = (typeof EXPECTED_WRITE_DOMAINS)[number];

/**
 * Authoritative 10-domain recovery matrix (#508 AC-5):
 * - A (`Guarded`): automatic rollback only when post-write fingerprint still matches
 * - B (`Retain`): external/live ingestion or drift-preserving sync; never overwrite external edits
 * - C (`AuditOnly`): secret raw values, external OS/process/network actions, mixed mutations, or audit/usage state
 * - R (`Dedicated`): dedicated cross-directory migration, whole-DB restore, or `.fyagent-pack` import baseline
 * - `Inherit`: batch, auto-sync, and undo-itself entrypoints inheriting strictest child domain bounds
 */
const ALLOWED_TIERS_BY_DOMAIN: Readonly<
  Record<WriteDomainName, ReadonlySet<UndoTierName>>
> = {
  ModelsAndProviders: new Set<UndoTierName>(["Guarded", "Retain", "AuditOnly"]),
  Mcp: new Set<UndoTierName>(["Guarded", "Retain", "AuditOnly"]),
  Skills: new Set<UndoTierName>(["Guarded", "Retain", "AuditOnly"]),
  Prompts: new Set<UndoTierName>(["Guarded", "Retain"]),
  ProjectAndClientRules: new Set<UndoTierName>([
    "Guarded",
    "Retain",
    "AuditOnly",
  ]),
  SettingsPathsAndConnections: new Set<UndoTierName>([
    "Guarded",
    "Retain",
    "AuditOnly",
    "Dedicated",
  ]),
  SubscriptionAndAuth: new Set<UndoTierName>([
    "Guarded",
    "Retain",
    "AuditOnly",
  ]),
  DatabaseAndConfigPack: new Set<UndoTierName>(["Dedicated", "AuditOnly"]),
  BatchSyncAndUndo: new Set<UndoTierName>(["Inherit"]),
  CredentialAuditAndUsage: new Set<UndoTierName>(["AuditOnly"]),
};

type ParsedCommandPolicy =
  | { readonly kind: "ReadOnly" }
  | {
      readonly kind: "Write";
      readonly domain: string;
      readonly tier: string;
    };

interface ParsedRegistryEntry {
  readonly command: string;
  readonly policy: ParsedCommandPolicy;
}

interface TauriCommandImplementation {
  readonly name: string;
  readonly files: readonly string[];
  readonly maskedBody: string;
}

interface GuardEvaluation {
  readonly handlerCommands: readonly string[];
  readonly registryEntries: readonly ParsedRegistryEntry[];
  readonly domainCounts: Readonly<Record<WriteDomainName, number>>;
  readonly tierCounts: Readonly<Record<UndoTierName, number>>;
  readonly readOnlyCount: number;
  readonly violations: readonly string[];
}

const RUST_PATH_ENTRY_RE =
  /^\s*(?:::)?\s*(?:r#)?[A-Za-z_][A-Za-z0-9_]*(?:\s*::\s*(?:r#)?[A-Za-z_][A-Za-z0-9_]*)*\s*$/u;

const FORBIDDEN_POLICY_FOR_HEURISTIC_RE =
  /\b(?:starts_with|ends_with|strip_prefix|strip_suffix|contains|split_once|Regex)\b/u;

/**
 * Commands whose names express state mutation, lifecycle execution, or external OS openers
 * must never be classified `ReadOnly` (native file-picker `*_dialog` commands are pure pickers).
 */
const MUTATION_VERB_COMMAND_RE =
  /^(?:(?:add|create|update|upsert|save|set|delete|remove|clear|apply|restore|import|export|install|uninstall|toggle|batch|enable|disable|dismiss|skip|reset|rebuild|sync|resync|migrate|start|stop|cancel|launch|restart|exit|enter|undo|record|reconcile|continue|bind|adopt|rename|write|copy|ensure)_(?!file_dialog$)|open_(?!.*_dialog$)|(?:auth|managed_auth|copilot)_(?:start|poll|cancel|reopen|switch|set_default|remove|logout|apply)\b|codex_desktop_(?:start_install|cancel_install|launch|open_log_directory)$|stream_check_model_cancel$|update_tray_menu$)/u;

/**
 * Side-effect signatures inside a `#[tauri::command]` body that disqualify `ReadOnly`
 * even when the command name begins with `get_`, `list_`, `check_`, `verify_`, `preview_`, `test`, or `query`.
 */
const READ_ONLY_FORBIDDEN_BODY_PATTERNS: readonly {
  readonly label: string;
  readonly pattern: RegExp;
}[] = [
  {
    label: "direct filesystem mutation",
    pattern:
      /\b(?:std::fs|tokio::fs|fs)::(?:write|remove_file|remove_dir|remove_dir_all|create_dir|create_dir_all|rename|copy)\s*\(/u,
  },
  {
    label: "common config recovery writer",
    pattern:
      /\bconfig::(?:atomic_write|atomic_write_private|write_text_file|write_json_file|delete_file)\s*\(/u,
  },
  {
    label: "OS opener / clipboard / child-process execution",
    pattern:
      /\b(?:Command::new|\.opener\(\)|arboard::Clipboard|open_url|open_path)\b/u,
  },
  {
    label: "SQLite model pricing seed/sync write",
    pattern: /\b(?:ensure_model_pricing_seeded|sync_local_model_pricing)\s*\(/u,
  },
  {
    label: "destructive one-shot state drain",
    pattern:
      /\b(?:take_migration_success|take_skills_migration_result|take_startup_attach_failures)\s*\(/u,
  },
  {
    label: "SQLite change-plan or reconciled job persistence",
    pattern:
      /\b(?:insert_change_plan|change_plan::get_change_job|change_plan::list_recoverable_change_jobs)\s*\(/u,
  },
  {
    label: "SQLite stream check log or active probe job mutation",
    pattern:
      /\b(?:save_stream_check_log|start_stream_check_model|traework_probe_jobs)\b/u,
  },
  {
    label: "remote skill hash write or updater ETag disk cache write",
    pattern: /\b(?:\.check_updates\s*\(|app_updater\.check\s*\()/u,
  },
  {
    label: "session restore receipt stage persistence",
    pattern: /\brestore::verify_native_readback\s*\(/u,
  },
  {
    label: "usage script execution / quota cache & OAuth token refresh",
    pattern:
      /\b(?:execute_usage_script|put_script|get_subscription_quota_for_provider|get_codex_oauth_quota_from_account|get_xai_oauth_quota_for_provider|get_account_quota|get_valid_token_for_account|fetch_xai_models|fetch_models_for_account|auth_manager\s*\.\s*fetch_models|auth_manager\s*\.\s*fetch_usage)\b/u,
  },
  {
    label: "saved-model telemetry write or remote MCP/SSH/WSL execution probe",
    pattern:
      /\b(?:saved_model_probe::probe_saved_model|probe_remote_server|remote_push::test_ssh_target|remote_push::preview_ssh_config_push|remote_push::subsystem::preview_wsl_config_sync)\b/u,
  },
];

/**
 * Commands whose semantics perform external OS/process/network/auth-grant/export actions
 * can never promise automatic `UndoTier::Guarded` rollback.
 */
const GUARDED_FORBIDDEN_ACTION_NAME_RE =
  /^(?:open_|launch_|start_|stop_|cancel_|restart_|exit_|enter_|export_|test_|testUsage|probe_|query|check_|verify_|reconcile_|record_|rebuild_|copy_|run_|auth_|copilot_|managed_auth_|codex_desktop_|update_tray_menu$)/u;

/**
 * External/unmanaged live-file ingestion commands must preserve external files (`Retain` / B),
 * never claim `Guarded` (A) rollback over unmanaged live artifacts.
 */
const EXTERNAL_LIVE_IMPORT_COMMANDS = new Set<string>([
  "import_default_config",
  "import_default_config_with_result",
  "import_opencode_providers_from_live",
  "import_openclaw_providers_from_live",
  "import_hermes_providers_from_live",
  "import_mcp_from_apps",
  "import_skills_from_apps",
  "import_prompt_from_file",
]);

/**
 * Source-audited commands that destroy vault secrets without snapshot pinning, carry raw secrets,
 * execute mixed local + background/runtime/remote actions, or perform unbacked destructive deletes.
 */
const GUARDED_DISQUALIFIED_REASONS: Readonly<Record<string, string>> = {
  delete_provider:
    "purges OS vault SecretHandle via ProviderCredentials::cleanup without snapshot credential pinning (secret raw value C)",
  delete_provider_with_result:
    "purges OS vault SecretHandle via ProviderCredentials::cleanup without snapshot credential pinning (secret raw value C)",
  apply_api_key_rotation:
    "rotates raw credential value in secret store (secret raw value C)",
  import_from_deeplink:
    "imports untrusted external deep-link credential payload (secret raw value C)",
  set_global_proxy_url:
    "accepts proxy credentials and reconfigures live global HTTP client (secret/runtime C)",
  set_openclaw_env:
    "writes raw environment variables that may carry plaintext secrets (secret raw value C)",
  delete_env_vars:
    "mutates OS process/registry/shell environment variables with dedicated env backup recovery",
  save_settings:
    "mixed action: writes settings.json, redirects client paths, and spawns Codex unified session history migration",
  managed_auth_apply_connection_action:
    "mixed polymorphic action combining projection writes with Refresh, Restart, and OpenConsumer",
  update_proxy_config:
    "mixed DB configuration update and live proxy server runtime state",
  set_auto_failover_enabled:
    "toggles live proxy automatic failover runtime routing behavior",
  reset_circuit_breaker:
    "resets in-memory live proxy circuit-breaker state and health counters",
  set_auto_launch:
    "mutates external OS login item / Windows Registry / macOS LaunchAgent state",
  apply_ssh_config_push:
    "mutates remote SSH host filesystem over external ssh transport",
  apply_wsl_config_sync:
    "mutates external WSL distro filesystem via wsl.exe child process",
  delete_daily_memory_file:
    "calls raw std::fs::remove_file without config::delete_file backup preimage",
  delete_skill_backup:
    "permanently removes skill backup directory outside config::atomic_write",
  clear_updater_cache:
    "permanently deletes downloaded updater cache artifacts on disk",
  create_db_backup: "creates standalone SQLite backup artifact on disk",
  rename_db_backup: "renames standalone SQLite backup artifact on disk",
  delete_db_backup:
    "permanently deletes standalone SQLite backup artifact on disk",
  delete_session: "permanently deletes external client session transcript",
  delete_sessions: "permanently deletes external client session transcripts",
};

const GUARDED_FORBIDDEN_BODY_PATTERNS: readonly {
  readonly label: string;
  readonly pattern: RegExp;
}[] = [
  {
    label: "unbacked raw filesystem deletion in command entrypoint",
    pattern: /\b(?:std::fs|tokio::fs|fs)::(?:remove_file|remove_dir_all)\s*\(/u,
  },
  {
    label:
      "external OS opener / clipboard / child-process spawn in command entrypoint",
    pattern: /\b(?:Command::new|\.opener\(\)|arboard::Clipboard)\b/u,
  },
];

function readRepoFile(relativePath: string): string {
  return fs.readFileSync(path.join(repositoryRoot, relativePath), "utf8");
}

function matchingCloseDelimiter(openChar: string): string | null {
  if (openChar === "[") return "]";
  if (openChar === "(") return ")";
  if (openChar === "{") return "}";
  return null;
}

function splitTopLevelRustItems(sourceSlice: string): string[] {
  const items: string[] = [];
  let depthParen = 0;
  let depthBracket = 0;
  let depthBrace = 0;
  let itemStart = 0;
  let cursor = 0;

  while (cursor < sourceSlice.length) {
    const ch = sourceSlice[cursor];
    if (
      ch === "/" ||
      ch === '"' ||
      ch === "'" ||
      ch === "r" ||
      ch === "b" ||
      ch === "c"
    ) {
      const next = skipRustToken(sourceSlice, cursor);
      if (next > cursor + 1) {
        cursor = next;
        continue;
      }
    }
    if (ch === "(") {
      depthParen += 1;
    } else if (ch === ")") {
      depthParen -= 1;
    } else if (ch === "[") {
      depthBracket += 1;
    } else if (ch === "]") {
      depthBracket -= 1;
    } else if (ch === "{") {
      depthBrace += 1;
    } else if (ch === "}") {
      depthBrace -= 1;
    } else if (
      ch === "," &&
      depthParen === 0 &&
      depthBracket === 0 &&
      depthBrace === 0
    ) {
      items.push(sourceSlice.slice(itemStart, cursor));
      itemStart = cursor + 1;
    }
    cursor += 1;
  }
  items.push(sourceSlice.slice(itemStart));
  return items;
}

function parseGenerateHandlerCommands(libRustSource: string): {
  readonly commands: string[];
  readonly violations: string[];
} {
  const production = stripRustTestItems(libRustSource);
  const masked = maskRustCommentsAndStrings(production);
  const macroRe = /(?:\btauri\s*::\s*)?\bgenerate_handler\s*!/gu;
  const commands: string[] = [];
  const violations: string[] = [];
  let invocationCount = 0;

  for (const match of masked.matchAll(macroRe)) {
    invocationCount += 1;
    const afterBang = skipRustWhitespaceAndComments(
      production,
      (match.index ?? 0) + match[0].length,
    );
    const openChar = production[afterBang] ?? "";
    const closeChar = matchingCloseDelimiter(openChar);
    if (!closeChar) {
      violations.push(
        `generate_handler! at offset ${match.index ?? 0} is not followed by a balanced delimiter`,
      );
      continue;
    }
    const endOffset = skipBalancedRustDelimiter(
      production,
      afterBang,
      openChar,
      closeChar,
    );
    const bodyMasked = masked.slice(afterBang + 1, endOffset - 1);
    const rawItems = splitTopLevelRustItems(bodyMasked);

    for (const rawItem of rawItems) {
      const trimmed = rawItem.trim();
      if (!trimmed) continue;
      if (!RUST_PATH_ENTRY_RE.test(trimmed)) {
        violations.push(
          `malformed generate_handler! entry (non-path or macro bypass rejected): "${trimmed}"`,
        );
        continue;
      }
      const segments = trimmed.split("::").map((part) => part.trim());
      const leaf = (segments.at(-1) ?? "").replace(/^r#/u, "");
      if (!leaf) {
        violations.push(
          `empty command segment in generate_handler!: "${trimmed}"`,
        );
        continue;
      }
      commands.push(leaf);
    }
  }

  if (invocationCount === 0) {
    violations.push("no tauri::generate_handler! invocation found in lib.rs");
  }

  return { commands, violations };
}

function parseRustEnumVariants(
  productionSource: string,
  maskedSource: string,
  enumName: string,
): string[] | null {
  const enumRe = new RegExp(`\\benum\\s+${enumName}\\b`, "u");
  const match = enumRe.exec(maskedSource);
  if (!match || match.index === undefined) {
    return null;
  }
  const openBrace = maskedSource.indexOf("{", match.index + match[0].length);
  if (openBrace === -1) {
    return null;
  }
  const closeBrace = skipBalancedRustDelimiter(
    productionSource,
    openBrace,
    "{",
    "}",
  );
  const bodyMasked = maskedSource.slice(openBrace + 1, closeBrace - 1);
  const variants: string[] = [];
  for (const item of splitTopLevelRustItems(bodyMasked)) {
    const cleaned = item.replace(/#\[[^\]]*\]/gu, "").trim();
    if (!cleaned) continue;
    const variantMatch = /^((?:r#)?[A-Za-z_][A-Za-z0-9_]*)/u.exec(cleaned);
    if (variantMatch) {
      variants.push(variantMatch[1].replace(/^r#/u, ""));
    }
  }
  return variants;
}

function unquoteRustStringLiteral(literal: string): string | null {
  const trimmed = literal.trim();
  if (
    trimmed.length >= 2 &&
    trimmed.startsWith('"') &&
    trimmed.endsWith('"') &&
    !trimmed.slice(1, -1).includes("\\") &&
    !trimmed.slice(1, -1).includes('"')
  ) {
    return trimmed.slice(1, -1);
  }
  return null;
}

function stripRegistryComments(snippet: string): string {
  const chunks: string[] = [];
  let cursor = 0;
  while (cursor < snippet.length) {
    if (snippet.startsWith("//", cursor) || snippet.startsWith("/*", cursor)) {
      cursor = skipRustToken(snippet, cursor);
    } else if (
      snippet[cursor] === '"' ||
      snippet[cursor] === "'" ||
      snippet[cursor] === "r" ||
      snippet[cursor] === "b" ||
      snippet[cursor] === "c"
    ) {
      const next = skipRustToken(snippet, cursor);
      chunks.push(snippet.slice(cursor, next));
      cursor = next;
    } else {
      chunks.push(snippet[cursor]);
      cursor += 1;
    }
  }
  return chunks.join("");
}

function parseSingleRegistryEntry(
  rawEntry: string,
): ParsedRegistryEntry | { readonly error: string } {
  const uncommented = stripRegistryComments(rawEntry).trim();
  const readOnlyCallMatch = /^read_only\s*\(\s*("[^"]+")\s*,?\s*\)$/su.exec(
    uncommented,
  );
  if (readOnlyCallMatch) {
    const command = unquoteRustStringLiteral(readOnlyCallMatch[1]);
    if (!command) {
      return {
        error: `invalid command literal in COMMAND_REGISTRY: ${uncommented}`,
      };
    }
    return { command, policy: { kind: "ReadOnly" } };
  }

  const writeCallMatch =
    /^write\s*\(\s*("[^"]+")\s*,\s*(?:WriteDomain\s*::\s*)?([A-Za-z_][A-Za-z0-9_]*)\s*,\s*(?:UndoTier\s*::\s*)?([A-Za-z_][A-Za-z0-9_]*)\s*,?\s*\)$/su.exec(
      uncommented,
    );
  if (writeCallMatch) {
    const command = unquoteRustStringLiteral(writeCallMatch[1]);
    if (!command) {
      return {
        error: `invalid command literal in COMMAND_REGISTRY: ${uncommented}`,
      };
    }
    return {
      command,
      policy: {
        kind: "Write",
        domain: writeCallMatch[2],
        tier: writeCallMatch[3],
      },
    };
  }

  const structReadOnlyMatch =
    /^CommandRegistryEntry\s*\{\s*command\s*:\s*("[^"]+")\s*,\s*policy\s*:\s*CommandPolicy\s*::\s*ReadOnly\s*,?\s*\}$/su.exec(
      uncommented,
    );
  if (structReadOnlyMatch) {
    const command = unquoteRustStringLiteral(structReadOnlyMatch[1]);
    if (!command) {
      return {
        error: `invalid command literal in COMMAND_REGISTRY: ${uncommented}`,
      };
    }
    return { command, policy: { kind: "ReadOnly" } };
  }

  const structWriteMatch =
    /^CommandRegistryEntry\s*\{\s*command\s*:\s*("[^"]+")\s*,\s*policy\s*:\s*CommandPolicy\s*::\s*Write\s*\(\s*WritePolicy\s*\{\s*domain\s*:\s*(?:WriteDomain\s*::\s*)?([A-Za-z_][A-Za-z0-9_]*)\s*,\s*tier\s*:\s*(?:UndoTier\s*::\s*)?([A-Za-z_][A-Za-z0-9_]*)\s*,?\s*\}\s*\)\s*,?\s*\}$/su.exec(
      uncommented,
    );
  if (structWriteMatch) {
    const command = unquoteRustStringLiteral(structWriteMatch[1]);
    if (!command) {
      return {
        error: `invalid command literal in COMMAND_REGISTRY: ${uncommented}`,
      };
    }
    return {
      command,
      policy: {
        kind: "Write",
        domain: structWriteMatch[2],
        tier: structWriteMatch[3],
      },
    };
  }

  return {
    error: `unrecognized COMMAND_REGISTRY entry (only explicit static entries are permitted): ${uncommented}`,
  };
}

function parseRegistrySource(registryRustSource: string): {
  readonly entries: ParsedRegistryEntry[];
  readonly violations: string[];
} {
  const production = stripRustTestItems(registryRustSource);
  const masked = maskRustCommentsAndStrings(production);
  const violations: string[] = [];

  const undoTiers = parseRustEnumVariants(production, masked, "UndoTier");
  if (!undoTiers || undoTiers.join(",") !== EXPECTED_UNDO_TIERS.join(",")) {
    violations.push(
      `UndoTier variants must equal [${EXPECTED_UNDO_TIERS.join(", ")}], found [${(undoTiers ?? []).join(", ")}]`,
    );
  }

  const writeDomains = parseRustEnumVariants(production, masked, "WriteDomain");
  if (
    !writeDomains ||
    writeDomains.join(",") !== EXPECTED_WRITE_DOMAINS.join(",")
  ) {
    violations.push(
      `WriteDomain variants must equal [${EXPECTED_WRITE_DOMAINS.join(", ")}], found [${(writeDomains ?? []).join(", ")}]`,
    );
  }

  const fnSpans = collectRustFunctionSpans(masked);
  const policyForSpan = fnSpans.find((span) => span.name === "policy_for");
  if (!policyForSpan) {
    violations.push(
      "missing pub(crate) fn policy_for(command: &str) -> Option<CommandPolicy>",
    );
  } else {
    const signatureSlice = masked.slice(
      policyForSpan.headerStart,
      policyForSpan.bodyStart,
    );
    if (!/->\s*Option\s*<\s*CommandPolicy\s*>/u.test(signatureSlice)) {
      violations.push(
        "policy_for must return Option<CommandPolicy> to distinguish ReadOnly from unregistered",
      );
    }
    const bodyMasked = masked.slice(
      policyForSpan.bodyStart,
      policyForSpan.bodyEnd,
    );
    if (!/\bCOMMAND_REGISTRY\b/u.test(bodyMasked)) {
      violations.push("policy_for must look up commands in COMMAND_REGISTRY");
    }
    if (FORBIDDEN_POLICY_FOR_HEURISTIC_RE.test(bodyMasked)) {
      violations.push(
        "policy_for must perform exact command lookup without prefix/substring/regex heuristics",
      );
    }
  }

  const registryDeclMatch =
    /\b(?:const|static)\s+COMMAND_REGISTRY\s*:\s*&\s*\[\s*CommandRegistryEntry\s*\]\s*=\s*&/u.exec(
      masked,
    );
  const entries: ParsedRegistryEntry[] = [];
  if (!registryDeclMatch || registryDeclMatch.index === undefined) {
    violations.push(
      "missing single authoritative COMMAND_REGISTRY: &[CommandRegistryEntry] table",
    );
    return { entries, violations };
  }

  const arrayOpen = skipRustWhitespaceAndComments(
    production,
    registryDeclMatch.index + registryDeclMatch[0].length,
  );
  if (production[arrayOpen] !== "[") {
    violations.push(
      "COMMAND_REGISTRY initializer must be a static slice literal &[...]",
    );
    return { entries, violations };
  }
  const arrayClose = skipBalancedRustDelimiter(production, arrayOpen, "[", "]");
  const sliceBody = production.slice(arrayOpen + 1, arrayClose - 1);

  for (const rawItem of splitTopLevelRustItems(sliceBody)) {
    const uncommented = stripRegistryComments(rawItem).trim();
    if (!uncommented) continue;
    const parsed = parseSingleRegistryEntry(rawItem);
    if ("error" in parsed) {
      violations.push(parsed.error);
    } else {
      entries.push(parsed);
    }
  }

  return { entries, violations };
}

function findItemAttributePrefixStart(
  maskedSource: string,
  lowerBound: number,
  headerStart: number,
): number {
  let itemStart = lowerBound;
  let cursor = lowerBound;
  while (cursor < headerStart) {
    if (maskedSource.startsWith("#[", cursor)) {
      cursor = skipBalancedRustDelimiter(maskedSource, cursor + 1, "[", "]");
      continue;
    }
    const ch = maskedSource[cursor];
    if (ch === "(") {
      cursor = skipBalancedRustDelimiter(maskedSource, cursor, "(", ")");
    } else if (ch === "[") {
      cursor = skipBalancedRustDelimiter(maskedSource, cursor, "[", "]");
    } else if (ch === "{") {
      cursor = skipBalancedRustDelimiter(maskedSource, cursor, "{", "}");
      itemStart = cursor;
    } else if (ch === ";") {
      cursor += 1;
      itemStart = cursor;
    } else {
      cursor += 1;
    }
  }
  return itemStart;
}

function loadTauriCommandImplementations(): ReadonlyMap<
  string,
  TauriCommandImplementation
> {
  const commandFiles = [
    "src-tauri/src/lib.rs",
    ...fs
      .readdirSync(path.join(repositoryRoot, "src-tauri/src/commands"), {
        recursive: true,
        encoding: "utf8",
      })
      .filter((entry) => entry.endsWith(".rs"))
      .map(
        (entry) => `src-tauri/src/commands/${entry.split(path.sep).join("/")}`,
      )
      .sort(),
  ];

  const byName = new Map<string, { files: string[]; maskedBodies: string[] }>();

  for (const relativeFile of commandFiles) {
    const production = stripRustTestItems(readRepoFile(relativeFile));
    const masked = maskRustCommentsAndStrings(production);
    const spans = collectRustFunctionSpans(masked);

    for (let index = 0; index < spans.length; index += 1) {
      const span = spans[index];
      const lowerBound = index === 0 ? 0 : spans[index - 1].bodyEnd;
      const itemStart = findItemAttributePrefixStart(
        masked,
        lowerBound,
        span.headerStart,
      );
      const itemPrefix = masked.slice(itemStart, span.headerStart);
      if (!/#\s*\[\s*(?:tauri\s*::\s*)?command\b/u.test(itemPrefix)) {
        continue;
      }
      const commandName = span.name.replace(/^r#/u, "");
      const bodyMasked = masked.slice(span.bodyStart, span.bodyEnd);
      const existing = byName.get(commandName);
      if (existing) {
        if (!existing.files.includes(relativeFile)) {
          existing.files.push(relativeFile);
        }
        existing.maskedBodies.push(bodyMasked);
      } else {
        byName.set(commandName, {
          files: [relativeFile],
          maskedBodies: [bodyMasked],
        });
      }
    }
  }

  const out = new Map<string, TauriCommandImplementation>();
  for (const [name, data] of byName) {
    out.set(name, {
      name,
      files: data.files,
      maskedBody: data.maskedBodies.join("\n"),
    });
  }
  return out;
}

function evaluateSnapshotRegistryGuard(options: {
  readonly libRustSource: string;
  readonly registryRustSource: string;
  readonly commandImplementations?: ReadonlyMap<
    string,
    TauriCommandImplementation
  >;
  readonly requireResolvedImplementations?: boolean;
}): GuardEvaluation {
  const violations: string[] = [];
  const parsedHandlers = parseGenerateHandlerCommands(options.libRustSource);
  violations.push(...parsedHandlers.violations);

  const parsedRegistry = parseRegistrySource(options.registryRustSource);
  violations.push(...parsedRegistry.violations);

  const handlerSeen = new Set<string>();
  for (const command of parsedHandlers.commands) {
    if (handlerSeen.has(command)) {
      violations.push(`duplicate generate_handler! command: "${command}"`);
    }
    handlerSeen.add(command);
    if (
      options.requireResolvedImplementations &&
      options.commandImplementations &&
      !options.commandImplementations.has(command)
    ) {
      violations.push(
        `generate_handler! command "${command}" has no #[tauri::command] definition`,
      );
    }
  }

  const domainCounts: Record<WriteDomainName, number> = {
    ModelsAndProviders: 0,
    Mcp: 0,
    Skills: 0,
    Prompts: 0,
    ProjectAndClientRules: 0,
    SettingsPathsAndConnections: 0,
    SubscriptionAndAuth: 0,
    DatabaseAndConfigPack: 0,
    BatchSyncAndUndo: 0,
    CredentialAuditAndUsage: 0,
  };
  const tierCounts: Record<UndoTierName, number> = {
    Guarded: 0,
    Retain: 0,
    AuditOnly: 0,
    Dedicated: 0,
    Inherit: 0,
  };
  let readOnlyCount = 0;

  const registryMap = new Map<string, ParsedCommandPolicy>();
  for (const entry of parsedRegistry.entries) {
    if (registryMap.has(entry.command)) {
      violations.push(`duplicate COMMAND_REGISTRY entry: "${entry.command}"`);
    }
    registryMap.set(entry.command, entry.policy);

    if (!handlerSeen.has(entry.command)) {
      violations.push(
        `stale COMMAND_REGISTRY entry not registered in generate_handler!: "${entry.command}"`,
      );
    }

    const impl = options.commandImplementations?.get(entry.command);
    if (entry.policy.kind === "ReadOnly") {
      readOnlyCount += 1;
      if (MUTATION_VERB_COMMAND_RE.test(entry.command)) {
        violations.push(
          `mislabeled ReadOnly command "${entry.command}": command name expresses a mutating/external action`,
        );
      }
      if (impl) {
        for (const rule of READ_ONLY_FORBIDDEN_BODY_PATTERNS) {
          if (rule.pattern.test(impl.maskedBody)) {
            violations.push(
              `mislabeled ReadOnly command "${entry.command}" (${impl.files.join(", ")}): body performs ${rule.label}`,
            );
          }
        }
      }
    } else {
      const domain = entry.policy.domain as WriteDomainName;
      const tier = entry.policy.tier as UndoTierName;
      const allowedTiers = ALLOWED_TIERS_BY_DOMAIN[domain];
      if (!allowedTiers) {
        violations.push(
          `unknown WriteDomain "${entry.policy.domain}" on command "${entry.command}"`,
        );
      } else {
        domainCounts[domain] += 1;
        if (!allowedTiers.has(tier)) {
          violations.push(
            `invalid (WriteDomain, UndoTier) pair (${entry.policy.domain}, ${entry.policy.tier}) on command "${entry.command}"`,
          );
        }
      }
      if ((EXPECTED_UNDO_TIERS as readonly string[]).includes(tier)) {
        tierCounts[tier] += 1;
      } else {
        violations.push(
          `unknown UndoTier "${entry.policy.tier}" on command "${entry.command}"`,
        );
      }

      if (entry.policy.tier === "Guarded") {
        if (GUARDED_FORBIDDEN_ACTION_NAME_RE.test(entry.command)) {
          violations.push(
            `mislabeled Guarded command "${entry.command}": external/process/auth/probe/export actions cannot promise undo`,
          );
        }
        if (EXTERNAL_LIVE_IMPORT_COMMANDS.has(entry.command)) {
          violations.push(
            `mislabeled Guarded command "${entry.command}": unmanaged external live-file import must use Retain (B), not Guarded (A)`,
          );
        }
        const disqualifiedReason = GUARDED_DISQUALIFIED_REASONS[entry.command];
        if (disqualifiedReason) {
          violations.push(
            `mislabeled Guarded command "${entry.command}": ${disqualifiedReason}`,
          );
        }
        if (impl) {
          for (const rule of GUARDED_FORBIDDEN_BODY_PATTERNS) {
            if (rule.pattern.test(impl.maskedBody)) {
              violations.push(
                `mislabeled Guarded command "${entry.command}" (${impl.files.join(", ")}): ${rule.label}`,
              );
            }
          }
        }
      }
    }
  }

  for (const command of handlerSeen) {
    if (!registryMap.has(command)) {
      violations.push(
        `unregistered Tauri command in generate_handler! missing from COMMAND_REGISTRY: "${command}"`,
      );
    }
  }

  if (readOnlyCount === 0) {
    violations.push("missing ReadOnly coverage in COMMAND_REGISTRY");
  }
  for (const domain of EXPECTED_WRITE_DOMAINS) {
    if (domainCounts[domain] === 0) {
      violations.push(`missing WriteDomain coverage: ${domain}`);
    }
  }
  for (const tier of EXPECTED_UNDO_TIERS) {
    if (tierCounts[tier] === 0) {
      violations.push(`missing UndoTier coverage: ${tier}`);
    }
  }

  return {
    handlerCommands: parsedHandlers.commands,
    registryEntries: parsedRegistry.entries,
    domainCounts,
    tierCounts,
    readOnlyCount,
    violations,
  };
}

function injectIntoGenerateHandler(
  libRustSource: string,
  injectedEntry: string,
): string {
  const marker = "commands::list_config_pack_candidates,";
  if (!libRustSource.includes(marker)) {
    throw new Error(`Expected ${marker} in src-tauri/src/lib.rs`);
  }
  return libRustSource.replace(
    marker,
    `${marker}\n            ${injectedEntry},`,
  );
}

function replaceRequired(
  source: string,
  pattern: RegExp | string,
  replacement: string,
): string {
  const next = source.replace(pattern, replacement);
  if (next === source) {
    throw new Error(`Expected pattern ${String(pattern)} to match source`);
  }
  return next;
}

describe("Write command recovery snapshot registry guard (#508 AC-5)", () => {
  const libSource = readRepoFile("src-tauri/src/lib.rs");
  const registryPath = "src-tauri/src/services/change_snapshot/registry.rs";
  const commandImplementations = loadTauriCommandImplementations();

  it("verifies the single Rust COMMAND_REGISTRY covers every real generate_handler! command with valid domain, tier, and 10-domain coverage", () => {
    expect(fs.existsSync(path.join(repositoryRoot, registryPath))).toBe(true);
    const registrySource = readRepoFile(registryPath);
    const result = evaluateSnapshotRegistryGuard({
      libRustSource: libSource,
      registryRustSource: registrySource,
      commandImplementations,
      requireResolvedImplementations: true,
    });

    expect(result.violations).toEqual([]);
    expect(result.handlerCommands.length).toBeGreaterThanOrEqual(449);
    expect(result.registryEntries.length).toBe(result.handlerCommands.length);
    expect(result.readOnlyCount).toBeGreaterThan(0);

    for (const domain of EXPECTED_WRITE_DOMAINS) {
      expect(result.domainCounts[domain]).toBeGreaterThan(0);
    }
    for (const tier of EXPECTED_UNDO_TIERS) {
      expect(result.tierCounts[tier]).toBeGreaterThan(0);
    }
  });

  it("fails closed when any new Tauri command is added to generate_handler! without explicit registry declaration regardless of command naming", () => {
    const registrySource = readRepoFile(registryPath);

    for (const [injectedEntry, expectedName] of [
      ["commands::brand_new_write_command", "brand_new_write_command"],
      [
        "commands::get_sneaky_unregistered_reader",
        "get_sneaky_unregistered_reader",
      ],
      ["bare_root_handler_fn", "bare_root_handler_fn"],
      ["nested::submod::CamelCaseHandler", "CamelCaseHandler"],
      ["commands::r#override", "override"],
    ] as const) {
      const mutatedLib = injectIntoGenerateHandler(libSource, injectedEntry);
      const result = evaluateSnapshotRegistryGuard({
        libRustSource: mutatedLib,
        registryRustSource: registrySource,
        commandImplementations,
      });
      expect(result.violations).toEqual(
        expect.arrayContaining([
          `unregistered Tauri command in generate_handler! missing from COMMAND_REGISTRY: "${expectedName}"`,
        ]),
      );
    }

    const macroBypassLib = injectIntoGenerateHandler(
      libSource,
      "delegate_hidden_commands!()",
    );
    const macroBypassResult = evaluateSnapshotRegistryGuard({
      libRustSource: macroBypassLib,
      registryRustSource: registrySource,
      commandImplementations,
    });
    expect(
      macroBypassResult.violations.some((item) =>
        item.includes("malformed generate_handler! entry"),
      ),
    ).toBe(true);
  });

  it("fails closed on duplicate entries in generate_handler! or COMMAND_REGISTRY and on stale registry rows", () => {
    const registrySource = readRepoFile(registryPath);

    const duplicateHandlerLib = injectIntoGenerateHandler(
      libSource,
      "commands::add_provider",
    );
    const dupHandlerResult = evaluateSnapshotRegistryGuard({
      libRustSource: duplicateHandlerLib,
      registryRustSource: registrySource,
      commandImplementations,
    });
    expect(dupHandlerResult.violations).toEqual(
      expect.arrayContaining([
        'duplicate generate_handler! command: "add_provider"',
      ]),
    );

    const duplicateRegistrySource = replaceRequired(
      registrySource,
      'read_only("list_config_pack_candidates"),',
      'read_only("list_config_pack_candidates"),\n    read_only("list_config_pack_candidates"),',
    );
    const dupRegistryResult = evaluateSnapshotRegistryGuard({
      libRustSource: libSource,
      registryRustSource: duplicateRegistrySource,
      commandImplementations,
    });
    expect(dupRegistryResult.violations).toEqual(
      expect.arrayContaining([
        'duplicate COMMAND_REGISTRY entry: "list_config_pack_candidates"',
      ]),
    );

    const staleRegistrySource = replaceRequired(
      registrySource,
      'read_only("list_config_pack_candidates"),',
      'read_only("list_config_pack_candidates"),\n    read_only("retired_legacy_command"),',
    );
    const staleResult = evaluateSnapshotRegistryGuard({
      libRustSource: libSource,
      registryRustSource: staleRegistrySource,
      commandImplementations,
    });
    expect(staleResult.violations).toEqual(
      expect.arrayContaining([
        'stale COMMAND_REGISTRY entry not registered in generate_handler!: "retired_legacy_command"',
      ]),
    );
  });

  it("fails closed on mislabeled ReadOnly or Guarded commands, invalid domain-tier pairs, and prefix heuristics in policy_for", () => {
    const registrySource = readRepoFile(registryPath);

    // 1. Mutating verb mislabeled ReadOnly
    const verbAsReadOnly = replaceRequired(
      registrySource,
      /write\(\s*"add_provider",\s*WriteDomain::ModelsAndProviders,\s*UndoTier::Guarded,?\s*\)/u,
      'read_only("add_provider")',
    );
    expect(
      evaluateSnapshotRegistryGuard({
        libRustSource: libSource,
        registryRustSource: verbAsReadOnly,
        commandImplementations,
      }).violations.some((v) =>
        v.includes('mislabeled ReadOnly command "add_provider"'),
      ),
    ).toBe(true);

    // 2. Non-write-prefixed DB-seeding `get_model_pricing` mislabeled ReadOnly (caught by Rust body inspection)
    const getPricingAsReadOnly = replaceRequired(
      registrySource,
      /write\(\s*"get_model_pricing",\s*WriteDomain::CredentialAuditAndUsage,\s*UndoTier::AuditOnly,?\s*\)/u,
      'read_only("get_model_pricing")',
    );
    expect(
      evaluateSnapshotRegistryGuard({
        libRustSource: libSource,
        registryRustSource: getPricingAsReadOnly,
        commandImplementations,
      }).violations.some(
        (v) =>
          v.includes('mislabeled ReadOnly command "get_model_pricing"') &&
          v.includes("SQLite model pricing seed/sync write"),
      ),
    ).toBe(true);

    // 3. Vault-secret-destroying `delete_provider`, mixed `save_settings`, raw-delete `delete_daily_memory_file`, and external-live `import_default_config` mislabeled Guarded
    for (const [targetPattern, replacement, commandName] of [
      [
        /write\(\s*"delete_provider",\s*WriteDomain::ModelsAndProviders,\s*UndoTier::AuditOnly,?\s*\)/u,
        'write("delete_provider", WriteDomain::ModelsAndProviders, UndoTier::Guarded)',
        "delete_provider",
      ],
      [
        /write\(\s*"save_settings",\s*WriteDomain::SettingsPathsAndConnections,\s*UndoTier::AuditOnly,?\s*\)/u,
        'write("save_settings", WriteDomain::SettingsPathsAndConnections, UndoTier::Guarded)',
        "save_settings",
      ],
      [
        /write\(\s*"delete_daily_memory_file",\s*WriteDomain::ProjectAndClientRules,\s*UndoTier::AuditOnly,?\s*\)/u,
        'write("delete_daily_memory_file", WriteDomain::ProjectAndClientRules, UndoTier::Guarded)',
        "delete_daily_memory_file",
      ],
      [
        /write\(\s*"import_default_config",\s*WriteDomain::ModelsAndProviders,\s*UndoTier::Retain,?\s*\)/u,
        'write("import_default_config", WriteDomain::ModelsAndProviders, UndoTier::Guarded)',
        "import_default_config",
      ],
    ] as const) {
      const mislabeledGuarded = replaceRequired(
        registrySource,
        targetPattern,
        replacement,
      );
      expect(
        evaluateSnapshotRegistryGuard({
          libRustSource: libSource,
          registryRustSource: mislabeledGuarded,
          commandImplementations,
        }).violations.some((v) =>
          v.includes(`mislabeled Guarded command "${commandName}"`),
        ),
      ).toBe(true);
    }

    // 4. Invalid (WriteDomain, UndoTier) pair against the 10-domain matrix
    const invalidMatrixPair = replaceRequired(
      registrySource,
      /write\(\s*"apply_change_plan",\s*WriteDomain::BatchSyncAndUndo,\s*UndoTier::Inherit,?\s*\)/u,
      'write("apply_change_plan", WriteDomain::BatchSyncAndUndo, UndoTier::Guarded)',
    );
    expect(
      evaluateSnapshotRegistryGuard({
        libRustSource: libSource,
        registryRustSource: invalidMatrixPair,
        commandImplementations,
      }).violations,
    ).toEqual(
      expect.arrayContaining([
        'invalid (WriteDomain, UndoTier) pair (BatchSyncAndUndo, Guarded) on command "apply_change_plan"',
      ]),
    );

    // 5. Prefix-inference heuristic injected into `policy_for`
    const prefixHeuristicRegistry = replaceRequired(
      registrySource,
      /fn policy_for\(command: &str\) -> Option<CommandPolicy> \{/u,
      'fn policy_for(command: &str) -> Option<CommandPolicy> {\n    let _ = command.starts_with("get_");',
    );
    expect(
      evaluateSnapshotRegistryGuard({
        libRustSource: libSource,
        registryRustSource: prefixHeuristicRegistry,
        commandImplementations,
      }).violations,
    ).toEqual(
      expect.arrayContaining([
        "policy_for must perform exact command lookup without prefix/substring/regex heuristics",
      ]),
    );
  });

  it("fails closed when any of the 10 WriteDomains or 5 UndoTiers loses coverage", () => {
    const registrySource = readRepoFile(registryPath);

    const missingPromptsDomain = registrySource.replaceAll(
      "WriteDomain::Prompts",
      "WriteDomain::ProjectAndClientRules",
    );
    expect(missingPromptsDomain).not.toBe(registrySource);
    expect(
      evaluateSnapshotRegistryGuard({
        libRustSource: libSource,
        registryRustSource: missingPromptsDomain,
        commandImplementations,
      }).violations,
    ).toEqual(
      expect.arrayContaining(["missing WriteDomain coverage: Prompts"]),
    );

    const missingRetainTier = registrySource
      .replace(
        /WriteDomain::Prompts,\s*UndoTier::Retain/gu,
        "WriteDomain::ProjectAndClientRules, UndoTier::AuditOnly",
      )
      .replace(/UndoTier::Retain(\s*,?\s*\))/gu, "UndoTier::AuditOnly$1");
    expect(missingRetainTier).not.toBe(registrySource);
    expect(
      evaluateSnapshotRegistryGuard({
        libRustSource: libSource,
        registryRustSource: missingRetainTier,
        commandImplementations,
      }).violations,
    ).toEqual(expect.arrayContaining(["missing UndoTier coverage: Retain"]));
  });
});
