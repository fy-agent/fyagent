import { useQueryClient } from "@tanstack/react-query";
import { act, renderHook, waitFor } from "@testing-library/react";
import { StrictMode, useEffect, type ReactNode } from "react";
import { afterEach, describe, expect, it, vi } from "vitest";

import { useMatrixDrift } from "@/pages/mcp/useMatrixDrift";
import { usePublishProject } from "@/shared/features/active-project";
import type { FeaturePorts } from "@/shared/features/ports";
import type { ProjectHomeView } from "@/shared/features/project-home";
import { FeatureProvider } from "@/shared/features/provider";
import { createMcpAssignments, type McpServer } from "@/shared/features/types";
import { createBrowserFeaturePorts } from "@/shared/platform/browser/features";
import { PersistentSurface } from "@/shared/ui/PersistentSurface";

type DriftStatus = "current" | "changed" | "unknown";
type DriftMap = ReadonlyMap<string, DriftStatus>;
type DriftRecord = Record<string, DriftStatus>;
type DriftInput = DriftMap | Readonly<DriftRecord>;
type DriftReader = (scope: string) => Promise<DriftMap>;

const ACTIVE_PROJECT_QUERY_KEY = [
  "fyagent",
  "active-workbench-project",
] as const;
const SCOPE_A = "11111111-1111-4111-8111-111111111111";
const SCOPE_B = "22222222-2222-4222-8222-222222222222";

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

const PROJECT_A = makeProjectView(SCOPE_A, "project-a", "项目 A");
const PROJECT_B = makeProjectView(SCOPE_B, "project-b", "项目 B");
const NO_PROJECT = makeProjectView(null);

function toRecord(map: DriftMap): DriftRecord {
  return Object.fromEntries(map.entries());
}

function isDriftMap(input: DriftInput): input is DriftMap {
  return input instanceof Map;
}

function toDriftMap(input: DriftInput): DriftMap {
  if (isDriftMap(input)) {
    return input;
  }
  return new Map<string, DriftStatus>(
    Object.entries(input) as Array<[string, DriftStatus]>,
  );
}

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

interface PendingDriftRead {
  readonly scope: string;
  resolve: (input: DriftInput) => Promise<void>;
  reject: (reason?: unknown) => Promise<void>;
}

function createDriftReader() {
  const requests: Array<PendingDriftRead | null> = [];
  let pendingSyncError: unknown = null;

  const read = vi.fn<DriftReader>((scope: string) => {
    if (pendingSyncError !== null) {
      const error = pendingSyncError;
      pendingSyncError = null;
      requests.push(null);
      throw error;
    }

    const deferred = createDeferred<DriftMap>();
    requests.push({
      scope,
      resolve: async (input: DriftInput) => {
        await act(async () => {
          deferred.resolve(toDriftMap(input));
          await deferred.promise;
        });
      },
      reject: async (reason?: unknown) => {
        await act(async () => {
          deferred.reject(reason);
          await deferred.promise.catch(() => {});
        });
      },
    });
    return deferred.promise;
  });

  const getCall = (
    callNumber: number,
    expectedScope?: string,
  ): PendingDriftRead => {
    if (expectedScope !== undefined) {
      expect(read).toHaveBeenNthCalledWith(callNumber, expectedScope);
    }
    const pending = requests[callNumber - 1];
    if (!pending) {
      throw new Error(`Missing pending drift read #${callNumber}`);
    }
    return pending;
  };

  const waitForCall = async (
    callNumber: number,
    expectedScope?: string,
  ): Promise<PendingDriftRead> => {
    await waitFor(() => expect(read).toHaveBeenCalledTimes(callNumber));
    return getCall(callNumber, expectedScope);
  };

  const resolveCall = async (
    callNumber: number,
    expectedScope: string,
    input: DriftInput,
  ): Promise<void> => {
    const pending = await waitForCall(callNumber, expectedScope);
    await pending.resolve(input);
  };

  const throwSyncOnce = (error: unknown): void => {
    pendingSyncError = error;
  };

  return {
    read,
    getCall,
    waitForCall,
    resolveCall,
    throwSyncOnce,
  };
}

