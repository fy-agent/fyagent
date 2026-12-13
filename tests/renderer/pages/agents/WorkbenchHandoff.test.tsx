import {
  act,
  cleanup,
  fireEvent,
  render,
  screen,
  waitFor,
  within,
} from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, expect, it, vi } from "vitest";
import { WorkbenchHandoff } from "@/pages/agents/handoff";
import { SeatDrawer } from "@/pages/agents/project-home/SeatDrawer";
import type {
  Draft,
  Preview,
  WorkbenchHandoffPort,
} from "@/shared/features/workbench-handoff";

const scope = "c0000000-a001-8000-a000-000000000001";
const other = "50000000-a001-4000-a000-000000000002";
type Request = Parameters<WorkbenchHandoffPort["preview"]>[1];
function inspect({ targetAgent, input }: Request): Preview {
  const rule = input.ruleIds.includes("base");
  const required = targetAgent === "claude-code";
  const result: Preview = {
    packet: input.packet,
    targetAgent,
    targetSeatRef: other,
    sourceSessionRef: null,
    manualPasteOnly: true,
    verifyBilling: true,
    model: null,
    billingDisclosure: null,
    rules: [
      {
        id: "base",
        text: "使用中文",
        scope: "project",
        selected: rule,
        required,
      },
    ],
    artifacts: [
      {
        id: other,
        title: "已核对的清单",
        selected: input.artifactIds.includes(other),
      },
    ],
    gaps: [],
    contextManifestDigest: "a".repeat(64),
    grantGeneration: 7,
    expiresAtMs: Date.now() + 60_000,
  };
  if (!input.packet.goal) result.gaps.push("missingGoal");
  if (!input.packet.nextStep) result.gaps.push("missingNextStep");
  if (required && !rule) result.gaps.push("missingRule");
  return result;
}
const draft: Draft = {
  content:
    "目标\n编辑报告\n\n已确认事项\n保留两项\n邀请复核\n\n涉及文件\ndocs/记录.md\n\n成果引用\n已核对的清单（50000000-a001-4000-a000-000000000002）\n\n选定的规则与记忆\n使用中文\n\n下一步\n核对意见",
  manualPasteOnly: true,
  verifyBilling: true,
};
function ports() {
  return {
    preview: vi.fn<WorkbenchHandoffPort["preview"]>(async (_, request) =>
      inspect(request),
    ),
    prepare: vi.fn<WorkbenchHandoffPort["prepare"]>(async () => draft),
  };
}
function show(port: WorkbenchHandoffPort, project = scope, active = true) {
  return <WorkbenchHandoff scope={project} active={active} port={port} />;
}
function target(value = "claude-code") {
  fireEvent.change(screen.getByRole("combobox", { name: "交接给" }), {
    target: { value },
  });
}
function edit(label: string, value: string) {
  fireEvent.change(screen.getByRole("textbox", { name: label }), {
    target: { value },
  });
}
const review = () => screen.getByRole("button", { name: "检查交接内容" });
const confirm = () => screen.getByRole("button", { name: "确认生成交接包" });
async function fill() {
  target();
  const rule = await screen.findByRole("checkbox", { name: /使用中文/ });
  expect(rule).not.toBeChecked();
  edit("交接目标", "编辑报告");
  edit("已确认事项", "保留两项\n邀请复核");
  edit("涉及文件", "docs/记录.md");
  edit("下一步", "核对意见");
  fireEvent.click(rule);
  fireEvent.click(screen.getByRole("checkbox", { name: /已核对的清单/ }));
  fireEvent.click(review());
  await waitFor(() => expect(confirm()).toBeEnabled());
}
afterEach(() => {
  cleanup();
  vi.useRealTimers();
  vi.unstubAllGlobals();
  vi.restoreAllMocks();
});

it("invalidates a reviewed choice exactly at expiry, even without another keystroke", async () => {
  const port = ports();
  render(show(port));
  await fill();
  vi.useFakeTimers({ toFake: ["Date", "setTimeout", "clearTimeout"] });
  await act(async () => {
    fireEvent.click(review());
  });
  expect(confirm()).toBeEnabled();
  act(() => {
    vi.advanceTimersByTime(60000);
  });
  expect(confirm()).toBeDisabled();
  expect(screen.getByRole("alert")).toHaveTextContent("已过期");
  expect(port.prepare).not.toHaveBeenCalled();
});

