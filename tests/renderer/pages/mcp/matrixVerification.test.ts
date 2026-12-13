import { describe, expect, it, vi } from "vitest";

import { verifyExtendedMatrixValue } from "@/pages/mcp/matrixReadback";
import {
  mcpAssignmentItem,
  skillAssignmentItem,
} from "@/shared/features/assignment-items";
import { verifyMatrixValue } from "@/shared/features/controls/matrixVerification";
import type { ResourceMatrixChange } from "@/shared/features/controls/ResourceAssignmentMatrix";
import {
  createMcpAssignments,
  createSkillAssignments,
  type AgentCatalogId,
  type InstalledSkill,
  type McpServer,
} from "@/shared/features/types";
import type { AgentInstallState } from "@/shared/features/agent-install-readiness";
import { createBrowserFeaturePorts } from "@/shared/platform/browser/features";
import { mockReadiness } from "./assignmentReadiness";

const REVISION = "a".repeat(64);
const MISSING_FLAG_REASON = "缺少目标分配状态，未能确认结果。请刷新后再核对。";
const DRIFT_REASON = "分配状态已变化。请移除这项草稿，核对后重新选择。";
const CONFLICT_REASON = "目标配置存在冲突，未改写。请检查后重新核对。";
const UNAVAILABLE_REASON = "无法核对目标配置，未改写。请检查后重新核对。";

function createTestPorts(
  readiness: Partial<Record<AgentCatalogId, AgentInstallState>> = {
    codex: "installed",
  },
  verifyImpl: () => Promise<boolean> = async () => true,
) {
  const ports = createBrowserFeaturePorts();
  mockReadiness(ports, readiness);
  const verify =
    vi.fn<typeof ports.changeSnapshots.verifyAssignment>(verifyImpl);
  ports.changeSnapshots.verifyAssignment = verify;
  return { ports, verify };
}

function createSyntheticMcpItem(
  apps: Record<string, boolean | undefined>,
  id = "demo-mcp",
) {
  const server: McpServer = {
    id,
    name: "Demo MCP",
    apps: apps as McpServer["apps"],
    server: { type: "stdio", command: "npx", args: ["-y", "@demo/mcp"] },
  };
  return mcpAssignmentItem(server);
}

function createSyntheticSkillItem(
  apps: Record<string, boolean | undefined>,
  id = "demo-skill",
) {
  const skill: InstalledSkill = {
    id,
    name: "Demo Skill",
    directory: id,
    apps: apps as InstalledSkill["apps"],
    contentHash: "hash-demo",
    sourceRevision: REVISION,
    installedAt: 1,
    updatedAt: 1,
    readOnly: false,
    readOnlyTargets: [],
  };
  return skillAssignmentItem(skill);
}

function createMcpChange(
  targetId: string,
  targetLabel: string,
  enabled: boolean,
): ResourceMatrixChange {
  return {
    itemId: "demo-mcp",
    itemName: "Demo MCP",
    targetId,
    targetLabel,
    enabled,
    verifyOnly: true,
  };
}

function createSkillChange(enabled: boolean): ResourceMatrixChange {
  return {
    itemId: "demo-skill",
    itemName: "Demo Skill",
    targetId: "codex",
    targetLabel: "Codex",
    enabled,
    verifyOnly: true,
  };
}

function buildAppsWithMissingKey(
  missingTarget: "codex" | "gemini",
  mode: "omitted" | "undefined",
): Record<string, boolean | undefined> {
  const apps: Record<string, boolean | undefined> = {
    ...createMcpAssignments([]),
  };
  if (mode === "omitted") {
    delete apps[missingTarget];
  } else {
    apps[missingTarget] = undefined;
  }
  return apps;
}

