import { beforeEach, describe, expect, it, vi } from "vitest";

import {
  PROJECT_HOME_CANCELLED_CODE,
  PROJECT_HOME_LIMITS,
  PROJECT_OUTCOME_MAX_UTF8_BYTES,
  type ProjectDetail,
  type ProjectHomeView,
} from "@/shared/features/project-home";
import { createProjectHomePort } from "@/shared/platform/tauri/feature-ports/projectHome";

const { invoke } = vi.hoisted(() => ({ invoke: vi.fn() }));
vi.mock("@tauri-apps/api/core", () => ({ invoke }));

const SCOPE_1 = "11111111-aaaa-4111-8111-111111111111";
const SCOPE_2 = "22222222-bbbb-4222-8222-222222222222";
const PROJ_A_ID = "aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa";
const PROJ_B_ID = "bbbbbbbb-bbbb-4bbb-8bbb-bbbbbbbbbbbb";
const PROJ_C_ID = "cccccccc-cccc-4ccc-8ccc-cccccccccccc";
const SEAT_A_ID = "10000000-0000-4000-8000-000000000001";
const SEAT_B_ID = "20000000-0000-4000-8000-000000000002";
const ITEM_A1_ID = "30000000-0000-4000-8000-000000000001";
const ITEM_A2_ID = "30000000-0000-4000-8000-000000000002";
const ITEM_B1_ID = "40000000-0000-4000-8000-000000000001";
const PENDING_A1_ID = "50000000-0000-4000-8000-000000000001";
const PENDING_MISSING_ITEM_ID = "60000000-0000-4000-8000-000000000099";

const REV_A1 = "a".repeat(64);
const REV_A2 = "1".repeat(64);
const REV_B1 = "b".repeat(64);
const REV_C1 = "c".repeat(64);

const TS_1 = 1_760_000_000_000;
const TS_2 = 1_760_000_100_000;

function createDeferred<T>() {
  let resolve!: (value: T) => void;
  let reject!: (reason?: unknown) => void;
  const promise = new Promise<T>((res, rej) => {
    resolve = res;
    reject = rej;
  });
  return { promise, resolve, reject };
}

function makeProjectA(overrides: Partial<ProjectDetail> = {}): ProjectDetail {
  return {
    id: PROJ_A_ID,
    name: "首页重构",
    revision: REV_A1,
    updatedAtMs: TS_2,
    resume: {
      atMs: TS_2,
      lastCompletedItemId: ITEM_A1_ID,
      lastCompletedTitle: "架构定稿",
      nextStep: "核对原生端口测试",
      source: "native",
      pendingCount: 1,
    },
    pendingItems: [
      {
        id: PENDING_A1_ID,
        title: "待核对缺失条目",
        atMs: TS_1,
        agentId: "codex",
        seatId: SEAT_A_ID,
        itemId: PENDING_MISSING_ITEM_ID,
      },
    ],
    seats: [
      {
        id: SEAT_A_ID,
        agentId: "codex",
        label: "主 Codex",
        status: "ready",
        modelLabel: "gpt-5.4",
        billingIdentity: "官方账号",
        memoryScope: "仅本项目",
        capabilities: ["代码改动", "MCP"],
        pendingCount: 1,
        updatedAtMs: TS_2,
      },
    ],
    items: [
      {
        id: ITEM_A1_ID,
        title: "架构定稿",
        stage: "completed",
        atMs: TS_2,
        kind: "document",
        taskLabel: "信息架构",
        agentId: "codex",
        seatId: SEAT_A_ID,
        fileState: "present",
        evidenceNote: "原生核验通过",
        openable: true,
      },
      {
        id: ITEM_A2_ID,
        title: "历史草稿",
        stage: "unknown",
        atMs: TS_1,
        kind: "other",
        taskLabel: "归档",
        agentId: "codex",
        seatId: SEAT_A_ID,
        fileState: "missing",
        openable: false,
        manuallyReviewed: true,
      },
    ],
    ...overrides,
  };
}

function makeProjectB(overrides: Partial<ProjectDetail> = {}): ProjectDetail {
  return {
    id: PROJ_B_ID,
    name: "发布校验",
    revision: REV_B1,
    updatedAtMs: TS_2,
    resume: null,
    pendingItems: [],
    seats: [
      {
        id: SEAT_B_ID,
        agentId: "claude-code",
        status: "ready",
        modelLabel: "claude-sonnet",
      },
    ],
    items: [
      {
        id: ITEM_B1_ID,
        title: "发布清单",
        stage: "completed",
        atMs: TS_2,
        agentId: "claude-code",
        seatId: SEAT_B_ID,
        fileState: "present",
        openable: true,
      },
    ],
    ...overrides,
  };
}

function makeViewA(overrides: Partial<ProjectHomeView> = {}): ProjectHomeView {
  return {
    scope: SCOPE_1,
    offline: false,
    projects: [
      { id: PROJ_A_ID, name: "首页重构", updatedAtMs: TS_2 },
      { id: PROJ_B_ID, name: "发布校验", updatedAtMs: TS_1 },
    ],
    current: makeProjectA(),
    ...overrides,
  };
}

function makeViewB(overrides: Partial<ProjectHomeView> = {}): ProjectHomeView {
  return {
    scope: SCOPE_2,
    offline: false,
    projects: [
      { id: PROJ_A_ID, name: "首页重构", updatedAtMs: TS_2 },
      { id: PROJ_B_ID, name: "发布校验", updatedAtMs: TS_2 },
    ],
    current: makeProjectB(),
    ...overrides,
  };
}

