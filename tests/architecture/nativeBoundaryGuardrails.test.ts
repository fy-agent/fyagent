import fs from "node:fs";
import path from "node:path";
import { describe, expect, it } from "vitest";
import {
  auditExactCountRatchet,
  countOccurrences,
  type RatchetEntry,
} from "./support/ratchet";
import {
  collectRustFunctionSpans,
  enclosingRustFunctionName,
  hasRustCallParensAfterOptionalTurbofish,
  maskRustCommentsAndStrings,
  parseRustUseBindings,
  stripRustTestItems,
  validateRustDelimiterStack,
} from "./support/rustSource";
import {
  auditTauriHandlerPermissionClosure,
  loadRepositoryTauriAclInput,
} from "./support/tauriAcl";

const repositoryRoot = path.resolve(process.cwd());

const LEGACY_COMMAND_DB_ACCESS_RATCHET: readonly RatchetEntry[] = [
  {
    key: "src-tauri/src/commands/usage.rs::get_model_pricing",
    count: 3,
    category: "command-inline-sql",
    reason:
      "Direct lock_conn! + query_row + prepare inside commands/usage.rs; pending DAO extraction",
    trackingIssue: "#491",
  },
];

const LEGACY_COMMAND_CROSS_MODULE_HELPER_RATCHET: readonly RatchetEntry[] = [
  {
    key: "src-tauri/src/commands/provider.rs::query_provider_usage_inner",
    count: 1,
    category: "cross-command-helper-coupling",
    reason:
      "Calls crate::commands::xai_oauth::query_xai_oauth_quota_for shared pub(crate) helper; pending service extraction",
    trackingIssue: "#439",
  },
];

const LEGACY_COMMAND_REQWEST_RATCHET: readonly RatchetEntry[] = [
  {
    key: "src-tauri/src/commands/global_proxy.rs::test_proxy_url",
    count: 2,
    category: "legacy-command-http",
    reason:
      "Uncalled legacy command using reqwest directly inside commands layer",
    trackingIssue: "#438",
  },
  {
    key: "src-tauri/src/commands/hermes.rs::open_hermes_web_ui",
    count: 1,
    category: "legacy-command-http",
    reason:
      "Uncalled legacy command using reqwest probe directly inside commands layer",
    trackingIssue: "#438",
  },
];

const PUBLIC_COMMAND_MODULE_RATCHET: readonly RatchetEntry[] = [
  {
    key: "commands/mod.rs::skill",
    count: 1,
    category: "public-command-module",
    reason: "Reviewed historical public command submodule",
    trackingIssue: "#439",
  },
];

const PUBLIC_PROXY_SUBMODULE_RATCHET: readonly RatchetEntry[] = [
  "body_filter",
  "cache_injector",
  "circuit_breaker",
  "copilot_optimizer",
  "error",
  "error_mapper",
  "gemini_url",
  "handler_config",
  "handler_context",
  "http_client",
  "hyper_client",
  "log_codes",
  "media_sanitizer",
  "model_mapper",
  "opaque_state_rectifier",
  "provider_router",
  "providers",
  "response_processor",
  "session",
  "thinking_budget_rectifier",
  "thinking_optimizer",
  "thinking_rectifier",
  "usage",
].map((modName) => ({
  key: `proxy/mod.rs::${modName}`,
  count: 1,
  category: "public-proxy-submodule",
  reason: "Reviewed proxy submodule visibility surface",
  trackingIssue: "#439",
}));

/**
 * Categorized bidirectional ratchet of existing production raw `fs::write` calls.
 * Distinguishes real live user-config/settings/credential debt from benign
 * temporary/backup/IPC staging writes. Any removed callsite MUST shrink this list.
 */