describe("FyAgent #514 AC-C4: verifyMatrixValue（MCP 正常目标）严格布尔校验", () => {
  it.each(["omitted", "undefined"] as const)(
    "核对撤回时缺失目标字段（%s）视为未确认并停止，绝不送往原生核对",
    async (mode) => {
      const { ports, verify } = createTestPorts({ codex: "installed" });
      const item = createSyntheticMcpItem(
        buildAppsWithMissingKey("codex", mode),
      );

      const result = await verifyMatrixValue(
        ports,
        "mcp.bulk",
        "codex",
        createMcpChange("codex", "Codex", false),
        item,
      );

      expect(result).toEqual({
        itemId: "demo-mcp",
        itemName: "Demo MCP",
        targetId: "codex",
        targetLabel: "Codex",
        reason: MISSING_FLAG_REASON,
        verifyOnly: true,
      });
      expect(verify).not.toHaveBeenCalled();
    },
  );

  it.each(["omitted", "undefined"] as const)(
    "核对启用时缺失目标字段（%s）同样视为未确认并停止，不送往原生核对",
    async (mode) => {
      const { ports, verify } = createTestPorts({ codex: "installed" });
      const item = createSyntheticMcpItem(
        buildAppsWithMissingKey("codex", mode),
      );

      const result = await verifyMatrixValue(
        ports,
        "mcp.bulk",
        "codex",
        createMcpChange("codex", "Codex", true),
        item,
      );

      expect(result).toEqual({
        itemId: "demo-mcp",
        itemName: "Demo MCP",
        targetId: "codex",
        targetLabel: "Codex",
        reason: MISSING_FLAG_REASON,
        verifyOnly: true,
      });
      expect(verify).not.toHaveBeenCalled();
    },
  );

  it("显式 false 核对撤回时继续送往原生核对并按原生结果结算", async () => {
    const { ports, verify } = createTestPorts({ codex: "installed" });
    const item = createSyntheticMcpItem(createMcpAssignments([]));

    const ok = await verifyMatrixValue(
      ports,
      "mcp.bulk",
      "codex",
      createMcpChange("codex", "Codex", false),
      item,
    );

    expect(ok).toBeNull();
    expect(verify).toHaveBeenCalledExactlyOnceWith("mcp.bulk", {
      ids: ["demo-mcp"],
      target: "codex",
      enabled: false,
      expectedIdentities: {
        "demo-mcp": expect.objectContaining({ id: "demo-mcp" }),
      },
    });

    verify.mockResolvedValueOnce(false);
    const conflict = await verifyMatrixValue(
      ports,
      "mcp.bulk",
      "codex",
      createMcpChange("codex", "Codex", false),
      item,
    );
    expect(conflict).toEqual({
      itemId: "demo-mcp",
      itemName: "Demo MCP",
      targetId: "codex",
      targetLabel: "Codex",
      reason: CONFLICT_REASON,
      verifyOnly: true,
    });

    verify.mockRejectedValueOnce(new Error("native-unavailable"));
    const unavailable = await verifyMatrixValue(
      ports,
      "mcp.bulk",
      "codex",
      createMcpChange("codex", "Codex", false),
      item,
    );
    expect(unavailable).toEqual({
      itemId: "demo-mcp",
      itemName: "Demo MCP",
      targetId: "codex",
      targetLabel: "Codex",
      reason: UNAVAILABLE_REASON,
      verifyOnly: true,
    });
  });

  it("显式 true 核对启用时正常送往原生核对并通过", async () => {
    const { ports, verify } = createTestPorts({ codex: "installed" });
    const item = createSyntheticMcpItem(createMcpAssignments(["codex"]));

    const result = await verifyMatrixValue(
      ports,
      "mcp.bulk",
      "codex",
      createMcpChange("codex", "Codex", true),
      item,
    );

    expect(result).toBeNull();
    expect(verify).toHaveBeenCalledExactlyOnceWith("mcp.bulk", {
      ids: ["demo-mcp"],
      target: "codex",
      enabled: true,
      expectedIdentities: {
        "demo-mcp": expect.objectContaining({ id: "demo-mcp" }),
      },
    });
  });

  it.each([
    { observed: true, enabled: false, label: "true 与撤回期望不符" },
    { observed: false, enabled: true, label: "false 与启用期望不符" },
  ])(
    "显式布尔值与期望不符（$label）时停止且不送往原生核对",
    async ({ observed, enabled }) => {
      const { ports, verify } = createTestPorts({ codex: "installed" });
      const item = createSyntheticMcpItem(
        createMcpAssignments(observed ? ["codex"] : []),
      );

      const result = await verifyMatrixValue(
        ports,
        "mcp.bulk",
        "codex",
        createMcpChange("codex", "Codex", enabled),
        item,
      );

      expect(result).toEqual({
        itemId: "demo-mcp",
        itemName: "Demo MCP",
        targetId: "codex",
        targetLabel: "Codex",
        reason: DRIFT_REASON,
        verifyOnly: true,
      });
      expect(verify).not.toHaveBeenCalled();
    },
  );

  it.each([
    { state: "not_installed" as const, expectedText: "软件未安装" },
    { state: "unknown" as const, expectedText: "无法确认软件是否安装" },
  ])(
    "保留 MCP 安装检查：目标状态为 $state 时在核对前拦截且不送往原生核对",
    async ({ state, expectedText }) => {
      const { ports, verify } = createTestPorts({ codex: state });
      const item = createSyntheticMcpItem(createMcpAssignments([]));

      const result = await verifyMatrixValue(
        ports,
        "mcp.bulk",
        "codex",
        createMcpChange("codex", "Codex", false),
        item,
      );

      expect(result).toEqual(
        expect.objectContaining({
          itemId: "demo-mcp",
          itemName: "Demo MCP",
          targetId: "codex",
          targetLabel: "Codex",
          verifyOnly: true,
          reason: expect.stringContaining(expectedText),
        }),
      );
      expect(ports.agentInstallReadiness.get).toHaveBeenCalledWith("codex");
      expect(verify).not.toHaveBeenCalled();
    },
  );
});

