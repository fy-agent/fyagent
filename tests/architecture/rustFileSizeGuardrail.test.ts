import fs from "node:fs";
import path from "node:path";
import { describe, expect, it } from "vitest";

const repositoryRoot = path.resolve(process.cwd());

/**
 * Hard ceiling for every new or unratcheted Rust source file in the repository.
 * Includes inline `#[cfg(test)]` blocks because oversized monoliths blow up
 * AI/reviewer context windows regardless of whether lines are prod or test code.
 */
export const MAX_RS_FILE_LINES = 1000;

/**
 * Tolerance band before a shrunk legacy entry must be tightened.
 * Prevents noisy conflicts on trivial 1-2 line edits while locking in every real split.
 */
export const RATCHET_SHRINK_TOLERANCE_LINES = 200;

interface OversizedRsFileEntry {
  readonly path: string;
  readonly maxLines: number;
}

/**
 * Downward-only baseline ratchet for legacy `.rs` files still above 1,000 lines.
 *
 * Rules (enforced by `.trellis/spec/backend/rust-file-size.md` and `AGENTS.md`):
 * - NEVER add a new file here or raise an existing `maxLines` cap to silence a failure.
 * - Split oversized modules into private sibling submodules + `tests/` (<= 1,000 lines each).
 * - Remove an entry once its file drops to <= 1,000 lines or is deleted/renamed.
 * - Lower `maxLines` whenever a file shrinks by more than 200 lines.
 */
