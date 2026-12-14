import {
  fireEvent,
  render,
  screen,
  waitFor,
  within,
} from "@testing-library/react";
import { expect, it, vi } from "vitest";
import { useTaskContext } from "@/pages/agents/first-use/useTaskContext";
import { TaskContextInspector } from "@/pages/agents/first-use/TaskContextInspector";
import { createBrowserFeaturePorts } from "@/shared/platform/browser/features";
import { FeatureProvider } from "@/shared/features/provider";
import type { ContextPreview } from "@/shared/features/workbench-context";

const subject = { promptText: "总结", source: { revision: "v1" } };
const scope = "c0000000-a001-8000-a000-000000000001";
const toolIdA = "60000000-a001-4000-a000-000000000001";
const toolIdB = "60000000-a001-4000-a000-000000000002";
const schemaA = '{"type":"object","properties":{"path":{"type":"string"}}}';
const schemaB = '{"type":"object","properties":{"query":{"type":"string"}}}';
const futureExpiry = Date.now() + 60 * 60 * 1000;

const basePreview: ContextPreview = {
  agentId: "codex",
  sourceRevision: "v1",
  digest: "a".repeat(64),
  modelLabel: "样例",
  billingDisclosure: "按用量计费",
  estimatedTokens: 120,
  toolTokens: 0,
  conflicts: [],
  memories: [],
  sensitive: false,
  redactedPrompt: null,
  blocked: false,
};

function makeTool(
  id: string,
  toolName: string,
  estimatedTokens: number,
  selected: boolean,
) {
  return {
    id,
    serverId: "mcp-docs",
    toolName,
    estimatedTokens,
    expiresAt: futureExpiry,
    selected,
    schema: selected ? (id === toolIdA ? schemaA : schemaB) : null,
  };
}

function Fixture() {
  const state = useTaskContext(subject, scope);
  return (
    <>
      {state && <TaskContextInspector state={state} onRedact={() => {}} />}
      <button disabled={!state?.approval}>提交</button>
      <output data-testid="approval">{JSON.stringify(state?.approval)}</output>
    </>
  );
}

it("shows no budget notice below 80%, warns at 80% with dynamic project budget, and allows reducing selection", async () => {
  const ports = createBrowserFeaturePorts();
  const inspect = vi
    .fn()
    .mockResolvedValueOnce({
      ...basePreview,
      availableTools: [
        makeTool(toolIdA, "read_doc", 6553, false),
        makeTool(toolIdB, "search_doc", 1, false),
      ],
    } satisfies ContextPreview)
    .mockResolvedValueOnce({
      ...basePreview,
      digest: "b".repeat(64),
      estimatedTokens: 6600,
      toolTokens: 6553,
      availableTools: [
        makeTool(toolIdA, "read_doc", 6553, true),
        makeTool(toolIdB, "search_doc", 1, false),
      ],
      toolBudget: {
        estimatedTokens: 6553,
        limit: 8192,
        status: "within",
      },
    } satisfies ContextPreview)
    .mockResolvedValueOnce({
      ...basePreview,
      digest: "c".repeat(64),
      estimatedTokens: 6601,
      toolTokens: 6554,
      availableTools: [
        makeTool(toolIdA, "read_doc", 6553, true),
        makeTool(toolIdB, "search_doc", 1, true),
      ],
      toolBudget: {
        estimatedTokens: 6554,
        limit: 8192,
        status: "warning",
      },
    } satisfies ContextPreview)
    .mockResolvedValueOnce({
      ...basePreview,
      digest: "d".repeat(64),
      estimatedTokens: 6600,
      toolTokens: 6553,
      availableTools: [
        makeTool(toolIdA, "read_doc", 6553, true),
        makeTool(toolIdB, "search_doc", 1, false),
      ],
      toolBudget: {
        estimatedTokens: 6553,
        limit: 8192,
        status: "within",
      },
    } satisfies ContextPreview);
  ports.workbenchContext = { inspect };

  render(
    <FeatureProvider ports={ports}>
      <Fixture />
    </FeatureProvider>,
  );

  const readBox = await screen.findByRole("checkbox", { name: /read_doc/ });
  fireEvent.click(readBox);
  await waitFor(() =>
    expect(screen.getByText(/工具说明约 6553 个 Token/)).toBeVisible(),
  );
  expect(screen.queryByText(/项目预算/)).not.toBeInTheDocument();
  expect(screen.getByRole("button", { name: "提交" })).toBeEnabled();

  fireEvent.click(screen.getByRole("checkbox", { name: /search_doc/ }));
  const warning = await screen.findByText(/项目预算.*6554 \/ 8192.*80%/);
  expect(warning).toBeVisible();
  expect(warning.textContent).toMatch(/取消/);
  expect(screen.queryByText(/本次内容过长/)).not.toBeInTheDocument();
  expect(screen.getByRole("button", { name: "提交" })).toBeEnabled();

  const approval = JSON.parse(screen.getByTestId("approval").textContent!);
  expect("toolBudget" in approval).toBe(false);
  expect("toolBudget" in (inspect.mock.calls.at(-1)?.[1] as object)).toBe(
    false,
  );

  fireEvent.click(screen.getByRole("checkbox", { name: /search_doc/ }));
  await waitFor(() =>
    expect(screen.queryByText(/项目预算/)).not.toBeInTheDocument(),
  );
});

