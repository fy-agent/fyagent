import fs from "node:fs";
import { describe, expect, it } from "vitest";
import {
  maskRustCommentsAndStrings,
  skipBalancedRustDelimiter,
  stripRustTestItems,
} from "./support/rustSource";

function extractNamedRustFunctionBodies(
  productionSource: string,
  fnName: string,
): string[] {
  const masked = maskRustCommentsAndStrings(productionSource);
  const bodies: string[] = [];
  const fnRe = new RegExp(`\\bfn\\s+${fnName}\\b`, "gu");
  for (const match of masked.matchAll(fnRe)) {
    const start = match.index ?? 0;
    const openBrace = masked.indexOf("{", start);
    if (openBrace === -1) continue;
    const closeBrace = skipBalancedRustDelimiter(masked, openBrace, "{", "}");
    bodies.push(masked.slice(openBrace + 1, closeBrace - 1));
  }
  return bodies;
}

describe("native security source-order regressions", () => {
  it("keeps the reviewed account and session identifiers out of diagnostic messages across full production source", () => {
    const production = (file: string) =>
      stripRustTestItems(fs.readFileSync(`src-tauri/src/${file}`, "utf8"));

    for (const file of [
      "proxy/providers/copilot_auth.rs",
      "proxy/providers/codex_oauth_auth.rs",
    ]) {
      const source = production(file);
      expect(source).not.toContain("账号 {account_id}");
      expect(source).not.toContain("移除账号: {account_id}");
    }
    // Confirm full production coverage past line 1395 in codex_oauth_auth.rs
    expect(production("proxy/providers/codex_oauth_auth.rs")).toContain(
      "fn migrate_v1_store",
    );

    expect(production("proxy/handler_context.rs")).not.toContain(
      "Session ID: {}",
    );
    for (const [file, prefix] of [
      ["session_usage_opencode.rs", "OPENCODE"],
      ["session_usage_gemini.rs", "GEMINI"],
    ]) {
      const source = production(`services/${file}`);
      expect(source).not.toContain(`log::warn!("[${prefix}-SYNC] {msg}")`);
      expect(source).toContain("详细信息仅返回当前同步结果");
    }
    const grokSources = [
      "services/session_usage_grokbuild.rs",
      ...fs
        .readdirSync("src-tauri/src/services/session_usage_grokbuild", {
          recursive: true,
          encoding: "utf8",
        })
        .filter(
          (entry) =>
            entry.endsWith(".rs") &&
            !entry.split(/[\\/]/u).includes("tests"),
        )
        .map(
          (entry) =>
            `services/session_usage_grokbuild/${entry.split("\\").join("/")}`,
        ),
    ];
    for (const file of grokSources) {
      const grok = production(file);
      expect(grok, file).not.toContain("request_id={request_id}");
      expect(grok, file).not.toContain("插入失败 ({request_id})");
    }
  });

  it("keeps the Windows package bridge handle-pinned and non-reparsing across full production source", () => {
    const raw = fs.readFileSync(
      "src-tauri/src/codex_desktop/platform/windows/package_bridge.rs",
      "utf8",
    );
    const production = stripRustTestItems(raw);
    const masked = maskRustCommentsAndStrings(production);

    // Verify full production extraction past the early #[cfg(test)] block at line 97
    expect(masked).toContain("fn decode_sha256");

    // Require real operational usage expressions (not merely `use` imports)
    expect(masked).toMatch(/\bOBJ_CASE_INSENSITIVE\s*\|\s*OBJ_DONT_REPARSE\b/u);
    expect(masked).toMatch(
      /\bFILE_(?:DIRECTORY|NON_DIRECTORY)_FILE\s*\|\s*FILE_OPEN_REPARSE_POINT\b/u,
    );

    // Legacy `verify_exact_descriptor` stub contract:
    // either removed completely (0 defs + 0 calls), or kept strictly as a single no-op `Ok(())` stub.
    const descriptorBodies = extractNamedRustFunctionBodies(
      production,
      "verify_exact_descriptor",
    );
    const descriptorCalls = [
      ...masked.matchAll(/(?<!\bfn\s+)\bverify_exact_descriptor\s*\(/gu),
    ];
    if (descriptorBodies.length > 0) {
      expect(descriptorBodies).toHaveLength(1);
      expect(descriptorBodies[0].replace(/\s+/gu, "")).toBe("Ok(())");
    } else {
      expect(descriptorCalls).toHaveLength(0);
    }
  });
});
