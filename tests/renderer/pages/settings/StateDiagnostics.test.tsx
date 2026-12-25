import { MemoryRouter } from "react-router-dom";
import {
  act,
  fireEvent,
  render,
  screen,
  waitFor,
  within,
} from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, describe, expect, it, vi } from "vitest";

import { StateDiagnosticsPanel } from "@/shared/features/state-diagnostics-ui";
import type { AgentCatalogId } from "@/shared/features/directory";
import {
  STATE_DIAGNOSTICS_EVIDENCE,
  STATE_DIAGNOSTICS_STATUSES,
  type StateDiagnosticsLayer,
  type StateDiagnosticsPort,
  type StateDiagnosticsSnapshot,
} from "@/shared/features/state-diagnostics";
import { PersistentSurface } from "@/shared/ui/PersistentSurface";
import { FeatureProvider } from "@/shared/features/provider";
import { createBrowserFeaturePorts } from "@/shared/platform/browser/features";
import { SystemSafetyDialog } from "@/widgets/app-shell/SystemSafetyDialog";
import { TopBar } from "@/widgets/app-shell/TopBar";

const BASE_TIME_MS = 1_765_600_000_000;

function createDeferred<T>() {
  let resolve!: (value: T) => void;
  let reject!: (reason?: unknown) => void;
  const promise = new Promise<T>((res, rej) => {
    resolve = res;
    reject = rej;
  });
  return { promise, resolve, reject };
}

function makeLayer(
  overrides: Partial<StateDiagnosticsLayer> = {},
): StateDiagnosticsLayer {
  return {
    status: "normal",
    evidence: "source_present",
    checkedAtMs: BASE_TIME_MS,
    ...overrides,
  };
}

function makeSnapshot(
  agentId: AgentCatalogId = "codex",
  overrides: Partial<StateDiagnosticsSnapshot> = {},
): StateDiagnosticsSnapshot {
  return {
    agentId,
    database: makeLayer({
      status: "normal",
      evidence: "source_present",
      checkedAtMs: BASE_TIME_MS,
    }),
    configuration: makeLayer({
      status: "normal",
      evidence: "fields_match",
      checkedAtMs: BASE_TIME_MS + 1_000,
    }),
    credentials: makeLayer({
      status: "normal",
      evidence: "source_present",
      checkedAtMs: BASE_TIME_MS + 2_000,
    }),
    adoption: makeLayer({
      status: "unknown",
      evidence: "no_adoption_proof",
      checkedAtMs: BASE_TIME_MS + 3_000,
    }),
    ...overrides,
  };
}

function createMockPort(initial: StateDiagnosticsSnapshot) {
  const read = vi.fn<StateDiagnosticsPort["read"]>(async () => initial);
  const port: StateDiagnosticsPort = { read };
  return { port, read };
}

