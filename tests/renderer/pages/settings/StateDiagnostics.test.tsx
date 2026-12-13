import { act, render, screen, waitFor, within } from "@testing-library/react";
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
        onPlanRepair={vi.fn()}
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

  it("shows 预览修复方案 only when risky and onPlanRepair is provided, invokes it without claiming fixed", async () => {
    const user = userEvent.setup();
    const riskySnapshot = makeSnapshot("codex", {
      credentials: makeLayer({
        status: "expired",
        evidence: "credential_expired",
      }),
    });
    const { port } = createMockPort(riskySnapshot);

    // Without onPlanRepair: no repair button even when risky
    const { rerender } = render(
      <StateDiagnosticsPanel agentId="codex" port={port} active={true} />,
    );
    expect(await screen.findByText("已过期")).toBeInTheDocument();
    expect(
      screen.queryByRole("button", { name: "预览修复方案" }),
    ).not.toBeInTheDocument();

    // With onPlanRepair: shows repair preview button
    const onPlanRepair = vi.fn();
    rerender(
      <StateDiagnosticsPanel
        agentId="codex"
        port={port}
        active={true}
        onPlanRepair={onPlanRepair}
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

    expect(onPlanRepair).toHaveBeenCalledTimes(1);
    expect(onPlanRepair).toHaveBeenCalledWith("codex");
    expect(port.read).toHaveBeenCalledTimes(1);

    // Rerendering with a new callback or window focus never triggers auto re-read
    const nextPlanRepair = vi.fn();
    rerender(
      <StateDiagnosticsPanel
        agentId="codex"
        port={port}
        active={true}
        onPlanRepair={nextPlanRepair}
      />,
    );
    window.dispatchEvent(new Event("focus"));
    document.dispatchEvent(new Event("visibilitychange"));
    expect(port.read).toHaveBeenCalledTimes(1);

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
