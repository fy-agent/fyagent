import {
  act,
  fireEvent,
  render,
  screen,
  waitFor,
} from "@testing-library/react";
import { afterEach, it, expect, vi } from "vitest";
import { useTaskContext } from "@/pages/agents/first-use/useTaskContext";
import { TaskContextInspector } from "@/pages/agents/first-use/TaskContextInspector";
import { createBrowserFeaturePorts } from "@/shared/platform/browser/features";
import { FeatureProvider } from "@/shared/features/provider";
import type { ContextPreview } from "@/shared/features/workbench-context";

interface ToolOptionFixture {
  id: string;
  serverId: string;
  toolName: string;
  estimatedTokens: number;
  expiresAt: number;
  selected: boolean;
  schema: string | null;
}
type PreviewWithTools = ContextPreview & {
  availableTools?: ToolOptionFixture[];
};

vi.mock("@/pages/agents/first-use/TaskToolPicker", () => ({
  TaskToolPicker: ({
    tools,
    onChange,
    disabled,
  }: {
    tools: readonly ToolOptionFixture[];
    onChange: (ids: string[]) => void;
    disabled?: boolean;
  }) => (
    <div data-testid="task-tool-picker">
      {tools.map((tool) => (
        <label key={tool.id}>
          <input
            type="checkbox"
            aria-label={`${tool.serverId}/${tool.toolName}`}
            checked={tool.selected}
            disabled={disabled}
            onChange={(event) => {
              const selected = tools
                .filter((item) => item.selected)
                .map((item) => item.id);
              onChange(
                event.target.checked
                  ? [...selected, tool.id]
                  : selected.filter((itemId) => itemId !== tool.id),
              );
            }}
          />
          {tool.serverId}/{tool.toolName}
        </label>
      ))}
    </div>
  ),
}));

const subject = { promptText: "总结", source: { revision: "v1" } };
const nextSubject = { promptText: "改写标题", source: { revision: "v2" } };
const scope = "c0000000-a001-8000-a000-000000000001";
const other = "c0000000-a001-8000-a000-000000000002";
const id = "50000000-a001-4000-a000-000000000002";
const toolIdA = "60000000-a001-4000-a000-000000000001";
const toolIdB = "60000000-a001-4000-a000-000000000002";
const futureExpiry = Date.now() + 60 * 60 * 1000;
const toolA: ToolOptionFixture = {
  id: toolIdA,
  serverId: "mcp-docs",
  toolName: "read_doc",
  estimatedTokens: 24,
  expiresAt: futureExpiry,
  selected: false,
  schema: null,
};
const toolB: ToolOptionFixture = {
  id: toolIdB,
  serverId: "mcp-docs",
  toolName: "search_doc",
  estimatedTokens: 36,
  expiresAt: futureExpiry,
  selected: false,
  schema: null,
};
const schemaA = '{"type":"object","properties":{"path":{"type":"string"}}}';
const schemaB = '{"type":"object","properties":{"query":{"type":"string"}}}';
const hasToolIds = (value: object) =>
  Object.prototype.hasOwnProperty.call(value, "toolIds");
