import { spawnSync } from "node:child_process";
import fs from "node:fs";
import path from "node:path";
import { ESLint } from "eslint";
import { parse as parseToml } from "smol-toml";
import ts from "typescript";
import { describe, expect, it } from "vitest";

const repositoryRoot = path.resolve(process.cwd());
const subsystemToken = ["w", "sl"].join("");

const LEGACY_TYPED_TAURI_INVOKE_RATCHET = new Set([
  "src/shared/platform/tauri/feature-ports/changeSnapshots.ts::batch_toggle_mcp_app",
  "src/shared/platform/tauri/feature-ports/changeSnapshots.ts::batch_toggle_skill_app",
  "src/shared/platform/tauri/feature-ports/changeSnapshots.ts::list_change_snapshots",
  "src/shared/platform/tauri/feature-ports/changeSnapshots.ts::undo_change_snapshot",
  "src/shared/platform/tauri/feature-ports/models.ts::apply_provider_quick_setup_with_result",
  "src/shared/platform/tauri/feature-ports/models.ts::fetch_workbuddy_models",
  "src/shared/platform/tauri/feature-ports/models.ts::get_workbuddy_model_ids",
  "src/shared/platform/tauri/feature-ports/models.ts::get_workbuddy_status",
  "src/shared/platform/tauri/feature-ports/models.ts::save_workbuddy_models",
  "src/shared/platform/tauri/feature-ports/providerAggregation.ts::add_provider_with_result",
  "src/shared/platform/tauri/feature-ports/providerAggregation.ts::adopt_codex_stack_catalog",
  "src/shared/platform/tauri/feature-ports/providerAggregation.ts::set_proxy_stack_member",
  "src/shared/platform/tauri/feature-ports/providerAggregation.ts::switch_provider_with_result",
  "src/shared/platform/tauri/feature-ports/providerAggregation.ts::update_provider_with_result",
  "src/shared/platform/tauri/feature-ports/simple.ts::add_skill_repo",
  "src/shared/platform/tauri/feature-ports/simple.ts::check_skill_updates",
  "src/shared/platform/tauri/feature-ports/simple.ts::delete_mcp_server",
  "src/shared/platform/tauri/feature-ports/simple.ts::delete_skill_backup",
  "src/shared/platform/tauri/feature-ports/simple.ts::discover_available_skills_page",
  "src/shared/platform/tauri/feature-ports/simple.ts::get_mcp_servers",
  "src/shared/platform/tauri/feature-ports/simple.ts::get_settings",
  "src/shared/platform/tauri/feature-ports/simple.ts::get_skill_backups",
  "src/shared/platform/tauri/feature-ports/simple.ts::get_skill_repos",
  "src/shared/platform/tauri/feature-ports/simple.ts::import_skills_from_apps",
  "src/shared/platform/tauri/feature-ports/simple.ts::install_skill_unified",
  "src/shared/platform/tauri/feature-ports/simple.ts::install_skillhub",
  "src/shared/platform/tauri/feature-ports/simple.ts::install_skills_from_zip",
  "src/shared/platform/tauri/feature-ports/simple.ts::migrate_skill_storage",
  "src/shared/platform/tauri/feature-ports/simple.ts::open_zip_file_dialog",
  "src/shared/platform/tauri/feature-ports/simple.ts::remove_skill_repo",
  "src/shared/platform/tauri/feature-ports/simple.ts::restore_skill_backup",
  "src/shared/platform/tauri/feature-ports/simple.ts::save_settings",
  "src/shared/platform/tauri/feature-ports/simple.ts::search_skillhub",
  "src/shared/platform/tauri/feature-ports/simple.ts::toggle_skill_app",
  "src/shared/platform/tauri/feature-ports/simple.ts::uninstall_skill_unified",
  "src/shared/platform/tauri/feature-ports/simple.ts::update_skill",
  "src/shared/platform/tauri/feature-ports/workspaceTransfer.ts::apply_ssh_config_push",
  "src/shared/platform/tauri/feature-ports/workspaceTransfer.ts::apply_workspace_pack_import",
  `src/shared/platform/tauri/feature-ports/workspaceTransfer.ts::apply_${subsystemToken}_config_sync`,
  "src/shared/platform/tauri/feature-ports/workspaceTransfer.ts::delete_ssh_push_profile",
  "src/shared/platform/tauri/feature-ports/workspaceTransfer.ts::export_workspace_pack",
  "src/shared/platform/tauri/feature-ports/workspaceTransfer.ts::inspect_workspace_pack",
  "src/shared/platform/tauri/feature-ports/workspaceTransfer.ts::list_ssh_hosts",
  "src/shared/platform/tauri/feature-ports/workspaceTransfer.ts::list_ssh_push_profiles",
  `src/shared/platform/tauri/feature-ports/workspaceTransfer.ts::list_${subsystemToken}_distros`,
  "src/shared/platform/tauri/feature-ports/workspaceTransfer.ts::pick_workspace_pack_export_path",
  "src/shared/platform/tauri/feature-ports/workspaceTransfer.ts::pick_workspace_pack_file",
  "src/shared/platform/tauri/feature-ports/workspaceTransfer.ts::preview_ssh_config_push",
  "src/shared/platform/tauri/feature-ports/workspaceTransfer.ts::preview_workspace_pack_export",
  `src/shared/platform/tauri/feature-ports/workspaceTransfer.ts::preview_${subsystemToken}_config_sync`,
  "src/shared/platform/tauri/feature-ports/workspaceTransfer.ts::save_ssh_push_profile",
  "src/shared/platform/tauri/feature-ports/workspaceTransfer.ts::test_ssh_target",
]);

const LEGACY_COMMAND_REQWEST_RATCHET = new Set([
  "src-tauri/src/commands/global_proxy.rs::test_proxy_url",
  "src-tauri/src/commands/hermes.rs::open_hermes_web_ui",
]);

const PUBLIC_COMMAND_MODULE_RATCHET = new Set(["skill"]);

const PUBLIC_PROXY_SUBMODULE_RATCHET = new Set([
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
]);