const LEGACY_OVERSIZED_RS_FILE_RATCHET: readonly OversizedRsFileEntry[] = [
  { path: "src-tauri/src/agent_install/desktop.rs", maxLines: 1036 },
  { path: "src-tauri/src/agent_install/inventory.rs", maxLines: 1339 },
  { path: "src-tauri/src/agent_install/mod.rs", maxLines: 1380 },
  { path: "src-tauri/src/agent_install/windows.rs", maxLines: 1350 },
  { path: "src-tauri/src/app_config.rs", maxLines: 1104 },
  { path: "src-tauri/src/claude_desktop_config.rs", maxLines: 1326 },
  { path: "src-tauri/src/codex_desktop/platform/macos/bundle.rs", maxLines: 1041 },
  { path: "src-tauri/src/codex_desktop/platform/macos/dmg.rs", maxLines: 1819 },
  { path: "src-tauri/src/codex_desktop/platform/windows/helper.rs", maxLines: 1977 },
  { path: "src-tauri/src/codex_desktop/platform/windows/package_bridge.rs", maxLines: 1451 },
  { path: "src-tauri/src/codex_desktop/temp.rs", maxLines: 1565 },
  { path: "src-tauri/src/codex_history_migration.rs", maxLines: 1282 },
  { path: "src-tauri/src/commands/agent_catalog.rs", maxLines: 1050 },
  { path: "src-tauri/src/commands/credential_vault.rs", maxLines: 1096 },
  { path: "src-tauri/src/commands/provider.rs", maxLines: 2177 },
  { path: "src-tauri/src/config.rs", maxLines: 1737 },
  { path: "src-tauri/src/database/backup.rs", maxLines: 1951 },
  { path: "src-tauri/src/database/dao/managed_auth.rs", maxLines: 1092 },
  { path: "src-tauri/src/database/dao/providers.rs", maxLines: 1131 },
  { path: "src-tauri/src/database/fde_restore_tests.rs", maxLines: 1259 },
  { path: "src-tauri/src/database/schema.rs", maxLines: 5170 },
  { path: "src-tauri/src/database/tests.rs", maxLines: 1588 },
  { path: "src-tauri/src/deeplink/tests.rs", maxLines: 1158 },
  { path: "src-tauri/src/hermes_config.rs", maxLines: 1138 },
  { path: "src-tauri/src/lib.rs", maxLines: 4479 },
  { path: "src-tauri/src/omp_config/mod.rs", maxLines: 1694 },
  { path: "src-tauri/src/provider.rs", maxLines: 1181 },
  { path: "src-tauri/src/proxy/handlers.rs", maxLines: 3494 },
  { path: "src-tauri/src/proxy/providers/claude.rs", maxLines: 1011 },
  { path: "src-tauri/src/proxy/providers/codex.rs", maxLines: 1200 },
  { path: "src-tauri/src/proxy/providers/codex_oauth_auth.rs", maxLines: 2150 },
  { path: "src-tauri/src/proxy/providers/copilot_auth.rs", maxLines: 1551 },
  { path: "src-tauri/src/proxy/providers/transform_codex_anthropic.rs", maxLines: 1634 },
  { path: "src-tauri/src/proxy/providers/transform_codex_chat.rs", maxLines: 2242 },
  { path: "src-tauri/src/proxy/providers/transform_codex_responses_xai_sanitize.rs", maxLines: 1082 },
  { path: "src-tauri/src/proxy/providers/transform_gemini.rs", maxLines: 1279 },
  { path: "src-tauri/src/proxy/providers/transform_responses.rs", maxLines: 2775 },
  { path: "src-tauri/src/proxy/providers/xai_oauth_auth.rs", maxLines: 1201 },
  { path: "src-tauri/src/proxy/response_processor.rs", maxLines: 1441 },
  { path: "src-tauri/src/proxy/workbuddy.rs", maxLines: 1063 },
  { path: "src-tauri/src/services/antigravity/importer.rs", maxLines: 1060 },
  { path: "src-tauri/src/services/change_snapshot/config_write.rs", maxLines: 1107 },
  { path: "src-tauri/src/services/change_snapshot/config_write_tests.rs", maxLines: 1768 },
  { path: "src-tauri/src/services/codex_desktop/mod.rs", maxLines: 1452 },
  { path: "src-tauri/src/services/coding_plan.rs", maxLines: 1806 },
  { path: "src-tauri/src/services/managed_auth/codex_handoff_tests.rs", maxLines: 1695 },
  { path: "src-tauri/src/services/managed_auth/proxy_refresh_tests.rs", maxLines: 1135 },
  { path: "src-tauri/src/services/managed_auth/service.rs", maxLines: 2926 },
  { path: "src-tauri/src/services/managed_auth/subscription_opencode_tests.rs", maxLines: 1352 },
  { path: "src-tauri/src/services/managed_auth/subscription_tests.rs", maxLines: 1019 },
  { path: "src-tauri/src/services/managed_auth/subscription_workbuddy_tests.rs", maxLines: 1971 },
  { path: "src-tauri/src/services/mcp_rollback_tests.rs", maxLines: 1673 },
  { path: "src-tauri/src/services/opencode_models.rs", maxLines: 1333 },
  { path: "src-tauri/src/services/provider/batch_setup.rs", maxLines: 1555 },
  { path: "src-tauri/src/services/provider/credentials/tests.rs", maxLines: 1934 },
  { path: "src-tauri/src/services/provider/live.rs", maxLines: 2390 },
  { path: "src-tauri/src/services/provider/model_overview.rs", maxLines: 1270 },
  { path: "src-tauri/src/services/qoderwork.rs", maxLines: 1934 },
  { path: "src-tauri/src/services/remote_push/transport.rs", maxLines: 2207 },
  { path: "src-tauri/src/services/session_usage.rs", maxLines: 3699 },
  { path: "src-tauri/src/services/session_usage_codex.rs", maxLines: 2431 },
  { path: "src-tauri/src/services/session_usage_gemini.rs", maxLines: 2533 },
  { path: "src-tauri/src/services/session_usage_opencode.rs", maxLines: 1018 },
  { path: "src-tauri/src/services/skill/bulk_assignment.rs", maxLines: 1350 },
  { path: "src-tauri/src/services/skill/bulk_assignment/tests.rs", maxLines: 1155 },
  { path: "src-tauri/src/services/subscription.rs", maxLines: 1755 },
  { path: "src-tauri/src/services/tooling.rs", maxLines: 5438 },
  { path: "src-tauri/src/services/tooling/grok.rs", maxLines: 1499 },
  { path: "src-tauri/src/services/traework.rs", maxLines: 1469 },
  { path: "src-tauri/src/services/workbench/catalog/tests.rs", maxLines: 1347 },
  { path: "src-tauri/src/services/workbuddy/config.rs", maxLines: 1223 },
  { path: "src-tauri/src/services/workbuddy/subscription.rs", maxLines: 1266 },
  { path: "src-tauri/src/services/workbuddy/windows_storage.rs", maxLines: 1063 },
  { path: "src-tauri/src/services/workspace_pack/e2e_tests.rs", maxLines: 2072 },
  { path: "src-tauri/src/services/workspace_pack/mod.rs", maxLines: 1121 },
  { path: "src-tauri/src/session_manager/providers/claude.rs", maxLines: 1707 },
  { path: "src-tauri/src/session_manager/providers/codex.rs", maxLines: 2220 },
  { path: "src-tauri/src/session_manager/providers/codex_items.rs", maxLines: 1076 },
  { path: "src-tauri/src/session_manager/providers/opencode.rs", maxLines: 1251 },
  { path: "src-tauri/src/settings.rs", maxLines: 1209 },
  { path: "src-tauri/src/tray.rs", maxLines: 1130 },
  { path: "src-tauri/tests/mcp_commands.rs", maxLines: 2100 },
  { path: "src-tauri/tests/provider_commands.rs", maxLines: 1116 },
  { path: "src-tauri/tests/provider_service.rs", maxLines: 5390 },
  { path: "src-tauri/user-helper/src/windows.rs", maxLines: 2667 },
];

