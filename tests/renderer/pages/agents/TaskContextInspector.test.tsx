import {
  act,
  fireEvent,
  render,
  screen,
  waitFor,
} from "@testing-library/react";
import { it, expect, vi } from "vitest";
import { useTaskContext } from "@/pages/agents/first-use/useTaskContext";
import { TaskContextInspector } from "@/pages/agents/first-use/TaskContextInspector";
import { createBrowserFeaturePorts } from "@/shared/platform/browser/features";
import { FeatureProvider } from "@/shared/features/provider";
import type { ContextPreview } from "@/shared/features/workbench-context";

const subject = { promptText: "总结", source: { revision: "v1" } };
const scope = "c0000000-a001-8000-a000-000000000001";
const other = "c0000000-a001-8000-a000-000000000002";
const id = "50000000-a001-4000-a000-000000000002";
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
function Fixture({ project }: { project: string }) {
  const state = useTaskContext(subject, project);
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
  expect(screen.getByRole("button", { name: "提交" })).toBeDisabled();
  expect(document.body.textContent).not.toContain("private-fixture");
  fireEvent.click(retry);
  await waitFor(() =>
    expect(screen.getByRole("button", { name: "提交" })).toBeEnabled(),
  );
  expect(inspect).toHaveBeenCalledTimes(2);
});