const LEGACY_RAW_FS_WRITE_RATCHET = new Set([
  "src-tauri/src/claude_plugin.rs::write_claude_config",
  "src-tauri/src/claude_plugin.rs::clear_claude_config",
  "src-tauri/src/proxy/providers/codex_oauth_auth.rs::backup_v1_store",
  "src-tauri/src/proxy/providers/codex_oauth_auth.rs::migrate_v1_store",
  "src-tauri/src/services/config.rs::create_backup",
  "src-tauri/src/services/env_manager.rs::create_backup",
  "src-tauri/src/services/env_manager.rs::delete_single_env",
  "src-tauri/src/services/env_manager.rs::restore_single_env",
  "src-tauri/src/services/skill.rs::create_uninstall_backup",
  "src-tauri/src/services/tooling.rs::launch_macos_terminal",
  "src-tauri/src/services/tooling/terminal.rs::launch_terminal_running",
  "src-tauri/src/services/workbuddy/config.rs::save_with_history_locked",
  "src-tauri/src/session_manager/migrate/native/gemini.rs::call",
  "src-tauri/src/session_manager/migrate/native/hermes.rs::call",
  "src-tauri/src/session_manager/migrate/native/opencode.rs::restore",
  "src-tauri/src/settings.rs::save_settings_file",
]);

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

/**
 * Lexical Rust scanner that strips ONLY items annotated with test-only attributes
 * (`#[test]`, `#[tokio::test]`, `#[cfg(test)]`, or `#[cfg(all(..., test, ...))]`),
 * while preserving `#[cfg(any(..., test))]` and 100% of production items that
 * appear after an early test item in the same file.
 */
function isRustTestOnlyAttribute(rawAttribute: string): boolean {
  const compact = rawAttribute.replace(/\s+/gu, "");
  if (compact === "#[test]" || compact === "#[tokio::test]") {
    return true;
  }
  if (!compact.startsWith("#[cfg(") || !compact.endsWith(")]")) {
    return false;
  }
  const inner = compact.slice(6, -2);
  if (inner === "test") {
    return true;
  }
  if (inner.startsWith("all(") && inner.endsWith(")")) {
    const clauses = splitTopLevelCommas(inner.slice(4, -1));
    return clauses.includes("test");
  }
  return false;
}

function splitTopLevelCommas(input: string): string[] {
  const parts: string[] = [];
  let depth = 0;
  let start = 0;
  for (let index = 0; index < input.length; index += 1) {
    const ch = input[index];
    if (ch === "(") depth += 1;
    else if (ch === ")") depth -= 1;
    else if (ch === "," && depth === 0) {
      parts.push(input.slice(start, index));
      start = index + 1;
    }
  }
  parts.push(input.slice(start));
  return parts;
}

function skipRustToken(source: string, position: number): number {
  const length = source.length;
  if (source.startsWith("//", position)) {
    const newline = source.indexOf("\n", position);
    return newline === -1 ? length : newline + 1;
  }
  if (source.startsWith("/*", position)) {
    let depth = 1;
    let cursor = position + 2;
    while (cursor < length && depth > 0) {
      if (source.startsWith("/*", cursor)) {
        depth += 1;
        cursor += 2;
      } else if (source.startsWith("*/", cursor)) {
        depth -= 1;
        cursor += 2;
      } else {
        cursor += 1;
      }
    }
    return cursor;
  }
  const rawMatch = /^b?r(#*)"/u.exec(source.slice(position));
  if (rawMatch) {
    const closing = `"${rawMatch[1]}`;
    const endIndex = source.indexOf(closing, position + rawMatch[0].length);
    return endIndex === -1 ? length : endIndex + closing.length;
  }
  if (source[position] === '"' || source.startsWith('b"', position)) {
    let cursor = position + (source[position] === "b" ? 2 : 1);
    while (cursor < length) {
      if (source[cursor] === "\\") cursor += 2;
      else if (source[cursor] === '"') return cursor + 1;
      else cursor += 1;
    }
    return length;
  }
  if (source[position] === "'") {
    const charMatch = /^'(?:\\.|[^'\\])'/u.exec(source.slice(position));
    return charMatch ? position + charMatch[0].length : position + 1;
  }
  return position + 1;
}

function skipRustWhitespaceAndComments(
  source: string,
  position: number,
): number {
  let cursor = position;
  while (cursor < source.length) {
    const ch = source[cursor];
    if (ch === " " || ch === "\t" || ch === "\r" || ch === "\n") {
      cursor += 1;
    } else if (
      source.startsWith("//", cursor) ||
      source.startsWith("/*", cursor)
    ) {
      cursor = skipRustToken(source, cursor);
    } else {
      break;
    }
  }
  return cursor;
}

function skipBalancedRustDelimiter(
  source: string,
  position: number,
  openChar: string,
  closeChar: string,
): number {
  let depth = 1;
  let cursor = position + 1;
  while (cursor < source.length && depth > 0) {
    const ch = source[cursor];
    if (ch === openChar) {
      depth += 1;
      cursor += 1;
    } else if (ch === closeChar) {
      depth -= 1;
      cursor += 1;
    } else if (
      ch === "/" ||
      ch === '"' ||
      ch === "'" ||
      ch === "r" ||
      ch === "b"
    ) {
      cursor = skipRustToken(source, cursor);
    } else {
      cursor += 1;
    }
  }
  return cursor;
}

function skipRustAnnotatedItem(source: string, position: number): number {
  let cursor = position;
  while (cursor < source.length) {
    cursor = skipRustWhitespaceAndComments(source, cursor);
    if (source.startsWith("#[", cursor)) {
      cursor = skipBalancedRustDelimiter(source, cursor + 1, "[", "]");
    } else {
      break;
    }
  }
  while (cursor < source.length) {
    const ch = source[cursor];
    if (ch === ";") return cursor + 1;
    if (ch === "{") {
      return skipBalancedRustDelimiter(source, cursor, "{", "}");
    }
    if (ch === "(") {
      cursor = skipBalancedRustDelimiter(source, cursor, "(", ")");
    } else if (ch === "[") {
      cursor = skipBalancedRustDelimiter(source, cursor, "[", "]");
    } else if (
      ch === "/" ||
      ch === '"' ||
      ch === "'" ||
      ch === "r" ||
      ch === "b"
    ) {
      cursor = skipRustToken(source, cursor);
    } else {
      cursor += 1;
    }
  }
  return cursor;
}

export function stripRustTestItems(source: string): string {
  const chunks: string[] = [];
  let cursor = 0;
  while (cursor < source.length) {
    if (source.startsWith("#[", cursor)) {
      const attrEnd = skipBalancedRustDelimiter(source, cursor + 1, "[", "]");
      const attrText = source.slice(cursor, attrEnd);
      if (isRustTestOnlyAttribute(attrText)) {
        const itemEnd = skipRustAnnotatedItem(source, attrEnd);
        const newlineCount =
          source.slice(cursor, itemEnd).split("\n").length - 1;
        chunks.push("\n".repeat(newlineCount));
        cursor = itemEnd;
        continue;
      }
    }
    const ch = source[cursor];
    if (ch === "/" || ch === '"' || ch === "'" || ch === "r" || ch === "b") {
      const next = skipRustToken(source, cursor);
      chunks.push(source.slice(cursor, next));
      cursor = next;
    } else {
      chunks.push(ch);
      cursor += 1;
    }
  }
  return chunks.join("");
}

