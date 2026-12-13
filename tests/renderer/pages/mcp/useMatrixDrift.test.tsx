import { useQueryClient } from "@tanstack/react-query";
import { act, renderHook, waitFor } from "@testing-library/react";
import { StrictMode, type ReactNode } from "react";
import { afterEach, describe, expect, it, vi } from "vitest";

import { useMatrixDrift } from "@/pages/mcp/useMatrixDrift";
import { usePublishProject } from "@/shared/features/active-project";
import type { ProjectHomeView } from "@/shared/features/project-home";
import { FeatureProvider } from "@/shared/features/provider";
import { createMcpAssignments, type McpServer } from "@/shared/features/types";
import { createBrowserFeaturePorts } from "@/shared/platform/browser/features";
import { PersistentSurface } from "@/shared/ui/PersistentSurface";

type DriftStatus = "current" | "changed" | "unknown";
type DriftMap = ReadonlyMap<string, DriftStatus>;
type DriftReader = (scope: string) => Promise<DriftMap>;

const SCOPE_A = "11111111-1111-4111-8111-111111111111";
const SCOPE_B = "22222222-2222-4222-8222-222222222222";

interface Deferred<T> {
  promise: Promise<T>;
  resolve: (value: T) => void;
  reject: (reason?: unknown) => void;
}

function createDeferred<T>(): Deferred<T> {
  let resolve!: (value: T) => void;
  let reject!: (reason?: unknown) => void;
  const promise = new Promise<T>((res, rej) => {
    resolve = res;
    reject = rej;
  });
  return { promise, resolve, reject };
}

function makeServer(id: string, command = "npx"): McpServer {
  return {
    id,
    name: id,
    apps: createMcpAssignments(["codex"]),
    server: { type: "stdio", command, args: ["-y", `@demo/${id}`] },
  };
}

function makeProjectView(
  scope: string | null,
  id = "project-a",
  name = "项目 A",
): ProjectHomeView {
  return scope
    ? {
        scope,
        current: { id, name, revision: "1", seats: [], items: [] },
        projects: [{ id, name }],
      }
    : {
        scope: null,
        current: null,
        projects: [],
      };
}

function toRecord(map: DriftMap): Record<string, DriftStatus> {
  return Object.fromEntries(map.entries());
}

function driftMap(
  entries: ReadonlyArray<readonly [string, DriftStatus]>,
): DriftMap {
  return new Map<string, DriftStatus>(entries);
}

interface HarnessProps {
  active: boolean;
  surfaceActive?: boolean;
  revision: readonly McpServer[];
  read: DriftReader;
}

function renderMatrixDriftHarness(
  ports: ReturnType<typeof createBrowserFeaturePorts>,
  initialProps: HarnessProps,
) {
  let currentSurfaceActive = initialProps.surfaceActive ?? true;
  const observedRenders: Array<Record<string, DriftStatus>> = [];

  function Wrapper({ children }: { children: ReactNode }) {
    return (
      <FeatureProvider ports={ports}>
        <PersistentSurface active={currentSurfaceActive}>
          {children}
        </PersistentSurface>
      </FeatureProvider>
    );
  }

  const hook = renderHook(
    (props: HarnessProps) => {
      const drift = useMatrixDrift(props.active, props.revision, props.read);
      const publishProject = usePublishProject();
      const queryClient = useQueryClient();
      observedRenders.push(toRecord(drift));
      return { drift, publishProject, queryClient };
    },
    {
      initialProps,
      wrapper: Wrapper,
    },
  );

  const rerender = (next: HarnessProps) => {
    currentSurfaceActive = next.surfaceActive ?? true;
    hook.rerender(next);
  };

  return {
    ...hook,
    rerender,
    observedRenders,
  };
}

afterEach(() => {
  delete (globalThis as { isTauri?: unknown }).isTauri;
});

