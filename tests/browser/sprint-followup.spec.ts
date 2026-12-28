import type { BatchToggleOperation } from "../../src/shared/features/change-snapshots";
import type { McpServersMap } from "../../src/shared/features/mcp";
import type { InstalledSkill } from "../../src/shared/features/skills";
import { mkdir } from "node:fs/promises";
import path from "node:path";
import { expect, test, type Page } from "@playwright/test";
import {
  expectSingleAssignment,
  installRichTauriFeatureFixture,
} from "./support/features";
import {
  expectHealthyPage,
  expectNoHorizontalOverflow,
  monitorPageHealth,
  openRendererPage,
} from "./support";

type Scenario =
  | "skills"
  | "mcp"
  | "mismatch"
  | "uncommitted"
  | "linked"
  | "sessions";
interface SprintEvent {
  command: string;
  payload: Record<string, unknown>;
  observed?: unknown;
}
interface SprintSnapshot {
  skillIds: string[];
  skillApps: Record<string, InstalledSkill["apps"]>;
  unmanagedDirectories: string[];
  mcpApps: Record<string, McpServersMap[string]["apps"]>;
  events: SprintEvent[];
  attemptStage: string;
  hasAttestation: boolean;
}
declare global {
  interface Window {
    __FYAGENT_SPRINT_FIXTURE__: { snapshot(): SprintSnapshot };
  }
}