it("shows conflicts, drops old replies after new edits and never reflects private exceptions", async () => {
  const port = ports();
  render(show(port));
  await fill();
  let resolve!: (result: Preview) => void;
  port.preview.mockReturnValueOnce(
    new Promise((done) => {
      resolve = done;
    }),
  );
  fireEvent.click(review());
  const req = port.preview.mock.calls.at(-1)![1];
  edit("下一步", "请重新确认");
  await act(async () => resolve(inspect(req)));
  expect(confirm()).toBeDisabled();
  port.preview.mockImplementationOnce(async (_, req) => ({
    ...inspect(req),
    gaps: ["ruleConflict"],
  }));
  fireEvent.click(review());
  expect(await screen.findByText(/规则有冲突/)).toBeVisible();
  expect(confirm()).toBeDisabled();
  port.preview.mockRejectedValueOnce(new Error("raw-private-example"));
  fireEvent.click(review());
  expect(await screen.findByRole("alert")).toHaveTextContent("重新检查");
  expect(screen.queryByText(/raw-private-example/)).toBeNull();
  expect(screen.queryByText(/使用中文/)).toBeNull();
  fireEvent.click(screen.getByRole("button", { name: "清除选择" }));
  fireEvent.click(review());
  expect(port.preview.mock.calls.at(-1)![1].input).toMatchObject({
    ruleIds: [],
    artifactIds: [],
  });
  await screen.findByRole("checkbox", { name: /使用中文/ });
});

it.each([
  { ...draft, verifyBilling: false },
  { ...draft, content: draft.content.replace("使用中文", "其他项目的规则") },
])("drops a mismatched draft and needs a fresh review", async (result) => {
  const port = ports();
  port.prepare.mockResolvedValueOnce(result);
  render(show(port));
  await fill();
  fireEvent.click(confirm());
  await waitFor(() => expect(confirm()).toBeDisabled());
  expect(await screen.findByRole("alert")).toHaveTextContent("重新检查");
  expect(screen.queryByRole("textbox", { name: "交接包" })).toBeNull();
  expect(port.prepare).toHaveBeenCalledTimes(1);
});

it("stops waiting for a stalled preparation and ignores its late result", async () => {
  const port = ports();
  let resolve!: (output: Draft) => void;
  port.prepare.mockReturnValueOnce(
    new Promise((done) => {
      resolve = done;
    }),
  );
  render(show(port));
  await fill();
  vi.useFakeTimers({ toFake: ["Date", "setTimeout", "clearTimeout"] });
  fireEvent.click(confirm());
  act(() => {
    vi.advanceTimersByTime(30000);
  });
  await act(async () => resolve(draft));
  expect(screen.getByRole("alert")).toHaveTextContent("重新检查");
  expect(screen.getByRole("alert")).toHaveTextContent(/重新打开.*核对/);
  expect(screen.getByRole("combobox")).toBeEnabled();
  expect(screen.queryByRole("textbox", { name: "交接包" })).toBeNull();
  expect(port.prepare).toHaveBeenCalledTimes(1);
});

it("locks the seat dialog and fields until preparation settles, then restores Esc and focus", async () => {
  const user = userEvent.setup();
  const port = ports();
  let finish!: (result: Draft) => void;
  port.prepare.mockReturnValueOnce(
    new Promise((done) => {
      finish = done;
    }),
  );
  render(
    <SeatDrawer
      projectId={scope}
      seat={{ id: scope, agentId: "codex", status: "ready" }}
      originRef={undefined}
      onClose={vi.fn()}
      handoff={{ scope, port }}
    />,
  );
  const origin = await screen.findByRole("button", { name: "检查会话交接" });
  await user.click(origin);
  const dialog = await screen.findByRole("dialog", { name: "检查会话交接" });
  await fill();
  await user.click(confirm());
  await user.keyboard("{Escape}");
  expect(dialog).toBeVisible();
  expect(
    within(dialog).getByRole("button", { name: "关闭窗口" }),
  ).toBeDisabled();
  expect(screen.getByRole("combobox")).toBeDisabled();
  expect(screen.getByRole("button", { name: "清除选择" })).toBeDisabled();
  for (const field of [
    ...screen.getAllByRole("textbox"),
    ...screen.getAllByRole("checkbox"),
  ])
    expect(field).toBeDisabled();
  await act(async () => finish(draft));
  expect(await screen.findByRole("textbox", { name: "交接包" })).toHaveValue(
    draft.content,
  );
  await user.keyboard("{Escape}");
  await waitFor(() => expect(origin).toHaveFocus());
  expect(port.prepare).toHaveBeenCalledTimes(1);
});

