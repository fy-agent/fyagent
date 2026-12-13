import { QueryClient } from "@tanstack/react-query";
import { expect, it, describe } from "vitest";
import {
  reconcileTargetAuthority,
  confirmReviewedTarget,
} from "@/pages/models/writeReconcile";
import type {
  BlockedModelTargetId,
  BlockedWriteRecord,
} from "@/pages/models/writeReceipts";
import { createBrowserFeaturePorts } from "@/shared/platform/browser/features";
const targets = [
  "omp",
  "opencode",
  "claude",
  "codex",
  "grokbuild",
  "workbuddy",
] as const;
function fixture(target: BlockedModelTargetId) {
  const ports = createBrowserFeaturePorts();
  const client = new QueryClient({
    defaultOptions: { queries: { retry: false } },
  });
  let folder = "a",
    version = "b",
    unreadable = false;
  const paths = (dir: string) => {
    if (target === "omp") return [dir + "/models.yml", dir + "/config.yml"];
    if (target === "opencode") return [dir + "/opencode.json"];
    if (target === "workbuddy") return [dir + "/models.json"];
    return [dir + (target === "claude" ? "/settings.json" : "/config.toml")];
  };
  const revision = () => {
    if (unreadable) throw new Error("synthetic");
    return version.repeat(64);
  };
  const record: BlockedWriteRecord = {
    target,
    outcome: "rollback_failed",
    beforeRevision:
      target === "omp" ? "a".repeat(64) + "|" + "c".repeat(64) : "a".repeat(64),
    paths: paths("a"),
  };
  ports.providers.getSummary = async (app) => ({
    providers: {},
    currentId: "",
    writeTargets: [
      {
        path: paths(folder)[0]!,
        backupPath: paths(folder)[0] + ".fyagent.backup",
        exists: true,
      },
    ],
    live: {
      target: app,
      state: "not_configured",
      exists: true,
      connection: null,
    },
    // Simulate the native inclusion of the display path in the opaque tag.
    recoveryRevision: folder === "a" ? revision() : "e".repeat(64),
  });
  ports.ompModels.readConfig = async () => ({
    profile: folder,
    modelsPath: paths(folder)[0]!,
    configPath: paths(folder)[1]!,
    modelsRevision: revision(),
    configRevision: "c".repeat(64),
    providers: [],
    defaultModel: null,
    modelsFileStatus: "ok",
    configFileStatus: "ok",
  });
  ports.opencodeModels.getSnapshot = async () => ({
    path: paths(folder)[0]!,
    backupPath: paths(folder)[0] + ".backup",
    exists: true,
    providers: [],
    revision: revision(),
  });
  ports.workbuddy.getStatus = async () => ({
    path: paths(folder)[0]!,
    backupPath: paths(folder)[0] + ".backup",
    exists: true,
    modelCount: 0,
    revision: revision(),
    backupExists: false,
    format: "objectRoot",
  });
  ports.workbuddy.getModelIds = async () => ({ ids: [], revision: revision() });
  const inspect = () => reconcileTargetAuthority(ports, client, target, record);
  const confirm = (review: Awaited<ReturnType<typeof inspect>>) =>
    confirmReviewedTarget(ports, client, target, record, review);
  return {
    inspect,
    confirm,
    drift: () => {
      version = "d";
    },
    move: () => {
      folder = "b";
    },
    fail: () => {
      unreadable = true;
    },
  };
}
describe.each(targets)("500B %s", (target) => {
  it("同路径同版本两次检查可确认且不可复用", async () => {
    const x = fixture(target),
      review = await x.inspect();
    expect(review.requiresExplicitConfirm).toBe(true);
    expect((await x.confirm(review)).ok).toBe(true);
    expect((await x.confirm(review)).ok).toBe(false);
  });
  it("确认时版本变化拒绝", async () => {
    const x = fixture(target),
      review = await x.inspect();
    x.drift();
    expect((await x.confirm(review)).ok).toBe(false);
  });
  it("确认时读失败拒绝", async () => {
    const x = fixture(target),
      review = await x.inspect();
    x.fail();
    expect((await x.confirm(review)).ok).toBe(false);
  });
  it("两次检查之间换了路径，不能确认", async () => {
    const x = fixture(target),
      review = await x.inspect();
    x.move();
    expect((await x.confirm(review)).ok).toBe(false);
  });
  it("首次检查之前已非原目标，不能以新文件两次读到相同内容解除原目标限制", async () => {
    const x = fixture(target);
    x.move();
    const review = await x.inspect();
    expect((await x.confirm(review)).ok).toBe(false);
  });
});