// Controlled Tauri-boundary runtime only: no filesystem, CLI, accounts or network.
async function installSprintFixture(page: Page, scenario: Scenario) {
  await installRichTauriFeatureFixture(page);
  await page.addInitScript(
    ({ scenario }) => {
      const targets = [
        "qoderwork",
        "trae-work",
        "workbuddy",
        "grokbuild",
        "codex",
        "claude",
        "opencode",
      ];
      const apps = (enabled: string[] = []) =>
        Object.fromEntries(
          targets.map((id) => [id, enabled.includes(id)]),
        ) as InstalledSkill["apps"];
      const unmanaged = Array.from({ length: 70 }, (_, index) => ({
        directory: `sprint-directory-${index}`,
        name: index === 69 ? "unique-import-skill" : `sprint-skill-${index}`,
        description: "Controlled observation only",
        path: `/synthetic/sprint/source-${index}`,
        foundIn: ["claude"],
        readOnly: false,
      }));
      const skills: InstalledSkill[] =
        scenario === "linked"
          ? [
              {
                id: "local:sprint-linked",
                directory: "sprint-linked",
                name: "Observed Linked Skill",
                description:
                  "Synthetic linked-source and linked-target DTO; no real link created",
                apps: apps(["claude"]),
                installedAt: 0,
                updatedAt: 1,
                contentHash: "synthetic-linked-content",
                readOnly: true,
                readOnlyTargets: ["claude"],
              },
            ]
          : [];
      const servers: McpServersMap = Object.fromEntries(
        ["success", "throw", "mismatch"].map((id) => [
          id,
          {
            id,
            name: `Sprint MCP ${id}`,
            description: "Controlled MCP assignment",
            server: { type: "stdio", command: "synthetic-never-executed" },
            apps: apps(),
          },
        ]),
      );
      // The standard write fixture and our observed snapshots must see the same data.
      const assignments = { skills, servers };
      window.__FYAGENT_FEATURE_FIXTURE__.assignments = assignments;
      let staleRead = false;
      const events: SprintEvent[] = [];
      const attempt = {
        attemptId: "22222222-2222-4222-8222-222222222222",
        requestId: "33333333-3333-4333-8333-333333333333",
        snapshotId: `fys1:${"b".repeat(64)}`,
        requestKind: "defaultImport",
        idempotencySlot: `fyslot1:${"c".repeat(64)}`,
        contentDigest: `fyc1:${"a".repeat(64)}`,
        origin: {
          originId: "11111111-1111-4111-8111-111111111111",
          providerId: "codex",
          sessionId: "sprint-source",
          cliVersion: "0.154.0",
        },
        targetProviderId: "codex",
        targetStoreId: "synthetic-sprint-store",
        targetNativeNonce: "synthetic-sprint-nonce",
        targetNativeId: "synthetic-sprint-native",
        targetWorkspace: "/synthetic/sprint/workspace",
        stage: "nextTurnRequestVerified",
        attemptCount: 1,
        createdAt: 1795478400000,
        updatedAt: 1795478401000,
        userAttestation: null as null | {
          attestedAt: number;
          claimedStage: string;
          note?: string;
        },
      };
      const snapshot = (): SprintSnapshot =>
        structuredClone({
          skillIds: skills.map((row) => row.id),
          skillApps: Object.fromEntries(
            skills.map((row) => [row.id, row.apps]),
          ),
          unmanagedDirectories: unmanaged
            .filter(
              (row) =>
                !skills.some((skill) => skill.directory === row.directory),
            )
            .map((row) => row.directory),
          mcpApps: Object.fromEntries(
            Object.entries(servers).map(([id, row]) => [id, row.apps]),
          ),
          events,
          attemptStage: attempt.stage,
          hasAttestation: attempt.userAttestation !== null,
        });
      window.__FYAGENT_SPRINT_FIXTURE__ = { snapshot };
      const delegate = window.__TAURI_INTERNALS__.invoke;
      const observed = (event: SprintEvent, value: unknown) => {
        event.observed = structuredClone(value);
        return structuredClone(value);
      };
      window.__TAURI_INTERNALS__.invoke = async (command, payload = {}) => {
        if (
          [
            "preview_assignment_write",
            "apply_assignment_write",
            "acknowledge_assignment",
            "get_write_operation_receipt",
            "list_pending_assignments",
          ].includes(command)
        ) {
          const event: SprintEvent = {
            command,
            payload: structuredClone(payload),
          };
          events.push(event);
          if (
            command === "preview_assignment_write" &&
            scenario === "uncommitted"
          )
            throw Error("Synthetic pre-write refusal");
          const result = await delegate(command, payload);
          if (command === "apply_assignment_write" && scenario === "mismatch")
            staleRead = true;
          return observed(event, result);
        }
        const handled = [
          "get_installed_skills",
          "scan_unmanaged_skills",
          "import_skills_from_apps",
          "toggle_skill_app",
          "batch_toggle_skill_app",
          "get_mcp_servers",
          "toggle_mcp_app",
          "batch_toggle_mcp_app",
        ];
        if (scenario === "sessions")
          handled.push(
            "list_restore_attempts",
            "record_user_attestation",
            "get_release_capability_matrix",
          );
        if (!handled.includes(command)) return delegate(command, payload);
        const event: SprintEvent = {
          command,
          payload: structuredClone(payload),
        };
        events.push(event);
        window.__FYAGENT_FEATURE_FIXTURE__.calls.push({ command, payload });
        switch (command) {
          case "get_installed_skills":
            return observed(event, skills);
          case "scan_unmanaged_skills":
            return observed(
              event,
              unmanaged.filter(
                (row) =>
                  !skills.some((skill) => skill.directory === row.directory),
              ),
            );
          case "import_skills_from_apps": {
            const selections = payload.imports as Array<{
              directory: string;
              apps: InstalledSkill["apps"];
            }>;
            const imported = selections.map((selection) => {
              const source = unmanaged.find(
                (row) => row.directory === selection.directory,
              );
              if (
                !source ||
                skills.some((row) => row.directory === selection.directory)
              )
                throw new Error(
                  "Unexpected duplicate or unknown synthetic import",
                );
              const row = {
                id: `local:${source.directory}`,
                directory: source.directory,
                name: source.name,
                description: source.description,
                apps: { ...selection.apps },
                installedAt: 0,
                updatedAt: 1,
                contentHash: "synthetic-imported-content",
                readOnly: false,
                readOnlyTargets: [] as string[],
              };
              skills.push(row);
              return row;
            });
            return observed(event, imported);
          }
          case "get_mcp_servers": {
            if (!staleRead) return observed(event, servers);
            // Only the first page projection is stale. A fresh read must
            // reconcile its receipt, never submit a compensating write.
            staleRead = false;
            const stale = structuredClone(servers);
            stale.mismatch.apps.codex = false;
            return observed(event, stale);
          }
          case "toggle_skill_app":
          case "batch_toggle_skill_app":
          case "toggle_mcp_app":
          case "batch_toggle_mcp_app":
            throw Error("Unexpected legacy assignment write");
          case "list_restore_attempts":
            return observed(event, [attempt]);
          case "get_release_capability_matrix":
            return [];
          case "record_user_attestation":
            if (payload.attemptId !== attempt.attemptId)
              throw new Error("Unknown synthetic receipt");
            attempt.userAttestation = {
              attestedAt: 1795478402000,
              claimedStage: String(payload.claimedStage),
              ...(typeof payload.note === "string"
                ? { note: payload.note }
                : {}),
            };
            return observed(event, attempt);
          default:
            throw new Error(`Unimplemented synthetic command ${command}`);
        }
      };
    },
    { scenario },
  );
}