it("retires generated text at the native deadline but keeps the author's own notes", async () => {
  const port = ports();
  render(show(port));
  await fill();
  vi.useFakeTimers({ toFake: ["Date", "setTimeout", "clearTimeout"] });
  await act(async () => {
    fireEvent.click(confirm());
  });
  expect(screen.getByRole("textbox", { name: "交接包" })).toHaveValue(
    draft.content,
  );
  act(() => {
    vi.advanceTimersByTime(60_000);
  });
  expect(screen.queryByRole("textbox", { name: "交接包" })).toBeNull();
  expect(screen.queryByRole("button", { name: "选中全文" })).toBeNull();
  expect(screen.queryByText(/使用中文/)).toBeNull();
  expect(screen.getByRole("textbox", { name: "交接目标" })).toHaveValue(
    "编辑报告",
  );
  expect(screen.getByRole("alert")).toHaveTextContent("已过期");
  expect(confirm()).toBeDisabled();
});

it.each(["focus", "visibilitychange", "pageshow", "copy"])(
  "rechecks the wall clock on %s even if sleep suspended the deadline timer",
  async (event) => {
    const port = ports();
    render(show(port));
    await fill();
    vi.useFakeTimers({ toFake: ["Date", "setTimeout", "clearTimeout"] });
    await act(async () => {
      fireEvent.click(confirm());
    });
    const output = screen.getByRole("textbox", { name: "交接包" });
    expect(fireEvent.copy(output)).toBe(true);
    vi.setSystemTime(Date.now() + 65_000);
    if (event === "copy") {
      expect(fireEvent.copy(output)).toBe(false);
    } else {
      fireEvent(
        event === "visibilitychange" ? document : window,
        new Event(event),
      );
    }
    expect(screen.queryByRole("textbox", { name: "交接包" })).toBeNull();
    expect(screen.getByRole("alert")).toHaveTextContent("已过期");
    expect(screen.getByRole("textbox", { name: "交接目标" })).toHaveValue(
      "编辑报告",
    );
    expect(port.prepare).toHaveBeenCalledTimes(1);
  },
);

it("offers a saved-note check when the prepare port reports expiry after submission", async () => {
  const port = ports();
  port.prepare.mockRejectedValueOnce(new Error("expired"));
  render(show(port));
  await fill();
  fireEvent.click(confirm());
  expect(await screen.findByRole("alert")).toHaveTextContent(
    /重新打开.*核对上次要点/,
  );
  expect(screen.queryByRole("textbox", { name: "交接包" })).toBeNull();
  expect(confirm()).toBeDisabled();
  expect(port.prepare).toHaveBeenCalledTimes(1);
});

it("restores only the same recipient's own notes on request and requires fresh permission checks", async () => {
  const port = ports();
  const previousPacket = {
    goal: "上次的提纲",
    confirmedDecisions: ["第一项", "第二项"],
    openQuestions: ["日期"],
    touchedFiles: ["docs/报告.md"],
    nextStep: "审阅",
  };
  port.preview.mockImplementation(async (_, req) => ({
    ...inspect(req),
    ...(req.targetAgent === "claude-code" ? { previousPacket } : {}),
  }));
  render(show(port));
  await fill();
  const goal = screen.getByRole("textbox", { name: "交接目标" });
  expect(goal).toHaveValue("编辑报告");
  expect(screen.getByText(/生成.*替换.*上次.*草稿/)).toBeVisible();
  fireEvent.click(screen.getByRole("button", { name: /恢复上次要点/ }));
  expect(goal).toHaveValue("上次的提纲");
  expect(screen.getByRole("textbox", { name: "已确认事项" })).toHaveValue(
    "第一项\n第二项",
  );
  expect(confirm()).toBeDisabled();
  expect(port.prepare).not.toHaveBeenCalled();
  fireEvent.click(review());
  expect(await screen.findByText(/请勾选.*必需/)).toBeVisible();
  expect(port.preview.mock.calls.at(-1)?.[1].input).toEqual({
    packet: previousPacket,
    ruleIds: [],
    artifactIds: [],
  });
  target("omp");
  await screen.findByRole("checkbox", { name: /使用中文/ });
  expect(screen.queryByRole("button", { name: /恢复上次要点/ })).toBeNull();
  expect(port.preview.mock.calls.at(-1)?.[1].input.packet.goal).toBe("");
  expect(port.prepare).not.toHaveBeenCalled();
});

