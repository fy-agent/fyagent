import { expect, it, vi } from "vitest";
import { listChangeSnapshots } from "@/shared/platform/tauri/feature-ports/changeSnapshots";

const { invoke } = vi.hoisted(() => ({ invoke: vi.fn() }));
vi.mock("@tauri-apps/api/core", () => ({ invoke }));

it("keeps history compatible and displays only complete, unambiguous changes to listed paths", async () => {
  const path = "~/.codex/config.toml";
  const item = {
    snapshotId: "11111111-1111-4111-8111-111111111111",
    actionType: "model_save",
    summary: "保存配置",
    createdAt: "2026-01-01",
    apps: ["codex"],
    canUndo: true,
    undoneAt: null,
    affectedPaths: [path],
  };
  const kind = "updated";
  const valid = { ...item, fileChanges: [{ path, kind }] };
  invoke.mockResolvedValueOnce([item, valid]);
  expect(await listChangeSnapshots()).toEqual([item, valid]);
  for (const fileChanges of [
    [{}],
    null,
    true,
    [{ path, kind: "raw" }],
    [{ path: "private-sentinel", kind }],
    [{ path, kind, before: "private-sentinel" }],
    [
      { path, kind },
      { path, kind: "removed" },
    ],
  ]) {
    invoke.mockResolvedValueOnce([{ ...item, fileChanges }]);
    expect(await listChangeSnapshots()).toEqual([item]);
  }
});