describe("useMatrixDrift", () => {
  it("跨项目切换时立即清空旧项目记录，迟到的旧项目响应不得覆盖新项目，切回原项目也不得复活旧缓存", async () => {
    const ports = createBrowserFeaturePorts();
    ports.projectHome.read = vi.fn(async () =>
      makeProjectView(SCOPE_A, "project-a", "项目 A"),
    );

    const readA1 = createDeferred<DriftMap>();
    const readB1 = createDeferred<DriftMap>();
    const readA2 = createDeferred<DriftMap>();
    const read = vi
      .fn<DriftReader>()
      .mockImplementationOnce(() => readA1.promise)
      .mockImplementationOnce(() => readB1.promise)
      .mockImplementationOnce(() => readA2.promise);

    const revision = [makeServer("alpha")];
    const harness = renderMatrixDriftHarness(ports, {
      active: true,
      revision,
      read,
    });

    await waitFor(() => expect(read).toHaveBeenCalledTimes(1));
    expect(read).toHaveBeenNthCalledWith(1, SCOPE_A);
    expect(harness.result.current.drift.size).toBe(0);

    await act(async () => {
      readA1.resolve(
        driftMap([
          ["alpha", "changed"],
          ["beta", "unknown"],
        ]),
      );
      await readA1.promise;
    });
    expect(toRecord(harness.result.current.drift)).toEqual({
      alpha: "changed",
      beta: "unknown",
    });

    // 切到项目 B：切换瞬间立即清空，绝不向项目 B 泄漏项目 A 的漂移记录
    harness.observedRenders.length = 0;
    act(() => {
      harness.result.current.publishProject(
        makeProjectView(SCOPE_B, "project-b", "项目 B"),
      );
    });
    await waitFor(() => expect(read).toHaveBeenCalledTimes(2));
    expect(harness.observedRenders.length).toBeGreaterThan(0);
    expect(harness.observedRenders).not.toContainEqual({
      alpha: "changed",
      beta: "unknown",
    });
    expect(harness.result.current.drift.size).toBe(0);
    expect(read).toHaveBeenNthCalledWith(2, SCOPE_B);

    // 项目 B 请求尚未返回时切回项目 A：既不得复活项目 A 旧记录，也必须重新读取一次
    harness.observedRenders.length = 0;
    act(() => {
      harness.result.current.publishProject(
        makeProjectView(SCOPE_A, "project-a", "项目 A"),
      );
    });
    await waitFor(() => expect(read).toHaveBeenCalledTimes(3));
    expect(harness.observedRenders.length).toBeGreaterThan(0);
    expect(harness.observedRenders).not.toContainEqual({
      alpha: "changed",
      beta: "unknown",
    });
    expect(harness.result.current.drift.size).toBe(0);
    expect(read).toHaveBeenNthCalledWith(3, SCOPE_A);

    // 迟到的项目 B 响应必须被丢弃
    await act(async () => {
      readB1.resolve(driftMap([["gamma", "changed"]]));
      await readB1.promise;
    });
    expect(harness.result.current.drift.size).toBe(0);

    // 当前项目 A 的新响应正常生效
    await act(async () => {
      readA2.resolve(driftMap([["alpha", "current"]]));
      await readA2.promise;
    });
    expect(toRecord(harness.result.current.drift)).toEqual({
      alpha: "current",
    });
  });

  it("并发竞态下先切走后旧项目的迟到响应不得覆盖已就绪的新项目结果", async () => {
    const ports = createBrowserFeaturePorts();
    ports.projectHome.read = vi.fn(async () =>
      makeProjectView(SCOPE_A, "project-a", "项目 A"),
    );

    const slowA = createDeferred<DriftMap>();
    const fastB = createDeferred<DriftMap>();
    const read = vi
      .fn<DriftReader>()
      .mockImplementationOnce(() => slowA.promise)
      .mockImplementationOnce(() => fastB.promise);

    const revision = [makeServer("alpha")];
    const harness = renderMatrixDriftHarness(ports, {
      active: true,
      revision,
      read,
    });

    await waitFor(() => expect(read).toHaveBeenCalledTimes(1));

    await act(async () => {
      harness.result.current.publishProject(
        makeProjectView(SCOPE_B, "project-b", "项目 B"),
      );
    });
    await waitFor(() => expect(read).toHaveBeenCalledTimes(2));

    await act(async () => {
      fastB.resolve(driftMap([["beta", "changed"]]));
      await fastB.promise;
    });
    expect(toRecord(harness.result.current.drift)).toEqual({
      beta: "changed",
    });

    // 项目 A 迟到响应在项目 B 完成后才抵达，必须丢弃
    await act(async () => {
      slowA.resolve(driftMap([["alpha", "unknown"]]));
      await slowA.promise;
    });
    expect(toRecord(harness.result.current.drift)).toEqual({
      beta: "changed",
    });
  });

  it("遵守可见性约束：不可见或切页隐藏时不读项目也不读漂移，切页立即清空并丢弃在途响应，切回后重新读取", async () => {
    const ports = createBrowserFeaturePorts();
    const readProject = vi.fn(async () =>
      makeProjectView(SCOPE_A, "project-a", "项目 A"),
    );
    ports.projectHome.read = readProject;

    const firstRead = createDeferred<DriftMap>();
    const secondRead = createDeferred<DriftMap>();
    const thirdRead = createDeferred<DriftMap>();
    const read = vi
      .fn<DriftReader>()
      .mockImplementationOnce(() => firstRead.promise)
      .mockImplementationOnce(() => secondRead.promise)
      .mockImplementationOnce(() => thirdRead.promise);

    const revision = [makeServer("alpha")];
    const harness = renderMatrixDriftHarness(ports, {
      active: false,
      surfaceActive: true,
      revision,
      read,
    });

    expect(readProject).not.toHaveBeenCalled();
    expect(read).not.toHaveBeenCalled();
    expect(harness.result.current.drift.size).toBe(0);

    // 矩阵激活但页面位于隐藏的 PersistentSurface 中：仍不得发起任何读取
    harness.rerender({
      active: true,
      surfaceActive: false,
      revision,
      read,
    });
    expect(readProject).not.toHaveBeenCalled();
    expect(read).not.toHaveBeenCalled();
    expect(harness.result.current.drift.size).toBe(0);

    // 页面与矩阵同时可见：仅读一次本地批量视图
    harness.rerender({
      active: true,
      surfaceActive: true,
      revision,
      read,
    });
    await waitFor(() => expect(read).toHaveBeenCalledTimes(1));
    expect(readProject).toHaveBeenCalledTimes(1);
    expect(read).toHaveBeenNthCalledWith(1, SCOPE_A);

    await act(async () => {
      firstRead.resolve(driftMap([["alpha", "changed"]]));
      await firstRead.promise;
    });
    expect(toRecord(harness.result.current.drift)).toEqual({
      alpha: "changed",
    });

    // 同 scope、同 revision 下以新内联 read 引用重渲染，不得重复读取或自动轮询
    harness.rerender({
      active: true,
      surfaceActive: true,
      revision,
      read: (scope) => read(scope),
    });
    expect(read).toHaveBeenCalledTimes(1);
    expect(toRecord(harness.result.current.drift)).toEqual({
      alpha: "changed",
    });

    // 切页（PersistentSurface 隐藏）：立刻清空旧记录
    harness.rerender({
      active: true,
      surfaceActive: false,
      revision,
      read,
    });
    expect(harness.result.current.drift.size).toBe(0);

    // 切回页面：不复用旧记录，重新读一次；中途切出矩阵（active=false）后迟到响应必须丢弃
    harness.rerender({
      active: true,
      surfaceActive: true,
      revision,
      read,
    });
    expect(harness.result.current.drift.size).toBe(0);
    await waitFor(() => expect(read).toHaveBeenCalledTimes(2));

    harness.rerender({
      active: false,
      surfaceActive: true,
      revision,
      read,
    });
    expect(harness.result.current.drift.size).toBe(0);

    await act(async () => {
      secondRead.resolve(driftMap([["alpha", "unknown"]]));
      await secondRead.promise;
    });
    expect(harness.result.current.drift.size).toBe(0);

    // 再次切回矩阵：重新读一次并生效
    harness.rerender({
      active: true,
      surfaceActive: true,
      revision,
      read,
    });
    await waitFor(() => expect(read).toHaveBeenCalledTimes(3));
    await act(async () => {
      thirdRead.resolve(driftMap([["alpha", "current"]]));
      await thirdRead.promise;
    });
    expect(toRecord(harness.result.current.drift)).toEqual({
      alpha: "current",
    });
  });

  it("revision 引用更新时立即丢弃旧响应并重新读取当前 scope", async () => {
    const ports = createBrowserFeaturePorts();
    ports.projectHome.read = vi.fn(async () =>
      makeProjectView(SCOPE_A, "project-a", "项目 A"),
    );

    const rev1Read = createDeferred<DriftMap>();
    const rev2Read = createDeferred<DriftMap>();
    const rev3Read = createDeferred<DriftMap>();
    const read = vi
      .fn<DriftReader>()
      .mockImplementationOnce(() => rev1Read.promise)
      .mockImplementationOnce(() => rev2Read.promise)
      .mockImplementationOnce(() => rev3Read.promise);

    const revision1 = [makeServer("alpha", "npx")];
    const harness = renderMatrixDriftHarness(ports, {
      active: true,
      revision: revision1,
      read,
    });

    await waitFor(() => expect(read).toHaveBeenCalledTimes(1));
    await act(async () => {
      rev1Read.resolve(driftMap([["alpha", "changed"]]));
      await rev1Read.promise;
    });
    expect(toRecord(harness.result.current.drift)).toEqual({
      alpha: "changed",
    });

    // revision 引用变化（如 useMemo 返回新数组）：立即清空旧记录并发起新读
    const revision2 = [makeServer("alpha", "node")];
    harness.observedRenders.length = 0;
    harness.rerender({
      active: true,
      revision: revision2,
      read,
    });
    expect(harness.observedRenders).not.toContainEqual({ alpha: "changed" });
    expect(harness.result.current.drift.size).toBe(0);
    await waitFor(() => expect(read).toHaveBeenCalledTimes(2));

    // revision2 尚未完成时又更新为 revision3：revision2 迟到响应必须被丢弃
    const revision3 = [makeServer("alpha", "uvx")];
    harness.rerender({
      active: true,
      revision: revision3,
      read,
    });
    await waitFor(() => expect(read).toHaveBeenCalledTimes(3));

    await act(async () => {
      rev2Read.resolve(driftMap([["alpha", "unknown"]]));
      await rev2Read.promise;
    });
    expect(harness.result.current.drift.size).toBe(0);

    await act(async () => {
      rev3Read.resolve(driftMap([["alpha", "current"]]));
      await rev3Read.promise;
    });
    expect(toRecord(harness.result.current.drift)).toEqual({
      alpha: "current",
    });
  });

  it("切到无项目或项目查询报错时立即清空且不触发读取，恢复后重新读取", async () => {
    Object.defineProperty(globalThis, "isTauri", {
      value: true,
      configurable: true,
    });
    const ports = createBrowserFeaturePorts();
    let projectReadShouldFail = false;
    ports.projectHome.read = vi.fn(async () => {
      if (projectReadShouldFail) {
        throw new Error("project read unavailable");
      }
      return makeProjectView(SCOPE_A, "project-a", "项目 A");
    });

    const read = vi
      .fn<DriftReader>()
      .mockResolvedValueOnce(driftMap([["alpha", "changed"]]))
      .mockResolvedValueOnce(driftMap([["alpha", "unknown"]]))
      .mockResolvedValueOnce(driftMap([["alpha", "current"]]));

    const revision = [makeServer("alpha")];
    const harness = renderMatrixDriftHarness(ports, {
      active: true,
      revision,
      read,
    });

    await waitFor(() =>
      expect(toRecord(harness.result.current.drift)).toEqual({
        alpha: "changed",
      }),
    );
    expect(read).toHaveBeenCalledTimes(1);

    // 切到无项目（current: null, scope: null）：立刻清空，不得再次调 read
    harness.observedRenders.length = 0;
    act(() => {
      harness.result.current.publishProject(makeProjectView(null));
    });
    await waitFor(() =>
      expect(harness.observedRenders.length).toBeGreaterThan(0),
    );
    expect(harness.observedRenders).not.toContainEqual({ alpha: "changed" });
    expect(harness.result.current.drift.size).toBe(0);
    expect(read).toHaveBeenCalledTimes(1);

    // 再次选中项目 A：恢复并重新读取
    act(() => {
      harness.result.current.publishProject(
        makeProjectView(SCOPE_A, "project-a", "项目 A"),
      );
    });
    await waitFor(() =>
      expect(toRecord(harness.result.current.drift)).toEqual({
        alpha: "unknown",
      }),
    );
    expect(read).toHaveBeenCalledTimes(2);

    // 项目查询刷新失败（isError: true，即使缓存里仍有旧 data）：必须清空旧漂移记录
    projectReadShouldFail = true;
    harness.observedRenders.length = 0;
    await act(async () => {
      await harness.result.current.queryClient.refetchQueries({
        queryKey: ["fyagent", "active-workbench-project"],
      });
    });
    expect(
      harness.result.current.queryClient.getQueryState([
        "fyagent",
        "active-workbench-project",
      ])?.status,
    ).toBe("error");
    await waitFor(() =>
      expect(harness.observedRenders.length).toBeGreaterThan(0),
    );
    expect(harness.observedRenders).not.toContainEqual({ alpha: "unknown" });
    expect(harness.result.current.drift.size).toBe(0);
    expect(read).toHaveBeenCalledTimes(2);

    // 项目查询恢复成功：重新读取当前 scope
    projectReadShouldFail = false;
    await act(async () => {
      await harness.result.current.queryClient.refetchQueries({
        queryKey: ["fyagent", "active-workbench-project"],
      });
    });
    await waitFor(() =>
      expect(toRecord(harness.result.current.drift)).toEqual({
        alpha: "current",
      }),
    );
    expect(read).toHaveBeenCalledTimes(3);
  });

  it("read 异步失败或同步抛错时不泄漏旧记录，且后续变更可正常恢复", async () => {
    const ports = createBrowserFeaturePorts();
    ports.projectHome.read = vi.fn(async () =>
      makeProjectView(SCOPE_A, "project-a", "项目 A"),
    );

    const firstSuccess = createDeferred<DriftMap>();
    const secondFailure = createDeferred<DriftMap>();
    const fourthRecovery = createDeferred<DriftMap>();
    const read = vi
      .fn<DriftReader>()
      .mockImplementationOnce(() => firstSuccess.promise)
      .mockImplementationOnce(() => secondFailure.promise)
      .mockImplementationOnce(() => {
        throw new Error("sync read failure");
      })
      .mockImplementationOnce(() => fourthRecovery.promise);

    const rev1 = [makeServer("alpha", "v1")];
    const harness = renderMatrixDriftHarness(ports, {
      active: true,
      revision: rev1,
      read,
    });

    await waitFor(() => expect(read).toHaveBeenCalledTimes(1));
    await act(async () => {
      firstSuccess.resolve(driftMap([["alpha", "changed"]]));
      await firstSuccess.promise;
    });
    expect(toRecord(harness.result.current.drift)).toEqual({
      alpha: "changed",
    });

    // revision 更新后读取 reject：不得保留或回退为 rev1 的旧结果
    const rev2 = [makeServer("alpha", "v2")];
    harness.rerender({
      active: true,
      revision: rev2,
      read,
    });
    await waitFor(() => expect(read).toHaveBeenCalledTimes(2));
    await act(async () => {
      secondFailure.reject(new Error("local drift view unavailable"));
      await secondFailure.promise.catch(() => {});
    });
    expect(harness.result.current.drift.size).toBe(0);

    // 同步 throw 也被隔离为空 Map
    const rev3 = [makeServer("alpha", "v3")];
    harness.rerender({
      active: true,
      revision: rev3,
      read,
    });
    await waitFor(() => expect(read).toHaveBeenCalledTimes(3));
    expect(harness.result.current.drift.size).toBe(0);

    // 后续 revision 更新后读取成功：正常恢复
    const rev4 = [makeServer("alpha", "v4")];
    harness.rerender({
      active: true,
      revision: rev4,
      read,
    });
    await waitFor(() => expect(read).toHaveBeenCalledTimes(4));
    await act(async () => {
      fourthRecovery.resolve(
        driftMap([
          ["alpha", "current"],
          ["beta", "changed"],
        ]),
      );
      await fourthRecovery.promise;
    });
    expect(toRecord(harness.result.current.drift)).toEqual({
      alpha: "current",
      beta: "changed",
    });
  });

  it("组件卸载时丢弃在途响应且不触发 React act 警告", async () => {
    const ports = createBrowserFeaturePorts();
    ports.projectHome.read = vi.fn(async () =>
      makeProjectView(SCOPE_A, "project-a", "项目 A"),
    );

    const pending = createDeferred<DriftMap>();
    const read = vi.fn<DriftReader>(() => pending.promise);

    const harness = renderMatrixDriftHarness(ports, {
      active: true,
      revision: [makeServer("alpha")],
      read,
    });

    await waitFor(() => expect(read).toHaveBeenCalledTimes(1));
    harness.unmount();

    await act(async () => {
      pending.resolve(driftMap([["alpha", "changed"]]));
      await pending.promise;
    });
  });

  it("初始无项目时不调用 read；读到结果后隔离外部 Map 变更，且在 StrictMode 下丢弃首轮过期响应", async () => {
    const emptyPorts = createBrowserFeaturePorts();
    const readEmptyProject = vi.fn(async () => makeProjectView(null));
    emptyPorts.projectHome.read = readEmptyProject;
    const unusedRead = vi.fn<DriftReader>(async () => new Map());

    const emptyHarness = renderMatrixDriftHarness(emptyPorts, {
      active: true,
      revision: [makeServer("alpha")],
      read: unusedRead,
    });

    await waitFor(() => expect(readEmptyProject).toHaveBeenCalledTimes(1));
    expect(unusedRead).not.toHaveBeenCalled();
    expect(emptyHarness.result.current.drift.size).toBe(0);
    emptyHarness.unmount();

    const strictPorts = createBrowserFeaturePorts();
    strictPorts.projectHome.read = vi.fn(async () =>
      makeProjectView(SCOPE_A, "project-a", "项目 A"),
    );
    const firstMountRead = createDeferred<DriftMap>();
    const secondMountRead = createDeferred<DriftMap>();
    const strictRead = vi
      .fn<DriftReader>()
      .mockImplementationOnce(() => firstMountRead.promise)
      .mockImplementationOnce(() => secondMountRead.promise);

    const revision = [makeServer("alpha")];
    let latestStrictDrift: DriftMap = new Map();
    function StrictProbe() {
      latestStrictDrift = useMatrixDrift(true, revision, strictRead);
      return null;
    }

    let mountProbe = false;
    function StrictWrapper({ children }: { children: ReactNode }) {
      return (
        <FeatureProvider ports={strictPorts}>
          <PersistentSurface active={true}>
            {children}
            {mountProbe ? (
              <StrictMode>
                <StrictProbe />
              </StrictMode>
            ) : null}
          </PersistentSurface>
        </FeatureProvider>
      );
    }

    const strictHost = renderHook(() => usePublishProject(), {
      wrapper: StrictWrapper,
    });
    act(() => {
      strictHost.result.current(
        makeProjectView(SCOPE_A, "project-a", "项目 A"),
      );
    });
    mountProbe = true;
    strictHost.rerender();

    await waitFor(() => expect(strictRead).toHaveBeenCalledTimes(2));

    await act(async () => {
      firstMountRead.resolve(driftMap([["alpha", "unknown"]]));
      await firstMountRead.promise;
    });
    expect(latestStrictDrift.size).toBe(0);

    const returned = new Map<string, DriftStatus>([["alpha", "changed"]]);
    await act(async () => {
      secondMountRead.resolve(returned);
      await secondMountRead.promise;
    });
    returned.set("alpha", "current");
    expect(toRecord(latestStrictDrift)).toEqual({ alpha: "changed" });
  });
});