async function snapshot(page: Page) {
  return page.evaluate(() => window.__FYAGENT_SPRINT_FIXTURE__.snapshot());
}
const writes = (state: SprintSnapshot, command: string) =>
  state.events.filter((event) => event.command === command);

async function captureSprintEvidence(page: Page, filename: string) {
  // Ordinary CI owns artifacts per test/project; controlled exports remain opt-in.
  const info = test.info();
  const exportRoot = process.env.FYAGENT_SPRINT_EVIDENCE_DIR;
  const destination = exportRoot
    ? path.join(exportRoot, info.project.name, filename)
    : info.outputPath(filename);
  await mkdir(path.dirname(destination), { recursive: true });
  await page.screenshot({ path: destination, fullPage: false });
  await info.attach(filename, { path: destination, contentType: "image/png" });
}

test.use({ viewport: { width: 900, height: 600 }, trace: "off" });

test("Skills imports one of seventy only after preview confirmation, then verifies its bulk assignment", async ({
  page,
}) => {
  await installSprintFixture(page, "skills");
  const health = monitorPageHealth(page);
  await openRendererPage(page, "/skills");
  const initial = await snapshot(page);
  expect(initial.unmanagedDirectories).toHaveLength(70);
  await page.getByRole("button", { name: "更多", exact: true }).click();
  await page
    .getByRole("button", { name: "导入本地 Skill", exact: true })
    .click();
  const dialog = page.getByRole("dialog", {
    name: "导入本地 Skills",
    exact: true,
  });
  await expect(
    dialog.getByRole("checkbox", {
      name: "选择 unique-import-skill",
      exact: true,
    }),
  ).toBeAttached();
  await expect(
    dialog.getByRole("button", { name: "预览导入 · 0", exact: true }),
  ).toBeDisabled();
  const search = dialog.getByRole("searchbox", {
    name: "筛选本地 Skills",
    exact: true,
  });
  await search.fill("unique-import");
  await dialog
    .getByRole("button", { name: "选择筛选结果", exact: true })
    .click();
  await search.fill("no-such-skill");
  await expect(
    dialog.getByText("没有筛选结果，已选项目仍保留。", { exact: true }),
  ).toBeVisible();
  await dialog
    .getByRole("button", { name: "预览导入 · 1", exact: true })
    .click();
  expect(writes(await snapshot(page), "import_skills_from_apps")).toHaveLength(
    0,
  );
  await dialog.getByRole("button", { name: "重新选择", exact: true }).click();
  await dialog
    .getByRole("button", { name: "预览导入 · 1", exact: true })
    .click();
  await dialog
    .getByRole("button", { name: "确认导入 · 1", exact: true })
    .click();
  await expect(dialog.getByText("导入完成", { exact: true })).toBeVisible();
  const imported = await snapshot(page);
  const imports = writes(imported, "import_skills_from_apps");
  expect(imports).toHaveLength(1);
  expect(imports[0].payload.imports).toEqual([
    {
      directory: "sprint-directory-69",
      apps: expect.objectContaining({ claude: true, codex: false }),
    },
  ]);
  expect(imported.skillIds).toEqual(["local:sprint-directory-69"]);
  expect(imported.unmanagedDirectories).toEqual(
    initial.unmanagedDirectories.slice(0, 69),
  );
  const importIndex = imported.events.findIndex(
    (event) => event.command === "import_skills_from_apps",
  );
  expect(
    imported.events
      .slice(importIndex + 1)
      .some(
        (event) =>
          event.command === "get_installed_skills" &&
          Array.isArray(event.observed) &&
          event.observed.length === 1,
      ),
  ).toBe(true);
  await dialog.getByRole("button", { name: "取消", exact: true }).click();
  await expect(dialog).toHaveCount(0);
  await page.getByRole("button", { name: "批量分配", exact: true }).click();
  const bulk = page.getByRole("dialog", {
    name: "Skills 批量分配",
    exact: true,
  });
  await expect(
    bulk.getByRole("button", { name: "预览所选 · 0", exact: true }),
  ).toBeDisabled();
  await bulk
    .getByRole("combobox", { name: "目标软件", exact: true })
    .selectOption("codex");
  await bulk.getByRole("button", { name: "选择筛选结果", exact: true }).click();
  await bulk.getByRole("button", { name: "预览所选 · 1", exact: true }).click();
  expect(writes(await snapshot(page), "batch_toggle_skill_app")).toHaveLength(
    0,
  );
  expect(writes(await snapshot(page), "apply_assignment_write")).toHaveLength(
    0,
  );
  await bulk.getByRole("button", { name: "确认执行 · 1", exact: true }).click();
  await expect(
    bulk.getByText("完成：分配已更新", { exact: true }),
  ).toBeVisible();
  await expectSingleAssignment(page, "skill.bulk", {
    id: "local:sprint-directory-69",
    target: "codex",
    enabled: true,
  });
  const finished = await snapshot(page);
  expect(writes(finished, "batch_toggle_skill_app")).toHaveLength(0);
  expect(finished.skillApps["local:sprint-directory-69"]).toEqual({
    ...imported.skillApps["local:sprint-directory-69"],
    codex: true,
  });
  expect(finished.unmanagedDirectories).toEqual(
    initial.unmanagedDirectories.slice(0, 69),
  );
  const finalSkillWrite = finished.events
    .map((event) => event.command)
    .lastIndexOf("apply_assignment_write");
  expect(
    finished.events
      .slice(finalSkillWrite + 1)
      .some((event) => event.command === "get_installed_skills"),
  ).toBe(true);
  await captureSprintEvidence(page, "sprint-skills-import-bulk-900x600.png");
  await expectHealthyPage(page, health);
});

