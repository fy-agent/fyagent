import { afterEach, expect, it, vi } from "vitest";
import { handoffRequest } from "@/shared/features/workbench-handoff";
import { createWorkbenchHandoffPort } from "@/shared/platform/tauri/feature-ports/workbenchHandoff";
const { invoke } = vi.hoisted(() => ({ invoke: vi.fn() }));
vi.mock("@tauri-apps/api/core", () => ({ invoke }));
afterEach(() => vi.resetAllMocks());
const scope = "c0000000-a001-8000-a000-000000000001";
const id = "50000000-a001-4000-a000-000000000002";
const packet = {
  goal: "整理报告",
  confirmedDecisions: ["沿用原计划"],
  openQuestions: [],
  touchedFiles: ["docs/规划.md"],
  nextStep: "提交审阅",
};
const input = { packet, ruleIds: ["rule"], artifactIds: [id] };
const request = { targetAgent: "claude-code" as const, input };
const approval = () => ({
  contextManifestDigest: "d".repeat(64),
  grantGeneration: 7,
  expiresAtMs: Date.now() + 60_000,
});
const rule = {
  id: "rule",
  scope: "project",
  text: "使用中文",
  required: true,
  selected: true,
};
const artifact = { id, title: "报告", selected: true };
const preview = () => ({
  packet,
  sourceSessionRef: null,
  targetSeatRef: id,
  targetAgent: request.targetAgent,
  model: null,
  billingDisclosure: null,
  verifyBilling: true,
  manualPasteOnly: true,
  rules: [rule],
  artifacts: [artifact],
  gaps: [],
  ...approval(),
});
const draft = {
  content:
    "目标\n整理报告\n\n已确认事项\n沿用原计划\n\n涉及文件\ndocs/规划.md\n\n成果引用\n报告（50000000-a001-4000-a000-000000000002）\n\n选定的规则与记忆\n使用中文\n\n下一步\n提交审阅",
  manualPasteOnly: true,
  verifyBilling: true,
};

it("submits only the exact project, recipient, editable packet, selections and approval", async () => {
  const port = createWorkbenchHandoffPort();
  const view = preview();
  invoke.mockResolvedValueOnce(view).mockResolvedValueOnce(draft);
  await expect(port.preview(scope, request)).resolves.toEqual(view);
  const confirm = {
    ...request,
    approval: { ...approval(), expiresAtMs: view.expiresAtMs },
  };
  await expect(port.prepare(scope, confirm)).resolves.toEqual(draft);
  expect(invoke.mock.calls).toEqual([
    ["preview_workbench_handoff", { scope, request }],
    ["prepare_workbench_handoff", { scope, request: confirm }],
  ]);
});

it("accepts only a strictly validated previous packet and never sends it back implicitly", async () => {
  const port = createWorkbenchHandoffPort();
  const previousPacket = { ...packet, goal: "上一次任务" };
  const view = { ...preview(), previousPacket };
  invoke.mockResolvedValueOnce(view);
  await expect(port.preview(scope, request)).resolves.toEqual(view);
  expect(invoke).toHaveBeenCalledExactlyOnceWith("preview_workbench_handoff", {
    scope,
    request,
  });
  for (const invalid of [
    null,
    { ...packet, rules: [] },
    { ...packet, ruleIds: [] },
    { ...packet, approval: approval() },
    { ...packet, nextStep: "" },
    { ...packet, openQuestions: ["token: fixture"] },
    { ...packet, touchedFiles: ["../记录.md"] },
    { ...packet, goal: "字".repeat(22_000) },
  ]) {
    invoke.mockResolvedValueOnce({ ...preview(), previousPacket: invalid });
    await expect(port.preview(scope, request)).rejects.toThrow("stale");
  }
});

it("accepts a numeric countToken metric in an unselected rule while rejecting credential fields", async () => {
  const port = createWorkbenchHandoffPort();
  const withOptionalRule = (text: string) => ({
    ...preview(),
    rules: [
      rule,
      { ...rule, id: "optional", required: false, selected: false, text },
    ],
  });
  const valid = withOptionalRule("countToken: 100");
  invoke.mockResolvedValueOnce(valid);
  await expect(port.preview(scope, request)).resolves.toEqual(valid);
  for (const text of [
    "token: 123",
    "accessToken: fixture",
    "password=abc",
    "Authorization: basic",
    "countToken: fixture",
    "countToken: 100 token: example",
  ]) {
    invoke.mockResolvedValueOnce(withOptionalRule(text));
    await expect(port.preview(scope, request)).rejects.toThrow("stale");
  }
});