function createTestPorts(
  projectSource: ProjectHomeView | (() => Promise<ProjectHomeView>) = PROJECT_A,
) {
  const ports = createBrowserFeaturePorts();
  const readProject = vi.fn(
    typeof projectSource === "function"
      ? projectSource
      : async () => projectSource,
  );
  ports.projectHome.read = readProject;
  return { ports, readProject };
}

function MatrixDriftHost({
  ports,
  surfaceActive = true,
  children,
}: {
  ports: FeaturePorts;
  surfaceActive?: boolean;
  children: ReactNode;
}) {
  return (
    <FeatureProvider ports={ports}>
      <PersistentSurface active={surfaceActive}>{children}</PersistentSurface>
    </FeatureProvider>
  );
}

interface HarnessProps {
  active: boolean;
  surfaceActive: boolean;
  revision: readonly McpServer[];
  read: DriftReader;
}

interface MountMatrixDriftOptions {
  active?: boolean;
  surfaceActive?: boolean;
  revision?: readonly McpServer[];
  read: DriftReader;
  initialProject?: ProjectHomeView;
  readProject?: () => Promise<ProjectHomeView>;
}

function mountMatrixDrift(options: MountMatrixDriftOptions) {
  const { ports, readProject } = createTestPorts(
    options.readProject ?? options.initialProject ?? PROJECT_A,
  );
  let currentProps: HarnessProps = {
    active: options.active ?? true,
    surfaceActive: options.surfaceActive ?? true,
    revision: options.revision ?? [makeServer("alpha")],
    read: options.read,
  };
  const observedRenders: DriftRecord[] = [];

  function Wrapper({ children }: { children: ReactNode }) {
    return (
      <MatrixDriftHost ports={ports} surfaceActive={currentProps.surfaceActive}>
        {children}
      </MatrixDriftHost>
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
      initialProps: currentProps,
      wrapper: Wrapper,
    },
  );

  const rerender = (patch: Partial<HarnessProps>) => {
    observedRenders.length = 0;
    currentProps = { ...currentProps, ...patch };
    hook.rerender(currentProps);
  };

  const switchProject = (projectView: ProjectHomeView) => {
    observedRenders.length = 0;
    act(() => {
      hook.result.current.publishProject(projectView);
    });
  };

  const refetchProject = async () => {
    observedRenders.length = 0;
    await act(async () => {
      await hook.result.current.queryClient.refetchQueries({
        queryKey: ACTIVE_PROJECT_QUERY_KEY,
      });
    });
  };

  const projectQueryState = () =>
    hook.result.current.queryClient.getQueryState(ACTIVE_PROJECT_QUERY_KEY);

  const drift = () => hook.result.current.drift;
  const driftRecord = () => toRecord(hook.result.current.drift);

  const expectResetWithoutLeaking = async (staleSnapshot: DriftRecord) => {
    await waitFor(() => {
      expect(observedRenders.length).toBeGreaterThan(0);
    });
    expect(observedRenders).not.toContainEqual(staleSnapshot);
    expect(hook.result.current.drift.size).toBe(0);
  };

  return {
    ports,
    readProject,
    observedRenders,
    rerender,
    switchProject,
    refetchProject,
    projectQueryState,
    drift,
    driftRecord,
    expectResetWithoutLeaking,
    unmount: hook.unmount,
  };
}

function StrictDriftProbe({
  revision,
  read,
  onDrift,
}: {
  revision: readonly McpServer[];
  read: DriftReader;
  onDrift: (drift: DriftMap) => void;
}) {
  const drift = useMatrixDrift(true, revision, read);
  useEffect(() => {
    onDrift(drift);
  }, [drift, onDrift]);
  return null;
}

function mountStrictMatrixDrift(options: {
  prepublishedProject: ProjectHomeView;
  revision?: readonly McpServer[];
  read: DriftReader;
}) {
  const { ports } = createTestPorts(options.prepublishedProject);
  const revision = options.revision ?? [makeServer("alpha")];
  let latestDrift: DriftMap = new Map();
  let probeMounted = false;
  const handleDrift = (next: DriftMap) => {
    latestDrift = next;
  };

  function StrictWrapper({ children }: { children: ReactNode }) {
    return (
      <MatrixDriftHost ports={ports}>
        {children}
        {probeMounted ? (
          <StrictMode>
            <StrictDriftProbe
              revision={revision}
              read={options.read}
              onDrift={handleDrift}
            />
          </StrictMode>
        ) : null}
      </MatrixDriftHost>
    );
  }

  const host = renderHook(() => usePublishProject(), {
    wrapper: StrictWrapper,
  });
  act(() => {
    host.result.current(options.prepublishedProject);
  });
  probeMounted = true;
  host.rerender();

  return {
    drift: () => latestDrift,
    driftRecord: () => toRecord(latestDrift),
    unmount: host.unmount,
  };
}