const mcpDone = "完成：分配已更新";
const batchWrites = (s: SprintSnapshot) =>
  writes(s, "apply_assignment_write").map(({ payload }) => {
    const { targetId, operations } = payload.request as {
      targetId: string;
      operations: BatchToggleOperation[];
    };
    expect(targetId).toBe("mcp.bulk");
    expect(operations.every((op) => op.target === "codex" && op.enabled)).toBe(
      true,
    );
    return operations.map((op) => op.id);
  });

async function mcpBatch(page: Page) {
  await page.getByRole("button", { name: "批量分配", exact: true }).click();
  const dialog = page.getByRole("dialog", {
    name: "MCP 批量分配",
    exact: true,
  });
  const button = (name: string) =>
    dialog.getByRole("button", { name, exact: true });
  await expect(button("预览所选 · 0")).toBeDisabled();
  await dialog
    .getByRole("combobox", { name: "目标软件", exact: true })
    .selectOption("codex");
  const submit = async (ids: string[]) => {
    const before = await snapshot(page);
    for (const id of ids)
      await dialog
        .getByRole("checkbox", { name: "选择 Sprint MCP " + id, exact: true })
        .click();
    await button("预览所选 · " + ids.length).click();
    expect(batchWrites(await snapshot(page))).toEqual(batchWrites(before));
    expect(writes(await snapshot(page), "batch_toggle_mcp_app")).toHaveLength(
      0,
    );
    await button("确认执行 · " + ids.length).click();
  };
  return { button, dialog, submit };
}

test("MCP preserves a confirmed assignment and retries only the failed transaction after a fresh preview", async ({
  page,
}) => {
  await installSprintFixture(page, "mcp");
  const health = monitorPageHealth(page);
  await openRendererPage(page, "/mcp");
  // Native applies each submitted batch atomically. A completed operation
  // must stay untouched while the following failed batch is re-previewed.
  const initial = await mcpBatch(page);
  await initial.submit(["success"]);
  await expect(
    initial.dialog.getByText(mcpDone, { exact: true }),
  ).toBeVisible();
  await initial.button("完成").click();
  await expect(initial.dialog).toHaveCount(0);
  const { button, dialog, submit } = await mcpBatch(page);
  await page.evaluate(() => {
    window.__FYAGENT_FEATURE_FIXTURE__.assignments.failNextCommit = true;
  });
  await submit(["throw", "mismatch"]);
  const row = (name: string) =>
    dialog
      .locator("article")
      .filter({ has: page.getByText("Sprint MCP " + name, { exact: true }) });
  await expect(row("throw").getByText(/^失败：/)).toBeVisible();
  await expect(row("mismatch").getByText(/^失败：/)).toBeVisible();
  await expect(dialog.getByText(mcpDone, { exact: true })).toHaveCount(0);
  const first = await snapshot(page);
  expect(batchWrites(first)).toEqual([["success"], ["throw", "mismatch"]]);
  expect(first.mcpApps.success.codex).toBe(true);
  expect(first.mcpApps.throw.codex).toBe(false);
  expect(first.mcpApps.mismatch.codex).toBe(false);
  await button("选择未完成项重新预览").click();
  await button("预览所选 · 2").click();
  await expect(
    dialog.getByText("Sprint MCP success", { exact: true }),
  ).toHaveCount(0);
  expect(batchWrites(await snapshot(page))).toEqual(batchWrites(first));
  await button("确认执行 · 2").click();
  await expect(dialog.getByText(mcpDone, { exact: true })).toHaveCount(2);
  const last = await snapshot(page);
  expect(batchWrites(last)).toEqual([
    ["success"],
    ["throw", "mismatch"],
    ["throw", "mismatch"],
  ]);
  expect(last.mcpApps).toEqual(
    Object.fromEntries(
      Object.entries(first.mcpApps).map(([id, state]) => [
        id,
        { ...state, codex: true },
      ]),
    ),
  );
  const lastWrite = last.events
    .map((e) => e.command)
    .lastIndexOf("apply_assignment_write");
  expect(
    last.events
      .slice(lastWrite + 1)
      .some((e) => e.command === "get_mcp_servers"),
  ).toBe(true);
  await captureSprintEvidence(page, "sprint-mcp-retry-900x600.png");
  await expectHealthyPage(page, health);
});