it("blocks at 100% tool budget without an override button, avoids duplicate too-large copy, and uses native limit dynamically", async () => {
  const ports = createBrowserFeaturePorts();
  const inspect = vi
    .fn()
    .mockResolvedValueOnce({
      ...basePreview,
      availableTools: [
        makeTool(toolIdA, "read_doc", 60, false),
        makeTool(toolIdB, "search_doc", 40, false),
      ],
    } satisfies ContextPreview)
    .mockResolvedValueOnce({
      ...basePreview,
      digest: "b".repeat(64),
      estimatedTokens: 160,
      toolTokens: 60,
      availableTools: [
        makeTool(toolIdA, "read_doc", 60, true),
        makeTool(toolIdB, "search_doc", 40, false),
      ],
      toolBudget: {
        estimatedTokens: 60,
        limit: 100,
        status: "within",
      },
    } satisfies ContextPreview)
    .mockResolvedValueOnce({
      ...basePreview,
      digest: "c".repeat(64),
      estimatedTokens: 200,
      toolTokens: 100,
      blocked: true,
      tooLarge: true,
      availableTools: [
        makeTool(toolIdA, "read_doc", 60, true),
        makeTool(toolIdB, "search_doc", 40, true),
      ],
      toolBudget: {
        estimatedTokens: 100,
        limit: 100,
        status: "requires_confirmation",
      },
    } satisfies ContextPreview)
    .mockResolvedValueOnce({
      ...basePreview,
      digest: "d".repeat(64),
      estimatedTokens: 160,
      toolTokens: 60,
      blocked: false,
      tooLarge: false,
      availableTools: [
        makeTool(toolIdA, "read_doc", 60, true),
        makeTool(toolIdB, "search_doc", 40, false),
      ],
      toolBudget: {
        estimatedTokens: 60,
        limit: 100,
        status: "within",
      },
    } satisfies ContextPreview);
  ports.workbenchContext = { inspect };

  render(
    <FeatureProvider ports={ports}>
      <Fixture />
    </FeatureProvider>,
  );

  fireEvent.click(await screen.findByRole("checkbox", { name: /read_doc/ }));
  await waitFor(() =>
    expect(screen.getByText(/工具说明约 60 个 Token/)).toBeVisible(),
  );

  fireEvent.click(screen.getByRole("checkbox", { name: /search_doc/ }));
  const notice = await screen.findByText(/100 \/ 100.*100%/);
  expect(notice).toBeVisible();
  expect(notice.textContent).toMatch(/取消部分工具说明/);
  expect(screen.queryByText(/内容过长/)).not.toBeInTheDocument();
  expect(screen.getByRole("button", { name: "提交" })).toBeDisabled();
  expect(JSON.parse(screen.getByTestId("approval").textContent!)).toBeNull();

  const inspector = screen.getByRole("region", { name: "本次发送内容" });
  expect(within(inspector).queryAllByRole("button")).toHaveLength(0);

  fireEvent.click(screen.getByRole("checkbox", { name: /search_doc/ }));
  await waitFor(() =>
    expect(screen.getByRole("button", { name: "提交" })).toBeEnabled(),
  );
  expect(screen.queryByText(/项目预算/)).not.toBeInTheDocument();
});

it("keeps too-large notice when warning budget coexists with an oversized prompt", () => {
  const preview: ContextPreview = {
    ...basePreview,
    estimatedTokens: 70000,
    toolTokens: 80,
    blocked: true,
    tooLarge: true,
    availableTools: [makeTool(toolIdA, "read_doc", 80, true)],
    toolBudget: {
      estimatedTokens: 80,
      limit: 100,
      status: "warning",
    },
  };

  const state = {
    preview,
    approval: null,
    edit: {
      subject,
      scope,
      excludedIds: [],
      preferProject: [],
      toolIds: [toolIdA],
    },
    setEdit: vi.fn(),
  };

  render(<TaskContextInspector state={state} onRedact={() => {}} />);
  expect(screen.getByText(/项目预算.*80 \/ 100.*80%/)).toBeVisible();
  expect(screen.getByText(/本次内容过长/)).toBeVisible();
});

it("shows exceeded-budget copy when over 100% without tooLarge and preserves legacy too-large previews", () => {
  const overBudgetPreview: ContextPreview = {
    ...basePreview,
    estimatedTokens: 8250,
    toolTokens: 8193,
    blocked: true,
    tooLarge: false,
    availableTools: [makeTool(toolIdA, "read_doc", 8193, true)],
    toolBudget: {
      estimatedTokens: 8193,
      limit: 8192,
      status: "requires_confirmation",
    },
  };
  const { rerender } = render(
    <TaskContextInspector
      state={{
        preview: overBudgetPreview,
        approval: null,
        edit: {
          subject,
          scope,
          excludedIds: [],
          preferProject: [],
          toolIds: [toolIdA],
        },
        setEdit: vi.fn(),
      }}
      onRedact={() => {}}
    />,
  );
  const overNotice = screen.getByText(/超出项目预算上限.*8193 \/ 8192.*100%/);
  expect(overNotice).toBeVisible();
  expect(overNotice.textContent).toMatch(/取消部分工具说明/);
  expect(screen.queryByText(/内容过长/)).not.toBeInTheDocument();

  rerender(
    <TaskContextInspector
      state={{
        preview: {
          ...basePreview,
          estimatedTokens: 70000,
          toolTokens: 60,
          blocked: true,
          tooLarge: true,
          availableTools: [makeTool(toolIdA, "read_doc", 60, true)],
        },
        approval: null,
        edit: {
          subject,
          scope,
          excludedIds: [],
          preferProject: [],
          toolIds: [toolIdA],
        },
        setEdit: vi.fn(),
      }}
      onRedact={() => {}}
    />,
  );
  expect(screen.getByText(/本次内容过长/)).toBeVisible();
  expect(screen.queryByText(/项目预算/)).not.toBeInTheDocument();
});