function collectRustFiles(rootDir: string): Map<string, number> {
  const results = new Map<string, number>();

  function walk(currentDir: string) {
    for (const entry of fs.readdirSync(currentDir, { withFileTypes: true })) {
      if (
        entry.name === "target" ||
        entry.name === "node_modules" ||
        entry.name === ".git"
      ) {
        continue;
      }
      const fullPath = path.join(currentDir, entry.name);
      if (entry.isDirectory()) {
        walk(fullPath);
      } else if (entry.isFile() && entry.name.endsWith(".rs")) {
        const rel = path.relative(rootDir, fullPath).split(path.sep).join("/");
        const content = fs.readFileSync(fullPath, "utf8");
        const lineCount =
          content.length === 0
            ? 0
            : content.split(/\r?\n/u).length - (content.endsWith("\n") ? 1 : 0);
        results.set(rel, lineCount);
      }
    }
  }

  walk(rootDir);
  return results;
}

function auditRustFileSizes(
  observed: ReadonlyMap<string, number>,
  ratchet: readonly OversizedRsFileEntry[],
  maxLines = MAX_RS_FILE_LINES,
  shrinkTolerance = RATCHET_SHRINK_TOLERANCE_LINES,
): string[] {
  const violations: string[] = [];
  const byPath = new Map<string, OversizedRsFileEntry>();

  for (const entry of ratchet) {
    if (byPath.has(entry.path)) {
      violations.push(`Duplicate ratchet entry: ${entry.path}`);
      continue;
    }
    if (entry.maxLines <= maxLines) {
      violations.push(
        `Invalid ratchet entry (already <= ${maxLines}): ${entry.path} (maxLines=${entry.maxLines})`,
      );
      continue;
    }
    byPath.set(entry.path, entry);
  }

  for (const [relPath, actual] of [...observed.entries()].sort(([a], [b]) =>
    a.localeCompare(b),
  )) {
    const entry = byPath.get(relPath);
    if (!entry) {
      if (actual > maxLines) {
        violations.push(
          `New or unratcheted oversized Rust file: ${relPath} has ${actual} lines (limit: ${maxLines}). Split into private sibling submodules and tests/.`,
        );
      }
      continue;
    }
    if (actual > entry.maxLines) {
      violations.push(
        `Oversized Rust file grew: ${relPath} is ${actual} lines (ratcheted cap: ${entry.maxLines}). Extract new code into a small private submodule instead of growing this monolith.`,
      );
    } else if (actual <= maxLines) {
      violations.push(
        `Ratchet entry resolved: ${relPath} is now ${actual} lines (<= ${maxLines}). Remove it from LEGACY_OVERSIZED_RS_FILE_RATCHET.`,
      );
    } else if (entry.maxLines - actual > shrinkTolerance) {
      violations.push(
        `Stale ratchet cap: ${relPath} shrank from ${entry.maxLines} to ${actual} lines (saved ${entry.maxLines - actual} > ${shrinkTolerance}). Tighten maxLines to ${actual}.`,
      );
    }
  }

  for (const entry of [...ratchet].sort((a, b) => a.path.localeCompare(b.path))) {
    if (!observed.has(entry.path)) {
      violations.push(
        `Missing ratcheted file: ${entry.path} no longer exists. Remove it from LEGACY_OVERSIZED_RS_FILE_RATCHET.`,
      );
    }
  }

  return violations;
}

describe("Rust file size budget guardrail", () => {
  it("keeps all new .rs files <= 1,000 lines and freezes legacy monoliths with a downward ratchet", () => {
    const observed = collectRustFiles(repositoryRoot);
    expect(observed.size).toBeGreaterThanOrEqual(700);
    expect(auditRustFileSizes(observed, LEGACY_OVERSIZED_RS_FILE_RATCHET)).toEqual([]);
  });

  it("detects unratcheted bloat, growth, resolved entries, stale caps, and missing files", () => {
    const baseline = new Map<string, number>([
      ["src-tauri/src/new_bloat.rs", 1001],
      ["src-tauri/src/grew.rs", 1501],
      ["src-tauri/src/fixed.rs", 950],
      ["src-tauri/src/shrunk.rs", 1600],
      ["src-tauri/src/ok.rs", 400],
    ]);
    const ratchet: OversizedRsFileEntry[] = [
      { path: "src-tauri/src/grew.rs", maxLines: 1500 },
      { path: "src-tauri/src/fixed.rs", maxLines: 1200 },
      { path: "src-tauri/src/shrunk.rs", maxLines: 2000 },
      { path: "src-tauri/src/deleted.rs", maxLines: 1800 },
    ];

    const violations = auditRustFileSizes(baseline, ratchet);
    expect(violations).toHaveLength(5);
    expect(violations.some((v) => v.includes("new_bloat.rs"))).toBe(true);
    expect(violations.some((v) => v.includes("grew.rs"))).toBe(true);
    expect(violations.some((v) => v.includes("fixed.rs"))).toBe(true);
    expect(violations.some((v) => v.includes("shrunk.rs"))).toBe(true);
    expect(violations.some((v) => v.includes("deleted.rs"))).toBe(true);
  });
});