test("MCP mismatched readback holds the entire batch until read-only verification", async ({
  page,
}) => {
  await installSprintFixture(page, "mismatch");
  const health = monitorPageHealth(page);
  await openRendererPage(page, "/mcp");
  const { dialog, button, submit } = await mcpBatch(page);
  const ids = ["success", "throw", "mismatch"];
  await submit(ids);
  await expect(button("刷新核对")).toBeVisible();
  await expect(dialog.getByText(mcpDone, { exact: true })).toHaveCount(0);
  await expect(
    dialog.locator("article").filter({ hasText: "待核对" }),
  ).toHaveCount(3);
  await expect(button("选择未完成项重新预览")).toHaveCount(0);
  await expect(page.getByTestId("undo-toast")).toHaveCount(0);
  const pending = await snapshot(page);
  expect(batchWrites(pending)).toEqual([ids]);
  expect(ids.every((id) => pending.mcpApps[id].codex)).toBe(true);
  const applied = pending.events.findIndex(
    (e) => e.command === "apply_assignment_write",
  );
  expect(
    pending.events
      .slice(applied + 1)
      .find((e) => e.command === "get_mcp_servers")?.observed,
  ).toMatchObject({
    success: { apps: { codex: true } },
    throw: { apps: { codex: true } },
    mismatch: { apps: { codex: false } },
  });
  expect(writes(pending, "acknowledge_assignment")).toHaveLength(0);
  await button("刷新核对").click();
  await expect(dialog.getByText(mcpDone, { exact: true })).toHaveCount(3);
  const verified = await snapshot(page);
  expect(batchWrites(verified)).toEqual([ids]);
  expect(writes(verified, "preview_assignment_write")).toHaveLength(1);
  expect(writes(verified, "get_mcp_servers").at(-1)?.observed).toMatchObject({
    mismatch: { apps: { codex: true } },
  });
  expect(verified.mcpApps).toEqual(pending.mcpApps);
  expect(writes(verified, "get_mcp_servers").length).toBeGreaterThan(
    writes(pending, "get_mcp_servers").length,
  );
  await expectHealthyPage(page, health);
});

test("MCP pre-submit refusal never auto-retries or attempts a write", async ({
  page,
}) => {
  await installSprintFixture(page, "uncommitted");
  const health = monitorPageHealth(page);
  await openRendererPage(page, "/mcp");
  const { dialog, button, submit } = await mcpBatch(page);
  const before = await snapshot(page);
  await submit(["success", "throw", "mismatch"]);
  await expect(dialog.getByText(/^未提交：/)).toHaveCount(3);
  await expect(button("选择未完成项重新预览")).toBeVisible();
  await expect(page.getByTestId("undo-toast")).toHaveCount(0);
  await button("关闭").click();
  await expect(dialog).toHaveCount(0);
  const failed = await snapshot(page);
  expect(writes(failed, "preview_assignment_write")).toHaveLength(1);
  expect(batchWrites(failed)).toEqual([]);
  expect(writes(failed, "get_write_operation_receipt")).toHaveLength(0);
  expect(writes(failed, "acknowledge_assignment")).toHaveLength(0);
  expect(failed.mcpApps).toEqual(before.mcpApps);
  await expectHealthyPage(page, health);
});