describe("FyAgent #514 AC-C4: verifyExtendedMatrixValue（Gemini 旧目标）严格布尔校验", () => {
  it.each(["omitted", "undefined"] as const)(
    "核对撤回时缺失 gemini 字段（%s）视为未确认并停止，绝不送往原生核对",
    async (mode) => {
      const { ports, verify } = createTestPorts({});
      const item = createSyntheticMcpItem(
        buildAppsWithMissingKey("gemini", mode),
      );

      const result = await verifyExtendedMatrixValue(
        ports,
        "gemini",
        createMcpChange("gemini", "Gemini", false),
        item,
      );

      expect(result).toEqual({
        itemId: "demo-mcp",
        itemName: "Demo MCP",
        targetId: "gemini",
        targetLabel: "Gemini",
        reason: MISSING_FLAG_REASON,
        verifyOnly: true,
      });
      expect(verify).not.toHaveBeenCalled();
    },
  );

  it.each(["omitted", "undefined"] as const)(
    "核对启用时缺失 gemini 字段（%s）同样视为未确认并停止，不送往原生核对",
    async (mode) => {
      const { ports, verify } = createTestPorts({});
      const item = createSyntheticMcpItem(
        buildAppsWithMissingKey("gemini", mode),
      );

      const result = await verifyExtendedMatrixValue(
        ports,
        "gemini",
        createMcpChange("gemini", "Gemini", true),
        item,
      );

      expect(result).toEqual({
        itemId: "demo-mcp",
        itemName: "Demo MCP",
        targetId: "gemini",
        targetLabel: "Gemini",
        reason: MISSING_FLAG_REASON,
        verifyOnly: true,
      });
      expect(verify).not.toHaveBeenCalled();
    },
  );

  it("gemini 显式 false 核对撤回时继续送往原生核对并按原生结果结算", async () => {
    const { ports, verify } = createTestPorts({});
    const item = createSyntheticMcpItem({
      ...createMcpAssignments([]),
      gemini: false,
    });

    const ok = await verifyExtendedMatrixValue(
      ports,
      "gemini",
      createMcpChange("gemini", "Gemini", false),
      item,
    );

    expect(ok).toBeNull();
    expect(verify).toHaveBeenCalledExactlyOnceWith("mcp.bulk", {
      ids: ["demo-mcp"],
      target: "gemini",
      enabled: false,
      expectedIdentities: {
        "demo-mcp": expect.objectContaining({ id: "demo-mcp" }),
      },
    });

    verify.mockResolvedValueOnce(false);
    const conflict = await verifyExtendedMatrixValue(
      ports,
      "gemini",
      createMcpChange("gemini", "Gemini", false),
      item,
    );
    expect(conflict).toEqual({
      itemId: "demo-mcp",
      itemName: "Demo MCP",
      targetId: "gemini",
      targetLabel: "Gemini",
      reason: CONFLICT_REASON,
      verifyOnly: true,
    });

    verify.mockRejectedValueOnce(new Error("native-unavailable"));
    const unavailable = await verifyExtendedMatrixValue(
      ports,
      "gemini",
      createMcpChange("gemini", "Gemini", false),
      item,
    );
    expect(unavailable).toEqual({
      itemId: "demo-mcp",
      itemName: "Demo MCP",
      targetId: "gemini",
      targetLabel: "Gemini",
      reason: UNAVAILABLE_REASON,
      verifyOnly: true,
    });
  });

  it("gemini 显式 true 核对启用时正常送往原生核对并通过", async () => {
    const { ports, verify } = createTestPorts({});
    const item = createSyntheticMcpItem({
      ...createMcpAssignments([]),
      gemini: true,
    });

    const result = await verifyExtendedMatrixValue(
      ports,
      "gemini",
      createMcpChange("gemini", "Gemini", true),
      item,
    );

    expect(result).toBeNull();
    expect(verify).toHaveBeenCalledExactlyOnceWith("mcp.bulk", {
      ids: ["demo-mcp"],
      target: "gemini",
      enabled: true,
      expectedIdentities: {
        "demo-mcp": expect.objectContaining({ id: "demo-mcp" }),
      },
    });
  });

  it.each([
    { observed: true, enabled: false, label: "true 与撤回期望不符" },
    { observed: false, enabled: true, label: "false 与启用期望不符" },
  ])(
    "gemini 显式布尔值与期望不符（$label）时停止且不送往原生核对",
    async ({ observed, enabled }) => {
      const { ports, verify } = createTestPorts({});
      const item = createSyntheticMcpItem({
        ...createMcpAssignments([]),
        gemini: observed,
      });

      const result = await verifyExtendedMatrixValue(
        ports,
        "gemini",
        createMcpChange("gemini", "Gemini", enabled),
        item,
      );

      expect(result).toEqual({
        itemId: "demo-mcp",
        itemName: "Demo MCP",
        targetId: "gemini",
        targetLabel: "Gemini",
        reason: DRIFT_REASON,
        verifyOnly: true,
      });
      expect(verify).not.toHaveBeenCalled();
    },
  );
});