const LEGACY_RAW_FS_WRITE_RATCHET: readonly RatchetEntry[] = [
  {
    key: "src-tauri/src/claude_plugin.rs::write_claude_config",
    count: 1,
    category: "user-config-debt",
    reason:
      "Live ~/.claude/config.json raw write via legacy command; pending retirement or atomic_write",
    trackingIssue: "#438",
  },
  {
    key: "src-tauri/src/claude_plugin.rs::clear_claude_config",
    count: 1,
    category: "user-config-debt",
    reason:
      "Live ~/.claude/config.json raw clear via legacy command; pending retirement or atomic_write",
    trackingIssue: "#438",
  },
  {
    key: "src-tauri/src/proxy/providers/codex_oauth_auth.rs::backup_v1_store",
    count: 1,
    category: "credential-store-debt",
    reason:
      "OAuth v1 backup written via raw fs::write; pending 0600 atomic_write_private",
    trackingIssue: "#495",
  },
  {
    key: "src-tauri/src/proxy/providers/codex_oauth_auth.rs::migrate_v1_store",
    count: 1,
    category: "credential-store-debt",
    reason:
      "OAuth v1->v2 migration written via raw fs::write instead of write_store_atomic",
    trackingIssue: "#495",
  },
  {
    key: "src-tauri/src/services/config.rs::create_backup",
    count: 1,
    category: "backup-helper",
    reason: "Uncalled legacy backup copy helper",
    trackingIssue: "#438",
  },
  {
    key: "src-tauri/src/services/env_manager.rs::create_backup",
    count: 1,
    category: "legacy-env-debt",
    reason:
      "Uncalled legacy env backup helper writing env values without 0600 permissions",
    trackingIssue: "#438",
  },
  {
    key: "src-tauri/src/services/env_manager.rs::delete_single_env",
    count: 1,
    category: "legacy-env-debt",
    reason:
      "Uncalled legacy IPC command mutating shell profile via raw fs::write",
    trackingIssue: "#438",
  },
  {
    key: "src-tauri/src/services/env_manager.rs::restore_single_env",
    count: 1,
    category: "legacy-env-debt",
    reason:
      "Uncalled legacy IPC command restoring shell profile via raw fs::write",
    trackingIssue: "#438",
  },
  {
    key: "src-tauri/src/services/skill.rs::create_uninstall_backup",
    count: 1,
    category: "ephemeral-backup-meta",
    reason: "Writes meta.json inside newly created uninstall backup directory",
  },
  {
    key: "src-tauri/src/services/tooling.rs::launch_macos_terminal",
    count: 1,
    category: "ephemeral-launcher",
    reason:
      "Writes temporary macOS launcher .sh script; pending migration to write_persisted_temp_file",
    trackingIssue: "#439",
  },
  {
    key: "src-tauri/src/services/tooling/terminal.rs::launch_terminal_running",
    count: 1,
    category: "ephemeral-launcher",
    reason:
      "Writes temporary macOS launcher .sh script; pending migration to write_persisted_temp_file",
    trackingIssue: "#439",
  },
  {
    key: "src-tauri/src/session_manager/migrate/native/gemini.rs::call",
    count: 1,
    category: "ephemeral-ipc-staging",
    reason: "Writes ephemeral request JSON in private staging tempfile",
  },
  {
    key: "src-tauri/src/session_manager/migrate/native/hermes.rs::call",
    count: 1,
    category: "ephemeral-ipc-staging",
    reason: "Writes ephemeral request JSON in private staging tempfile",
  },
  {
    key: "src-tauri/src/session_manager/migrate/native/opencode.rs::restore",
    count: 1,
    category: "ephemeral-ipc-staging",
    reason: "Writes ephemeral request JSON in private staging tempfile",
  },
  {
    key: "src-tauri/src/settings.rs::save_settings_file",
    count: 1,
    category: "app-settings-debt",
    reason:
      "Windows branch writes settings.json via raw fs::write (macOS branch uses truncate OpenOptions); pending atomic_write_private",
    trackingIssue: "#495",
  },
];

function listFilesWithExtension(directory: string, pattern: RegExp): string[] {
  return fs
    .readdirSync(directory, { withFileTypes: true })
    .flatMap((entry) => {
      const fullPath = path.join(directory, entry.name);
      if (entry.isDirectory()) {
        return listFilesWithExtension(fullPath, pattern);
      }
      return entry.isFile() && pattern.test(entry.name) ? [fullPath] : [];
    })
    .sort();
}

function toPosixRelative(absolutePath: string): string {
  return path.relative(repositoryRoot, absolutePath).split(path.sep).join("/");
}

function isDedicatedRustTestFile(file: string): boolean {
  return (
    file.endsWith("_tests.rs") ||
    file.endsWith(`${path.sep}tests.rs`) ||
    file.includes(`${path.sep}tests${path.sep}`)
  );
}

interface CommandTransportScanResult {
  hardViolations: string[];
  dbAccessKeys: string[];
  crossModuleKeys: string[];
  reqwestKeys: string[];
}