test("linked observation explains protection and keeps the ordinary target writable at 900x600", async ({
  page,
}) => {
  await installSprintFixture(page, "linked");
  const health = monitorPageHealth(page);
  await openRendererPage(page, "/skills");
  await expect(
    page.getByRole("heading", { name: "Observed Linked Skill", exact: true }),
  ).toBeVisible();
  await expect(page.getByText(/检测到链接目录：/)).toBeVisible();
  await expect(page.getByText(/只读目标：Claude/)).toBeVisible();
  await expect(
    page.getByRole("button", { name: "卸载", exact: true }),
  ).toBeDisabled();
  const linked = page.getByRole("switch", {
    name: "Claude Code Skill 分配",
    exact: true,
  });
  const ordinary = page.getByRole("switch", {
    name: "Codex Skill 分配",
    exact: true,
  });
  await expect(linked).toBeDisabled();
  await expect(ordinary).toBeEnabled();
  expect(writes(await snapshot(page), "toggle_skill_app")).toHaveLength(0);
  const linkedNotice = page.getByText(/检测到链接目录：/);
  await linkedNotice.scrollIntoViewIfNeeded();
  await expect(linkedNotice).toBeInViewport();
  await captureSprintEvidence(page, "sprint-linked-notice-900x600.png");
  expect(writes(await snapshot(page), "apply_assignment_write")).toHaveLength(
    0,
  );
  await ordinary.click();
  await expect(ordinary).toBeChecked();
  await expect(ordinary).toBeEnabled();
  await expect(linked).toBeDisabled();
  await expectSingleAssignment(page, "skill.bulk", {
    id: "local:sprint-linked",
    target: "codex",
    enabled: true,
  });
  const state = await snapshot(page);
  expect(writes(state, "toggle_skill_app")).toHaveLength(0);
  expect(state.skillApps["local:sprint-linked"].codex).toBe(true);
  expect(state.skillApps["local:sprint-linked"].claude).toBe(true);
  await expectNoHorizontalOverflow(page);
  await captureSprintEvidence(page, "sprint-linked-observation-900x600.png");
  await expectHealthyPage(page, health);
});

test("Sessions collapses technical stage facts inside advanced diagnostics and omits manual attestation form", async ({
  page,
}) => {
  await installSprintFixture(page, "sessions");
  const health = monitorPageHealth(page);
  await openRendererPage(page, "/sessions");
  await page.getByRole("button", { name: /^恢复记录 \(1\)$/ }).click();
  await page
    .getByRole("complementary", { name: "会话列表", exact: true })
    .getByRole("listitem")
    .click();
  await expect(
    page.getByRole("button", { name: "标记：我已手动续聊", exact: true }),
  ).toHaveCount(0);
  const diagnostics = page.locator("details.fy-advanced-diagnostics");
  await expect(diagnostics).not.toHaveAttribute("open", "");
  await diagnostics.locator("summary").click();
  const stages = page.getByRole("region", {
    name: "会话能力与恢复阶段",
    exact: true,
  });
  for (const label of ["包导入", "目标写入", "目标历史核对", "打开与续聊"])
    await expect(stages.getByText(label, { exact: true })).toBeVisible();
  await expect(
    stages.getByText("系统已验证下一轮请求；真实回复尚未核验", { exact: true }),
  ).toBeVisible();
  await expect(
    stages.getByText("系统已验证真实模型回复", { exact: true }),
  ).toHaveCount(0);
  const state = await snapshot(page);
  expect(state.attemptStage).toBe("nextTurnRequestVerified");
  expect(writes(state, "record_user_attestation")).toHaveLength(0);
  for (const [index, label] of [
    "包导入",
    "目标写入",
    "目标历史核对",
    "打开与续聊",
  ].entries()) {
    const fact = stages.getByText(label, { exact: true });
    const value = fact.locator("xpath=following-sibling::dd[1]");
    await value.scrollIntoViewIfNeeded();
    await value.evaluate((element) =>
      element.scrollIntoView({ block: "center", inline: "nearest" }),
    );
    await expect(fact).toBeInViewport();
    await expect(value).toBeInViewport({ ratio: 1 });
    await captureSprintEvidence(
      page,
      `sprint-session-fact-${index + 1}-900x600.png`,
    );
  }
  const requestFact = stages.getByText(
    "系统已验证下一轮请求；真实回复尚未核验",
    { exact: true },
  );
  await requestFact.scrollIntoViewIfNeeded();
  await expect(requestFact).toBeInViewport();
  await captureSprintEvidence(
    page,
    "sprint-session-facts-loop-view-900x600.png",
  );
  await expectHealthyPage(page, health);
});