afterEach(() => {
  vi.restoreAllMocks();
  delete (globalThis as { isTauri?: unknown }).isTauri;
});

describe("useMatrixDrift", () => {
  it("跨项目切换时立即清空旧项目记录，迟到的旧项目响应不得覆盖新项目，切回原项目也不得复活旧缓存", async () => {
    const reader = createDriftReader();
    const harness = mountMatrixDrift({ read: reader.read });

    const readA1 = await reader.waitForCall(1, SCOPE_A);
    expect(harness.drift().size).toBe(0);

    await readA1.resolve({
      alpha: "changed",
      beta: "unknown",
    });
    expect(harness.driftRecord()).toEqual({
      alpha: "changed",
      beta: "unknown",
    });

    // 切到项目 B：切换瞬间立即清空，绝不向项目 B 泄漏项目 A 的漂移记录
    harness.switchProject(PROJECT_B);
    const readB1 = await reader.waitForCall(2, SCOPE_B);
    await harness.expectResetWithoutLeaking({
      alpha: "changed",
      beta: "unknown",
    });

    // 项目 B 请求尚未返回时切回项目 A：既不得复活项目 A 旧记录，也必须重新读取一次
    harness.switchProject(PROJECT_A);
    const readA2 = await reader.waitForCall(3, SCOPE_A);
    await harness.expectResetWithoutLeaking({
      alpha: "changed",
      beta: "unknown",
    });

    // 迟到的项目 B 响应必须被丢弃
    await readB1.resolve({ gamma: "changed" });
    expect(harness.drift().size).toBe(0);

    // 当前项目 A 的新响应正常生效
    await readA2.resolve({ alpha: "current" });
    expect(harness.driftRecord()).toEqual({
      alpha: "current",
    });
  });

  it("并发竞态下先切走后旧项目的迟到响应不得覆盖已就绪的新项目结果", async () => {
    const reader = createDriftReader();
    const harness = mountMatrixDrift({ read: reader.read });

    const slowA = await reader.waitForCall(1, SCOPE_A);

    harness.switchProject(PROJECT_B);
    const fastB = await reader.waitForCall(2, SCOPE_B);
    expect(harness.drift().size).toBe(0);

    await fastB.resolve({ beta: "changed" });
    expect(harness.driftRecord()).toEqual({
      beta: "changed",
    });

    // 项目 A 迟到响应在项目 B 完成后才抵达，必须丢弃
    await slowA.resolve({ alpha: "unknown" });
    expect(harness.driftRecord()).toEqual({
      beta: "changed",
    });
  });

  it("遵守可见性约束：不可见或切页隐藏时不读项目也不读漂移，切页立即清空并丢弃在途响应，切回后重新读取", async () => {
    const reader = createDriftReader();
    const harness = mountMatrixDrift({
      active: false,
      surfaceActive: true,
      read: reader.read,
    });

    expect(harness.readProject).not.toHaveBeenCalled();
    expect(reader.read).not.toHaveBeenCalled();
    expect(harness.drift().size).toBe(0);

    // 矩阵激活但页面位于隐藏的 PersistentSurface 中：仍不得发起任何读取
    harness.rerender({ active: true, surfaceActive: false });
    expect(harness.readProject).not.toHaveBeenCalled();
    expect(reader.read).not.toHaveBeenCalled();
    expect(harness.drift().size).toBe(0);

    // 页面与矩阵同时可见：仅读一次项目与本地批量视图
    harness.rerender({ active: true, surfaceActive: true });
    const firstRead = await reader.waitForCall(1, SCOPE_A);
    expect(harness.readProject).toHaveBeenCalledTimes(1);

    await firstRead.resolve({ alpha: "changed" });
    expect(harness.driftRecord()).toEqual({
      alpha: "changed",
    });

    // 同 scope、同 revision 下以新内联 read 引用重渲染，不得重复读取或自动轮询，但后续重读必须使用最新引用
    const latestRead = vi.fn<DriftReader>((scope) => reader.read(scope));
    harness.rerender({ read: latestRead });
    expect(latestRead).not.toHaveBeenCalled();
    expect(reader.read).toHaveBeenCalledTimes(1);
    expect(harness.driftRecord()).toEqual({
      alpha: "changed",
    });

    // 切页（PersistentSurface 隐藏）：立刻清空旧记录
    harness.rerender({ surfaceActive: false });
    await harness.expectResetWithoutLeaking({ alpha: "changed" });

    // 切回页面：不复用旧记录，通过最新 read 引用重新读一次；中途切出矩阵（active=false）后迟到响应必须丢弃
    harness.rerender({ surfaceActive: true });
    expect(harness.drift().size).toBe(0);
    const secondRead = await reader.waitForCall(2, SCOPE_A);
    expect(latestRead).toHaveBeenCalledTimes(1);
    expect(latestRead).toHaveBeenNthCalledWith(1, SCOPE_A);
    expect(harness.readProject).toHaveBeenCalledTimes(1);

    harness.rerender({ active: false });
    expect(harness.drift().size).toBe(0);

    await secondRead.resolve({ alpha: "unknown" });
    expect(harness.drift().size).toBe(0);

    // 再次切回矩阵：重新读一次并生效
    harness.rerender({ active: true });
    await reader.resolveCall(3, SCOPE_A, { alpha: "current" });
    expect(latestRead).toHaveBeenCalledTimes(2);
    expect(harness.driftRecord()).toEqual({
      alpha: "current",
    });
  });

  it("revision 引用更新时立即丢弃旧响应并重新读取当前 scope", async () => {
    const reader = createDriftReader();
    const harness = mountMatrixDrift({
      revision: [makeServer("alpha", "npx")],
      read: reader.read,
    });

    await reader.resolveCall(1, SCOPE_A, { alpha: "changed" });
    expect(harness.driftRecord()).toEqual({
      alpha: "changed",
    });

    // revision 引用变化（如 useMemo 返回新数组）：立即清空旧记录并发起新读
    harness.rerender({ revision: [makeServer("alpha", "node")] });
    await harness.expectResetWithoutLeaking({ alpha: "changed" });
    const rev2Read = await reader.waitForCall(2, SCOPE_A);

    // revision2 尚未完成时又更新为 revision3：revision2 迟到响应必须被丢弃
    harness.rerender({ revision: [makeServer("alpha", "uvx")] });
    const rev3Read = await reader.waitForCall(3, SCOPE_A);

    await rev2Read.resolve({ alpha: "unknown" });
    expect(harness.drift().size).toBe(0);

    await rev3Read.resolve({ alpha: "current" });
    expect(harness.driftRecord()).toEqual({
      alpha: "current",
    });
  });

  it("切到无项目或项目查询报错时立即清空且不触发读取，恢复后重新读取", async () => {
    Object.defineProperty(globalThis, "isTauri", {
      value: true,
      configurable: true,
    });
    let projectReadShouldFail = false;
    const reader = createDriftReader();
    const harness = mountMatrixDrift({
      read: reader.read,
      readProject: async () => {
        if (projectReadShouldFail) {
          throw new Error("project read unavailable");
        }
        return PROJECT_A;
      },
    });

    await reader.resolveCall(1, SCOPE_A, { alpha: "changed" });
    expect(harness.driftRecord()).toEqual({
      alpha: "changed",
    });

    // 切到无项目（current: null, scope: null）：立刻清空，不得再次调 read
    harness.switchProject(NO_PROJECT);
    await harness.expectResetWithoutLeaking({ alpha: "changed" });
    expect(reader.read).toHaveBeenCalledTimes(1);

    // 再次选中项目 A：恢复并重新读取
    harness.switchProject(PROJECT_A);
    await reader.resolveCall(2, SCOPE_A, { alpha: "unknown" });
    expect(harness.driftRecord()).toEqual({
      alpha: "unknown",
    });

    // 项目查询刷新失败（isError: true，即使缓存里仍有旧 data）：必须清空旧漂移记录
    projectReadShouldFail = true;
    await harness.refetchProject();
    expect(harness.projectQueryState()?.status).toBe("error");
    expect(harness.projectQueryState()?.data).toEqual({
      id: "project-a",
      name: "项目 A",
      scope: SCOPE_A,
    });
    await harness.expectResetWithoutLeaking({ alpha: "unknown" });
    expect(reader.read).toHaveBeenCalledTimes(2);

    // 项目查询恢复成功：重新读取当前 scope
    projectReadShouldFail = false;
    await harness.refetchProject();
    await reader.resolveCall(3, SCOPE_A, { alpha: "current" });
    expect(harness.driftRecord()).toEqual({
      alpha: "current",
    });
  });

  it("read 异步失败或同步抛错时不泄漏旧记录，且后续变更可正常恢复", async () => {
    const reader = createDriftReader();
    const harness = mountMatrixDrift({
      revision: [makeServer("alpha", "v1")],
      read: reader.read,
    });

    await reader.resolveCall(1, SCOPE_A, { alpha: "changed" });
    expect(harness.driftRecord()).toEqual({
      alpha: "changed",
    });

    // revision 更新后读取 reject：不得保留或回退为 rev1 的旧结果
    harness.rerender({ revision: [makeServer("alpha", "v2")] });
    await harness.expectResetWithoutLeaking({ alpha: "changed" });
    const secondFailure = await reader.waitForCall(2, SCOPE_A);
    await secondFailure.reject(new Error("local drift view unavailable"));
    expect(harness.drift().size).toBe(0);

    // 同步 throw 也被隔离为空 Map
    reader.throwSyncOnce(new Error("sync read failure"));
    harness.rerender({ revision: [makeServer("alpha", "v3")] });
    await waitFor(() => expect(reader.read).toHaveBeenCalledTimes(3));
    expect(reader.read).toHaveBeenNthCalledWith(3, SCOPE_A);
    expect(harness.drift().size).toBe(0);

    // 后续 revision 更新后读取成功：正常恢复
    harness.rerender({ revision: [makeServer("alpha", "v4")] });
    await reader.resolveCall(4, SCOPE_A, {
      alpha: "current",
      beta: "changed",
    });
    expect(harness.driftRecord()).toEqual({
      alpha: "current",
      beta: "changed",
    });
  });

  it("组件卸载时丢弃在途响应且不触发 React act 警告", async () => {
    const consoleError = vi.spyOn(console, "error");
    const reader = createDriftReader();
    const harness = mountMatrixDrift({ read: reader.read });

    const pending = await reader.waitForCall(1, SCOPE_A);
    harness.unmount();

    await pending.resolve({ alpha: "changed" });
    expect(consoleError).not.toHaveBeenCalled();
  });

  it("初始无项目时不调用 read；读到结果后隔离外部 Map 变更，且在 StrictMode 下丢弃首轮过期响应", async () => {
    const unusedReader = createDriftReader();
    const emptyHarness = mountMatrixDrift({
      initialProject: NO_PROJECT,
      read: unusedReader.read,
    });

    await waitFor(() =>
      expect(emptyHarness.readProject).toHaveBeenCalledTimes(1),
    );
    expect(unusedReader.read).not.toHaveBeenCalled();
    expect(emptyHarness.drift().size).toBe(0);
    emptyHarness.unmount();

    const strictReader = createDriftReader();
    const strictHarness = mountStrictMatrixDrift({
      prepublishedProject: PROJECT_A,
      read: strictReader.read,
    });

    const secondMountRead = await strictReader.waitForCall(2, SCOPE_A);
    const firstMountRead = strictReader.getCall(1, SCOPE_A);

    await firstMountRead.resolve({ alpha: "unknown" });
    expect(strictHarness.drift().size).toBe(0);

    const returned = new Map<string, DriftStatus>([["alpha", "changed"]]);
    await secondMountRead.resolve(returned);
    returned.set("alpha", "current");
    expect(strictHarness.driftRecord()).toEqual({ alpha: "changed" });
    strictHarness.unmount();
  });
});