function scanRustCommandTransportSource(
  relPath: string,
  rawSource: string,
): CommandTransportScanResult {
  const stripped = stripRustTestItems(rawSource);
  const masked = maskRustCommentsAndStrings(stripped);
  const spans = collectRustFunctionSpans(masked);
  const useBindings = parseRustUseBindings(masked);

  const hardViolations: string[] = [];
  const dbAccessKeys: string[] = [];
  const crossModuleKeys: string[] = [];
  const reqwestKeys: string[] = [];

  const recordHard = (offset: number, label: string) => {
    const fnName = enclosingRustFunctionName(masked, offset, spans);
    const line = masked.slice(0, offset).split("\n").length;
    hardViolations.push(`${relPath}:${line} (${fnName}): ${label}`);
  };

  for (const [pattern, label] of [
    [
      /\b(?:std\s*::\s*process\s*::\s*Command|tokio\s*::\s*process\s*::\s*Command|process\s*::\s*Command)\b/gu,
      "direct process::Command spawn in command transport",
    ],
    [
      /\b(?:std\s*::\s*fs|tokio\s*::\s*fs|fs)\s*::\s*write\b/gu,
      "raw fs::write in command transport",
    ],
  ] as Array<[RegExp, string]>) {
    for (const match of masked.matchAll(pattern)) {
      const offset = match.index ?? 0;
      if (
        label.startsWith("raw fs::write") &&
        !hasRustCallParensAfterOptionalTurbofish(
          masked,
          offset + match[0].length,
        )
      ) {
        continue;
      }
      recordHard(offset, label);
    }
  }

  // Catch aliased `use std::process as proc; proc::Command` and `use std::{process::Command};`
  for (const binding of useBindings) {
    if (
      binding.path === "std::process::Command" ||
      binding.path === "tokio::process::Command"
    ) {
      recordHard(
        binding.offset,
        `imported ${binding.path} in command transport`,
      );
    } else if (
      binding.path === "std::process" ||
      binding.path === "tokio::process"
    ) {
      const aliasRe = new RegExp(
        `\\b${binding.localName}\\s*::\\s*Command\\b`,
        "gu",
      );
      for (const match of masked.matchAll(aliasRe)) {
        recordHard(
          match.index ?? 0,
          `aliased ${binding.path}::Command in command transport`,
        );
      }
    }
  }

  const dbPatterns: RegExp[] = [
    /\brusqlite\b/gu,
    /\.conn\s*\.\s*lock\s*\(/gu,
    /\block_conn\s*!\s*\(/gu,
    /\.\s*(?:query_row|prepare|prepare_cached|execute_batch)\s*\(/gu,
  ];
  for (const pattern of dbPatterns) {
    for (const match of masked.matchAll(pattern)) {
      const offset = match.index ?? 0;
      const fnName = enclosingRustFunctionName(masked, offset, spans);
      dbAccessKeys.push(`${relPath}::${fnName}`);
    }
  }

  // Direct cross-command calls `crate::commands::*::*(...)`
  for (const match of masked.matchAll(
    /\bcrate\s*::\s*commands\s*::\s*(?:[A-Za-z0-9_]+\s*::\s*)*[A-Za-z0-9_]+/gu,
  )) {
    const offset = match.index ?? 0;
    if (
      hasRustCallParensAfterOptionalTurbofish(masked, offset + match[0].length)
    ) {
      const fnName = enclosingRustFunctionName(masked, offset, spans);
      crossModuleKeys.push(`${relPath}::${fnName}`);
    }
  }
  // Imported cross-command helpers AND module aliases:
  // `use crate::commands::xai_oauth::foo; foo(...)` AND `use crate::commands::xai_oauth; xai_oauth::foo(...)`
  // (No source-order restriction: Rust allows `use` below or inside functions.)
  for (const binding of useBindings) {
    if (!binding.path.startsWith("crate::commands::")) continue;
    const directCallRe = new RegExp(
      `(?<!::|\\.|\\bfn\\s+)\\b${binding.localName}\\b`,
      "gu",
    );
    for (const match of masked.matchAll(directCallRe)) {
      const offset = match.index ?? 0;
      if (
        hasRustCallParensAfterOptionalTurbofish(
          masked,
          offset + match[0].length,
        )
      ) {
        const fnName = enclosingRustFunctionName(masked, offset, spans);
        crossModuleKeys.push(`${relPath}::${fnName}`);
      }
    }
    const modMemberCallRe = new RegExp(
      `(?<!::|\\.)\\b${binding.localName}\\s*::\\s*(?:[A-Za-z0-9_]+\\s*::\\s*)*[A-Za-z0-9_]+`,
      "gu",
    );
    for (const match of masked.matchAll(modMemberCallRe)) {
      const offset = match.index ?? 0;
      if (
        hasRustCallParensAfterOptionalTurbofish(
          masked,
          offset + match[0].length,
        )
      ) {
        const fnName = enclosingRustFunctionName(masked, offset, spans);
        crossModuleKeys.push(`${relPath}::${fnName}`);
      }
    }
  }

  for (const match of masked.matchAll(/\breqwest\b/gu)) {
    const offset = match.index ?? 0;
    const fnName = enclosingRustFunctionName(masked, offset, spans);
    reqwestKeys.push(`${relPath}::${fnName}`);
  }

  return {
    hardViolations,
    dbAccessKeys,
    crossModuleKeys,
    reqwestKeys,
  };
}

function scanRustPublicModuleDeclarations(
  modSource: string,
  label: "commands/mod.rs" | "proxy/mod.rs",
): string[] {
  const masked = maskRustCommentsAndStrings(stripRustTestItems(modSource));
  const observedPublicKeys: string[] = [];

  for (const match of masked.matchAll(
    /\bpub(?:\s*\([^)]*\))?\s+mod\s+((?:r#)?[A-Za-z_][A-Za-z0-9_]*)\s*(?:;|\{)/gu,
  )) {
    const visibilityToken = match[0];
    const modName = match[1];
    const isNarrowCrateOnly =
      /^pub\s*\(\s*(?:crate|self|in\s+crate(?:::[A-Za-z0-9_]+)*)\s*\)/u.test(
        visibilityToken,
      );
    const isPubSuper = /^pub\s*\(\s*super\s*\)/u.test(visibilityToken);

    if (label === "commands/mod.rs") {
      observedPublicKeys.push(`${label}::${modName}`);
    } else if (!isNarrowCrateOnly && !isPubSuper) {
      observedPublicKeys.push(`${label}::${modName}`);
    }
  }
  return observedPublicKeys;
}

function scanProductionRawFsWrites(
  relPath: string,
  rawSource: string,
): string[] {
  const stripped = stripRustTestItems(rawSource);
  const masked = maskRustCommentsAndStrings(stripped);
  const spans = collectRustFunctionSpans(masked);
  const useBindings = parseRustUseBindings(masked);
  const observedKeys: string[] = [];

  const aliasedWriteNames = new Set<string>();
  const aliasedFsModules = new Set<string>();

  for (const binding of useBindings) {
    if (
      binding.path === "std::fs::write" ||
      binding.path === "tokio::fs::write"
    ) {
      aliasedWriteNames.add(binding.localName);
    } else if (binding.path === "std::fs" || binding.path === "tokio::fs") {
      if (binding.localName !== "fs") {
        aliasedFsModules.add(binding.localName);
      }
    }
  }

  for (const match of masked.matchAll(
    /\b(?:std\s*::\s*fs|tokio\s*::\s*fs|fs)\s*::\s*write\b/gu,
  )) {
    const offset = match.index ?? 0;
    if (
      hasRustCallParensAfterOptionalTurbofish(masked, offset + match[0].length)
    ) {
      const fnName = enclosingRustFunctionName(masked, offset, spans);
      observedKeys.push(`${relPath}::${fnName}`);
    }
  }

  for (const modAlias of aliasedFsModules) {
    const modRegex = new RegExp(`\\b${modAlias}\\s*::\\s*write\\b`, "gu");
    for (const match of masked.matchAll(modRegex)) {
      const offset = match.index ?? 0;
      if (
        hasRustCallParensAfterOptionalTurbofish(
          masked,
          offset + match[0].length,
        )
      ) {
        const fnName = enclosingRustFunctionName(masked, offset, spans);
        observedKeys.push(`${relPath}::${fnName}`);
      }
    }
  }

  for (const alias of aliasedWriteNames) {
    const aliasRegex = new RegExp(`(?<!::|\\.|\\bfn\\s+)\\b${alias}\\b`, "gu");
    for (const match of masked.matchAll(aliasRegex)) {
      const offset = match.index ?? 0;
      if (
        hasRustCallParensAfterOptionalTurbofish(
          masked,
          offset + match[0].length,
        )
      ) {
        const fnName = enclosingRustFunctionName(masked, offset, spans);
        observedKeys.push(`${relPath}::${fnName}`);
      }
    }
  }

  return observedKeys;
}

describe("Native boundary guardrails: Rust extractor, ACL closure, and bidirectional debt ratchets", () => {
  it("strips test-only Rust constructs accurately without swallowing production items, match guards, or const generics", () => {
    // 1. Struct fields, nested `>>>`, enum variants, match guards (`if x < 0`), pattern destructuring (`T { x } =>`),
    //    const generics (`fn f() -> A<{1+1}>`), generic return fns, parameterized tokio::test, and `#![cfg(test)]`
    const mixedConstructs = [
      "struct Service {",
      "    live: usize,",
      "    #[cfg(test)]",
      "    hook: Arc<Mutex<Option<Hook>>>,",
      "}",
      "pub fn after_struct() { let _ = 1; }",
      "enum Mode {",
      "    Live,",
      "    #[cfg(test)]",
      "    Mock { seed: u64, flag: bool },",
      "}",
      "pub fn match_guard_fn(n: i32, t: T) -> Result<(), ()> {",
      "    match n {",
      "        #[cfg(test)]",
      "        x if x < 0 => (),",
      "        _ => production(),",
      "    }",
      "    match t {",
      "        #[cfg(test)]",
      "        T { x } => test_only(x),",
      "        _ => prod_branch(),",
      "    }",
      "    Ok(())",
      "}",
      "pub fn const_generic_fn() -> A<{1 + 1}> {",
      '    std::fs::write("inside_const_generic_fn", b"x").unwrap();',
      "    A",
      "}",
      "#[cfg(test)]",
      "pub(super) fn generic_return_test() -> Result<String, CustomError> {",
      '    std::fs::write("/tmp/test", b"ok").unwrap();',
      '    Ok("x".into())',
      "}",
      '#[tokio::test(flavor = "multi_thread")]',
      "async fn parameterized_tokio_test() {",
      '    std::fs::write("/tmp/tokio", b"ok").unwrap();',
      "}",
      "mod inner_test_only {",
      "    #![cfg(test)]",
      '    fn hidden() { std::fs::write("/tmp/inner", b"ok").unwrap(); }',
      "}",
      "#[cfg(test)] const SMALL: bool = 1 < 2;",
      "const LIVE_AFTER_TEST_CONST: bool = 2 > 1;",
      "pub fn after_inner_test() {}",
    ].join("\n");

    const stripped = stripRustTestItems(mixedConstructs);
    const masked = maskRustCommentsAndStrings(stripped);
    expect(stripped).toContain("pub fn after_struct()");
    expect(stripped).toContain("_ => production(),");
    expect(stripped).toContain("_ => prod_branch(),");
    expect(stripped).toContain("const LIVE_AFTER_TEST_CONST: bool = 2 > 1;");
    expect(stripped).toContain("pub fn after_inner_test()");
    expect(stripped).not.toContain("const SMALL:");
    expect(stripped).not.toContain("hook:");
    expect(stripped).not.toContain("Mock {");
    expect(stripped).not.toContain("test_only(x)");
    expect(stripped).not.toContain("generic_return_test");
    expect(stripped).not.toContain("parameterized_tokio_test");
    expect(stripped).not.toContain("hidden()");
    expect(validateRustDelimiterStack(masked)).toBeNull();

    // Verify const-generic fn attributes call inside real body, not `<module>`
    const constGenericCallOffset = masked.indexOf("std::fs::write");
    expect(enclosingRustFunctionName(masked, constGenericCallOffset)).toBe(
      "const_generic_fn",
    );

    // 2. Non-BMP emoji preserves exact UTF-16 length + Unicode char literal + C-string + post-fn isolation
    const edgeTokens = [
      "pub fn first_fn() {",
      "    // 🚀 non-BMP surrogate pair comment",
      "    let sep = '\\u{2028}';",
      '    let cstr = c"std::fs::write";',
      "    let _ = (sep, cstr);",
      "}",
      'static AFTER: &str = "ok";',
    ].join("\n");
    const maskedEdge = maskRustCommentsAndStrings(edgeTokens);
    expect(maskedEdge.length).toBe(edgeTokens.length);
    expect(maskedEdge).not.toContain("std::fs::write");
    const afterOffset = maskedEdge.indexOf("static AFTER");
    expect(enclosingRustFunctionName(maskedEdge, afterOffset)).toBe("<module>");

    // 3. Preserves production items across ALL 7 previously swallowed files + strips deployment.rs test fn
    for (const [rel, expectedSymbol] of [
      [
        "src-tauri/src/codex_desktop/platform.rs",
        "fn open_artifact_for_pinning",
      ],
      ["src-tauri/src/config/recovery.rs", "struct VerifiedFileRecovery"],
      ["src-tauri/src/config/recovery.rs", "fn verified_file_recovery"],
      [
        "src-tauri/src/services/proxy.rs",
        "fn inspect_codex_switch_environment",
      ],
      ["src-tauri/src/services/skill.rs", "impl Default for SkillService"],
      ["src-tauri/src/services/skill.rs", "fn invalidate_discovery_cache"],
      ["src-tauri/src/updater/mod.rs", "struct UpdateState"],
      ["src-tauri/src/updater/mod.rs", "fn attach"],
      ["src-tauri/src/services/session_usage_codex.rs", "CODEX_REPLAY_CACHES"],
      [
        "src-tauri/src/services/workbuddy/subscription.rs",
        "fn subscription_fault",
      ],
    ]) {
      const strippedLive = stripRustTestItems(
        fs.readFileSync(path.join(repositoryRoot, rel), "utf8"),
      );
      expect(strippedLive, `${rel} must retain ${expectedSymbol}`).toContain(
        expectedSymbol,
      );
    }
    const deploymentStripped = stripRustTestItems(
      fs.readFileSync(
        path.join(
          repositoryRoot,
          "src-tauri/src/codex_desktop/platform/windows/deployment.rs",
        ),
        "utf8",
      ),
    );
    expect(deploymentStripped).not.toContain("fn current_process_sid_for_test");
    expect(deploymentStripped).toContain("fn volume_root_for");
  });

  it("enforces handler/permission/capability set closure including cross-permission deny and duplicate IDs", () => {
    const input = loadRepositoryTauriAclInput(repositoryRoot);
    const audit = auditTauriHandlerPermissionClosure(input);

    expect(audit.registeredHandlers).toContain("get_settings");
    expect(audit.registeredHandlers.length).toBeGreaterThanOrEqual(200);
    expect(audit.permissionFileCount).toBeGreaterThanOrEqual(8);
    expect(audit.duplicateHandlers).toEqual([]);
    expect(audit.duplicatePermissionIdentifiers).toEqual([]);
    expect(audit.unresolvedCapabilityPermissions).toEqual([]);
    expect(audit.overlappingActiveCommands).toEqual([]);
    expect(audit.allowDenyConflicts).toEqual([]);
    expect(audit.handlersMissingPermission).toEqual([]);
    expect(audit.permittedMissingHandler).toEqual([]);

    // Mutation 1: Handler registered without permission
    const missingPerm = auditTauriHandlerPermissionClosure({
      ...input,
      libRsSource: input.libRsSource.replace(
        "tauri::generate_handler![",
        "tauri::generate_handler![commands::unpermitted_ghost_cmd,",
      ),
    });
    expect(missingPerm.handlersMissingPermission).toEqual([
      "unpermitted_ghost_cmd",
    ]);

    // Mutation 2: Active permission grants unregistered handler
    const deadPerm = auditTauriHandlerPermissionClosure({
      ...input,
      capabilityJson: {
        ...input.capabilityJson,
        permissions: [...input.capabilityJson.permissions, "allow-ghost-test"],
      },
      permissionTomls: [
        ...input.permissionTomls,
        {
          file: "src-tauri/permissions/ghost.toml",
          source:
            '[[permission]]\nidentifier = "allow-ghost-test"\ndescription = "probe"\ncommands.allow = ["unregistered_permitted_cmd"]\n',
        },
      ],
    });
    expect(deadPerm.permittedMissingHandler).toEqual([
      "unregistered_permitted_cmd",
    ]);

    // Mutation 3: Overlapping active command across two permissions
    const overlap = auditTauriHandlerPermissionClosure({
      ...input,
      capabilityJson: {
        ...input.capabilityJson,
        permissions: [
          ...input.capabilityJson.permissions,
          "allow-duplicate-probe",
        ],
      },
      permissionTomls: [
        ...input.permissionTomls,
        {
          file: "src-tauri/permissions/dup.toml",
          source: `[[permission]]\nidentifier = "allow-duplicate-probe"\ndescription = "probe"\ncommands.allow = ["${audit.registeredHandlers[0]}"]\n`,
        },
      ],
    });
    expect(overlap.overlappingActiveCommands).toEqual([
      audit.registeredHandlers[0],
    ]);

    // Mutation 4: Duplicate permission identifier across TOML files
    const dupId = auditTauriHandlerPermissionClosure({
      ...input,
      permissionTomls: [
        ...input.permissionTomls,
        {
          file: "src-tauri/permissions/dup-id.toml",
          source:
            '[[permission]]\nidentifier = "allow-app-updater"\ndescription = "dup"\ncommands.allow = []\n',
        },
      ],
    });
    expect(dupId.duplicatePermissionIdentifiers).toEqual(["allow-app-updater"]);

    // Mutation 5: Cross-permission deny conflicts with allow in another TOML and removes command from effective set
    const crossDeny = auditTauriHandlerPermissionClosure({
      ...input,
      capabilityJson: {
        ...input.capabilityJson,
        permissions: [
          ...input.capabilityJson.permissions,
          "deny-settings-probe",
        ],
      },
      permissionTomls: [
        ...input.permissionTomls,
        {
          file: "src-tauri/permissions/deny-probe.toml",
          source:
            '[[permission]]\nidentifier = "deny-settings-probe"\ndescription = "cross-permission deny"\ncommands.deny = ["get_settings"]\n',
        },
      ],
    });
    expect(crossDeny.allowDenyConflicts).toEqual([
      expect.stringContaining("get_settings"),
    ]);
    expect(crossDeny.activeAllowedCommands.has("get_settings")).toBe(false);
    expect(crossDeny.handlersMissingPermission).toContain("get_settings");

    // Mutation 6: #[cfg(test)] entry inside generate_handler! must not truncate subsequent handlers
    const cfgTestHandler = auditTauriHandlerPermissionClosure({
      ...input,
      libRsSource: input.libRsSource.replace(
        "tauri::generate_handler![",
        "tauri::generate_handler![\n#[cfg(test)]\ncommands::only_in_tests,",
      ),
    });
    expect(cfgTestHandler.registeredHandlers.length).toBe(
      audit.registeredHandlers.length,
    );
    expect(cfgTestHandler.handlersMissingPermission).toEqual([]);
  });

  it("enforces full-crate Rust delimiter stack, transport, visibility, and raw fs::write bidirectional ratchets", () => {
    const commandsDir = path.join(repositoryRoot, "src-tauri/src/commands");
    const allCommandFiles = listFilesWithExtension(
      commandsDir,
      /\.rs$/u,
    ).filter((file) => !isDedicatedRustTestFile(file));
    expect(allCommandFiles.length).toBeGreaterThanOrEqual(25);

    const commandHardViolations: string[] = [];
    const observedDbKeys: string[] = [];
    const observedCrossKeys: string[] = [];
    const observedReqwestKeys: string[] = [];

    for (const file of allCommandFiles) {
      const raw = fs.readFileSync(file, "utf8");
      const result = scanRustCommandTransportSource(toPosixRelative(file), raw);
      commandHardViolations.push(...result.hardViolations);
      observedDbKeys.push(...result.dbAccessKeys);
      observedCrossKeys.push(...result.crossModuleKeys);
      observedReqwestKeys.push(...result.reqwestKeys);
    }

    expect(commandHardViolations).toEqual([]);
    expect(
      auditExactCountRatchet(
        countOccurrences(observedDbKeys),
        LEGACY_COMMAND_DB_ACCESS_RATCHET,
        "LEGACY_COMMAND_DB_ACCESS_RATCHET",
      ).violations,
    ).toEqual([]);
    expect(
      auditExactCountRatchet(
        countOccurrences(observedCrossKeys),
        LEGACY_COMMAND_CROSS_MODULE_HELPER_RATCHET,
        "LEGACY_COMMAND_CROSS_MODULE_HELPER_RATCHET",
      ).violations,
    ).toEqual([]);
    expect(
      auditExactCountRatchet(
        countOccurrences(observedReqwestKeys),
        LEGACY_COMMAND_REQWEST_RATCHET,
        "LEGACY_COMMAND_REQWEST_RATCHET",
      ).violations,
    ).toEqual([]);

    // Module visibility checks
    const commandsMod = fs.readFileSync(
      path.join(commandsDir, "mod.rs"),
      "utf8",
    );
    const proxyMod = fs.readFileSync(
      path.join(repositoryRoot, "src-tauri/src/proxy/mod.rs"),
      "utf8",
    );
    expect(
      auditExactCountRatchet(
        countOccurrences(
          scanRustPublicModuleDeclarations(commandsMod, "commands/mod.rs"),
        ),
        PUBLIC_COMMAND_MODULE_RATCHET,
        "PUBLIC_COMMAND_MODULE_RATCHET",
      ).violations,
    ).toEqual([]);
    expect(
      auditExactCountRatchet(
        countOccurrences(
          scanRustPublicModuleDeclarations(proxyMod, "proxy/mod.rs"),
        ),
        PUBLIC_PROXY_SUBMODULE_RATCHET,
        "PUBLIC_PROXY_SUBMODULE_RATCHET",
      ).violations,
    ).toEqual([]);

    // Stack-based delimiter check across ALL .rs files under src-tauri/src (all 561 files!),
    // while scanning non-test production files for raw fs::write.
    const allCrateRustFiles = listFilesWithExtension(
      path.join(repositoryRoot, "src-tauri/src"),
      /\.rs$/u,
    );
    expect(allCrateRustFiles.length).toBeGreaterThanOrEqual(300);

    const stackErrors: string[] = [];
    const observedFsWriteKeys: string[] = [];
    for (const file of allCrateRustFiles) {
      const rel = toPosixRelative(file);
      const raw = fs.readFileSync(file, "utf8");
      const masked = maskRustCommentsAndStrings(stripRustTestItems(raw));
      const stackIssue = validateRustDelimiterStack(masked);
      if (stackIssue) {
        stackErrors.push(`${rel}: ${stackIssue}`);
      }
      if (!isDedicatedRustTestFile(file)) {
        observedFsWriteKeys.push(...scanProductionRawFsWrites(rel, raw));
      }
    }
    expect(stackErrors).toEqual([]);

    const fsWriteAudit = auditExactCountRatchet(
      countOccurrences(observedFsWriteKeys),
      LEGACY_RAW_FS_WRITE_RATCHET,
      "LEGACY_RAW_FS_WRITE_RATCHET",
    );
    expect(fsWriteAudit.violations).toEqual([]);
    expect(fsWriteAudit.observedTotal).toBe(15);

    // Negative mutation probes for every Rust bypass class
    // 1. Command transport: spaced `lock_conn ! (`, multiline `.conn.lock()`, aliased `use std::process as proc`,
    //    `use reqwest::Client`, imported helper AND imported command module alias (placed after callsite!)
    const cmdMutation = [
      "#[cfg(test)]",
      "mod early_tests { fn t() {} }",
      "use std::process as proc;",
      "use reqwest::Client;",
      "pub fn bad_cmd(db: &Db) {",
      "    let _c = crate::database::lock_conn ! (db.conn);",
      "    let _m = db.conn\n        .lock();",
      '    let _ = proc::Command::new("sh");',
      "    let _ = Client::new();",
      "    let _ = query_xai_oauth_quota_for();",
      "    let _ = xai_oauth::query_xai_oauth_quota_for();",
      "}",
      "use crate::commands::xai_oauth;",
      "use crate::commands::xai_oauth::query_xai_oauth_quota_for;",
    ].join("\n");
    const cmdMutResult = scanRustCommandTransportSource(
      "src-tauri/src/commands/probe.rs",
      cmdMutation,
    );
    expect(cmdMutResult.hardViolations.length).toBe(1);
    expect(cmdMutResult.dbAccessKeys.length).toBe(2);
    expect(cmdMutResult.crossModuleKeys.length).toBe(2);
    expect(cmdMutResult.reqwestKeys.length).toBe(1);

    // 2. Module visibility: inline `pub mod leaked {}` caught; `pub(super) mod` allowed in proxy/mod.rs
    expect(
      scanRustPublicModuleDeclarations(
        "pub mod leaked { pub fn x() {} }\n",
        "commands/mod.rs",
      ),
    ).toEqual(["commands/mod.rs::leaked"]);
    expect(
      scanRustPublicModuleDeclarations(
        "pub(super) mod internal_helper;\n",
        "proxy/mod.rs",
      ),
    ).toEqual([]);
    expect(
      scanRustPublicModuleDeclarations(
        "pub(super) mod widened_root_cmd;\n",
        "commands/mod.rs",
      ),
    ).toEqual(["commands/mod.rs::widened_root_cmd"]);

    // 3. Raw fs::write: nested `use std::{fs as disk, path::Path}`, `use std::fs::{self as disk2}`,
    //    nested turbofish `::<_, Vec<u8>>`, #[cfg(any(unix, test))], no fn-def FP, module-scope isolation
    const fsWriteMutation = [
      "use std::{fs as disk, path::Path};",
      "use std::fs::{self as disk2, write as raw_dump};",
      "pub fn raw_dump_def() {}",
      "#[cfg(any(unix, test))]",
      "pub fn bypass_writer(p: &Path) {",
      '    disk::write(p, b"1").unwrap();',
      '    disk2::write(p, b"2").unwrap();',
      '    raw_dump(p, b"3").unwrap();',
      "    std::fs::write::<_, Vec<u8>>(p, vec![1]).unwrap();",
      "}",
      "fn safe_fn() {}",
      'static OUTSIDE: fn() = || { std::fs::write("x", b"5").unwrap(); };',
    ].join("\n");
    const fsMutKeys = scanProductionRawFsWrites(
      "src-tauri/src/services/probe.rs",
      fsWriteMutation,
    );
    expect(fsMutKeys).toHaveLength(5);
    expect(fsMutKeys.filter((k) => k.endsWith("::bypass_writer"))).toHaveLength(
      4,
    );
    expect(fsMutKeys.filter((k) => k.endsWith("::<module>"))).toHaveLength(1);
  });
});
