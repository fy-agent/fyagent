import { describe, expect, it } from "vitest";

import {
  AGENT_CATALOG_IDS,
  AGENT_DISPLAY_ORDER,
  isOfficialOnlyAgent,
  isOfficialOnlyModelTarget,
  MCP_TARGET_IDS,
  MODEL_DIRECTORY_IDS,
  PRODUCT_DIRECTORY,
  PROMPT_APP_IDS,
  PROMPT_ONLY_DIRECTORY,
} from "@/shared/features/directory";

describe("Shared product directory", () => {
  it("keeps Agent, Skills/MCP, Models, and Prompt IDs aligned to one ordered catalog", () => {
    expect(PRODUCT_DIRECTORY.map((entry) => entry.agentId)).toEqual([
      ...AGENT_CATALOG_IDS,
    ]);
    expect(
      PRODUCT_DIRECTORY.flatMap((entry) =>
        entry.assignmentId ? [entry.assignmentId] : [],
      ),
    ).toEqual([...MCP_TARGET_IDS]);
    expect(
      new Set(PRODUCT_DIRECTORY.map((entry) => entry.modelTarget)),
    ).toEqual(new Set(MODEL_DIRECTORY_IDS));
    expect([
      ...PRODUCT_DIRECTORY.flatMap((entry) =>
        entry.promptAppId ? [entry.promptAppId] : [],
      ),
      ...PROMPT_ONLY_DIRECTORY.map((entry) => entry.promptAppId),
    ]).toEqual([...PROMPT_APP_IDS]);
    expect(AGENT_CATALOG_IDS).toEqual([
      "qoderwork",
      "trae-work",
      "workbuddy",
      "grokbuild",
      "codex",
      "claude-code",
      "opencode",
      "omp",
    ]);
    expect(AGENT_DISPLAY_ORDER).toEqual([
      "workbuddy",
      "codex",
      "claude-code",
      "opencode",
      "omp",
      "grokbuild",
      "qoderwork",
      "trae-work",
    ]);
    expect(MODEL_DIRECTORY_IDS).toEqual([
      "workbuddy",
      "codex",
      "claude",
      "opencode",
      "omp",
      "grokbuild",
      "qoderwork",
      "trae",
    ]);
    expect(AGENT_CATALOG_IDS.filter(isOfficialOnlyAgent)).toEqual([
      "qoderwork",
      "trae-work",
    ]);
    expect(MODEL_DIRECTORY_IDS.filter(isOfficialOnlyModelTarget)).toEqual([
      "qoderwork",
      "trae",
    ]);
  });
});

describe("versioned agent registry", () => {
  it("keeps matrix membership independent of presentation order", () => {
    const primary = PRODUCT_DIRECTORY.filter(
      (row) => row.matrixTier === "primary",
    );
    expect(primary.map((row) => row.assignmentId)).toEqual([...MCP_TARGET_IDS]);
    expect(
      PRODUCT_DIRECTORY.filter((row) => row.matrixTier === "extended").map(
        (row) => row.agentId,
      ),
    ).toEqual(["omp"]);
    expect(new Set(PRODUCT_DIRECTORY.map((row) => row.variantId)).size).toBe(
      PRODUCT_DIRECTORY.length,
    );
    const reordered = [...PRODUCT_DIRECTORY].reverse();
    expect(
      new Set(
        reordered
          .filter((row) => row.matrixTier === "primary")
          .map((row) => row.assignmentId),
      ),
    ).toEqual(new Set(MCP_TARGET_IDS));
  });
});