it("lengthens colliding references before the user selects a same-minute result", async () => {
  const port = ports();
  const first = "50000000-a001-4000-a000-000000000001";
  port.preview.mockImplementationOnce(async (_, req) => {
    const result = inspect(req);
    result.artifacts.push({ ...result.artifacts[0], id: first });
    return result;
  });
  render(show(port));
  target("omp");
  await screen.findByRole("checkbox", { name: /使用中文/ });
  const one = screen.getByRole("checkbox", {
    name: /已核对的清单.*50000000.*1$/,
  });
  const two = screen.getByRole("checkbox", {
    name: /已核对的清单.*50000000.*2$/,
  });
  fireEvent.click(one);
  expect(two).not.toBeChecked();
  fireEvent.click(review());
  expect(port.preview.mock.calls.at(-1)?.[1].input.artifactIds).toEqual([
    first,
  ]);
  await screen.findByRole("checkbox", { name: /使用中文/ });
});

it("identifies same-minute results before selection and gives an actionable team restriction", async () => {
  const port = ports();
  port.preview.mockImplementationOnce(async (_, req) => {
    const result = inspect(req);
    result.artifacts.push({ ...result.artifacts[0], id: scope });
    return result;
  });
  render(show(port));
  target();
  expect(
    await screen.findByRole("checkbox", { name: /已核对的清单.*50000000/ }),
  ).toBeVisible();
  expect(
    screen.getByRole("checkbox", { name: /已核对的清单.*c0000000/ }),
  ).toBeVisible();
  port.preview.mockRejectedValueOnce(new Error("ruleUnavailable"));
  target("omp");
  expect(await screen.findByRole("alert")).toHaveTextContent(/团队.*允许/);
  expect(screen.queryByRole("button", { name: "清除选择" })).toBeNull();
});

it("starts empty and requires the exact checked input before providing a keyboard-selectable manual packet", async () => {
  const port = ports();
  const user = userEvent.setup();
  const write = vi.spyOn(navigator.clipboard, "writeText");
  render(show(port));
  expect(port.preview).not.toHaveBeenCalled();
  await fill();
  expect(port.preview).toHaveBeenNthCalledWith(1, scope, {
    targetAgent: "claude-code",
    input: {
      packet: {
        goal: "",
        confirmedDecisions: [],
        openQuestions: [],
        touchedFiles: [],
        nextStep: "",
      },
      artifactIds: [],
      ruleIds: [],
    },
  });
  const checked = port.preview.mock.calls.at(-1)![1];
  expect(checked.input).toEqual({
    packet: {
      goal: "编辑报告",
      confirmedDecisions: ["保留两项", "邀请复核"],
      openQuestions: [],
      touchedFiles: ["docs/记录.md"],
      nextStep: "核对意见",
    },
    ruleIds: ["base"],
    artifactIds: [other],
  });
  expect(screen.getByText(/自行核对.*计费/)).toBeVisible();
  expect(port.prepare).not.toHaveBeenCalled();
  vi.stubGlobal("PointerEvent", MouseEvent);
  confirm().focus();
  await user.keyboard("{Enter}");
  const output = await screen.findByRole("textbox", { name: "交接包" });
  expect(output).toHaveValue(draft.content);
  expect(output).toHaveAttribute("readonly");
  expect(port.prepare).toHaveBeenCalledExactlyOnceWith(scope, {
    ...checked,
    approval: {
      contextManifestDigest: "a".repeat(64),
      grantGeneration: 7,
      expiresAtMs: expect.any(Number),
    },
  });
  expect(screen.getByText(/请人工粘贴续聊/)).toBeVisible();
  expect(output).toHaveFocus();
  await user.tab();
  expect(screen.getByRole("button", { name: "选中全文" })).toHaveFocus();
  await user.keyboard("{Enter}");
  expect(output).toHaveFocus();
  expect(output).toHaveProperty("selectionStart", 0);
  expect(output).toHaveProperty("selectionEnd", draft.content.length);
  await user.click(screen.getByRole("button", { name: "返回编辑" }));
  await waitFor(() => expect(screen.getByRole("combobox")).toHaveFocus());
  expect(screen.getByRole("textbox", { name: "交接目标" })).toHaveValue(
    "编辑报告",
  );
  expect(confirm()).toBeDisabled();
  expect(write).not.toHaveBeenCalled();
  write.mockRestore();
});