const preview: ContextPreview = {
  agentId: "codex",
  sourceRevision: "v1",
  digest: "a".repeat(64),
  modelLabel: "样例",
  billingDisclosure: "按用量计费",
  estimatedTokens: 1,
  toolTokens: 0,
  conflicts: [],
  memories: [
    {
      id,
      version: 1,
      scope: "project",
      text: "中文",
      ruleKey: null,
      required: false,
      selected: true,
      sensitive: false,
    },
  ],
  sensitive: false,
  redactedPrompt: null,
  blocked: false,
};
function Fixture({
  project,
  task = subject,
}: {
  project: string | null;
  task?: typeof subject | null;
}) {
  const state = useTaskContext(task, project);
  return (
    <>
      {state && <TaskContextInspector state={state} onRedact={() => {}} />}
      <button disabled={!state?.approval}>提交</button>
      <output data-testid="approval">{JSON.stringify(state?.approval)}</output>
    </>
  );
}
it("ignores delayed context from the old project, and waits for the exclusion to be verified", async () => {
  const ports = createBrowserFeaturePorts();
  let resolve!: (v: ContextPreview) => void;
  const pending = new Promise<ContextPreview>((done) => {
    resolve = done;
  });
  let accept!: (v: ContextPreview) => void;
  const next = new Promise<ContextPreview>((done) => {
    accept = done;
  });
  const inspect = vi
    .fn()
    .mockReturnValueOnce(pending)
    .mockResolvedValueOnce({ ...preview, tooLarge: true, blocked: true })
    .mockReturnValueOnce(next);
  ports.workbenchContext = { inspect };
  const node = (project: string) => (
    <FeatureProvider ports={ports}>
      <Fixture project={project} />
    </FeatureProvider>
  );
  const view = render(node(scope));
  await waitFor(() => expect(inspect).toHaveBeenCalledTimes(1));
  view.rerender(node(other));
  expect(await screen.findByText(/本次内容过长/)).toBeVisible();
  expect(screen.queryByTestId("task-tool-picker")).not.toBeInTheDocument();
  await act(async () => {
    resolve(preview);
    await pending;
  });
  expect(screen.getByRole("button", { name: "提交" })).toBeDisabled();
  fireEvent.click(screen.getByRole("checkbox"));
  expect(screen.getByRole("button", { name: "提交" })).toBeDisabled();
  expect(inspect).toHaveBeenLastCalledWith(other, {
    promptText: "总结",
    sourceRevision: "v1",
    excludedIds: [id],
    preferProject: [],
  });
  const digest = "b".repeat(64);
  await act(async () => {
    accept({
      ...preview,
      digest,
      memories: [{ ...preview.memories[0]!, selected: false }],
    });
    await next;
  });
  expect(screen.getByRole("button", { name: "提交" })).toBeEnabled();
  expect(JSON.parse(screen.getByTestId("approval").textContent!)).toEqual({
    digest,
    excludedIds: [id],
    preferProject: [],
  });
});
it("never presents a failed preview as permission to send, and permits a fresh local check", async () => {
  const ports = createBrowserFeaturePorts();
  const inspect = vi
    .fn()
    .mockRejectedValueOnce(new Error("private-fixture"))
    .mockResolvedValueOnce(preview);
  ports.workbenchContext = { inspect };
  render(
    <FeatureProvider ports={ports}>
      <Fixture project={scope} />
    </FeatureProvider>,
  );
  const retry = await screen.findByRole("button", { name: "重新检查" });
  expect(
    screen.queryByRole("button", { name: "清除工具选择并重新检查" }),
  ).not.toBeInTheDocument();
  expect(screen.getByRole("button", { name: "提交" })).toBeDisabled();
  expect(document.body.textContent).not.toContain("private-fixture");
  fireEvent.click(retry);
  await waitFor(() =>
    expect(screen.getByRole("button", { name: "提交" })).toBeEnabled(),
  );
  expect(inspect).toHaveBeenCalledTimes(2);
});
it("selects MCP tool descriptions on demand, invalidates approval while checking, confirms only IDs, and omits toolIds once cleared", async () => {
  const ports = createBrowserFeaturePorts();
  let resolvePickA!: (v: PreviewWithTools) => void;
  const pickAPending = new Promise<PreviewWithTools>((done) => {
    resolvePickA = done;
  });
  let resolvePickBoth!: (v: PreviewWithTools) => void;
  const pickBothPending = new Promise<PreviewWithTools>((done) => {
    resolvePickBoth = done;
  });
  let resolveClear!: (v: PreviewWithTools) => void;
  const clearPending = new Promise<PreviewWithTools>((done) => {
    resolveClear = done;
  });
  const plainWithTools: PreviewWithTools = {
    ...preview,
    availableTools: [toolA, toolB],
  };
  const inspect = vi
    .fn()
    .mockResolvedValueOnce(plainWithTools)
    .mockReturnValueOnce(pickAPending)
    .mockReturnValueOnce(pickBothPending)
    .mockResolvedValueOnce({
      ...preview,
      digest: "c".repeat(64),
      toolTokens: toolA.estimatedTokens,
      availableTools: [{ ...toolA, selected: true, schema: schemaA }, toolB],
    } satisfies PreviewWithTools)
    .mockReturnValueOnce(clearPending);
  ports.workbenchContext = { inspect };
  render(
    <FeatureProvider ports={ports}>
      <Fixture project={scope} />
    </FeatureProvider>,
  );
  const toolBoxA = await screen.findByRole("checkbox", {
    name: "mcp-docs/read_doc",
  });
  expect(screen.getByRole("button", { name: "提交" })).toBeEnabled();
  expect(screen.getByText(/本次不附带工具说明/)).toBeVisible();
  expect(hasToolIds(inspect.mock.calls[0]![1] as object)).toBe(false);
  const initialApproval = JSON.parse(
    screen.getByTestId("approval").textContent!,
  );
  expect(hasToolIds(initialApproval)).toBe(false);

  fireEvent.click(toolBoxA);
  expect(screen.getByRole("button", { name: "提交" })).toBeDisabled();
  expect(JSON.parse(screen.getByTestId("approval").textContent!)).toBeNull();
  await waitFor(() => expect(inspect).toHaveBeenCalledTimes(2));
  expect(inspect).toHaveBeenLastCalledWith(scope, {
    promptText: "总结",
    sourceRevision: "v1",
    excludedIds: [],
    preferProject: [],
    toolIds: [toolIdA],
  });

  const pickedADigest = "c".repeat(64);
  await act(async () => {
    resolvePickA({
      ...preview,
      digest: pickedADigest,
      toolTokens: toolA.estimatedTokens,
      availableTools: [{ ...toolA, selected: true, schema: schemaA }, toolB],
    });
    await pickAPending;
  });
  expect(screen.getByRole("button", { name: "提交" })).toBeEnabled();
  expect(screen.getByText(/工具说明约 24 个 Token/)).toBeVisible();
  expect(JSON.parse(screen.getByTestId("approval").textContent!)).toEqual({
    digest: pickedADigest,
    excludedIds: [],
    preferProject: [],
    toolIds: [toolIdA],
  });

  fireEvent.click(
    screen.getByRole("checkbox", { name: "mcp-docs/search_doc" }),
  );
  expect(screen.getByRole("button", { name: "提交" })).toBeDisabled();
  expect(JSON.parse(screen.getByTestId("approval").textContent!)).toBeNull();
  await waitFor(() => expect(inspect).toHaveBeenCalledTimes(3));
  expect(inspect).toHaveBeenLastCalledWith(scope, {
    promptText: "总结",
    sourceRevision: "v1",
    excludedIds: [],
    preferProject: [],
    toolIds: [toolIdA, toolIdB],
  });

  const pickedBothDigest = "1".repeat(64);
  await act(async () => {
    resolvePickBoth({
      ...preview,
      digest: pickedBothDigest,
      toolTokens: toolA.estimatedTokens + toolB.estimatedTokens,
      availableTools: [
        { ...toolA, selected: true, schema: schemaA },
        { ...toolB, selected: true, schema: schemaB },
      ],
    });
    await pickBothPending;
  });
  expect(screen.getByRole("button", { name: "提交" })).toBeEnabled();
  expect(screen.getByText(/工具说明约 60 个 Token/)).toBeVisible();
  expect(JSON.parse(screen.getByTestId("approval").textContent!)).toEqual({
    digest: pickedBothDigest,
    excludedIds: [],
    preferProject: [],
    toolIds: [toolIdA, toolIdB],
  });

  fireEvent.click(
    screen.getByRole("checkbox", { name: "mcp-docs/search_doc" }),
  );
  await waitFor(() => expect(inspect).toHaveBeenCalledTimes(4));
  await waitFor(() =>
    expect(screen.getByRole("button", { name: "提交" })).toBeEnabled(),
  );

  fireEvent.click(screen.getByRole("checkbox", { name: "mcp-docs/read_doc" }));
  expect(screen.getByRole("button", { name: "提交" })).toBeDisabled();
  expect(JSON.parse(screen.getByTestId("approval").textContent!)).toBeNull();
  await waitFor(() => expect(inspect).toHaveBeenCalledTimes(5));
  const clearedReq = inspect.mock.calls[4]![1] as object;
  expect(clearedReq).toEqual({
    promptText: "总结",
    sourceRevision: "v1",
    excludedIds: [],
    preferProject: [],
  });
  expect(hasToolIds(clearedReq)).toBe(false);

  const clearedDigest = "d".repeat(64);
  await act(async () => {
    resolveClear({
      ...plainWithTools,
      digest: clearedDigest,
    });
    await clearPending;
  });
  expect(screen.getByRole("button", { name: "提交" })).toBeEnabled();
  const clearedApproval = JSON.parse(
    screen.getByTestId("approval").textContent!,
  );
  expect(clearedApproval).toEqual({
    digest: clearedDigest,
    excludedIds: [],
    preferProject: [],
  });
  expect(hasToolIds(clearedApproval)).toBe(false);
});
it("resets selected tools when switching project or task and ignores delayed tool previews", async () => {
  const ports = createBrowserFeaturePorts();
  let resolveOther!: (v: PreviewWithTools) => void;
  const otherPending = new Promise<PreviewWithTools>((done) => {
    resolveOther = done;
  });
  let resolveStaleTool!: (v: PreviewWithTools) => void;
  const staleToolPending = new Promise<PreviewWithTools>((done) => {
    resolveStaleTool = done;
  });
  const inspect = vi
    .fn()
    .mockResolvedValueOnce({
      ...preview,
      availableTools: [toolA],
    } satisfies PreviewWithTools)
    .mockResolvedValueOnce({
      ...preview,
      digest: "c".repeat(64),
      toolTokens: toolA.estimatedTokens,
      availableTools: [{ ...toolA, selected: true, schema: schemaA }],
    } satisfies PreviewWithTools)
    .mockReturnValueOnce(otherPending)
    .mockReturnValueOnce(staleToolPending)
    .mockResolvedValueOnce({
      ...preview,
      sourceRevision: "v2",
      digest: "e".repeat(64),
      availableTools: [toolB],
    } satisfies PreviewWithTools);
  ports.workbenchContext = { inspect };
  const node = (project: string, task = subject) => (
    <FeatureProvider ports={ports}>
      <Fixture project={project} task={task} />
    </FeatureProvider>
  );
  const view = render(node(scope));
  fireEvent.click(
    await screen.findByRole("checkbox", { name: "mcp-docs/read_doc" }),
  );
  await waitFor(() =>
    expect(JSON.parse(screen.getByTestId("approval").textContent!)).toEqual({
      digest: "c".repeat(64),
      excludedIds: [],
      preferProject: [],
      toolIds: [toolIdA],
    }),
  );

  view.rerender(node(other));
  expect(screen.getByRole("button", { name: "提交" })).toBeDisabled();
  expect(JSON.parse(screen.getByTestId("approval").textContent!)).toBeNull();
  await waitFor(() => expect(inspect).toHaveBeenCalledTimes(3));
  expect(inspect).toHaveBeenLastCalledWith(other, {
    promptText: "总结",
    sourceRevision: "v1",
    excludedIds: [],
    preferProject: [],
  });
  expect(hasToolIds(inspect.mock.calls[2]![1] as object)).toBe(false);
  await act(async () => {
    resolveOther({
      ...preview,
      digest: "d".repeat(64),
      availableTools: [toolB],
    });
    await otherPending;
  });
  expect(screen.getByRole("button", { name: "提交" })).toBeEnabled();
  expect(
    hasToolIds(JSON.parse(screen.getByTestId("approval").textContent!)),
  ).toBe(false);

  fireEvent.click(
    screen.getByRole("checkbox", { name: "mcp-docs/search_doc" }),
  );
  await waitFor(() => expect(inspect).toHaveBeenCalledTimes(4));
  expect(inspect).toHaveBeenLastCalledWith(other, {
    promptText: "总结",
    sourceRevision: "v1",
    excludedIds: [],
    preferProject: [],
    toolIds: [toolIdB],
  });

  view.rerender(node(other, nextSubject));
  await waitFor(() => expect(inspect).toHaveBeenCalledTimes(5));
  expect(inspect).toHaveBeenLastCalledWith(other, {
    promptText: "改写标题",
    sourceRevision: "v2",
    excludedIds: [],
    preferProject: [],
  });
  expect(hasToolIds(inspect.mock.calls[4]![1] as object)).toBe(false);
  await waitFor(() =>
    expect(screen.getByRole("button", { name: "提交" })).toBeEnabled(),
  );

  await act(async () => {
    resolveStaleTool({
      ...preview,
      digest: "f".repeat(64),
      toolTokens: toolB.estimatedTokens,
      availableTools: [{ ...toolB, selected: true, schema: schemaB }],
    });
    await staleToolPending;
  });
  const finalApproval = JSON.parse(screen.getByTestId("approval").textContent!);
  expect(finalApproval).toEqual({
    digest: "e".repeat(64),
    excludedIds: [],
    preferProject: [],
  });
  expect(hasToolIds(finalApproval)).toBe(false);
});
it("allows clearing an expired tool selection after preview failure while preserving memory exclusions", async () => {
  const ports = createBrowserFeaturePorts();
  const excludedPreview: PreviewWithTools = {
    ...preview,
    digest: "b".repeat(64),
    memories: [{ ...preview.memories[0]!, selected: false }],
    availableTools: [toolA],
  };
  const inspect = vi
    .fn()
    .mockResolvedValueOnce({
      ...preview,
      availableTools: [toolA],
    } satisfies PreviewWithTools)
    .mockResolvedValueOnce(excludedPreview)
    .mockRejectedValueOnce(new Error("expired-tool-secret"))
    .mockResolvedValueOnce({
      ...excludedPreview,
      digest: "c".repeat(64),
      availableTools: [],
    } satisfies PreviewWithTools);
  ports.workbenchContext = { inspect };
  render(
    <FeatureProvider ports={ports}>
      <Fixture project={scope} />
    </FeatureProvider>,
  );
  await screen.findByRole("checkbox", { name: "mcp-docs/read_doc" });
  const memoryBox = screen
    .getAllByRole("checkbox")
    .find((node) => node.getAttribute("aria-label") !== "mcp-docs/read_doc")!;
  fireEvent.click(memoryBox);
  await waitFor(() => expect(inspect).toHaveBeenCalledTimes(2));
  fireEvent.click(
    await screen.findByRole("checkbox", { name: "mcp-docs/read_doc" }),
  );
  const clearTools = await screen.findByRole("button", {
    name: "清除工具选择并重新检查",
  });
  expect(screen.getByRole("button", { name: "提交" })).toBeDisabled();
  expect(JSON.parse(screen.getByTestId("approval").textContent!)).toBeNull();
  expect(document.body.textContent).not.toContain("expired-tool-secret");

  fireEvent.click(clearTools);
  await waitFor(() => expect(inspect).toHaveBeenCalledTimes(4));
  const retryReq = inspect.mock.calls[3]![1] as object;
  expect(retryReq).toEqual({
    promptText: "总结",
    sourceRevision: "v1",
    excludedIds: [id],
    preferProject: [],
  });
  expect(hasToolIds(retryReq)).toBe(false);
  await waitFor(() =>
    expect(screen.getByRole("button", { name: "提交" })).toBeEnabled(),
  );
  const recoveredApproval = JSON.parse(
    screen.getByTestId("approval").textContent!,
  );
  expect(recoveredApproval).toEqual({
    digest: "c".repeat(64),
    excludedIds: [id],
    preferProject: [],
  });
  expect(hasToolIds(recoveredApproval)).toBe(false);
});
it("refuses approval when preview substitutes or drops a selected tool and allows clearing selection", async () => {
  const ports = createBrowserFeaturePorts();
  const inspect = vi
    .fn()
    .mockResolvedValueOnce({
      ...preview,
      availableTools: [toolA, toolB],
    } satisfies PreviewWithTools)
    .mockResolvedValueOnce({
      ...preview,
      digest: "c".repeat(64),
      toolTokens: toolB.estimatedTokens,
      availableTools: [toolA, { ...toolB, selected: true, schema: schemaB }],
    } satisfies PreviewWithTools)
    .mockResolvedValueOnce({
      ...preview,
      digest: "d".repeat(64),
      availableTools: [toolA, toolB],
    } satisfies PreviewWithTools);
  ports.workbenchContext = { inspect };
  render(
    <FeatureProvider ports={ports}>
      <Fixture project={scope} />
    </FeatureProvider>,
  );
  fireEvent.click(
    await screen.findByRole("checkbox", { name: "mcp-docs/read_doc" }),
  );
  const clearTools = await screen.findByRole("button", {
    name: "清除工具选择并重新检查",
  });
  expect(screen.getByRole("button", { name: "提交" })).toBeDisabled();
  expect(JSON.parse(screen.getByTestId("approval").textContent!)).toBeNull();

  fireEvent.click(clearTools);
  await waitFor(() =>
    expect(screen.getByRole("button", { name: "提交" })).toBeEnabled(),
  );
  const recovered = JSON.parse(screen.getByTestId("approval").textContent!);
  expect(recovered).toEqual({
    digest: "d".repeat(64),
    excludedIds: [],
    preferProject: [],
  });
  expect(hasToolIds(recovered)).toBe(false);
});
afterEach(() => {
  vi.useRealTimers();
});
it("invalidates approval automatically when a selected tool expires, ignores unselected expiry, and rechecks after unchecking", async () => {
  vi.useFakeTimers();
  const baseNow = new Date("2026-12-14T04:00:00.000Z").getTime();
  vi.setSystemTime(baseNow);

  const ports = createBrowserFeaturePorts();
  const unselectedSoon: ToolOptionFixture = {
    ...toolA,
    expiresAt: baseNow + 5_000,
  };
  const selectedLater: ToolOptionFixture = {
    ...toolB,
    expiresAt: baseNow + 30_000,
  };
  let resolveRecheck!: (v: PreviewWithTools) => void;
  const recheckPending = new Promise<PreviewWithTools>((done) => {
    resolveRecheck = done;
  });
  const selectedDigest = "c".repeat(64);
  const inspect = vi
    .fn()
    .mockResolvedValueOnce({
      ...preview,
      availableTools: [unselectedSoon, selectedLater],
    } satisfies PreviewWithTools)
    .mockResolvedValueOnce({
      ...preview,
      digest: selectedDigest,
      toolTokens: selectedLater.estimatedTokens,
      availableTools: [
        unselectedSoon,
        { ...selectedLater, selected: true, schema: schemaB },
      ],
    } satisfies PreviewWithTools)
    .mockReturnValueOnce(recheckPending);
  ports.workbenchContext = { inspect };

  render(
    <FeatureProvider ports={ports}>
      <Fixture project={scope} />
    </FeatureProvider>,
  );
  await act(async () => {
    await Promise.resolve();
  });

  fireEvent.click(
    screen.getByRole("checkbox", { name: "mcp-docs/search_doc" }),
  );
  await act(async () => {
    await Promise.resolve();
  });
  expect(inspect).toHaveBeenCalledTimes(2);
  expect(screen.getByRole("button", { name: "提交" })).toBeEnabled();
  expect(JSON.parse(screen.getByTestId("approval").textContent!)).toEqual({
    digest: selectedDigest,
    excludedIds: [],
    preferProject: [],
    toolIds: [toolIdB],
  });

  // Unselected tool expires: must not block approval or re-inspect
  act(() => {
    vi.advanceTimersByTime(5_000);
  });
  expect(screen.getByRole("button", { name: "提交" })).toBeEnabled();
  expect(JSON.parse(screen.getByTestId("approval").textContent!)).toEqual({
    digest: selectedDigest,
    excludedIds: [],
    preferProject: [],
    toolIds: [toolIdB],
  });
  expect(inspect).toHaveBeenCalledTimes(2);

  // Selected tool expires: approval becomes null without extra user interaction
  act(() => {
    vi.advanceTimersByTime(25_000);
  });
  expect(screen.getByRole("button", { name: "提交" })).toBeDisabled();
  expect(JSON.parse(screen.getByTestId("approval").textContent!)).toBeNull();
  expect(inspect).toHaveBeenCalledTimes(2);

  // No lingering timers or polling loops after expiry
  act(() => {
    vi.advanceTimersByTime(60_000);
  });
  expect(vi.getTimerCount()).toBe(0);
  expect(inspect).toHaveBeenCalledTimes(2);

  // Uncheck expired tool -> triggers fresh kernel inspect without toolIds
  fireEvent.click(
    screen.getByRole("checkbox", { name: "mcp-docs/search_doc" }),
  );
  expect(screen.getByRole("button", { name: "提交" })).toBeDisabled();
  expect(JSON.parse(screen.getByTestId("approval").textContent!)).toBeNull();
  expect(inspect).toHaveBeenCalledTimes(3);
  const recheckReq = inspect.mock.calls[2]![1] as object;
  expect(recheckReq).toEqual({
    promptText: "总结",
    sourceRevision: "v1",
    excludedIds: [],
    preferProject: [],
  });
  expect(hasToolIds(recheckReq)).toBe(false);

  const recheckedDigest = "d".repeat(64);
  await act(async () => {
    resolveRecheck({
      ...preview,
      digest: recheckedDigest,
      availableTools: [unselectedSoon, selectedLater],
    });
    await recheckPending;
  });
  expect(screen.getByRole("button", { name: "提交" })).toBeEnabled();
  const recovered = JSON.parse(screen.getByTestId("approval").textContent!);
  expect(recovered).toEqual({
    digest: recheckedDigest,
    excludedIds: [],
    preferProject: [],
  });
  expect(hasToolIds(recovered)).toBe(false);
});
it("keeps approval empty when inspect resolves with an already-expired selected tool", async () => {
  vi.useFakeTimers();
  const baseNow = new Date("2026-12-14T04:00:00.000Z").getTime();
  vi.setSystemTime(baseNow);

  const ports = createBrowserFeaturePorts();
  const staleTool: ToolOptionFixture = {
    ...toolA,
    expiresAt: baseNow + 5_000,
  };
  let resolvePick!: (v: PreviewWithTools) => void;
  const pickPending = new Promise<PreviewWithTools>((done) => {
    resolvePick = done;
  });
  const inspect = vi
    .fn()
    .mockResolvedValueOnce({
      ...preview,
      availableTools: [staleTool],
    } satisfies PreviewWithTools)
    .mockReturnValueOnce(pickPending);
  ports.workbenchContext = { inspect };

  render(
    <FeatureProvider ports={ports}>
      <Fixture project={scope} />
    </FeatureProvider>,
  );
  await act(async () => {
    await Promise.resolve();
  });
  fireEvent.click(screen.getByRole("checkbox", { name: "mcp-docs/read_doc" }));
  act(() => {
    vi.advanceTimersByTime(10_000);
  });
  await act(async () => {
    resolvePick({
      ...preview,
      digest: "e".repeat(64),
      toolTokens: staleTool.estimatedTokens,
      availableTools: [{ ...staleTool, selected: true, schema: schemaA }],
    });
    await pickPending;
  });

  expect(screen.getByRole("button", { name: "提交" })).toBeDisabled();
  expect(JSON.parse(screen.getByTestId("approval").textContent!)).toBeNull();
  expect(
    screen.getByRole("checkbox", { name: "mcp-docs/read_doc" }),
  ).toBeChecked();
  expect(vi.getTimerCount()).toBe(0);
});