describe("<StateDiagnosticsPanel />", () => {
  afterEach(() => {
    vi.useRealTimers();
    vi.unstubAllGlobals();
  });

  it("opens the diagnostic choice from the command palette without running a check or changing ordinary drawer focus", async () => {
    vi.stubGlobal("PointerEvent", MouseEvent);
    const user = userEvent.setup();
    const { port, read } = createMockPort(makeSnapshot("opencode"));
    const ports = createBrowserFeaturePorts();
    render(
      <FeatureProvider ports={{ ...ports, stateDiagnostics: port }}>
        <MemoryRouter>
          <TopBar />
        </MemoryRouter>
      </FeatureProvider>,
    );
    fireEvent.keyDown(window, { key: "k", metaKey: true });
    const input = await screen.findByRole("combobox", {
      name: "输入本地页面或软件名称",
    });
    await user.type(input, "诊断");
    expect(screen.getByRole("option", { name: /状态诊断/ })).toBeVisible();
    await user.keyboard("{Enter}");
    const choice = await screen.findByRole("button", { name: "诊断 Codex" });
    await waitFor(() => expect(choice).toHaveFocus());
    expect(read).not.toHaveBeenCalled();
    await user.tab();
    expect(screen.getByRole("button", { name: "诊断 OpenCode" })).toHaveFocus();
    await user.keyboard("{Enter}");
    expect(
      await screen.findByRole("list", { name: "四层状态诊断" }),
    ).toBeVisible();
    expect(read.mock.calls).toEqual([["opencode"]]);
    await user.keyboard("{Escape}");
    await waitFor(() =>
      expect(screen.queryByRole("dialog")).not.toBeInTheDocument(),
    );
    fireEvent.keyDown(window, { key: "k", ctrlKey: true });
    await user.type(
      await screen.findByRole("combobox", { name: "输入本地页面或软件名称" }),
      "系统与安全",
    );
    await user.keyboard("{Enter}");
    await waitFor(() =>
      expect(
        screen.getByRole("button", { name: "暖纸白（浅色）" }),
      ).toHaveFocus(),
    );
    expect(read).toHaveBeenCalledTimes(1);
  });

  it("offers a fresh read-only repair order in the actual System & Safety drawer", async () => {
    vi.stubGlobal("PointerEvent", MouseEvent);
    const user = userEvent.setup();
    const { port, read } = createMockPort(
      makeSnapshot("codex", {
        configuration: makeLayer({
          status: "drift",
          evidence: "fields_changed",
        }),
        credentials: makeLayer({ status: "locked", evidence: "vault_locked" }),
        adoption: makeLayer({ status: "unknown", evidence: "pending_reload" }),
      }),
    );
    const ports = createBrowserFeaturePorts();
    const open = vi.fn();
    const close = vi.fn();
    const fetchSpy = vi.fn();
    vi.stubGlobal("fetch", fetchSpy);
    render(
      <FeatureProvider ports={{ ...ports, stateDiagnostics: port }}>
        <SystemSafetyDialog
          open
          onOpenChange={close}
          originRef={{ current: null }}
          onOpenChildDialog={open}
        />
      </FeatureProvider>,
    );
    expect(read).not.toHaveBeenCalled();
    await user.click(await screen.findByRole("button", { name: "诊断 Codex" }));
    expect(await screen.findByText("已偏离")).toBeVisible();
    const button = screen.getByRole("button", { name: "预览修复方案" });
    button.focus();
    await user.keyboard("{Enter}");
    expect(read.mock.calls).toEqual([["codex"], ["codex"]]);
    const plan = await screen.findByRole("region", {
      name: "修复变更单 · Codex",
    });
    expect(plan).toHaveTextContent("待确认");
    expect(plan).toHaveTextContent("未写入");
    expect(plan).toHaveTextContent("仅核对了状态");
    expect(plan).toHaveTextContent("合并");
    expect(plan).toHaveTextContent("解锁");
    expect(plan).toHaveTextContent("重新打开 Codex");
    const summary = within(plan).getByTestId("change-plan-three-line-summary");
    expect(summary.querySelectorAll("dt")).toHaveLength(3);
    expect(summary).toHaveTextContent("影响哪些软件");
    expect(summary).toHaveTextContent("将开放哪些权限");
    expect(summary).toHaveTextContent("将走哪份计费来源");
    expect(within(plan).queryByRole("button")).not.toBeInTheDocument();
    expect(within(plan).queryByRole("link")).not.toBeInTheDocument();
    expect(open).not.toHaveBeenCalled();
    expect(close).not.toHaveBeenCalled();
    expect(fetchSpy).not.toHaveBeenCalled();
  });

  it("requires another review on changed identity or evidence and never exposes the revision", async () => {
    const user = userEvent.setup();
    const changed = makeSnapshot("opencode", {
      evidenceRevision: "b".repeat(64),
      configuration: makeLayer({ status: "drift", evidence: "fields_changed" }),
    });
    const missing = {
      ...changed,
      configuration: makeLayer({ status: "drift", evidence: "file_missing" }),
    };
    const { port, read } = createMockPort(missing);
    read
      .mockResolvedValueOnce({ ...changed, evidenceRevision: "a".repeat(64) })
      .mockResolvedValueOnce(changed)
      .mockResolvedValueOnce(missing)
      .mockResolvedValueOnce({
        ...missing,
        configuration: {
          ...missing.configuration,
          checkedAtMs: BASE_TIME_MS + 1,
        },
      });
    render(
      <StateDiagnosticsPanel
        agentId="opencode"
        active
        port={port}
        allowRepairPreview
      />,
    );
    const button = await screen.findByRole("button", { name: "预览修复方案" });
    for (let i = 0; i < 2; i++) {
      await user.click(button);
      expect(await screen.findByText(/检查结果有变化/)).toBeVisible();
      expect(
        screen.queryByTestId("change-plan-three-line-summary"),
      ).not.toBeInTheDocument();
    }
    expect(screen.getByText(/未找到该软件的目标配置文件/)).toBeVisible();
    await user.click(button);
    const plan = await screen.findByRole("region", {
      name: "修复变更单 · OpenCode",
    });
    expect(plan).toHaveTextContent("重新写入配置");
    expect(plan).not.toHaveTextContent("仅核对了状态");
    expect(document.body.innerHTML).not.toContain("b".repeat(64));
    expect(read.mock.calls).toEqual(
      Array.from({ length: 4 }, () => ["opencode"]),
    );
    await user.click(screen.getByRole("button", { name: "收起修复方案" }));
    expect(plan).not.toBeInTheDocument();
    expect(read).toHaveBeenCalledTimes(4);
  });

  it("drops duplicate previews, stale responses on target switches and invalid second observations", async () => {
    const user = userEvent.setup();
    const first = makeSnapshot("codex", {
      credentials: makeLayer({ status: "locked", evidence: "vault_locked" }),
    });
    const late = createDeferred<StateDiagnosticsSnapshot>();
    const { port, read } = createMockPort(first);
    read
      .mockResolvedValueOnce(first)
      .mockReturnValueOnce(late.promise)
      .mockResolvedValueOnce(
        makeSnapshot("opencode", {
          adoption: makeLayer({
            status: "unknown",
            evidence: "pending_reload",
          }),
        }),
      );
    const panel = (agentId: AgentCatalogId) => (
      <StateDiagnosticsPanel
        agentId={agentId}
        active
        port={port}
        allowRepairPreview
      />
    );
    const { rerender } = render(panel("codex"));
    const preview = await screen.findByRole("button", { name: "预览修复方案" });
    await user.dblClick(preview);
    expect(read).toHaveBeenCalledTimes(2);
    expect(screen.getByRole("button", { name: "重新检查" })).toBeDisabled();
    expect(
      screen.queryByTestId("change-plan-three-line-summary"),
    ).not.toBeInTheDocument();
    rerender(panel("opencode"));
    await act(async () => {
      late.resolve(first);
      await late.promise;
    });
    expect(
      screen.queryByTestId("change-plan-three-line-summary"),
    ).not.toBeInTheDocument();
    await user.click(
      await screen.findByRole("button", { name: "预览修复方案" }),
    );
    expect(await screen.findByRole("alert")).toHaveTextContent(
      "与当前目标软件不一致",
    );
    expect(read.mock.calls).toEqual([
      ["codex"],
      ["codex"],
      ["opencode"],
      ["opencode"],
    ]);
    expect(
      screen.queryByTestId("change-plan-three-line-summary"),
    ).not.toBeInTheDocument();
  });

  it("proposes a restart on positive local evidence alone and retires it on manual recheck", async () => {
    const user = userEvent.setup();
    const { port, read } = createMockPort(
      makeSnapshot("codex", {
        adoption: makeLayer({ status: "unknown", evidence: "pending_reload" }),
      }),
    );
    render(
      <StateDiagnosticsPanel
        agentId="codex"
        active
        port={port}
        allowRepairPreview
      />,
    );
    await user.click(
      await screen.findByRole("button", { name: "预览修复方案" }),
    );
    const plan = await screen.findByRole("region", {
      name: "修复变更单 · Codex",
    });
    expect(plan).toHaveTextContent("重新打开 Codex");
    expect(plan).not.toHaveTextContent(/已采用|已生效|合并|重新写入/);
    expect(within(plan).getAllByRole("listitem")).toHaveLength(1);
    read.mockResolvedValueOnce(makeSnapshot());
    await user.click(screen.getByRole("button", { name: "重新检查" }));
    expect(plan).not.toBeInTheDocument();
    expect(await screen.findByText("未直接观测")).toBeVisible();
    expect(
      screen.queryByRole("button", { name: "预览修复方案" }),
    ).not.toBeInTheDocument();
  });

  it("rejects a stale second observation and keeps the keyboard on the surviving check button", async () => {
    const user = userEvent.setup();
    const first = makeSnapshot("codex", {
      credentials: makeLayer({
        status: "expired",
        evidence: "credential_expired",
      }),
    });
    const { port, read } = createMockPort(first);
    read.mockResolvedValueOnce(first).mockResolvedValueOnce({
      ...first,
      adoption: { ...first.adoption, checkedAtMs: BASE_TIME_MS - 1 },
    });
    render(
      <StateDiagnosticsPanel
        agentId="codex"
        active
        port={port}
        allowRepairPreview
      />,
    );
    await user.click(
      await screen.findByRole("button", { name: "预览修复方案" }),
    );
    expect(
      screen.queryByRole("list", { name: "四层状态诊断" }),
    ).not.toBeInTheDocument();
    expect(screen.getByRole("alert")).toHaveTextContent("更新时间无效");
    expect(screen.getByRole("button", { name: "重新检查" })).toHaveFocus();
    expect(read).toHaveBeenCalledTimes(2);
  });

  it("keeps keyboard focus after the issue disappears while preparing the order", async () => {
    const user = userEvent.setup();
    const { port, read } = createMockPort(makeSnapshot());
    read.mockResolvedValueOnce(
      makeSnapshot("codex", {
        credentials: makeLayer({ status: "locked", evidence: "vault_locked" }),
      }),
    );
    render(
      <StateDiagnosticsPanel
        agentId="codex"
        active
        port={port}
        allowRepairPreview
      />,
    );
    await user.click(
      await screen.findByRole("button", { name: "预览修复方案" }),
    );
    expect(await screen.findByText(/检查结果有变化/)).toBeVisible();
    expect(screen.getByRole("button", { name: "重新检查" })).toHaveFocus();
    expect(
      screen.queryByRole("button", { name: "预览修复方案" }),
    ).not.toBeInTheDocument();
  });

  it("keeps recovery of broken local bindings and credentials separate from unsafe file writes", async () => {
    const user = userEvent.setup();
    const { port } = createMockPort(
      makeSnapshot("codex", {
        database: makeLayer({ status: "error", evidence: "binding_missing" }),
        credentials: makeLayer({
          status: "error",
          evidence: "credential_revoked",
        }),
        configuration: makeLayer({
          status: "unknown",
          evidence: "file_missing",
        }),
      }),
    );
    render(
      <StateDiagnosticsPanel
        agentId="codex"
        active
        port={port}
        allowRepairPreview
      />,
    );
    await user.click(
      await screen.findByRole("button", { name: "预览修复方案" }),
    );
    const plan = await screen.findByRole("region", {
      name: "修复变更单 · Codex",
    });
    const steps = within(plan).getAllByRole("listitem");
    expect(steps).toHaveLength(2);
    expect(steps[0]).toHaveTextContent("本机记录");
    expect(steps[1]).toHaveTextContent("凭据状态");
    expect(plan).toHaveTextContent("重新关联");
    expect(plan).not.toHaveTextContent("重新写入");
  });

  it("cannot infer a repair from unreadable metadata or unstable state", async () => {
    for (const data of [
      {
        configuration: makeLayer({
          status: "unknown",
          evidence: "syntax_only",
        }),
        credentials: makeLayer({
          status: "unknown",
          evidence: "metadata_unavailable",
        }),
      },
      {
        database: makeLayer({ status: "unknown", evidence: "state_changed" }),
        credentials: makeLayer({
          status: "expired",
          evidence: "credential_expired",
        }),
      },
    ]) {
      const { port } = createMockPort(makeSnapshot("codex", data));
      const view = render(
        <StateDiagnosticsPanel
          agentId="codex"
          active
          port={port}
          allowRepairPreview
        />,
      );
      expect(
        await screen.findByRole("list", { name: "四层状态诊断" }),
      ).toBeVisible();
      expect(
        screen.queryByRole("button", { name: "预览修复方案" }),
      ).not.toBeInTheDocument();
      view.unmount();
    }
  });

  it("renders all four read-only layers with Chinese copy, timestamps, and zero internal enum leakage", async () => {
    const fetchSpy = vi.fn();
    vi.stubGlobal("fetch", fetchSpy);

    const snapshot = makeSnapshot("codex");
    const { port, read } = createMockPort(snapshot);

    render(<StateDiagnosticsPanel agentId="codex" port={port} active={true} />);

    expect(
      await screen.findByRole("heading", { name: /Codex/ }),
    ).toBeInTheDocument();
    expect(read).toHaveBeenCalledTimes(1);
    expect(read).toHaveBeenCalledWith("codex");
    expect(fetchSpy).not.toHaveBeenCalled();

    const list = screen.getByRole("list", { name: "四层状态诊断" });
    const items = within(list).getAllByRole("listitem");
    expect(items).toHaveLength(4);

    expect(within(items[0]).getByText("本机记录")).toBeInTheDocument();
    expect(within(items[1]).getByText("配置文件")).toBeInTheDocument();
    expect(within(items[2]).getByText("凭据状态")).toBeInTheDocument();
    expect(within(items[2]).getByText("仅见关联记录")).toBeInTheDocument();
    expect(items[2]).toHaveTextContent("尚无法确认凭据是否可用");
    expect(within(items[3]).getByText("软件生效")).toBeInTheDocument();

    const times = list.querySelectorAll("time");
    expect(times).toHaveLength(4);
    expect(times[0]).toHaveAttribute(
      "datetime",
      new Date(BASE_TIME_MS).toISOString(),
    );
    expect(times[3]).toHaveAttribute(
      "datetime",
      new Date(BASE_TIME_MS + 3_000).toISOString(),
    );
    for (const timeEl of times) {
      expect(timeEl.textContent?.trim().length).toBeGreaterThan(8);
      expect(timeEl.textContent ?? "").not.toMatch(
        /Invalid Date|1970|时间无效/,
      );
    }

    const renderedText = document.body.textContent ?? "";
    for (const rawCode of [
      ...STATE_DIAGNOSTICS_STATUSES,
      ...STATE_DIAGNOSTICS_EVIDENCE,
    ]) {
      expect(renderedText).not.toContain(rawCode);
    }

    // Healthy snapshot with no_adoption_proof does not claim adopted or show repair entry
    expect(renderedText).not.toContain("已采用");
    expect(
      screen.queryByRole("button", { name: "预览修复方案" }),
    ).not.toBeInTheDocument();
  });

  it("represents pending_reload strictly as waiting for restart and never masquerades as adopted", async () => {
    const snapshot = makeSnapshot("codex", {
      adoption: makeLayer({
        status: "normal",
        evidence: "pending_reload",
        checkedAtMs: BASE_TIME_MS + 5_000,
      }),
    });
    const { port } = createMockPort(snapshot);

    render(
      <StateDiagnosticsPanel
        agentId="codex"
        port={port}
        active={true}
        allowRepairPreview
      />,
    );

    const list = await screen.findByRole("list", { name: "四层状态诊断" });
    const adoptionCard = within(list).getAllByRole("listitem")[3];

    expect(within(adoptionCard).getByText("待重启")).toBeInTheDocument();
    expect(within(adoptionCard).queryByText("正常")).not.toBeInTheDocument();
    expect(adoptionCard.textContent ?? "").toContain("待重启");
    expect(adoptionCard.textContent ?? "").not.toMatch(/已采用|已生效/);
    expect(
      screen.queryByRole("button", { name: "预览修复方案" }),
    ).not.toBeInTheDocument();
  });

  it("does not read when inactive or hidden in PersistentSurface, and drops old/in-flight results on hide", async () => {
    const slowRead = createDeferred<StateDiagnosticsSnapshot>();
    const read = vi.fn<StateDiagnosticsPort["read"]>(() => slowRead.promise);
    const port: StateDiagnosticsPort = { read };

    const { rerender } = render(
      <PersistentSurface active={false}>
        <StateDiagnosticsPanel agentId="codex" port={port} active={true} />
      </PersistentSurface>,
    );
    expect(read).not.toHaveBeenCalled();

    rerender(
      <PersistentSurface active={true}>
        <StateDiagnosticsPanel agentId="codex" port={port} active={false} />
      </PersistentSurface>,
    );
    expect(read).not.toHaveBeenCalled();

    rerender(
      <PersistentSurface active={true}>
        <StateDiagnosticsPanel agentId="codex" port={port} active={true} />
      </PersistentSurface>,
    );
    expect(read).toHaveBeenCalledTimes(1);

    // Hide before read resolves
    rerender(
      <PersistentSurface active={true}>
        <StateDiagnosticsPanel agentId="codex" port={port} active={false} />
      </PersistentSurface>,
    );

    // Late resolution from hidden read must be ignored
    await act(async () => {
      slowRead.resolve(
        makeSnapshot("codex", {
          configuration: makeLayer({
            status: "drift",
            evidence: "fields_changed",
          }),
        }),
      );
      await slowRead.promise;
    });
    expect(screen.queryByText("已偏离")).not.toBeInTheDocument();
    expect(
      screen.queryByRole("list", { name: "四层状态诊断" }),
    ).not.toBeInTheDocument();

    // Reactivating must perform a fresh read rather than reusing old hidden state
    const freshRead = createDeferred<StateDiagnosticsSnapshot>();
    read.mockImplementationOnce(() => freshRead.promise);

    rerender(
      <PersistentSurface active={true}>
        <StateDiagnosticsPanel agentId="codex" port={port} active={true} />
      </PersistentSurface>,
    );
    expect(read).toHaveBeenCalledTimes(2);
    expect(screen.queryByText("已偏离")).not.toBeInTheDocument();

    await act(async () => {
      freshRead.resolve(makeSnapshot("codex"));
      await freshRead.promise;
    });
    expect(
      await screen.findByRole("list", { name: "四层状态诊断" }),
    ).toBeInTheDocument();
    expect(screen.queryByText("已偏离")).not.toBeInTheDocument();
  });

  it("clears previous target immediately on agentId change and ignores late responses from the old target", async () => {
    const codexDeferred = createDeferred<StateDiagnosticsSnapshot>();
    const claudeDeferred = createDeferred<StateDiagnosticsSnapshot>();

    const read = vi.fn<StateDiagnosticsPort["read"]>((agentId) => {
      if (agentId === "codex") return codexDeferred.promise;
      return claudeDeferred.promise;
    });
    const port: StateDiagnosticsPort = { read };

    const { rerender } = render(
      <StateDiagnosticsPanel agentId="codex" port={port} active={true} />,
    );
    expect(read).toHaveBeenCalledWith("codex");

    // Switch target while codex request is still in-flight
    rerender(
      <StateDiagnosticsPanel agentId="claude-code" port={port} active={true} />,
    );
    expect(read).toHaveBeenCalledWith("claude-code");

    // Resolve Claude Code first
    await act(async () => {
      claudeDeferred.resolve(
        makeSnapshot("claude-code", {
          configuration: makeLayer({
            status: "normal",
            evidence: "fields_match",
          }),
        }),
      );
      await claudeDeferred.promise;
    });
    expect(
      await screen.findByRole("heading", { name: /Claude Code/ }),
    ).toBeInTheDocument();

    // Late Codex response with drift arrives -> MUST NOT bleed into Claude Code
    await act(async () => {
      codexDeferred.resolve(
        makeSnapshot("codex", {
          configuration: makeLayer({
            status: "drift",
            evidence: "fields_changed",
          }),
        }),
      );
      await codexDeferred.promise;
    });
    expect(screen.queryByText("已偏离")).not.toBeInTheDocument();
    expect(
      screen.getByRole("heading", { name: /Claude Code/ }),
    ).toBeInTheDocument();

    // Switching back to Codex clears Claude Code immediately while loading
    const codexSecond = createDeferred<StateDiagnosticsSnapshot>();
    read.mockImplementationOnce(() => codexSecond.promise);
    rerender(
      <StateDiagnosticsPanel agentId="codex" port={port} active={true} />,
    );
    expect(screen.queryByText(/Claude Code/)).not.toBeInTheDocument();
    expect(
      screen.queryByRole("list", { name: "四层状态诊断" }),
    ).not.toBeInTheDocument();

    await act(async () => {
      codexSecond.resolve(makeSnapshot("codex"));
      await codexSecond.promise;
    });
    expect(
      await screen.findByRole("heading", { name: /Codex/ }),
    ).toBeInTheDocument();
  });

  it("supports manual re-check only, prevents overlapping clicks, and never auto-polls or auto-retries", async () => {
    const user = userEvent.setup();
    const initial = makeSnapshot("codex", {
      configuration: makeLayer({
        status: "drift",
        evidence: "fields_changed",
      }),
    });
    const refreshed = makeSnapshot("codex", {
      configuration: makeLayer({
        status: "normal",
        evidence: "fields_match",
        checkedAtMs: BASE_TIME_MS + 60_000,
      }),
    });

    const { port, read } = createMockPort(initial);
    render(<StateDiagnosticsPanel agentId="codex" port={port} active={true} />);

    expect(await screen.findByText("已偏离")).toBeInTheDocument();
    expect(read).toHaveBeenCalledTimes(1);

    // Manual re-check with slow response prevents duplicate overlapping calls
    const manualDeferred = createDeferred<StateDiagnosticsSnapshot>();
    read.mockImplementationOnce(() => manualDeferred.promise);

    const recheckBtn = screen.getByRole("button", { name: "重新检查" });
    await user.click(recheckBtn);
    expect(read).toHaveBeenCalledTimes(2);
    expect(recheckBtn).toBeDisabled();

    await act(async () => {
      manualDeferred.resolve(refreshed);
      await manualDeferred.promise;
    });
    expect(
      await screen.findByRole("list", { name: "四层状态诊断" }),
    ).toBeInTheDocument();
    expect(screen.queryByText("已偏离")).not.toBeInTheDocument();
    expect(read).toHaveBeenCalledTimes(2);
  });

  it("does not auto-poll on timers and recovers only via manual re-check after failure without showing raw errors", async () => {
    vi.useFakeTimers();

    const read = vi
      .fn<StateDiagnosticsPort["read"]>()
      .mockRejectedValueOnce(
        new Error("EACCES /Users/alice/.codex/config.toml token=secret-123"),
      )
      .mockResolvedValueOnce(makeSnapshot("codex"));
    const port: StateDiagnosticsPort = { read };

    render(<StateDiagnosticsPanel agentId="codex" port={port} active={true} />);

    await act(async () => {
      await Promise.resolve();
    });

    const alert = screen.getByRole("alert");
    expect(alert.textContent ?? "").not.toContain("EACCES");
    expect(alert.textContent ?? "").not.toContain("/Users/alice");
    expect(alert.textContent ?? "").not.toContain("secret-123");
    expect(read).toHaveBeenCalledTimes(1);

    // Advancing timers must never auto-retry
    await act(async () => {
      await vi.advanceTimersByTimeAsync(120_000);
    });
    expect(read).toHaveBeenCalledTimes(1);

    // Manual click retries and loads valid diagnostics
    const recheckBtn = screen.getByRole("button", { name: "重新检查" });
    await act(async () => {
      recheckBtn.click();
      await Promise.resolve();
    });

    expect(read).toHaveBeenCalledTimes(2);
    expect(
      screen.getByRole("list", { name: "四层状态诊断" }),
    ).toBeInTheDocument();

    // Advancing timers after success must never auto-poll
    await act(async () => {
      await vi.advanceTimersByTimeAsync(120_000);
    });
    expect(read).toHaveBeenCalledTimes(2);
  });

  it("rechecks on keyboard activation only when repair previews are enabled, without claiming fixed", async () => {
    const user = userEvent.setup();
    const riskySnapshot = makeSnapshot("codex", {
      credentials: makeLayer({
        status: "expired",
        evidence: "credential_expired",
      }),
    });
    const { port } = createMockPort(riskySnapshot);

    // A read-only status consumer can omit previews.
    const { rerender } = render(
      <StateDiagnosticsPanel agentId="codex" port={port} active={true} />,
    );
    expect(await screen.findByText("已过期")).toBeInTheDocument();
    expect(
      screen.queryByRole("button", { name: "预览修复方案" }),
    ).not.toBeInTheDocument();

    // Enabling repair starts a separate observation for that workspace.
    rerender(
      <StateDiagnosticsPanel
        agentId="codex"
        port={port}
        active={true}
        allowRepairPreview
      />,
    );

    const repairBtn = await screen.findByRole("button", {
      name: "预览修复方案",
    });
    expect(repairBtn).toBeEnabled();

    // Keyboard activation via Tab + Enter
    vi.stubGlobal("PointerEvent", MouseEvent);
    const recheckBtn = screen.getByRole("button", { name: "重新检查" });
    recheckBtn.focus();
    await user.tab();
    expect(repairBtn).toHaveFocus();
    await user.keyboard("{Enter}");

    expect(
      await screen.findByRole("region", { name: "修复变更单 · Codex" }),
    ).toHaveTextContent("重新登录");
    expect(port.read).toHaveBeenCalledTimes(3);
    expect(repairBtn).toHaveFocus();
    await user.tab();
    expect(
      screen.getByRole("region", { name: "修复变更单 · Codex" }),
    ).toHaveFocus();

    // Rerendering or window focus never triggers auto re-read
    rerender(
      <StateDiagnosticsPanel
        agentId="codex"
        port={port}
        active={true}
        allowRepairPreview
      />,
    );
    window.dispatchEvent(new Event("focus"));
    document.dispatchEvent(new Event("visibilitychange"));
    expect(port.read).toHaveBeenCalledTimes(3);

    // Must never claim already repaired or clear the risk status
    const bodyText = document.body.textContent ?? "";
    expect(bodyText).not.toMatch(/已修好|已修复|修复成功/);
    expect(screen.getByText("已过期")).toBeInTheDocument();
  });

  it("blocks invalid agentId, mismatched payload, bad timestamps, and unknown statuses even from an unvalidated mock port", async () => {
    const read = vi.fn<StateDiagnosticsPort["read"]>();
    const port: StateDiagnosticsPort = { read };

    // Invalid agentId prop
    const { rerender } = render(
      <StateDiagnosticsPanel
        agentId={"bogus-target" as AgentCatalogId}
        port={port}
        active={true}
      />,
    );
    expect(read).not.toHaveBeenCalled();
    const invalidAlert = screen.getByRole("alert");
    expect(invalidAlert.textContent ?? "").not.toContain("bogus-target");

    // Mismatched agentId in payload
    read.mockResolvedValueOnce(makeSnapshot("claude-code"));
    rerender(
      <StateDiagnosticsPanel agentId="codex" port={port} active={true} />,
    );
    expect(await screen.findByRole("alert")).toBeInTheDocument();
    expect(
      screen.queryByRole("list", { name: "四层状态诊断" }),
    ).not.toBeInTheDocument();

    // Invalid timestamp (seconds instead of milliseconds)
    read.mockResolvedValueOnce(
      makeSnapshot("workbuddy", {
        database: {
          status: "normal",
          evidence: "source_present",
          checkedAtMs: 1_700_000_000,
        },
      }),
    );
    rerender(
      <StateDiagnosticsPanel agentId="workbuddy" port={port} active={true} />,
    );
    expect(await screen.findByRole("alert")).toBeInTheDocument();
    expect(
      screen.queryByRole("list", { name: "四层状态诊断" }),
    ).not.toBeInTheDocument();

    // Unknown status from raw mock
    read.mockResolvedValueOnce({
      ...makeSnapshot("opencode"),
      configuration: {
        status: "mystery_state",
        evidence: "fields_match",
        checkedAtMs: BASE_TIME_MS,
      },
    } as unknown as StateDiagnosticsSnapshot);
    rerender(
      <StateDiagnosticsPanel agentId="opencode" port={port} active={true} />,
    );
    const statusAlert = await screen.findByRole("alert");
    expect(statusAlert.textContent ?? "").not.toContain("mystery_state");
    expect(
      screen.queryByRole("list", { name: "四层状态诊断" }),
    ).not.toBeInTheDocument();
  });

  it("maps every closed status and every closed evidence to natural Chinese without exposing raw codes", async () => {
    const read = vi.fn<StateDiagnosticsPort["read"]>();
    const port: StateDiagnosticsPort = { read };

    for (const evidence of STATE_DIAGNOSTICS_EVIDENCE) {
      read.mockResolvedValueOnce(
        makeSnapshot("codex", {
          configuration: makeLayer({
            status: "unknown",
            evidence,
          }),
        }),
      );
      const { unmount } = render(
        <StateDiagnosticsPanel agentId="codex" port={port} active={true} />,
      );
      const list = await screen.findByRole("list", { name: "四层状态诊断" });
      const configCard = within(list).getAllByRole("listitem")[1];
      const text = configCard.textContent ?? "";
      expect(text.trim().length).toBeGreaterThan(8);
      expect(text).not.toContain(evidence);
      unmount();
    }

    for (const status of STATE_DIAGNOSTICS_STATUSES) {
      read.mockResolvedValueOnce(
        makeSnapshot("codex", {
          database: makeLayer({
            status,
            evidence: "source_present",
          }),
        }),
      );
      const { unmount } = render(
        <StateDiagnosticsPanel agentId="codex" port={port} active={true} />,
      );
      const list = await screen.findByRole("list", { name: "四层状态诊断" });
      const dbCard = within(list).getAllByRole("listitem")[0];
      const text = dbCard.textContent ?? "";
      expect(text.trim().length).toBeGreaterThan(8);
      expect(text).not.toContain(status);
      unmount();
    }
  });

  it("times out hung checks cleanly without auto-retrying and ignores late results", async () => {
    vi.useFakeTimers();
    const hung = createDeferred<StateDiagnosticsSnapshot>();
    const read = vi.fn<StateDiagnosticsPort["read"]>(() => hung.promise);
    const port: StateDiagnosticsPort = { read };

    render(<StateDiagnosticsPanel agentId="codex" port={port} active={true} />);
    expect(read).toHaveBeenCalledTimes(1);

    await act(async () => {
      await vi.advanceTimersByTimeAsync(35_000);
    });

    expect(screen.getByRole("alert")).toHaveTextContent("重新检查");
    expect(read).toHaveBeenCalledTimes(1);

    // Late resolution after timeout must be ignored
    await act(async () => {
      hung.resolve(makeSnapshot("codex"));
      await hung.promise;
    });
    expect(
      screen.queryByRole("list", { name: "四层状态诊断" }),
    ).not.toBeInTheDocument();
    expect(screen.getByRole("alert")).toBeInTheDocument();
  });

  it("renders a scrollable region root suitable for narrow viewports", async () => {
    const { port } = createMockPort(makeSnapshot("codex"));
    const { container } = render(
      <StateDiagnosticsPanel agentId="codex" port={port} active={true} />,
    );

    await waitFor(() => {
      expect(
        screen.getByRole("list", { name: "四层状态诊断" }),
      ).toBeInTheDocument();
    });

    const root = container.querySelector(".fy-state-diagnostics");
    expect(root).not.toBeNull();
    expect(root?.tagName).toBe("SECTION");
  });
});