describe("createProjectHomePort (native Tauri port)", () => {
  beforeEach(() => {
    invoke.mockReset();
  });

  it("leaves a stalled opening read uncommitted and ignores its late reply after retry", async () => {
    vi.useFakeTimers();
    try {
      const port = createProjectHomePort();
      let release!: (view: ProjectHomeView) => void;
      invoke.mockReturnValueOnce(
        new Promise<ProjectHomeView>((resolve) => {
          release = resolve;
        }),
      );
      const first = port.read();
      const rejected = expect(first).rejects.toThrow(
        "Project home read failed",
      );
      await vi.advanceTimersByTimeAsync(4_000);
      await rejected;
      expect(invoke).toHaveBeenCalledTimes(1);
      invoke.mockResolvedValueOnce(makeViewB());
      await expect(port.read()).resolves.toEqual(makeViewB());
      release(makeViewA());
      await vi.advanceTimersByTimeAsync(0);
      await expect(port.read(PROJ_A_ID)).rejects.toThrow(
        "Project home request is invalid",
      );
      expect(invoke).toHaveBeenCalledTimes(2);
      expect(vi.getTimerCount()).toBe(0);
    } finally {
      vi.useRealTimers();
    }
  });

  it("uses only the 7 fixed commands with strict camelCase request payloads and tracks authoritative scope/revision", async () => {
    const port = createProjectHomePort();
    const viewA = makeViewA();
    const viewARemoved: ProjectHomeView = {
      ...viewA,
      removedItemId: ITEM_A2_ID,
      current: makeProjectA({
        revision: REV_A2,
        items: [makeProjectA().items[0]],
      }),
    };
    const revA3 = "3".repeat(64);
    const viewASaved: ProjectHomeView = {
      ...viewA,
      current: makeProjectA({
        revision: revA3,
        items: [makeProjectA().items[0]],
        resume: {
          atMs: TS_2,
          lastCompletedItemId: ITEM_A1_ID,
          lastCompletedTitle: "架构定稿",
          nextStep: "先核对断网回读再提交",
          source: "native",
          pendingCount: 1,
        },
      }),
    };
    const viewB = makeViewB();
    const viewC: ProjectHomeView = {
      scope: SCOPE_2,
      offline: false,
      projects: [
        ...viewB.projects,
        { id: PROJ_C_ID, name: "文档归档", updatedAtMs: TS_2 },
      ],
      current: {
        id: PROJ_C_ID,
        name: "文档归档",
        revision: REV_C1,
        resume: null,
        seats: [],
        items: [],
      },
    };

    invoke.mockResolvedValueOnce(viewA);
    const initial = await port.read();
    expect(initial).toEqual(viewA);
    expect(invoke).toHaveBeenLastCalledWith("read_workbench_project", {
      request: { projectId: null },
    });

    invoke.mockResolvedValueOnce(viewA);
    await expect(port.read(PROJ_A_ID)).resolves.toEqual(viewA);
    expect(invoke).toHaveBeenLastCalledWith("read_workbench_project", {
      request: { projectId: PROJ_A_ID },
    });

    invoke.mockResolvedValueOnce(viewARemoved);
    await expect(
      port.removeIndex({
        projectId: PROJ_A_ID,
        itemId: ITEM_A2_ID,
        revision: REV_A1,
      }),
    ).resolves.toEqual(viewARemoved);
    expect(invoke).toHaveBeenLastCalledWith("remove_workbench_index", {
      request: {
        projectId: PROJ_A_ID,
        itemId: ITEM_A2_ID,
        scope: SCOPE_1,
        revision: REV_A1,
      },
    });

    invoke.mockResolvedValueOnce(viewASaved);
    expect(port.saveNextStep).toBeTypeOf("function");
    await expect(
      port.saveNextStep!({
        projectId: PROJ_A_ID,
        nextStep: "  先核对断网回读再提交  ",
        revision: REV_A2,
      }),
    ).resolves.toEqual(viewASaved);
    expect(invoke).toHaveBeenLastCalledWith("save_workbench_next_step", {
      request: {
        projectId: PROJ_A_ID,
        nextStep: "先核对断网回读再提交",
        scope: SCOPE_1,
        revision: REV_A2,
      },
    });

    invoke.mockResolvedValueOnce({
      projectId: PROJ_A_ID,
      itemId: ITEM_A1_ID,
      outputText: "<script>alert(1)</script>\n正文第二行",
    });
    await expect(port.openItem(PROJ_A_ID, ITEM_A1_ID)).resolves.toEqual({
      projectId: PROJ_A_ID,
      itemId: ITEM_A1_ID,
      outputText: "<script>alert(1)</script>\n正文第二行",
    });
    expect(invoke).toHaveBeenLastCalledWith("read_workbench_outcome", {
      request: {
        projectId: PROJ_A_ID,
        itemId: ITEM_A1_ID,
        scope: SCOPE_1,
        revision: revA3,
      },
    });

    invoke.mockResolvedValueOnce({
      projectId: PROJ_A_ID,
      status: "exported",
    });
    await expect(port.exportHistory(PROJ_A_ID)).resolves.toEqual({
      projectId: PROJ_A_ID,
      status: "exported",
    });
    expect(invoke).toHaveBeenLastCalledWith("export_workbench_history", {
      request: {
        projectId: PROJ_A_ID,
        scope: SCOPE_1,
        revision: revA3,
      },
    });

    invoke.mockResolvedValueOnce(viewB);
    await expect(port.select(PROJ_B_ID)).resolves.toEqual(viewB);
    expect(invoke).toHaveBeenLastCalledWith("select_workbench_project", {
      request: {
        projectId: PROJ_B_ID,
        scope: SCOPE_1,
        revision: revA3,
      },
    });

    const randomUuidSpy = vi
      .spyOn(crypto, "randomUUID")
      .mockReturnValueOnce("99999999-9999-4999-8999-999999999999");
    invoke.mockResolvedValueOnce(viewC);
    await expect(port.create("  文档归档  ")).resolves.toEqual(viewC);
    expect(invoke).toHaveBeenLastCalledWith("create_workbench_project", {
      request: {
        name: "文档归档",
        requestId: "99999999-9999-4999-8999-999999999999",
        scope: SCOPE_2,
        revision: REV_B1,
      },
    });
    randomUuidSpy.mockRestore();
  });

  it("forbids writes, selects, opens, and exports before an authoritative read succeeds and isolates instances", async () => {
    const port1 = createProjectHomePort();
    const port2 = createProjectHomePort();

    await expect(port1.create("新项目")).rejects.toThrow();
    await expect(port1.select(PROJ_A_ID)).rejects.toThrow();
    await expect(
      port1.removeIndex({
        projectId: PROJ_A_ID,
        itemId: ITEM_A1_ID,
        revision: REV_A1,
      }),
    ).rejects.toThrow();
    await expect(
      port1.saveNextStep!({
        projectId: PROJ_A_ID,
        nextStep: "第一步",
        revision: REV_A1,
      }),
    ).rejects.toThrow();
    await expect(port1.openItem(PROJ_A_ID, ITEM_A1_ID)).rejects.toThrow();
    await expect(port1.exportHistory(PROJ_A_ID)).rejects.toThrow();
    expect(invoke).not.toHaveBeenCalled();

    // Reading on port1 must NOT authorize port2.
    invoke.mockResolvedValueOnce(makeViewA());
    await port1.read();
    await expect(port2.create("隔离测试")).rejects.toThrow();
    expect(invoke).toHaveBeenCalledTimes(1);

    // Empty initial state with scope: null and current: null still authorizes create().
    const emptyPort = createProjectHomePort();
    invoke.mockResolvedValueOnce({
      scope: null,
      projects: [],
      current: null,
    });
    await expect(emptyPort.read()).resolves.toEqual({
      scope: null,
      projects: [],
      current: null,
    });

    const createdFromEmpty: ProjectHomeView = {
      scope: SCOPE_1,
      projects: [{ id: PROJ_C_ID, name: "首个项目" }],
      current: {
        id: PROJ_C_ID,
        name: "首个项目",
        revision: REV_C1,
        resume: null,
        seats: [],
        items: [],
      },
    };
    invoke.mockResolvedValueOnce(createdFromEmpty);
    await expect(emptyPort.create("首个项目")).resolves.toEqual(
      createdFromEmpty,
    );
    expect(invoke).toHaveBeenLastCalledWith("create_workbench_project", {
      request: expect.objectContaining({
        name: "首个项目",
        scope: null,
        revision: null,
      }),
    });
  });

  it("rejects malformed native ProjectHomeView DTOs across schema, UUID, revision, enum, ownership, duplicate ID, timestamp, and limit checks", async () => {
    const cases: Array<[string, unknown]> = [
      ["non-object payload", "not-an-object"],
      ["missing scope field", { projects: [], current: null }],
      [
        "uppercase UUID in scope",
        { ...makeViewA(), scope: SCOPE_1.toUpperCase() },
      ],
      ["non-UUID scope", { ...makeViewA(), scope: "workspace-default" }],
      [
        "extra unknown root field",
        { ...makeViewA(), path: "/Users/secret/db.sqlite" },
      ],
      ["snake_case field", { ...makeViewA(), updated_at_ms: TS_1 }],
      [
        "invalid revision length",
        makeViewA({ current: makeProjectA({ revision: "abc123" }) }),
      ],
      [
        "uppercase hex revision",
        makeViewA({ current: makeProjectA({ revision: "A".repeat(64) }) }),
      ],
      [
        "current missing from projects",
        makeViewA({ projects: [{ id: PROJ_B_ID, name: "发布校验" }] }),
      ],
      [
        "current name disagrees with projects entry",
        makeViewA({
          projects: [
            { id: PROJ_A_ID, name: "篡改后的名字" },
            { id: PROJ_B_ID, name: "发布校验" },
          ],
        }),
      ],
      [
        "duplicate project IDs",
        makeViewA({
          projects: [
            { id: PROJ_A_ID, name: "首页重构" },
            { id: PROJ_A_ID, name: "首页重构" },
          ],
        }),
      ],
      [
        "duplicate seat IDs",
        makeViewA({
          current: makeProjectA({
            seats: [makeProjectA().seats[0], makeProjectA().seats[0]],
          }),
        }),
      ],
      [
        "duplicate item IDs",
        makeViewA({
          current: makeProjectA({
            items: [makeProjectA().items[0], makeProjectA().items[0]],
          }),
        }),
      ],
      [
        "duplicate pending IDs",
        makeViewA({
          current: makeProjectA({
            pendingItems: [
              makeProjectA().pendingItems![0],
              makeProjectA().pendingItems![0],
            ],
          }),
        }),
      ],
      [
        "unknown agentId enum",
        makeViewA({
          current: makeProjectA({
            seats: [
              {
                ...makeProjectA().seats[0],
                agentId: "unknown-agent" as never,
              },
            ],
          }),
        }),
      ],
      [
        "unknown outcome stage enum",
        makeViewA({
          current: makeProjectA({
            items: [
              {
                ...makeProjectA().items[0],
                stage: "done" as never,
              },
            ],
          }),
        }),
      ],
      [
        "item seatId not belonging to current seats (cross-project seat)",
        makeViewA({
          current: makeProjectA({
            items: [
              {
                ...makeProjectA().items[0],
                seatId: SEAT_B_ID,
              },
            ],
          }),
        }),
      ],
      [
        "item agentId disagrees with referenced seat agentId",
        makeViewA({
          current: makeProjectA({
            items: [
              {
                ...makeProjectA().items[0],
                agentId: "claude-code",
                seatId: SEAT_A_ID,
              },
            ],
          }),
        }),
      ],
      [
        "pending seatId not belonging to current seats",
        makeViewA({
          current: makeProjectA({
            pendingItems: [
              {
                ...makeProjectA().pendingItems![0],
                seatId: SEAT_B_ID,
              },
            ],
          }),
        }),
      ],
      [
        "resume lastCompletedItemId not in current items",
        makeViewA({
          current: makeProjectA({
            resume: {
              ...makeProjectA().resume!,
              lastCompletedItemId: ITEM_B1_ID,
            },
          }),
        }),
      ],
      [
        "negative timestamp",
        makeViewA({
          current: makeProjectA({
            items: [{ ...makeProjectA().items[0], atMs: -1 }],
          }),
        }),
      ],
      [
        "fractional timestamp",
        makeViewA({
          current: makeProjectA({
            items: [{ ...makeProjectA().items[0], atMs: TS_1 + 0.5 }],
          }),
        }),
      ],
      [
        "oversized resume nextStep > 400 chars",
        makeViewA({
          current: makeProjectA({
            resume: {
              ...makeProjectA().resume!,
              nextStep: "字".repeat(401),
            },
          }),
        }),
      ],
      [
        "too many capabilities on seat",
        makeViewA({
          current: makeProjectA({
            seats: [
              {
                ...makeProjectA().seats[0],
                capabilities: Array.from(
                  { length: PROJECT_HOME_LIMITS.maxCapabilitiesPerSeat + 1 },
                  (_, index) => `cap-${index}`,
                ),
              },
            ],
          }),
        }),
      ],
    ];

    for (const [label, payload] of cases) {
      const port = createProjectHomePort();
      invoke.mockResolvedValueOnce(payload);
      await expect(port.read(), `should reject: ${label}`).rejects.toThrow();
    }
  });

  it("enforces read(projectId) strict matching without switching and preserves last authoritative view on failure", async () => {
    const port = createProjectHomePort();
    invoke.mockResolvedValueOnce(makeViewA());
    await port.read();

    // Passing non-UUID rejects before IPC.
    await expect(port.read("proj-a")).rejects.toThrow();
    // Passing another project's UUID rejects before IPC without switching.
    await expect(port.read(PROJ_B_ID)).rejects.toThrow();
    expect(invoke).toHaveBeenCalledTimes(1);

    // Backend returning Project B when reading Project A must be rejected and NOT overwrite authoritative view.
    invoke.mockResolvedValueOnce(makeViewB());
    await expect(port.read(PROJ_A_ID)).rejects.toThrow();

    // Subsequent valid export still uses Project A's intact scope/revision.
    invoke.mockResolvedValueOnce({ projectId: PROJ_A_ID, status: "exported" });
    await expect(port.exportHistory(PROJ_A_ID)).resolves.toEqual({
      projectId: PROJ_A_ID,
      status: "exported",
    });
    expect(invoke).toHaveBeenLastCalledWith("export_workbench_history", {
      request: {
        projectId: PROJ_A_ID,
        scope: SCOPE_1,
        revision: REV_A1,
      },
    });
  });

  it("enforces saveNextStep 1-400 char bounds, readback equality, revision/idempotency rules, and cross-project rejection", async () => {
    const port = createProjectHomePort();
    const viewA = makeViewA();
    invoke.mockResolvedValueOnce(viewA);
    await port.read();

    // Empty / whitespace / >400 chars rejected before IPC.
    await expect(
      port.saveNextStep!({
        projectId: PROJ_A_ID,
        nextStep: "   ",
        revision: REV_A1,
      }),
    ).rejects.toThrow();
    await expect(
      port.saveNextStep!({
        projectId: PROJ_A_ID,
        nextStep: "汉".repeat(401),
        revision: REV_A1,
      }),
    ).rejects.toThrow();
    // Cross-project or stale revision rejected before IPC.
    await expect(
      port.saveNextStep!({
        projectId: PROJ_B_ID,
        nextStep: "有效内容",
        revision: REV_A1,
      }),
    ).rejects.toThrow();
    await expect(
      port.saveNextStep!({
        projectId: PROJ_A_ID,
        nextStep: "有效内容",
        revision: REV_A2,
      }),
    ).rejects.toThrow();
    expect(invoke).toHaveBeenCalledTimes(1);

    // Forged same-revision response with mutated nextStep must be rejected.
    invoke.mockResolvedValueOnce(
      makeViewA({
        current: makeProjectA({
          revision: REV_A1,
          resume: { ...makeProjectA().resume!, nextStep: "篡改但未升级版本" },
        }),
      }),
    );
    await expect(
      port.saveNextStep!({
        projectId: PROJ_A_ID,
        nextStep: "篡改但未升级版本",
        revision: REV_A1,
      }),
    ).rejects.toThrow();

    // Response where current.resume.nextStep does not match saved text must be rejected.
    invoke.mockResolvedValueOnce(
      makeViewA({
        current: makeProjectA({
          revision: REV_A2,
          resume: { ...makeProjectA().resume!, nextStep: "别的文本" },
        }),
      }),
    );
    await expect(
      port.saveNextStep!({
        projectId: PROJ_A_ID,
        nextStep: "我保存的文本",
        revision: REV_A1,
      }),
    ).rejects.toThrow();

    // Exact idempotent save (same nextStep, identical current & revision) is accepted.
    invoke.mockResolvedValueOnce(makeViewA());
    await expect(
      port.saveNextStep!({
        projectId: PROJ_A_ID,
        nextStep: "核对原生端口测试",
        revision: REV_A1,
      }),
    ).resolves.toEqual(viewA);

    // Exact 400-char boundary with emoji (400 Unicode scalar values) succeeds with new revision.
    const exact400 = "🚀".repeat(400);
    const updated400 = makeViewA({
      current: makeProjectA({
        revision: REV_A2,
        resume: { ...makeProjectA().resume!, nextStep: exact400 },
      }),
    });
    invoke.mockResolvedValueOnce(updated400);
    await expect(
      port.saveNextStep!({
        projectId: PROJ_A_ID,
        nextStep: exact400,
        revision: REV_A1,
      }),
    ).resolves.toEqual(updated400);
  });

  it("validates openItem UTF-8 65536 byte ceiling, rejects cross-project/unopenable/spoofed outcomes and late arrivals after switch", async () => {
    const port = createProjectHomePort();
    invoke.mockResolvedValueOnce(makeViewA());
    await port.read();

    // Cross-project or unopenable/missing items rejected before IPC.
    await expect(port.openItem(PROJ_B_ID, ITEM_B1_ID)).rejects.toThrow();
    await expect(port.openItem(PROJ_A_ID, ITEM_B1_ID)).rejects.toThrow();
    await expect(port.openItem(PROJ_A_ID, ITEM_A2_ID)).rejects.toThrow();
    expect(invoke).toHaveBeenCalledTimes(1);

    // Spoofed projectId / itemId / extra field (path) rejected.
    invoke.mockResolvedValueOnce({
      projectId: PROJ_B_ID,
      itemId: ITEM_A1_ID,
      outputText: "wrong project",
    });
    await expect(port.openItem(PROJ_A_ID, ITEM_A1_ID)).rejects.toThrow();

    invoke.mockResolvedValueOnce({
      projectId: PROJ_A_ID,
      itemId: ITEM_A1_ID,
      outputText: "ok",
      path: "/Users/secret/file.md",
    });
    await expect(port.openItem(PROJ_A_ID, ITEM_A1_ID)).rejects.toThrow();

    // Multi-byte UTF-8 boundary: 21845 * 3 = 65535 bytes accepted; 21846 * 3 = 65538 bytes rejected!
    const okUtf8 = "中".repeat(21845);
    expect(new TextEncoder().encode(okUtf8).byteLength).toBe(65535);
    invoke.mockResolvedValueOnce({
      projectId: PROJ_A_ID,
      itemId: ITEM_A1_ID,
      outputText: okUtf8,
    });
    await expect(port.openItem(PROJ_A_ID, ITEM_A1_ID)).resolves.toEqual({
      projectId: PROJ_A_ID,
      itemId: ITEM_A1_ID,
      outputText: okUtf8,
    });

    const overUtf8 = "中".repeat(21846);
    expect(new TextEncoder().encode(overUtf8).byteLength).toBeGreaterThan(
      PROJECT_OUTCOME_MAX_UTF8_BYTES,
    );
    invoke.mockResolvedValueOnce({
      projectId: PROJ_A_ID,
      itemId: ITEM_A1_ID,
      outputText: overUtf8,
    });
    await expect(port.openItem(PROJ_A_ID, ITEM_A1_ID)).rejects.toThrow();

    // Late openItem after switching to Project B must reject!
    const openDeferred = createDeferred<unknown>();
    invoke
      .mockImplementationOnce(() => openDeferred.promise)
      .mockResolvedValueOnce(makeViewB());

    const openPromise = port.openItem(PROJ_A_ID, ITEM_A1_ID);
    await port.select(PROJ_B_ID);
    openDeferred.resolve({
      projectId: PROJ_A_ID,
      itemId: ITEM_A1_ID,
      outputText: "Project A secret text",
    });
    await expect(openPromise).rejects.toThrow();
  });

  it("enforces strict exportHistory receipt (no path, exact status, matching project) and sanitizes errors & structured cancelled codes", async () => {
    const port = createProjectHomePort();
    invoke.mockResolvedValueOnce(makeViewA());
    await port.read();

    // Reject path / extra field / wrong status / wrong projectId.
    invoke.mockResolvedValueOnce({
      projectId: PROJ_A_ID,
      status: "exported",
      path: "/Users/secret/export.json",
    });
    await expect(port.exportHistory(PROJ_A_ID)).rejects.toThrow();

    invoke.mockResolvedValueOnce({
      projectId: PROJ_A_ID,
      status: "ok",
    });
    await expect(port.exportHistory(PROJ_A_ID)).rejects.toThrow();

    invoke.mockResolvedValueOnce({
      projectId: PROJ_B_ID,
      status: "exported",
    });
    await expect(port.exportHistory(PROJ_A_ID)).rejects.toThrow();

    // Exact cancelled status DTO succeeds cleanly.
    invoke.mockResolvedValueOnce({
      projectId: PROJ_A_ID,
      status: "cancelled",
    });
    await expect(port.exportHistory(PROJ_A_ID)).resolves.toEqual({
      projectId: PROJ_A_ID,
      status: "cancelled",
    });

    // Structured cancelled rejection is preserved with sanitized message (no raw paths/tokens).
    invoke.mockRejectedValueOnce({
      code: PROJECT_HOME_CANCELLED_CODE,
      message: "cancelled /Users/secret/token=sk-live-123",
    });
    await expect(port.exportHistory(PROJ_A_ID)).rejects.toMatchObject({
      code: PROJECT_HOME_CANCELLED_CODE,
    });
    invoke.mockRejectedValueOnce({
      code: PROJECT_HOME_CANCELLED_CODE,
      message: "cancelled /Users/secret/token=sk-live-123",
    });
    try {
      await port.exportHistory(PROJ_A_ID);
      expect.fail("expected rejection");
    } catch (error) {
      expect(String(error)).not.toContain("/Users/secret");
      expect(String(error)).not.toContain("sk-live-123");
    }

    // Plain string "cancelled" or AbortError must NOT be treated as structured cancellation, and raw secret is stripped!
    invoke.mockRejectedValueOnce("cancelled /Users/secret/id_rsa");
    try {
      await port.exportHistory(PROJ_A_ID);
      expect.fail("expected rejection");
    } catch (error) {
      expect((error as { code?: unknown }).code).toBeUndefined();
      expect(String(error)).not.toContain("/Users/secret");
      expect(String(error)).not.toContain("id_rsa");
    }

    // Raw error sanitization on read/save/open as well.
    invoke.mockRejectedValueOnce(
      new Error("EACCES /Users/secret/db.sqlite Bearer sk-secret-999"),
    );
    try {
      await port.read(PROJ_A_ID);
      expect.fail("expected rejection");
    } catch (error) {
      expect(String(error)).not.toContain("/Users/secret");
      expect(String(error)).not.toContain("sk-secret-999");
      expect(String(error)).not.toContain("EACCES");
    }
  });

  it("rejects out-of-order late concurrent reads and late selects so they never overwrite newer authoritative state", async () => {
    const port = createProjectHomePort();
    const read1Deferred = createDeferred<unknown>();
    const read2Deferred = createDeferred<unknown>();

    const viewOld = makeViewA({
      current: makeProjectA({ revision: REV_A1 }),
    });
    const viewNew = makeViewA({
      current: makeProjectA({ revision: REV_A2 }),
    });

    invoke
      .mockImplementationOnce(() => read1Deferred.promise)
      .mockImplementationOnce(() => read2Deferred.promise);

    const p1 = port.read();
    const p2 = port.read();

    // Newer read resolves first and commits REV_A2.
    read2Deferred.resolve(viewNew);
    await expect(p2).resolves.toEqual(viewNew);

    // Older read resolves late -> MUST reject and MUST NOT overwrite REV_A2!
    read1Deferred.resolve(viewOld);
    await expect(p1).rejects.toThrow();

    // Verify authoritative revision is STILL REV_A2 by running exportHistory.
    invoke.mockResolvedValueOnce({ projectId: PROJ_A_ID, status: "exported" });
    await port.exportHistory(PROJ_A_ID);
    expect(invoke).toHaveBeenLastCalledWith("export_workbench_history", {
      request: {
        projectId: PROJ_A_ID,
        scope: SCOPE_1,
        revision: REV_A2,
      },
    });

    // Also test late out-of-order read() superseded by select(B), while blocking concurrent select(A) during in-flight select(B).
    const lateReadDeferred = createDeferred<unknown>();
    const selectBDeferred = createDeferred<unknown>();
    const viewB = makeViewB();

    invoke
      .mockImplementationOnce(() => lateReadDeferred.promise)
      .mockImplementationOnce(() => selectBDeferred.promise);

    const lateRead = port.read();
    const selectB = port.select(PROJ_B_ID);

    // Concurrent second select while select(B) is in flight MUST be rejected before IPC without invalidating select(B).
    await expect(port.select(PROJ_A_ID)).rejects.toThrow();

    selectBDeferred.resolve(viewB);
    await expect(selectB).resolves.toEqual(viewB);

    // Older read resolves late after select(B) committed -> MUST reject and MUST NOT overwrite Project B!
    lateReadDeferred.resolve(viewOld);
    await expect(lateRead).rejects.toThrow();

    // Authoritative project is Project B (not overwritten by late read of A).
    invoke.mockResolvedValueOnce({ projectId: PROJ_B_ID, status: "exported" });
    await port.exportHistory(PROJ_B_ID);
    expect(invoke).toHaveBeenLastCalledWith("export_workbench_history", {
      request: {
        projectId: PROJ_B_ID,
        scope: SCOPE_2,
        revision: REV_B1,
      },
    });
  });

  it("blocks concurrent select calls while a switch is in flight and reconciles dropped-ACK select/create via targetless read()", async () => {
    const port = createProjectHomePort();
    invoke.mockResolvedValueOnce(makeViewA());
    await port.read();

    // Double-click B or B then C while select(B) is in flight must reject the 2nd select without IPC or invalidating B.
    const selectBDeferred = createDeferred<unknown>();
    invoke.mockImplementationOnce(() => selectBDeferred.promise);

    const firstSelectB = port.select(PROJ_B_ID);
    await expect(port.select(PROJ_B_ID)).rejects.toThrow();
    await expect(port.select(PROJ_A_ID)).rejects.toThrow();
    expect(invoke).toHaveBeenCalledTimes(2); // initial read + first select(B) only

    const viewB = makeViewB();
    selectBDeferred.resolve(viewB);
    await expect(firstSelectB).resolves.toEqual(viewB);

    // Dropped-ACK select(A): backend persisted A, IPC rejected; targetless read() reconciles authoritative scope/revision.
    invoke
      .mockRejectedValueOnce(new Error("IPC channel dropped"))
      .mockResolvedValueOnce(
        makeViewA({ current: makeProjectA({ revision: REV_A2 }) }),
      );
    await expect(port.select(PROJ_A_ID)).rejects.toThrow();
    await expect(port.read()).resolves.toEqual(
      makeViewA({ current: makeProjectA({ revision: REV_A2 }) }),
    );
    expect(invoke).toHaveBeenLastCalledWith("read_workbench_project", {
      request: { projectId: null },
    });

    // Subsequent export uses reconciled Project A rev 2.
    invoke.mockResolvedValueOnce({ projectId: PROJ_A_ID, status: "exported" });
    await port.exportHistory(PROJ_A_ID);
    expect(invoke).toHaveBeenLastCalledWith("export_workbench_history", {
      request: {
        projectId: PROJ_A_ID,
        scope: SCOPE_1,
        revision: REV_A2,
      },
    });
  });

  it("classifies pending_verification, not_written pre-write codes, and dropped-ACK failures distinctly on exportHistory without leaking secrets", async () => {
    const port = createProjectHomePort();
    invoke.mockResolvedValueOnce(makeViewA());
    await port.read();

    // Native pending_verification string -> sanitized code: "pending_verification"
    invoke.mockRejectedValueOnce("pending_verification");
    await expect(port.exportHistory(PROJ_A_ID)).rejects.toMatchObject({
      code: "pending_verification",
    });

    // Structured pending_verification with secret path -> sanitized message
    invoke.mockRejectedValueOnce({
      code: "pending_verification",
      message: "/Users/secret/export.json",
    });
    try {
      await port.exportHistory(PROJ_A_ID);
      expect.fail("expected rejection");
    } catch (error) {
      expect((error as { code?: unknown }).code).toBe("pending_verification");
      expect(String(error)).not.toContain("/Users/secret");
    }

    // Provably not-written native pre-write codes -> sanitized code: "not_written"
    for (const preWriteCode of [
      "unsafe_input",
      "stale",
      "unavailable",
      "storage",
    ]) {
      invoke.mockRejectedValueOnce(preWriteCode);
      await expect(port.exportHistory(PROJ_A_ID)).rejects.toMatchObject({
        code: "not_written",
      });
    }

    // Dropped ACK / arbitrary transport error -> sanitized, NO not_written & NO cancelled code
    invoke.mockRejectedValueOnce(
      new Error("connection aborted /Users/secret/x.json"),
    );
    try {
      await port.exportHistory(PROJ_A_ID);
      expect.fail("expected rejection");
    } catch (error) {
      expect((error as { code?: unknown }).code).toBeUndefined();
      expect(String(error)).not.toContain("/Users/secret");
    }
  });

  it("supports 2048-char billingIdentity (distinct from 200-char modelLabel), 80-char control-free project names, optional historyTruncated, and 500-project creation ceiling", async () => {
    const port = createProjectHomePort();

    // 1. billingIdentity up to 2048 accepted; 2049 rejected; modelLabel 201 still rejected.
    const longBilling = "计".repeat(2048);
    const viewLongBilling = makeViewA({
      current: makeProjectA({
        seats: [
          {
            ...makeProjectA().seats[0],
            billingIdentity: longBilling,
          },
        ],
      }),
    });
    invoke.mockResolvedValueOnce(viewLongBilling);
    await expect(port.read()).resolves.toEqual(viewLongBilling);

    const portOverBilling = createProjectHomePort();
    invoke.mockResolvedValueOnce(
      makeViewA({
        current: makeProjectA({
          seats: [
            {
              ...makeProjectA().seats[0],
              billingIdentity: "计".repeat(2049),
            },
          ],
        }),
      }),
    );
    await expect(portOverBilling.read()).rejects.toThrow();

    const portOverModel = createProjectHomePort();
    invoke.mockResolvedValueOnce(
      makeViewA({
        current: makeProjectA({
          seats: [
            {
              ...makeProjectA().seats[0],
              modelLabel: "m".repeat(201),
            },
          ],
        }),
      }),
    );
    await expect(portOverModel.read()).rejects.toThrow();

    // 2. historyTruncated optional boolean at root level preserved by read() and non-boolean rejected.
    const truncatedView = {
      ...makeViewA(),
      historyTruncated: true,
    };
    invoke.mockResolvedValueOnce(truncatedView);
    await expect(port.read()).resolves.toEqual(truncatedView);

    const portBadTruncated = createProjectHomePort();
    invoke.mockResolvedValueOnce({
      ...makeViewA(),
      historyTruncated: "true",
    });
    await expect(portBadTruncated.read()).rejects.toThrow();

    // 3. Project name max 80 Unicode chars (exact 80 accepted, 81 rejected) and no C0/DEL/C1 control chars on create() and read().
    const exact80Name = "名".repeat(80);
    const created80View: ProjectHomeView = {
      scope: SCOPE_1,
      projects: [
        ...makeViewA().projects,
        { id: PROJ_C_ID, name: exact80Name, updatedAtMs: TS_2 },
      ],
      current: {
        id: PROJ_C_ID,
        name: exact80Name,
        revision: REV_C1,
        resume: null,
        seats: [],
        items: [],
      },
    };
    invoke.mockResolvedValueOnce(created80View);
    await expect(port.create(exact80Name)).resolves.toEqual(created80View);

    const callsBeforeNameChecks = invoke.mock.calls.length;
    await expect(port.create("名".repeat(81))).rejects.toThrow();
    await expect(port.create("含换行\n项目")).rejects.toThrow();
    await expect(port.create("\t含制表")).rejects.toThrow();
    await expect(port.create("含控制\u0085字符")).rejects.toThrow();
    expect(invoke.mock.calls.length).toBe(callsBeforeNameChecks);

    const portOverNameDto = createProjectHomePort();
    invoke.mockResolvedValueOnce(
      makeViewA({
        projects: [
          { id: PROJ_A_ID, name: "名".repeat(81) },
          { id: PROJ_B_ID, name: "发布校验" },
        ],
        current: makeProjectA({ name: "名".repeat(81) }),
      }),
    );
    await expect(portOverNameDto.read()).rejects.toThrow();

    const portControlNameDto = createProjectHomePort();
    invoke.mockResolvedValueOnce(
      makeViewA({
        projects: [
          { id: PROJ_A_ID, name: "首页\u0085重构" },
          { id: PROJ_B_ID, name: "发布校验" },
        ],
        current: makeProjectA({ name: "首页\u0085重构" }),
      }),
    );
    await expect(portControlNameDto.read()).rejects.toThrow();

    // 4. 500 projects limit: read() accepts 500, create() rejects before IPC at 500, audited 2000/500 limits unchanged.
    expect(PROJECT_HOME_LIMITS.maxProjects).toBe(500);
    expect(PROJECT_HOME_LIMITS.maxItemsPerProject).toBe(2000);
    expect(PROJECT_HOME_LIMITS.maxPendingItemsPerProject).toBe(500);

    const maxProjectsList = Array.from({ length: 500 }, (_, i) => ({
      id: `${String(i + 1).padStart(8, "0")}-aaaa-4aaa-8aaa-aaaaaaaaaaaa`,
      name: `项目${i + 1}`,
    }));
    const fullPort = createProjectHomePort();
    invoke.mockResolvedValueOnce({
      scope: SCOPE_1,
      projects: maxProjectsList,
      current: null,
    });
    await fullPort.read();
    const callsBeforeFullCreate = invoke.mock.calls.length;
    await expect(fullPort.create("第501个项目")).rejects.toThrow();
    expect(invoke.mock.calls.length).toBe(callsBeforeFullCreate);
  });

  it("#511-1 & #511-2: validates removedItemId on removeIndex and manuallyReviewed gating on unknown items", async () => {
    const port = createProjectHomePort();
    const unreviewedId = "30000000-0000-4000-8000-000000000011";
    const legacyUnknownId = "30000000-0000-4000-8000-000000000012";
    const reviewedUnknownId = "30000000-0000-4000-8000-000000000013";

    const view = makeViewA({
      current: makeProjectA({
        items: [
          makeProjectA().items[0],
          {
            id: unreviewedId,
            title: "未核对未知记录",
            stage: "unknown",
            atMs: TS_1,
            agentId: "codex",
            seatId: SEAT_A_ID,
            openable: false,
            manuallyReviewed: false,
          } as ProjectDetail["items"][number],
          {
            id: legacyUnknownId,
            title: "历史未知记录",
            stage: "unknown",
            atMs: TS_1,
            agentId: "codex",
            seatId: SEAT_A_ID,
            openable: false,
          },
          {
            id: reviewedUnknownId,
            title: "已核对未知记录",
            stage: "unknown",
            atMs: TS_1,
            agentId: "codex",
            seatId: SEAT_A_ID,
            openable: false,
            manuallyReviewed: true,
          } as ProjectDetail["items"][number],
        ],
      }),
    });

    invoke.mockResolvedValueOnce(view);
    const loaded = await port.read();
    expect(loaded).toEqual(view);

    // Non-boolean manuallyReviewed must be rejected as malformed DTO.
    const badReviewedPort = createProjectHomePort();
    invoke.mockResolvedValueOnce(
      makeViewA({
        current: makeProjectA({
          items: [
            {
              ...makeProjectA().items[0],
              manuallyReviewed: "yes",
            } as unknown as ProjectDetail["items"][number],
          ],
        }),
      }),
    );
    await expect(badReviewedPort.read()).rejects.toThrow();

    // Unreviewed unknown (both explicit false and legacy omitted) MUST be blocked before IPC.
    const callsBeforeBlocked = invoke.mock.calls.length;
    await expect(
      port.removeIndex({
        projectId: PROJ_A_ID,
        itemId: unreviewedId,
        revision: REV_A1,
      }),
    ).rejects.toThrow();
    await expect(
      port.removeIndex({
        projectId: PROJ_A_ID,
        itemId: legacyUnknownId,
        revision: REV_A1,
      }),
    ).rejects.toThrow();
    expect(invoke.mock.calls.length).toBe(callsBeforeBlocked);

    // Direct remove_workbench_index without removedItemId or with mismatched removedItemId MUST reject!
    invoke.mockResolvedValueOnce(
      makeViewA({
        current: makeProjectA({
          revision: REV_A2,
          items: view.current!.items.filter((i) => i.id !== reviewedUnknownId),
        }),
      }),
    );
    await expect(
      port.removeIndex({
        projectId: PROJ_A_ID,
        itemId: reviewedUnknownId,
        revision: REV_A1,
      }),
    ).rejects.toThrow();

    invoke.mockResolvedValueOnce({
      ...makeViewA({
        current: makeProjectA({
          revision: REV_A2,
          items: view.current!.items.filter((i) => i.id !== reviewedUnknownId),
        }),
      }),
      removedItemId: ITEM_A1_ID,
    });
    await expect(
      port.removeIndex({
        projectId: PROJ_A_ID,
        itemId: reviewedUnknownId,
        revision: REV_A1,
      }),
    ).rejects.toThrow();

    // Unexpected removedItemId on read() must be rejected.
    const unexpectedRemovedPort = createProjectHomePort();
    invoke.mockResolvedValueOnce({
      ...view,
      removedItemId: ITEM_A1_ID,
    });
    await expect(unexpectedRemovedPort.read()).rejects.toThrow();

    // Direct remove_workbench_index WITH exact removedItemId + new revision + missing row succeeds!
    const validRemoved = {
      ...makeViewA({
        current: makeProjectA({
          revision: REV_A2,
          items: view.current!.items.filter((i) => i.id !== reviewedUnknownId),
        }),
      }),
      removedItemId: reviewedUnknownId,
    };
    invoke.mockResolvedValueOnce(validRemoved);
    await expect(
      port.removeIndex({
        projectId: PROJ_A_ID,
        itemId: reviewedUnknownId,
        revision: REV_A1,
      }),
    ).resolves.toEqual(validRemoved);
  });

  it("#511-3: supports readPage via static read_workbench_history_page, validates historyPage strictly, opens page 2 items, and blocks stale/late page reads", async () => {
    const makePageItems = (start: number, count: number) =>
      Array.from({ length: count }, (_, idx) => {
        const n = start + idx + 1;
        return {
          id: `${String(n).padStart(8, "0")}-3000-4000-8000-000000000001`,
          title: `历史条目-${n}`,
          stage: "completed" as const,
          atMs: TS_2 - n * 1000,
          kind: "result" as const,
          agentId: "codex" as const,
          seatId: SEAT_A_ID,
          fileState: "present" as const,
          openable: true,
        };
      });

    const page1Items = makePageItems(0, 500);
    const page2Items = makePageItems(500, 500);
    const page3Items = makePageItems(1000, 40);

    const page1View = {
      ...makeViewA({
        current: makeProjectA({
          revision: REV_A1,
          resume: {
            atMs: TS_2,
            lastCompletedItemId: page1Items[0].id,
            nextStep: "继续推进",
            source: "native",
            pendingCount: 0,
          },
          pendingItems: [],
          items: page1Items,
        }),
      }),
      historyTruncated: true,
      historyPage: { offset: 0, total: 1040, limit: 500 },
    };

    const page2View = {
      ...makeViewA({
        current: makeProjectA({
          revision: REV_A1,
          resume: {
            atMs: TS_2,
            lastCompletedItemId: null,
            nextStep: "继续推进",
            source: "native",
            pendingCount: 0,
          },
          pendingItems: [],
          items: page2Items,
        }),
      }),
      historyTruncated: true,
      historyPage: { offset: 500, total: 1040, limit: 500 },
    };

    const page3View = {
      ...makeViewA({
        current: makeProjectA({
          revision: REV_A1,
          resume: {
            atMs: TS_2,
            lastCompletedItemId: null,
            nextStep: "继续推进",
            source: "native",
            pendingCount: 0,
          },
          pendingItems: [],
          items: page3Items,
        }),
      }),
      historyTruncated: true,
      historyPage: { offset: 1000, total: 1040, limit: 500 },
    };

    // Malformed historyPage payloads MUST be rejected.
    const malformedCases: Array<[string, unknown]> = [
      [
        "historyPage without historyTruncated: true",
        { ...page1View, historyTruncated: undefined },
      ],
      [
        "historyPage total <= 500",
        {
          ...page1View,
          historyPage: { offset: 0, total: 500, limit: 500 },
        },
      ],
      [
        "historyPage limit !== 500",
        {
          ...page1View,
          historyPage: { offset: 0, total: 1040, limit: 200 },
        },
      ],
      [
        "historyPage items length mismatch",
        {
          ...page1View,
          current: {
            ...page1View.current,
            items: page1Items.slice(0, 499),
          },
        },
      ],
      ["read() returning non-zero offset", page2View],
    ];
    for (const [label, payload] of malformedCases) {
      const badPort = createProjectHomePort();
      invoke.mockResolvedValueOnce(payload);
      await expect(badPort.read(), `reject ${label}`).rejects.toThrow();
    }

    const port = createProjectHomePort();
    // readPage before initial read MUST fail without IPC.
    const readPage = port.readPage;
    expect(readPage).toBeTypeOf("function");
    const callsBeforeInitialReadPage = invoke.mock.calls.length;
    await expect(readPage!(500)).rejects.toThrow();
    expect(invoke.mock.calls.length).toBe(callsBeforeInitialReadPage);

    invoke.mockResolvedValueOnce(page1View);
    await expect(port.read()).resolves.toEqual(page1View);

    // Invalid offsets rejected before IPC.
    const callsAfterRead = invoke.mock.calls.length;
    await expect(readPage!(-500)).rejects.toThrow();
    await expect(readPage!(250)).rejects.toThrow();
    await expect(readPage!(1500)).rejects.toThrow();
    expect(invoke.mock.calls.length).toBe(callsAfterRead);

    // Valid readPage(500) invokes static read_workbench_history_page with exact camelCase fields and updates authoritativeView!
    invoke.mockResolvedValueOnce(page2View);
    await expect(readPage!(500)).resolves.toEqual(page2View);
    expect(invoke).toHaveBeenLastCalledWith("read_workbench_history_page", {
      request: {
        scope: SCOPE_1,
        projectId: PROJ_A_ID,
        revision: REV_A1,
        offset: 500,
      },
    });

    // Can open any item on Page 2!
    const page2Target = page2Items[42];
    invoke.mockResolvedValueOnce({
      projectId: PROJ_A_ID,
      itemId: page2Target.id,
      outputText: "第二页正文内容",
    });
    await expect(port.openItem(PROJ_A_ID, page2Target.id)).resolves.toEqual({
      projectId: PROJ_A_ID,
      itemId: page2Target.id,
      outputText: "第二页正文内容",
    });

    // Version mismatch (different revision in response OR native "stale" rejection) rejects with code: "stale" and keeps Page 2!
    invoke.mockResolvedValueOnce({
      ...page3View,
      current: { ...page3View.current, revision: REV_A2 },
    });
    await expect(readPage!(1000)).rejects.toMatchObject({ code: "stale" });

    invoke.mockRejectedValueOnce("stale");
    await expect(readPage!(1000)).rejects.toMatchObject({ code: "stale" });

    // Mismatched scope / offset / project rejects without updating authoritativeView.
    invoke.mockResolvedValueOnce({ ...page3View, scope: SCOPE_2 });
    await expect(readPage!(1000)).rejects.toThrow();

    invoke.mockResolvedValueOnce(page1View);
    await expect(readPage!(1000)).rejects.toThrow();

    // Out-of-order late readPage(0) after newer readPage(1000) MUST reject and NOT overwrite Page 3!
    const slowPage0 = createDeferred<unknown>();
    const fastPage3 = createDeferred<unknown>();
    invoke
      .mockImplementationOnce(() => slowPage0.promise)
      .mockImplementationOnce(() => fastPage3.promise);
    const pSlow = readPage!(0);
    const pFast = readPage!(1000);
    fastPage3.resolve(page3View);
    await expect(pFast).resolves.toEqual(page3View);
    slowPage0.resolve(page1View);
    await expect(pSlow).rejects.toThrow();

    // Authoritative view is still Page 3 -> can open Page 3 item, cannot open Page 1 item.
    invoke.mockResolvedValueOnce({
      projectId: PROJ_A_ID,
      itemId: page3Items[0].id,
      outputText: "第三页正文",
    });
    await expect(port.openItem(PROJ_A_ID, page3Items[0].id)).resolves.toEqual({
      projectId: PROJ_A_ID,
      itemId: page3Items[0].id,
      outputText: "第三页正文",
    });
    await expect(port.openItem(PROJ_A_ID, page1Items[0].id)).rejects.toThrow();

    // Write from Page 3 returning non-zero offset MUST reject; returning offset 0 succeeds!
    const badRemovePage2 = {
      ...page2View,
      removedItemId: page3Items[0].id,
      current: {
        ...page2View.current,
        revision: REV_A2,
      },
    };
    invoke.mockResolvedValueOnce(badRemovePage2);
    await expect(
      port.removeIndex({
        projectId: PROJ_A_ID,
        itemId: page3Items[0].id,
        revision: REV_A1,
      }),
    ).rejects.toThrow();

    const goodRemovePage1 = {
      ...page1View,
      removedItemId: page3Items[0].id,
      historyPage: { offset: 0, total: 1039, limit: 500 as const },
      current: {
        ...page1View.current,
        revision: REV_A2,
      },
    };
    invoke.mockResolvedValueOnce(goodRemovePage1);
    await expect(
      port.removeIndex({
        projectId: PROJ_A_ID,
        itemId: page3Items[0].id,
        revision: REV_A1,
      }),
    ).resolves.toEqual(goodRemovePage1);
  });
});