it("blocks malformed authority, arbitrary locators, extra fields and old deadlines before IPC", async () => {
  const port = createWorkbenchHandoffPort();
  await expect(port.preview("invalid", request)).rejects.toBeDefined();
  for (const targetAgent of ["claude", "other"]) {
    expect(handoffRequest.safeParse({ ...request, targetAgent }).success).toBe(
      false,
    );
  }
  for (const extra of [
    { sessionHistory: "raw" },
    { input: { ...input, ruleIds: ["a", "a"] } },
    { input: { ...input, artifactIds: ["not-an-id"] } },
    { input: { ...input, packet: { ...packet, chat: [] } } },
    {
      input: { ...input, packet: { ...packet, touchedFiles: ["../private"] } },
    },
    { input: { ...input, packet: { ...packet, goal: "文".repeat(22000) } } },
  ]) {
    const attempt = { ...request, ...extra };
    await expect(port.preview(scope, attempt)).rejects.toBeDefined();
  }
  for (const extra of [
    { grantGeneration: 0 },
    { expiresAtMs: Date.now() - 1 },
    { contextManifestDigest: "bad" },
    { proof: true },
  ]) {
    await expect(
      port.prepare(scope, {
        ...request,
        approval: { ...approval(), ...extra },
      }),
    ).rejects.toBeDefined();
  }
  expect(invoke).not.toHaveBeenCalled();
});

it("rejects a switched target, changed input, wrong selections and contradictory proof", async () => {
  const port = createWorkbenchHandoffPort();
  for (const extra of [
    { targetAgent: "codex" },
    { targetSeatRef: "other" },
    { sourceSessionRef: id },
    { packet: { ...packet, nextStep: "新目标" } },
    { artifacts: [] },
    { rules: [rule, rule] },
    { rules: [{ ...rule, selected: false }] },
    { rules: [{ ...rule, text: "password=private-test" }] },
    { artifacts: [artifact, { ...artifact, id: scope }] },
    { contextManifestDigest: "a" },
    { verifyBilling: false },
    { manualPasteOnly: false },
    { expiresAtMs: Date.now() - 10 },
    { gaps: ["other"] },
    { messages: [] },
  ]) {
    invoke.mockResolvedValueOnce({ ...preview(), ...extra });
    await expect(port.preview(scope, request)).rejects.toBeDefined();
  }
  for (const value of [
    { ...draft, content: "" },
    { ...draft, content: "Authorization: private-test" },
    { ...draft, content: "其他项目的交接稿" },
    { ...draft, extra: true },
    null,
  ]) {
    invoke.mockResolvedValueOnce(value);
    await expect(
      port.prepare(scope, { ...request, approval: approval() }),
    ).rejects.toBeDefined();
  }
  invoke
    .mockRejectedValueOnce("sensitive")
    .mockRejectedValueOnce(new Error("private-fixture"));
  await expect(port.preview(scope, request)).rejects.toThrow("sensitive");
  await expect(port.preview(scope, request)).rejects.not.toThrow(
    "private-fixture",
  );
});

it("requires the same list boundaries and both mandatory fields at confirmation", async () => {
  const port = createWorkbenchHandoffPort();
  const edited = { ...packet, confirmedDecisions: ["第一项", "第二项"] };
  invoke.mockResolvedValueOnce({
    ...preview(),
    packet: { ...packet, confirmedDecisions: ["第一项\u0000第二项"] },
  });
  await expect(
    port.preview(scope, { ...request, input: { ...input, packet: edited } }),
  ).rejects.toBeDefined();
  invoke.mockClear();
  for (const extra of [{ goal: "" }, { nextStep: "   " }]) {
    await expect(
      port.prepare(scope, {
        ...request,
        input: { ...input, packet: { ...packet, ...extra } },
        approval: approval(),
      }),
    ).rejects.toBeDefined();
  }
  expect(invoke).not.toHaveBeenCalled();
});