describe("verifyMatrixValue 保留 Skills 原契约与安装检查", () => {
  it.each(["omitted", "undefined"] as const)(
    "Skills 核对撤回时缺字段（%s）保留原 Boolean 契约并送往原生核对",
    async (mode) => {
      const { ports, verify } = createTestPorts({ codex: "installed" });
      const apps: Record<string, boolean | undefined> = {
        ...createSkillAssignments([]),
      };
      if (mode === "omitted") {
        delete apps.codex;
      } else {
        apps.codex = undefined;
      }
      const item = createSyntheticSkillItem(apps);

      const result = await verifyMatrixValue(
        ports,
        "skill.bulk",
        "codex",
        createSkillChange(false),
        item,
      );

      expect(result).toBeNull();
      expect(verify).toHaveBeenCalledExactlyOnceWith("skill.bulk", {
        ids: ["demo-skill"],
        target: "codex",
        enabled: false,
        expectedIdentities: {
          "demo-skill": expect.objectContaining({
            id: "demo-skill",
            sourceRevision: REVISION,
          }),
        },
        expectedVersions: {
          "demo-skill": REVISION,
        },
      });
    },
  );

  it("Skills 显式 false/true 匹配时正常核对，不符时返回状态已变化且不调用原生核对", async () => {
    const { ports, verify } = createTestPorts({ codex: "installed" });
    const disabledItem = createSyntheticSkillItem(createSkillAssignments([]));
    const enabledItem = createSyntheticSkillItem(
      createSkillAssignments(["codex"]),
    );

    expect(
      await verifyMatrixValue(
        ports,
        "skill.bulk",
        "codex",
        createSkillChange(false),
        disabledItem,
      ),
    ).toBeNull();
    expect(
      await verifyMatrixValue(
        ports,
        "skill.bulk",
        "codex",
        createSkillChange(true),
        enabledItem,
      ),
    ).toBeNull();
    expect(verify).toHaveBeenCalledTimes(2);

    const mismatch = await verifyMatrixValue(
      ports,
      "skill.bulk",
      "codex",
      createSkillChange(false),
      enabledItem,
    );
    expect(mismatch).toEqual({
      itemId: "demo-skill",
      itemName: "Demo Skill",
      targetId: "codex",
      targetLabel: "Codex",
      reason: DRIFT_REASON,
      verifyOnly: true,
    });
    expect(verify).toHaveBeenCalledTimes(2);
  });

  it("Skills 目标未安装时按原安装检查拦截且不送往原生核对", async () => {
    const { ports, verify } = createTestPorts({ codex: "not_installed" });
    const item = createSyntheticSkillItem(createSkillAssignments([]));

    const result = await verifyMatrixValue(
      ports,
      "skill.bulk",
      "codex",
      createSkillChange(false),
      item,
    );

    expect(result).toEqual(
      expect.objectContaining({
        itemId: "demo-skill",
        itemName: "Demo Skill",
        targetId: "codex",
        targetLabel: "Codex",
        verifyOnly: true,
        reason: expect.stringContaining("软件未安装"),
      }),
    );
    expect(verify).not.toHaveBeenCalled();
  });
});