/**
 * Replaces comments and string/char literal bodies with spaces (preserving newlines)
 * so lexical symbol checks never false-match comments or string messages.
 */
function maskRustCommentsAndStrings(source: string): string {
  const out: string[] = [];
  let cursor = 0;
  while (cursor < source.length) {
    const ch = source[cursor];
    if (
      source.startsWith("//", cursor) ||
      source.startsWith("/*", cursor) ||
      ch === '"' ||
      source.startsWith('b"', cursor) ||
      /^b?r#*"/u.test(source.slice(cursor)) ||
      (ch === "'" && /^'(?:\\.|[^'\\])'/u.test(source.slice(cursor)))
    ) {
      const end = skipRustToken(source, cursor);
      const slice = source.slice(cursor, end);
      out.push(slice.replace(/[^\n]/gu, " "));
      cursor = end;
    } else {
      out.push(ch);
      cursor += 1;
    }
  }
  return out.join("");
}

function enclosingRustFunctionName(
  maskedSource: string,
  offset: number,
): string {
  const prefix = maskedSource.slice(0, offset);
  const matches = [...prefix.matchAll(/\bfn\s+([A-Za-z_][A-Za-z0-9_]*)\b/gu)];
  return matches.at(-1)?.[1] ?? "<module>";
}

function parseRegisteredTauriHandlers(libRsSource: string): string[] {
  const production = maskRustCommentsAndStrings(
    stripRustTestItems(libRsSource),
  );
  const markerIndex = production.indexOf("generate_handler!");
  if (markerIndex === -1) {
    throw new Error("tauri::generate_handler! macro not found in lib.rs");
  }
  const openBracket = production.indexOf("[", markerIndex);
  if (openBracket === -1) {
    throw new Error("tauri::generate_handler! opening bracket not found");
  }
  const closeBracket = skipBalancedRustDelimiter(
    production,
    openBracket,
    "[",
    "]",
  );
  const body = production
    .slice(openBracket + 1, closeBracket - 1)
    .replace(/#\[[^\]]*\]/gu, "");
  return body
    .split(",")
    .map((entry) => entry.trim())
    .filter(Boolean)
    .map((entry) => entry.split("::").at(-1)!.trim());
}

interface TauriPermissionAudit {
  registeredHandlers: string[];
  duplicateHandlers: string[];
  unresolvedCapabilityPermissions: string[];
  overlappingActiveCommands: string[];
  handlersMissingPermission: string[];
  permittedMissingHandler: string[];
  permissionFileCount: number;
  declaredPermissionCount: number;
}

function auditTauriHandlerPermissionClosure(input: {
  libRsSource: string;
  capabilityJson: { permissions: string[] };
  permissionTomls: Array<{ file: string; source: string }>;
}): TauriPermissionAudit {
  const registeredHandlers = parseRegisteredTauriHandlers(input.libRsSource);
  const seenHandlers = new Set<string>();
  const duplicateHandlers = new Set<string>();
  for (const handler of registeredHandlers) {
    if (seenHandlers.has(handler)) duplicateHandlers.add(handler);
    seenHandlers.add(handler);
  }

  const declaredPermissions = new Map<string, string[]>();
  for (const { source } of input.permissionTomls) {
    const parsed = parseToml(source) as {
      permission?: Array<{
        identifier?: string;
        commands?: { allow?: string[] };
      }>;
    };
    for (const entry of parsed.permission ?? []) {
      if (typeof entry.identifier === "string") {
        declaredPermissions.set(entry.identifier, entry.commands?.allow ?? []);
      }
    }
  }

  const unresolvedCapabilityPermissions: string[] = [];
  const activeCommands: string[] = [];
  for (const permissionId of input.capabilityJson.permissions) {
    if (permissionId.includes(":")) {
      // Built-in scoped Tauri plugin permissions (e.g. log:allow-log) are audited
      // in desktopSecurityBoundary.test.ts.
      continue;
    }
    const commands = declaredPermissions.get(permissionId);
    if (!commands) {
      unresolvedCapabilityPermissions.push(permissionId);
      continue;
    }
    activeCommands.push(...commands);
  }

  const seenActive = new Set<string>();
  const overlappingActiveCommands = new Set<string>();
  for (const cmd of activeCommands) {
    if (seenActive.has(cmd)) overlappingActiveCommands.add(cmd);
    seenActive.add(cmd);
  }

  const handlersMissingPermission = [...seenHandlers]
    .filter((cmd) => !seenActive.has(cmd))
    .sort();
  const permittedMissingHandler = [...seenActive]
    .filter((cmd) => !seenHandlers.has(cmd))
    .sort();

  return {
    registeredHandlers,
    duplicateHandlers: [...duplicateHandlers].sort(),
    unresolvedCapabilityPermissions: unresolvedCapabilityPermissions.sort(),
    overlappingActiveCommands: [...overlappingActiveCommands].sort(),
    handlersMissingPermission,
    permittedMissingHandler,
    permissionFileCount: input.permissionTomls.length,
    declaredPermissionCount: declaredPermissions.size,
  };
}

interface TauriInvokeViolation {
  location: string;
  reason: string;
}

function analyzeTauriInvokeProgram(
  program: ts.Program,
  registeredHandlers: ReadonlySet<string>,
  ratchet: ReadonlySet<string>,
): {
  scannedSrcFiles: number;
  scannedBytes: number;
  scannedAstNodes: number;
  totalInvokeCalls: number;
  violations: TauriInvokeViolation[];
} {
  const checker = program.getTypeChecker();
  const srcPrefix = `${path.join(repositoryRoot, "src")}${path.sep}`;
  let scannedSrcFiles = 0;
  let scannedBytes = 0;
  let scannedAstNodes = 0;
  let totalInvokeCalls = 0;
  const violations: TauriInvokeViolation[] = [];

  for (const sourceFile of program.getSourceFiles()) {
    if (
      sourceFile.isDeclarationFile ||
      !sourceFile.fileName.startsWith(srcPrefix)
    ) {
      continue;
    }
    scannedSrcFiles += 1;
    scannedBytes += Buffer.byteLength(sourceFile.text, "utf8");
    const relPath = toPosixRelative(sourceFile.fileName);

    const visit = (node: ts.Node): void => {
      scannedAstNodes += 1;
      if (ts.isCallExpression(node)) {
        const symbol = checker.getSymbolAtLocation(node.expression);
        const resolvedSymbol =
          symbol && symbol.flags & ts.SymbolFlags.Alias
            ? checker.getAliasedSymbol(symbol)
            : symbol;
        const declFile =
          resolvedSymbol?.declarations?.[0]?.getSourceFile()?.fileName ?? "";
        if (
          declFile.includes("@tauri-apps/api") &&
          resolvedSymbol?.getName() === "invoke"
        ) {
          totalInvokeCalls += 1;
          const line =
            sourceFile.getLineAndCharacterOfPosition(node.getStart(sourceFile))
              .line + 1;
          const location = `${relPath}:${line}`;

          if (!relPath.startsWith("src/shared/platform/tauri/")) {
            violations.push({
              location,
              reason: "invoke call escaped src/shared/platform/tauri/**",
            });
          }

          const firstArg = node.arguments[0];
          if (!firstArg || !ts.isStringLiteralLike(firstArg)) {
            violations.push({
              location,
              reason: "invoke command name must be a static string literal",
            });
          } else {
            const commandName = firstArg.text;
            if (!registeredHandlers.has(commandName)) {
              violations.push({
                location,
                reason: `invoke command "${commandName}" is not registered in src-tauri/src/lib.rs generate_handler!`,
              });
            }

            const signature = checker.getResolvedSignature(node);
            const returnType = signature
              ? checker.getReturnTypeOfSignature(signature)
              : checker.getTypeAtLocation(node);
            const awaitedType =
              checker.getAwaitedType(returnType) ?? returnType;
            const awaitedName = checker.typeToString(awaitedType);

            let cursor: ts.Node = node.parent;
            if (cursor && ts.isAwaitExpression(cursor)) {
              cursor = cursor.parent;
            }
            while (cursor && ts.isParenthesizedExpression(cursor)) {
              cursor = cursor.parent;
            }
            const hasTypeAssertion = Boolean(
              cursor &&
                (ts.isAsExpression(cursor) ||
                  ts.isTypeAssertionExpression(cursor) ||
                  ts.isSatisfiesExpression(cursor)),
            );

            const ratchetKey = `${relPath}::${commandName}`;
            if (
              (awaitedName !== "unknown" && awaitedName !== "void") ||
              hasTypeAssertion
            ) {
              if (!ratchet.has(ratchetKey)) {
                violations.push({
                  location,
                  reason: `unparsed invoke boundary (${ratchetKey}) resolves to "${awaitedName}"${hasTypeAssertion ? " with type assertion" : ""}; start as unknown and validate at runtime`,
                });
              }
            }
          }
        }
      }
      ts.forEachChild(node, visit);
    };
    visit(sourceFile);
  }

  return {
    scannedSrcFiles,
    scannedBytes,
    scannedAstNodes,
    totalInvokeCalls,
    violations,
  };
}

function scanRustCommandTransportSource(
  relPath: string,
  rawSource: string,
  reqwestRatchet: ReadonlySet<string>,
): string[] {
  const stripped = stripRustTestItems(rawSource);
  const masked = maskRustCommentsAndStrings(stripped);
  const violations: string[] = [];

  const forbiddenPatterns: Array<[RegExp, string]> = [
    [/\brusqlite\b/gu, "direct rusqlite usage in command transport"],
    [/\.conn\.lock\s*\(/gu, "direct Database::conn lock in command transport"],
    [
      /\b(?:std::process::Command|tokio::process::Command|process::Command)\b/gu,
      "direct process::Command spawn in command transport",
    ],
    [
      /\b(?:std::fs::write|tokio::fs::write|fs::write)\s*\(/gu,
      "raw fs::write in command transport",
    ],
    [
      /\bcrate::commands::[A-Za-z0-9_]+\s*\(/gu,
      "cross-command invocation instead of shared service method",
    ],
  ];

  for (const [pattern, label] of forbiddenPatterns) {
    for (const match of masked.matchAll(pattern)) {
      const fnName = enclosingRustFunctionName(masked, match.index ?? 0);
      const line = masked.slice(0, match.index ?? 0).split("\n").length;
      violations.push(`${relPath}:${line} (${fnName}): ${label}`);
    }
  }

  for (const match of masked.matchAll(/\breqwest\b/gu)) {
    const offset = match.index ?? 0;
    const prefixLine = masked.slice(0, offset).split("\n").at(-1) ?? "";
    if (/^\s*use\b/u.test(prefixLine)) continue;
    const fnName = enclosingRustFunctionName(masked, offset);
    const key = `${relPath}::${fnName}`;
    if (!reqwestRatchet.has(key)) {
      const line = masked.slice(0, offset).split("\n").length;
      violations.push(
        `${relPath}:${line} (${key}): unratcheted reqwest HTTP client usage in command transport`,
      );
    }
  }

  return violations;
}

function scanRustModuleVisibility(
  modSource: string,
  allowedPublicModules: ReadonlySet<string>,
  label: string,
): string[] {
  const masked = maskRustCommentsAndStrings(stripRustTestItems(modSource));
  const violations: string[] = [];
  for (const match of masked.matchAll(
    /\bpub(?:\s*\([^)]*\))?\s+mod\s+([A-Za-z_][A-Za-z0-9_]*)\s*;/gu,
  )) {
    const visibilityToken = match[0];
    const modName = match[1];
    const isCrateScoped = /^pub\s*\(\s*crate\s*\)/u.test(visibilityToken);
    if (label === "commands/mod.rs") {
      if (!allowedPublicModules.has(modName)) {
        violations.push(
          `${label} exposes "${visibilityToken.trim()}" outside public allowlist`,
        );
      }
    } else if (!isCrateScoped && !allowedPublicModules.has(modName)) {
      violations.push(
        `${label} widens "${modName}" to public outside reviewed proxy allowlist`,
      );
    }
  }
  return violations;
}

function scanProductionRawFsWrites(
  relPath: string,
  rawSource: string,
  ratchet: ReadonlySet<string>,
): string[] {
  const stripped = stripRustTestItems(rawSource);
  const masked = maskRustCommentsAndStrings(stripped);
  const violations: string[] = [];

  const aliasedWriteNames = new Set<string>();
  for (const match of masked.matchAll(
    /\buse\s+(?:std|tokio)::fs::write(?:\s+as\s+([A-Za-z_][A-Za-z0-9_]*))?\s*;/gu,
  )) {
    aliasedWriteNames.add(match[1] ?? "write");
  }
  for (const match of masked.matchAll(
    /\buse\s+(?:std|tokio)::fs::\{([^}]*)\}/gu,
  )) {
    for (const item of match[1].split(",")) {
      const sub = /\bwrite(?:\s+as\s+([A-Za-z_][A-Za-z0-9_]*))?\b/u.exec(
        item.trim(),
      );
      if (sub) aliasedWriteNames.add(sub[1] ?? "write");
    }
  }

  const recordViolationIfUnratcheted = (offset: number) => {
    const fnName = enclosingRustFunctionName(masked, offset);
    const key = `${relPath}::${fnName}`;
    if (!ratchet.has(key)) {
      const line = masked.slice(0, offset).split("\n").length;
      violations.push(
        `${relPath}:${line} (${key}) calls raw fs::write; route user file mutations through config::atomic_write or atomic_write_private`,
      );
    }
  };

  for (const match of masked.matchAll(
    /\b(?:std::fs|tokio::fs|fs)::write\s*\(/gu,
  )) {
    recordViolationIfUnratcheted(match.index ?? 0);
  }

  for (const alias of aliasedWriteNames) {
    const aliasRegex = new RegExp(`(?<!::|\\.)\\b${alias}\\s*\\(`, "gu");
    for (const match of masked.matchAll(aliasRegex)) {
      recordViolationIfUnratcheted(match.index ?? 0);
    }
  }

  return violations;
}

interface HookConfigValidationInput {
  codexHooksRaw: string;
  cursorHooksRaw: string;
  fileExists: (relPath: string) => boolean;
  readHookScript: (relPath: string) => string;
}

function validateHookConfigs(input: HookConfigValidationInput): {
  scriptPaths: string[];
  totalHookBytes: number;
  violations: string[];
} {
  const violations: string[] = [];
  const scriptPaths = new Set<string>();

  const codex = JSON.parse(input.codexHooksRaw) as {
    hooks?: Record<
      string,
      Array<{
        matcher?: string;
        hooks?: Array<{ type?: string; command?: string; timeout?: number }>;
      }>
    >;
  };
  const codexEvents = Object.keys(codex.hooks ?? {}).sort();
  if (JSON.stringify(codexEvents) !== '["SubagentStart","UserPromptSubmit"]') {
    violations.push(
      `.codex/hooks.json must register exact events SubagentStart and UserPromptSubmit (found ${codexEvents.join(",")})`,
    );
  }
  for (const [eventName, entries] of Object.entries(codex.hooks ?? {})) {
    for (const entry of entries) {
      if (
        eventName === "SubagentStart" &&
        entry.matcher !==
          "^(?:trellis-implement|trellis-check|trellis-research)$"
      ) {
        violations.push(
          `.codex/hooks.json SubagentStart must keep closed subagent matcher (found ${String(entry.matcher)})`,
        );
      }
      for (const hook of entry.hooks ?? []) {
        if (
          typeof hook.timeout !== "number" ||
          hook.timeout <= 0 ||
          hook.timeout > 30
        ) {
          violations.push(
            `.codex/hooks.json ${eventName} has invalid timeout ${String(hook.timeout)}`,
          );
        }
        const scriptMatch =
          /(?:^|\s)(\.codex\/hooks\/[A-Za-z0-9_.-]+\.py)$/u.exec(
            hook.command ?? "",
          );
        if (!scriptMatch) {
          violations.push(
            `.codex/hooks.json ${eventName} command must target a repo-relative .codex/hooks/*.py file`,
          );
        } else {
          scriptPaths.add(scriptMatch[1]);
        }
      }
    }
  }

  const cursor = JSON.parse(input.cursorHooksRaw) as {
    version?: number;
    hooks?: Record<
      string,
      Array<{ command?: string; matcher?: string; timeout?: number }>
    >;
  };
  if (cursor.version !== 1) {
    violations.push(".cursor/hooks.json must declare version 1");
  }
  for (const [eventName, entries] of Object.entries(cursor.hooks ?? {})) {
    for (const hook of entries) {
      if (
        typeof hook.timeout !== "number" ||
        hook.timeout <= 0 ||
        hook.timeout > 30
      ) {
        violations.push(
          `.cursor/hooks.json ${eventName} has invalid timeout ${String(hook.timeout)}`,
        );
      }
      const scriptMatch =
        /(?:^|\s)(\.cursor\/hooks\/[A-Za-z0-9_.-]+\.py)$/u.exec(
          hook.command ?? "",
        );
      if (!scriptMatch) {
        violations.push(
          `.cursor/hooks.json ${eventName} command must target a repo-relative .cursor/hooks/*.py file`,
        );
      } else {
        scriptPaths.add(scriptMatch[1]);
      }
    }
  }

  let totalHookBytes = 0;
  for (const relScript of [...scriptPaths].sort()) {
    if (!input.fileExists(relScript)) {
      violations.push(
        `Hook configuration references missing script: ${relScript}`,
      );
      continue;
    }
    const content = input.readHookScript(relScript);
    totalHookBytes += Buffer.byteLength(content, "utf8");
    if (content.includes("\0") || !/\bdef\s+main\s*\(/u.test(content)) {
      violations.push(
        `Hook script ${relScript} is malformed or missing its main() entrypoint`,
      );
    }
  }

  return {
    scriptPaths: [...scriptPaths].sort(),
    totalHookBytes,
    violations,
  };
}

describe("Phase 2 non-vacuous mechanical guardrails and negative-mutation self-tests", () => {
  it("enforces ESLint AST rules across all src files and fails on >= 2 violating mutations per rule family", async () => {
    const eslint = new ESLint({ cwd: repositoryRoot });
    const srcFiles = listFilesWithExtension(
      path.join(repositoryRoot, "src"),
      /\.tsx?$/u,
    );
    const totalSrcBytes = srcFiles.reduce(
      (sum, file) => sum + fs.statSync(file).size,
      0,
    );
    expect(srcFiles.length).toBeGreaterThanOrEqual(340);
    expect(totalSrcBytes).toBeGreaterThanOrEqual(2_500_000);

    const cleanResults = await eslint.lintFiles(["src/**/*.{ts,tsx}"]);
    expect(cleanResults.length).toBe(srcFiles.length);
    const cleanErrors = cleanResults.flatMap((result) =>
      result.messages
        .filter((msg) => msg.severity === 2)
        .map(
          (msg) =>
            `${toPosixRelative(result.filePath)}:${msg.line} ${msg.ruleId}: ${msg.message}`,
        ),
    );
    expect(cleanErrors).toEqual([]);

    const negativeMutations: Array<{
      label: string;
      filePath: string;
      code: string;
      expectedRule: string;
    }> = [
      {
        label: "JSX dangerouslySetInnerHTML",
        filePath: "src/pages/agents/MutationProbe.tsx",
        code: "export function Probe({ html }: { html: string }) { return <div dangerouslySetInnerHTML={{ __html: html }} />; }\n",
        expectedRule: "no-restricted-syntax",
      },
      {
        label:
          "computed DOM innerHTML assignment and insertAdjacentHTML bypass",
        filePath: "src/shared/ui/MutationProbe.ts",
        code: 'export function inject(el: HTMLElement, raw: string) { el["innerHTML"] = raw; el.insertAdjacentHTML("beforeend", raw); }\n',
        expectedRule: "no-restricted-syntax",
      },
      {
        label: "global window.__TAURI_INTERNALS__ escape in page",
        filePath: "src/pages/models/MutationProbe.ts",
        code: "export const readTauri = (w: Record<string, unknown>) => w.__TAURI_INTERNALS__;\n",
        expectedRule: "no-restricted-syntax",
      },
      {
        label: "computed __TAURI_INTERNALS__['invoke'] bypass inside platform",
        filePath: "src/shared/platform/tauri/MutationProbe.ts",
        code: 'export const callRaw = (w: { __TAURI_INTERNALS__: { invoke: (c: string) => unknown } }) => w["__TAURI_INTERNALS__"]["invoke"]("get_settings");\n',
        expectedRule: "no-restricted-syntax",
      },
      {
        label: "inline queryKey array literal in page",
        filePath: "src/pages/skills/MutationProbe.ts",
        code: 'export const options = { queryKey: ["fyagent", "skills", "custom"] };\n',
        expectedRule: "no-restricted-syntax",
      },
      {
        label: "computed queryKey with as const bypass",
        filePath: "src/pages/mcp/MutationProbe.ts",
        code: 'export const options = { ["queryKey"]: ["fyagent", "mcp"] as const };\n',
        expectedRule: "no-restricted-syntax",
      },
      {
        label: "@ts-ignore compiler suppression",
        filePath: "src/domain/MutationProbe.ts",
        code: "// @ts-ignore\nexport const broken: string = 123;\n",
        expectedRule: "@typescript-eslint/ban-ts-comment",
      },
      {
        label: "unexplained @ts-expect-error suppression",
        filePath: "src/domain/MutationProbe2.ts",
        code: "// @ts-expect-error\nexport const broken: string = 123;\n",
        expectedRule: "@typescript-eslint/ban-ts-comment",
      },
    ];

    for (const mutation of negativeMutations) {
      const [lintResult] = await eslint.lintText(mutation.code, {
        filePath: path.join(repositoryRoot, mutation.filePath),
      });
      const errorRules = lintResult.messages
        .filter((msg) => msg.severity === 2)
        .map((msg) => msg.ruleId);
      expect(errorRules, mutation.label).toContain(mutation.expectedRule);
    }
  }, 30_000);

  it("enforces TypeScript TypeChecker unknown-boundary & registered-command closure across all invoke calls (including implicit generic inference and as-casts)", () => {
    const libRsSource = fs.readFileSync(
      path.join(repositoryRoot, "src-tauri/src/lib.rs"),
      "utf8",
    );
    const registeredHandlers = new Set(
      parseRegisteredTauriHandlers(libRsSource),
    );
    expect(registeredHandlers.size).toBeGreaterThanOrEqual(440);

    const configPath = ts.findConfigFile(
      repositoryRoot,
      ts.sys.fileExists,
      "tsconfig.json",
    );
    expect(configPath).toBeDefined();
    const configFile = ts.readConfigFile(configPath!, ts.sys.readFile);
    const parsedConfig = ts.parseJsonConfigFileContent(
      configFile.config,
      ts.sys,
      path.dirname(configPath!),
    );

    const baseProgram = ts.createProgram(
      parsedConfig.fileNames,
      parsedConfig.options,
    );
    const cleanAudit = analyzeTauriInvokeProgram(
      baseProgram,
      registeredHandlers,
      LEGACY_TYPED_TAURI_INVOKE_RATCHET,
    );

    expect(cleanAudit.scannedSrcFiles).toBeGreaterThanOrEqual(340);
    expect(cleanAudit.scannedBytes).toBeGreaterThanOrEqual(2_500_000);
    expect(cleanAudit.scannedAstNodes).toBeGreaterThanOrEqual(150_000);
    expect(cleanAudit.totalInvokeCalls).toBeGreaterThanOrEqual(200);
    expect(cleanAudit.violations).toEqual([]);

    const runWithOverlay = (virtualRelPath: string, sourceText: string) => {
      const virtualAbsPath = path.join(repositoryRoot, virtualRelPath);
      const baseHost = ts.createCompilerHost(parsedConfig.options);
      const origGetSourceFile = baseHost.getSourceFile.bind(baseHost);
      baseHost.getSourceFile = (
        fileName,
        languageVersion,
        onError,
        shouldCreateNewSourceFile,
      ) => {
        if (path.resolve(fileName) === virtualAbsPath) {
          return ts.createSourceFile(
            fileName,
            sourceText,
            languageVersion,
            true,
          );
        }
        return origGetSourceFile(
          fileName,
          languageVersion,
          onError,
          shouldCreateNewSourceFile,
        );
      };
      baseHost.fileExists = (fileName) =>
        path.resolve(fileName) === virtualAbsPath ||
        ts.sys.fileExists(fileName);
      baseHost.readFile = (fileName) =>
        path.resolve(fileName) === virtualAbsPath
          ? sourceText
          : ts.sys.readFile(fileName);

      const overlayFiles = parsedConfig.fileNames.includes(virtualAbsPath)
        ? parsedConfig.fileNames
        : [...parsedConfig.fileNames, virtualAbsPath];
      const mutatedProgram = ts.createProgram(
        overlayFiles,
        parsedConfig.options,
        baseHost,
        baseProgram,
      );
      return analyzeTauriInvokeProgram(
        mutatedProgram,
        registeredHandlers,
        LEGACY_TYPED_TAURI_INVOKE_RATCHET,
      );
    };

    // Mutation 1: Explicit generic type argument invoke<Dto>(...)
    const explicitGeneric = runWithOverlay(
      "src/shared/platform/tauri/feature-ports/__probeExplicit.ts",
      'import { invoke } from "@tauri-apps/api/core";\nexport const load = () => invoke<{ ok: boolean }>("get_agent_catalog");\n',
    );
    expect(explicitGeneric.violations.length).toBeGreaterThan(0);

    // Mutation 2: Implicit contextual generic inference (NO <T> syntax at callsite!)
    const implicitInference = runWithOverlay(
      "src/shared/platform/tauri/feature-ports/__probeImplicit.ts",
      'import { invoke } from "@tauri-apps/api/core";\nexport async function load(): Promise<{ ok: boolean }> { return invoke("get_agent_catalog"); }\n',
    );
    expect(implicitInference.violations.length).toBeGreaterThan(0);

    // Mutation 3: Post-await `as` cast on invoke<unknown>(...) + aliased import
    const asCastBypass = runWithOverlay(
      "src/shared/platform/tauri/feature-ports/__probeCast.ts",
      'import { invoke as callHost } from "@tauri-apps/api/core";\nexport async function load() { return (await callHost<unknown>("get_agent_catalog")) as { ok: boolean }; }\n',
    );
    expect(asCastBypass.violations.length).toBeGreaterThan(0);

    // Mutation 4: Unregistered native command literal + call outside platform/tauri
    const unregisteredEscape = runWithOverlay(
      "src/pages/agents/__probeEscape.ts",
      'import { invoke } from "@tauri-apps/api/core";\nexport const bad = () => invoke<unknown>("unregistered_ghost_command");\n',
    );
    expect(unregisteredEscape.violations.length).toBeGreaterThanOrEqual(2);
  }, 30_000);

  it("enforces exact disjoint-union bijection across Tauri generate_handler!, permissions/*.toml, and capabilities/default.json", () => {
    const libRsSource = fs.readFileSync(
      path.join(repositoryRoot, "src-tauri/src/lib.rs"),
      "utf8",
    );
    const capabilityJson = JSON.parse(
      fs.readFileSync(
        path.join(repositoryRoot, "src-tauri/capabilities/default.json"),
        "utf8",
      ),
    ) as { permissions: string[] };
    const permissionFiles = listFilesWithExtension(
      path.join(repositoryRoot, "src-tauri/permissions"),
      /\.toml$/u,
    );
    const permissionTomls = permissionFiles.map((file) => ({
      file: toPosixRelative(file),
      source: fs.readFileSync(file, "utf8"),
    }));

    const audit = auditTauriHandlerPermissionClosure({
      libRsSource,
      capabilityJson,
      permissionTomls,
    });
    expect(audit.permissionFileCount).toBeGreaterThanOrEqual(12);
    expect(audit.declaredPermissionCount).toBeGreaterThanOrEqual(18);
    expect(audit.registeredHandlers.length).toBeGreaterThanOrEqual(440);
    expect(audit.duplicateHandlers).toEqual([]);
    expect(audit.unresolvedCapabilityPermissions).toEqual([]);
    expect(audit.overlappingActiveCommands).toEqual([]);
    expect(audit.handlersMissingPermission).toEqual([]);
    expect(audit.permittedMissingHandler).toEqual([]);

    // Negative mutation 1: Handler registered in generate_handler! without permission
    const missingPermAudit = auditTauriHandlerPermissionClosure({
      libRsSource: libRsSource.replace(
        "tauri::generate_handler![",
        "tauri::generate_handler![commands::unpermitted_ghost_cmd,",
      ),
      capabilityJson,
      permissionTomls,
    });
    expect(missingPermAudit.handlersMissingPermission).toContain(
      "unpermitted_ghost_cmd",
    );

    // Negative mutation 2: Permission granted in active capability without registered handler
    const deadPermAudit = auditTauriHandlerPermissionClosure({
      libRsSource,
      capabilityJson: {
        permissions: [...capabilityJson.permissions, "allow-ghost-test"],
      },
      permissionTomls: [
        ...permissionTomls,
        {
          file: "src-tauri/permissions/ghost.toml",
          source:
            '[[permission]]\nidentifier = "allow-ghost-test"\ndescription = "probe"\ncommands.allow = ["unregistered_permitted_cmd"]\n',
        },
      ],
    });
    expect(deadPermAudit.permittedMissingHandler).toContain(
      "unregistered_permitted_cmd",
    );

    // Negative mutation 3: Overlapping command across two active permissions
    const overlapAudit = auditTauriHandlerPermissionClosure({
      libRsSource,
      capabilityJson: {
        permissions: [...capabilityJson.permissions, "allow-duplicate-probe"],
      },
      permissionTomls: [
        ...permissionTomls,
        {
          file: "src-tauri/permissions/dup.toml",
          source: `[[permission]]\nidentifier = "allow-duplicate-probe"\ndescription = "probe"\ncommands.allow = ["${audit.registeredHandlers[0]}"]\n`,
        },
      ],
    });
    expect(overlapAudit.overlappingActiveCommands).toContain(
      audit.registeredHandlers[0],
    );
  });

  it("enforces full-file token-aware Rust command transport & raw fs::write boundaries without #[cfg(test)] substring truncation", () => {
    const commandsDir = path.join(repositoryRoot, "src-tauri/src/commands");
    const allCommandFiles = listFilesWithExtension(
      commandsDir,
      /\.rs$/u,
    ).filter(
      (file) =>
        !file.endsWith("_tests.rs") &&
        !file.endsWith(`${path.sep}tests.rs`) &&
        !file.includes(`${path.sep}tests${path.sep}`),
    );
    let commandBytes = 0;
    const commandViolations: string[] = [];
    for (const file of allCommandFiles) {
      const raw = fs.readFileSync(file, "utf8");
      commandBytes += Buffer.byteLength(raw, "utf8");
      commandViolations.push(
        ...scanRustCommandTransportSource(
          toPosixRelative(file),
          raw,
          LEGACY_COMMAND_REQWEST_RATCHET,
        ),
      );
    }
    expect(allCommandFiles.length).toBeGreaterThanOrEqual(45);
    expect(commandBytes).toBeGreaterThanOrEqual(400_000);
    expect(commandViolations).toEqual([]);

    const commandsMod = fs.readFileSync(
      path.join(commandsDir, "mod.rs"),
      "utf8",
    );
    const proxyMod = fs.readFileSync(
      path.join(repositoryRoot, "src-tauri/src/proxy/mod.rs"),
      "utf8",
    );
    expect(
      scanRustModuleVisibility(
        commandsMod,
        PUBLIC_COMMAND_MODULE_RATCHET,
        "commands/mod.rs",
      ),
    ).toEqual([]);
    expect(
      scanRustModuleVisibility(
        proxyMod,
        PUBLIC_PROXY_SUBMODULE_RATCHET,
        "proxy/mod.rs",
      ),
    ).toEqual([]);

    const allRustFiles = listFilesWithExtension(
      path.join(repositoryRoot, "src-tauri/src"),
      /\.rs$/u,
    ).filter(
      (file) =>
        !file.endsWith("_tests.rs") &&
        !file.endsWith(`${path.sep}tests.rs`) &&
        !file.includes(`${path.sep}tests${path.sep}`),
    );
    let crateBytes = 0;
    const fsWriteViolations: string[] = [];
    for (const file of allRustFiles) {
      const raw = fs.readFileSync(file, "utf8");
      crateBytes += Buffer.byteLength(raw, "utf8");
      fsWriteViolations.push(
        ...scanProductionRawFsWrites(
          toPosixRelative(file),
          raw,
          LEGACY_RAW_FS_WRITE_RATCHET,
        ),
      );
    }
    expect(allRustFiles.length).toBeGreaterThanOrEqual(500);
    expect(crateBytes).toBeGreaterThanOrEqual(6_500_000);
    expect(fsWriteViolations).toEqual([]);

    // Negative mutation 1: Command transport violation placed AFTER an early #[cfg(test)] block
    // (a naive `split("#[cfg(test)]")[0]` scanner would miss this completely!)
    const postTestCommandSnippet = [
      "#[cfg(test)]",
      "mod early_test_helper { fn helper() {} }",
      "",
      "#[tauri::command]",
      "pub async fn sneak_sql(state: State<'_, AppState>) -> Result<(), String> {",
      "    let _guard = state.db.conn.lock().unwrap();",
      '    std::process::Command::new("whoami");',
      "    Ok(())",
      "}",
    ].join("\n");
    const postTestViolations = scanRustCommandTransportSource(
      "src-tauri/src/commands/probe.rs",
      postTestCommandSnippet,
      LEGACY_COMMAND_REQWEST_RATCHET,
    );
    expect(postTestViolations.length).toBe(2);

    // Negative mutation 2: Module visibility widening in commands/mod.rs and proxy/mod.rs
    expect(
      scanRustModuleVisibility(
        `${commandsMod}\npub mod workspace;\n`,
        PUBLIC_COMMAND_MODULE_RATCHET,
        "commands/mod.rs",
      ),
    ).not.toEqual([]);
    expect(
      scanRustModuleVisibility(
        proxyMod.replace("mod forwarder;", "pub mod forwarder;"),
        PUBLIC_PROXY_SUBMODULE_RATCHET,
        "proxy/mod.rs",
      ),
    ).not.toEqual([]);

    // Negative mutation 3: Aliased std::fs::write and #[cfg(any(unix, test))] non-test block
    const aliasedWriteSnippet = [
      "#[cfg(test)]",
      'fn unit_only() { std::fs::write("/tmp/a", b"ok").unwrap(); }',
      "",
      "use std::fs::{read_to_string, write as write_unbacked};",
      "#[cfg(any(unix, test))]",
      "pub fn mutate_live_config(p: &std::path::Path) {",
      '    write_unbacked(p, b"bypass").unwrap();',
      "}",
    ].join("\n");
    expect(
      scanProductionRawFsWrites(
        "src-tauri/src/services/probe_writer.rs",
        aliasedWriteSnippet,
        LEGACY_RAW_FS_WRITE_RATCHET,
      ),
    ).toEqual([
      "src-tauri/src/services/probe_writer.rs:7 (src-tauri/src/services/probe_writer.rs::mutate_live_config) calls raw fs::write; route user file mutations through config::atomic_write or atomic_write_private",
    ]);
  });

  it("verifies Tier-0 hook registrations, script targets, closed subagent matchers, and Python AST syntax", () => {
    const codexHooksRaw = fs.readFileSync(
      path.join(repositoryRoot, ".codex/hooks.json"),
      "utf8",
    );
    const cursorHooksRaw = fs.readFileSync(
      path.join(repositoryRoot, ".cursor/hooks.json"),
      "utf8",
    );

    const cleanHooks = validateHookConfigs({
      codexHooksRaw,
      cursorHooksRaw,
      fileExists: (rel) => {
        const full = path.join(repositoryRoot, rel);
        return fs.existsSync(full) && fs.statSync(full).isFile();
      },
      readHookScript: (rel) =>
        fs.readFileSync(path.join(repositoryRoot, rel), "utf8"),
    });
    expect(cleanHooks.scriptPaths.length).toBeGreaterThanOrEqual(5);
    expect(cleanHooks.totalHookBytes).toBeGreaterThanOrEqual(100_000);
    expect(cleanHooks.violations).toEqual([]);

    const pythonCandidates = [
      path.join(repositoryRoot, ".venv/bin/python"),
      path.join(repositoryRoot, ".venv/Scripts/python.exe"),
    ];
    const managedPython = pythonCandidates.find((candidate) =>
      fs.existsSync(candidate),
    );
    if (managedPython) {
      const pyCheck = spawnSync(
        managedPython,
        [
          "-c",
          "import ast, sys\nfor p in sys.argv[1:]:\n    ast.parse(open(p, 'rb').read(), filename=p)\n",
          ...cleanHooks.scriptPaths.map((rel) =>
            path.join(repositoryRoot, rel),
          ),
        ],
        { cwd: repositoryRoot, encoding: "utf8", windowsHide: true },
      );
      expect(pyCheck.status, pyCheck.stderr).toBe(0);
    }

    // Negative mutation 1: Dangling script path in .codex/hooks.json
    const missingScriptResult = validateHookConfigs({
      codexHooksRaw: codexHooksRaw.replace(
        ".codex/hooks/inject-workflow-state.py",
        ".codex/hooks/deleted-script.py",
      ),
      cursorHooksRaw,
      fileExists: (rel) => fs.existsSync(path.join(repositoryRoot, rel)),
      readHookScript: (rel) =>
        fs.readFileSync(path.join(repositoryRoot, rel), "utf8"),
    });
    expect(missingScriptResult.violations).toEqual(
      expect.arrayContaining([expect.stringContaining("deleted-script.py")]),
    );

    // Negative mutation 2: Unclosed wildcard SubagentStart matcher and excessive timeout
    const widenedMatcherResult = validateHookConfigs({
      codexHooksRaw: codexHooksRaw
        .replace("^(?:trellis-implement|trellis-check|trellis-research)$", ".*")
        .replace('"timeout": 15', '"timeout": 120'),
      cursorHooksRaw,
      fileExists: (rel) => fs.existsSync(path.join(repositoryRoot, rel)),
      readHookScript: (rel) =>
        fs.readFileSync(path.join(repositoryRoot, rel), "utf8"),
    });
    expect(widenedMatcherResult.violations.length).toBeGreaterThanOrEqual(2);
  });
});