it("discloses the known model and billing identity consistently for a manual draft", async () => {
  const port = ports();
  port.preview.mockImplementation(async (_, req) => ({
    ...inspect(req),
    verifyBilling: false,
    model: "合成模型",
    billingDisclosure: "按团队额度计费",
  }));
  port.prepare.mockResolvedValueOnce({ ...draft, verifyBilling: false });
  render(show(port));
  await fill();
  expect(screen.getByText(/合成模型.*按团队额度计费/)).toBeVisible();
  fireEvent.click(confirm());
  await screen.findByRole("textbox", { name: "交接包" });
  expect(
    screen.getByText(/Claude Code.*合成模型.*按团队额度计费/),
  ).toBeVisible();
  expect(screen.queryByText(/自行核对模型/)).toBeNull();
});

it("invalidates edits and required exclusions even if changed back, showing blocking gaps", async () => {
  const port = ports();
  render(show(port));
  await fill();
  edit("交接目标", "修改");
  edit("交接目标", "编辑报告");
  expect(confirm()).toBeDisabled();
  fireEvent.click(screen.getByRole("checkbox", { name: /使用中文/ }));
  fireEvent.click(review());
  expect(await screen.findByText(/请勾选.*必需/)).toBeVisible();
  expect(confirm()).toBeDisabled();
  expect(port.prepare).not.toHaveBeenCalled();
});

it("ignores old seat replies, discards old selections and never confirms for another project", async () => {
  const port = ports();
  let resolve!: (value: Preview) => void;
  port.preview.mockReturnValueOnce(
    new Promise((done) => {
      resolve = done;
    }),
  );
  const view = render(show(port));
  target();
  const original = port.preview.mock.calls[0][1];
  target("opencode");
  await screen.findByRole("checkbox", { name: /使用中文/ });
  await act(async () => {
    resolve({
      ...inspect(original),
      rules: [{ ...inspect(original).rules[0], text: "旧项目内容" }],
    });
  });
  expect(screen.queryByText(/旧项目内容/)).toBeNull();
  fireEvent.click(screen.getByRole("checkbox", { name: /使用中文/ }));
  target("omp");
  expect(port.preview.mock.calls.at(-1)?.[1].input.ruleIds).toEqual([]);
  view.rerender(show(port, other));
  expect(screen.getByRole("combobox")).toHaveValue("");
  expect(screen.queryByText(/使用中文/)).toBeNull();
  expect(port.prepare).not.toHaveBeenCalled();
});

it("drops delayed drafts after deactivation and does not submit duplicate prepares", async () => {
  const port = ports();
  let resolve!: (value: Draft) => void;
  port.prepare.mockReturnValueOnce(
    new Promise((done) => {
      resolve = done;
    }),
  );
  const view = render(show(port));
  await fill();
  fireEvent.click(confirm());
  fireEvent.click(confirm());
  expect(port.prepare).toHaveBeenCalledTimes(1);
  view.rerender(show(port, scope, false));
  await act(async () => {
    resolve(draft);
  });
  view.rerender(show(port));
  expect(screen.queryByRole("textbox", { name: "交接包" })).toBeNull();
  expect(port.prepare).toHaveBeenCalledTimes(1);
});
