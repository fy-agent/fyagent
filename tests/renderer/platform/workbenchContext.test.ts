import { expect, it, vi } from "vitest";
import { createContextPort } from "@/shared/platform/tauri/feature-ports/workbenchContext";
import { createBrowserFeaturePorts } from "@/shared/platform/browser/features";
const { invoke } = vi.hoisted(() => ({ invoke: vi.fn() }));
vi.mock("@tauri-apps/api/core", () => ({ invoke }));
const scope = "c0000000-a001-8000-a000-000000000001";
const id = "50000000-a001-4000-a000-000000000002";
const request = {
  sourceRevision: "b".repeat(64),
  promptText: "写摘要",
  excludedIds: [id],
  preferProject: [],
};
const memory = {
  id,
  version: 2,
  text: "无需发送",
  scope: "project",
  ruleKey: null,
  required: false,
  selected: false,
  sensitive: false,
};
const view = {
  agentId: "codex",
  sourceRevision: request.sourceRevision,
  digest: "d".repeat(64),
  modelLabel: "test",
  billingDisclosure: "按用量计费",
  estimatedTokens: 3,
  toolTokens: 0,
  conflicts: [],
  memories: [memory],
  sensitive: false,
  redactedPrompt: null,
  blocked: false,
};
it("binds the current project and checks exclusions against the native preview", async () => {
  const port = createContextPort();
  invoke.mockResolvedValueOnce(view);
  await expect(port.inspect(scope, request)).resolves.toEqual(view);
  expect(invoke).toHaveBeenCalledWith("inspect_workbench_context", {
    scope,
    request,
  });
  for (const reply of [
    { ...view, memories: [{ ...memory, selected: true }] },
    { ...view, sourceRevision: "other" },
    { ...view, sensitive: true },
    { ...view, tooLarge: true },
    { ...view, conflicts: ["语气"] },
    { ...view, memories: [memory, memory] },
    { ...view, memories: [] },
    { ...view, memories: [{ ...memory, required: true }] },
  ]) {
    invoke.mockResolvedValueOnce(reply);
    await expect(port.inspect(scope, request)).rejects.toBeDefined();
  }
  await expect(
    createBrowserFeaturePorts().workbenchContext.inspect(scope, request),
  ).rejects.toBeDefined();
});
it("does not log or echo native exception contents", async () => {
  invoke.mockRejectedValueOnce(new Error("private-fixture"));
  await expect(createContextPort().inspect(scope, request)).rejects.not.toThrow(
    "private-fixture",
  );
});
