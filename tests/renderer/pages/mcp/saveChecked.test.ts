import { describe, expect, it, vi } from "vitest";

import { sameSavedServer, saveNewServers } from "@/pages/mcp/saveChecked";
import type { McpPort } from "@/shared/features/ports";
import { createMcpAssignments, type McpServer } from "@/shared/features/types";
import { createBrowserFeaturePorts } from "@/shared/platform/browser/features";

function serverFixture(
  id: string,
  name: string,
  overrides: Partial<McpServer> = {},
): McpServer {
  return {
    id,
    name,
    apps: createMcpAssignments(["codex"]),
    server: { type: "stdio", command: "npx", args: ["-y", `@demo/${id}`] },
    ...overrides,
  };
}

function createPort(initial: Record<string, McpServer> = {}) {
  const store: Record<string, McpServer> = structuredClone(initial);
  const port: McpPort = createBrowserFeaturePorts().mcp;
  const getAll = vi.fn(async () => structuredClone(store));
  const create = vi.fn(async (server: McpServer) => {
    store[server.id] = structuredClone(server);
  });
  const upsert = vi.fn(async () => undefined);
  port.getAll = getAll;
  port.create = create;
  port.upsert = upsert;
  return { store, port, getAll, create, upsert };
}

describe("saveChecked", () => {
  it("stops on the first create failure while recording only earlier confirmed ids", async () => {
    const first = serverFixture("first", "First MCP");
    const second = serverFixture("second", "Second MCP");
    const third = serverFixture("third", "Third MCP");
    const { store, port, create, upsert } = createPort();
    create.mockImplementation(async (server: McpServer) => {
      if (server.id === "second") {
        throw new Error("write failed on second");
      }
      store[server.id] = structuredClone(server);
    });

    const confirmedIds: string[] = [];
    await expect(
      saveNewServers(port, [first, second, third], confirmedIds),
    ).rejects.toThrow("write failed on second");

    expect(confirmedIds).toEqual(["first"]);
    expect(create.mock.calls.map(([server]) => server.id)).toEqual([
      "first",
      "second",
    ]);
    expect(upsert).not.toHaveBeenCalled();
    expect(Object.keys(store)).toEqual(["first"]);
  });

  it("rejects the whole batch before any create when an id or name collides with existing or batch items", async () => {
    const existing = serverFixture("existing", "Docs Server");
    const fresh = serverFixture("fresh", "Fresh MCP");

    for (const duplicate of [
      serverFixture(" EXISTING ", "Other Name"),
      serverFixture("new-id", "  ｄｏｃｓ server "),
      serverFixture("   ", "Blank Id"),
      serverFixture("blank-name", "   "),
    ]) {
      const { port, create, upsert } = createPort({ existing });
      const confirmedIds: string[] = [];
      await expect(
        saveNewServers(port, [fresh, duplicate], confirmedIds),
      ).rejects.toThrow("已有同名服务，请核对后再添加");
      expect(create).not.toHaveBeenCalled();
      expect(upsert).not.toHaveBeenCalled();
      expect(confirmedIds).toEqual([]);
    }

    const batchDup = createPort();
    const batchConfirmed: string[] = [];
    await expect(
      saveNewServers(
        batchDup.port,
        [
          serverFixture("alpha", "Alpha MCP"),
          serverFixture("beta", "ａｌｐｈａ mcp"),
        ],
        batchConfirmed,
      ),
    ).rejects.toThrow("已有同名服务，请核对后再添加");
    expect(batchDup.create).not.toHaveBeenCalled();
    expect(batchConfirmed).toEqual([]);
  });

  it("reads back earlier confirmed items on retry without re-sending create for them", async () => {
    const first = serverFixture("first", "First MCP");
    const second = serverFixture("second", "Second MCP");
    const { store, port, getAll, create } = createPort();
    let failSecondOnce = true;
    create.mockImplementation(async (server: McpServer) => {
      if (server.id === "second" && failSecondOnce) {
        failSecondOnce = false;
        throw new Error("transient failure on second");
      }
      store[server.id] = structuredClone(server);
    });

    const firstAttemptConfirmed: string[] = [];
    await expect(
      saveNewServers(port, [first, second], firstAttemptConfirmed),
    ).rejects.toThrow("transient failure on second");
    expect(firstAttemptConfirmed).toEqual(["first"]);

    // Retrying only unconfirmed items reads back `first` and creates only `second`.
    const retryConfirmed: string[] = [];
    const remaining = [first, second].filter(
      (item) => !firstAttemptConfirmed.includes(item.id),
    );
    await saveNewServers(port, remaining, retryConfirmed);
    expect(retryConfirmed).toEqual(["second"]);
    expect(create.mock.calls.map(([server]) => server.id)).toEqual([
      "first",
      "second",
      "second",
    ]);
    expect(getAll).toHaveBeenCalled();

    // Even if a stale retry mistakenly re-submits an earlier persisted item,
    // readback rejects it before re-sending `port.create`.
    const staleConfirmed: string[] = [];
    await expect(
      saveNewServers(
        port,
        [first, serverFixture("third", "Third")],
        staleConfirmed,
      ),
    ).rejects.toThrow("已有同名服务，请核对后再添加");
    expect(staleConfirmed).toEqual([]);
    expect(create).toHaveBeenCalledTimes(3);

    // If an earlier attempt persisted on the backend before a transient readback
    // failure, a later retry observes it on readback instead of re-sending create.
    const transient = createPort();
    let reads = 0;
    transient.getAll.mockImplementation(async () => {
      reads += 1;
      if (reads === 2) throw new Error("temporary read failure");
      return structuredClone(transient.store);
    });
    const transientConfirmed: string[] = [];
    await expect(
      saveNewServers(transient.port, [first], transientConfirmed),
    ).rejects.toThrow("temporary read failure");
    expect(transientConfirmed).toEqual([]);
    expect(transient.create).toHaveBeenCalledTimes(1);

    await expect(
      saveNewServers(transient.port, [first], transientConfirmed),
    ).rejects.toThrow("已有同名服务，请核对后再添加");
    expect(transient.create).toHaveBeenCalledTimes(1);
  });

  it("never reports success when post-create readback loses, throws, or mutates the saved server", async () => {
    const first = serverFixture("first", "First MCP", {
      description: "Desc",
      tags: ["one"],
    });
    const second = serverFixture("second", "Second MCP");

    // 1. Missing entry on readback stops before creating subsequent items.
    const missing = createPort();
    missing.create.mockResolvedValue(undefined);
    const missingConfirmed: string[] = [];
    await expect(
      saveNewServers(missing.port, [first, second], missingConfirmed),
    ).rejects.toThrow("无法核对保存结果，请先检查管理列表");
    expect(missingConfirmed).toEqual([]);
    expect(missing.create.mock.calls.map(([server]) => server.id)).toEqual([
      "first",
    ]);

    // 2. Throwing readback never confirms the server.
    const throwing = createPort();
    let reads = 0;
    throwing.getAll.mockImplementation(async () => {
      reads += 1;
      if (reads === 1) return {};
      throw new Error("readback lost");
    });
    const throwingConfirmed: string[] = [];
    await expect(
      saveNewServers(throwing.port, [first], throwingConfirmed),
    ).rejects.toThrow("readback lost");
    expect(throwingConfirmed).toEqual([]);

    // 3. Mutated readback (target or spec mismatch) fails verification.
    const drifted = createPort();
    drifted.create.mockImplementation(async (server: McpServer) => {
      drifted.store[server.id] = {
        ...structuredClone(server),
        apps: createMcpAssignments(["claude"]),
      };
    });
    const driftedConfirmed: string[] = [];
    await expect(
      saveNewServers(drifted.port, [first], driftedConfirmed),
    ).rejects.toThrow("无法核对保存结果，请先检查管理列表");
    expect(driftedConfirmed).toEqual([]);

    expect(
      sameSavedServer(first, {
        ...structuredClone(first),
        apps: { ...first.apps, gemini: true },
        docs: "",
        homepage: "",
      }),
    ).toBe(true);
    expect(
      sameSavedServer(first, {
        ...structuredClone(first),
        server: { type: "stdio", command: "node" },
      }),
    ).toBe(false);
    expect(
      sameSavedServer(first, {
        ...structuredClone(first),
        tags: ["two"],
      }),
    ).toBe(false);
  });
});
