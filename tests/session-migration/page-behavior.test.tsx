import {
  fireEvent,
  render,
  screen,
  waitFor,
  within,
} from "@testing-library/react";
import userEvent, { type UserEvent } from "@testing-library/user-event";
import { MemoryRouter } from "react-router-dom";
import { describe, expect, it, vi } from "vitest";

import { SessionsPage } from "@/pages/sessions/Page";
import { FeatureProvider } from "@/shared/features/provider";
import {
  migratableSessionSchema,
  restoreAttemptSchema,
  sessionPackageSchema,
  type LocalProviderProbe,
  type MigratableSession,
  type RestoreAttempt,
  type RestoreRequest,
  type RestoreStage,
  type SessionMeta,
} from "@/shared/features/session-migration";
import { createBrowserFeaturePorts } from "@/shared/platform/browser/features";
import { restoreAttemptSample, sessionPackageSample } from "./samples";

vi.mock("@/shared/platform/runtime", () => ({
  detectRuntime: () => ({ isNative: true }),
}));

const sourceA = "/isolated/source-a.jsonl";
const sourceB = "/isolated/source-b.jsonl";

function sourceSession(
  providerId: string,
  sessionId: string,
  sourcePath: string,
  title: string,
): SessionMeta {
  return {
    providerId,
    sessionId,
    sourcePath,
    title,
    projectDir: "/tmp/current-workspace",
  };
}

function migrationPreview(
  providerId: string,
  sessionId: string,
  sourceIndex: number,
): MigratableSession {
  const raw = structuredClone(sessionPackageSample());
  const session = (raw.sessions as Array<Record<string, unknown>>)[0];
  const origin = session.origin as Record<string, unknown>;
  session.snapshotId = `fys1:${String(sourceIndex).repeat(64)}`;
  session.contentDigest = `fyc1:${String(sourceIndex + 2).repeat(64)}`;
  session.title = `预览 ${sessionId}`;
  origin.originId = `origin-${sessionId}`;
  origin.providerId = providerId;
  origin.sessionId = sessionId;
  return migratableSessionSchema.parse(session);
}

function pagePorts({
  preview,
}: {
  preview: (
    providerId: string,
    sourcePath: string,
  ) => Promise<MigratableSession>;
}) {
  const sessions = [
    sourceSession("codex", "session-a", sourceA, "来源 A"),
    sourceSession("codex", "session-b", sourceB, "来源 B"),
  ];
  const ports = createBrowserFeaturePorts();
  ports.sessions.listSessions = vi.fn(async () => sessions);
  ports.sessions.getSessionMessages = vi.fn(async () => []);
  ports.sessions.previewSessionMigration = vi.fn(preview);
  ports.sessions.listRestoreAttempts = vi.fn(async () => []);
  ports.sessions.probeLocalProvider = vi.fn(async (providerId) => ({
    providerId,
    installed: true,
    detectedVersion: providerId === "codex" ? "0.154.0" : "0.0.0",
    extractionSupported: providerId === "codex",
    writeSupported: false,
    reasonCode: "providerVersionUnsupported",
  }));
  ports.sessions.getReleaseCapabilityMatrix = vi.fn(async () => []);
  ports.sessions.exportSessionPackage = vi.fn(async (_items, targetPath) => ({
    path: targetPath,
    sessionCount: 2,
    byteLen: 512,
    packageFileDigest: "a".repeat(64),
  }));
  ports.sessions.pickExportPath = vi.fn(async () => "/tmp/frozen-export.json");
  return ports;
}

function renderPage(ports: ReturnType<typeof pagePorts>) {
  return render(
    <MemoryRouter>
      <FeatureProvider ports={ports}>
        <SessionsPage />
      </FeatureProvider>
    </MemoryRouter>,
  );
}

async function migrationMenu(user: UserEvent, name: RegExp) {
  await user.click(screen.getByRole("button", { name: "会话迁移" }));
  await user.click(await screen.findByRole("button", { name }));
}

async function selectBothSessions(user: ReturnType<typeof userEvent.setup>) {
  await screen.findByText("来源 A", {
    exact: true,
    selector: ".fy-thread-name",
  });
  await migrationMenu(user, /导出会话/u);
  await user.click(await screen.findByRole("checkbox", { name: /选择项目/u }));
}

function configureSupportedImport(
  ports: ReturnType<typeof pagePorts>,
  attempts: RestoreAttempt[],
) {
  ports.sessions.probeLocalProvider = vi.fn(async (providerId) => ({
    providerId,
    installed: true,
    detectedVersion: providerId === "codex" ? "0.154.0" : "0.0.0",
    extractionSupported: providerId === "codex",
    writeSupported: providerId === "codex",
    reasonCode:
      providerId === "codex" ? undefined : "providerVersionUnsupported",
  }));
  ports.sessions.pickPackageFile = vi.fn(async () => "/tmp/package.json");
  ports.sessions.readSessionPackage = vi.fn(async () => ({
    package: sessionPackageSchema.parse(sessionPackageSample()),
    attempts: [],
  }));
  ports.sessions.restoreSessionPackage = vi.fn(async () => attempts);
}

async function readPageImport(user: UserEvent) {
  const dialog = await screen.findByRole("dialog");
  await user.click(within(dialog).getByRole("button", { name: "选择文件" }));
  await user.click(within(dialog).getByRole("button", { name: "解析会话包" }));
  await within(dialog).findByText("会话包解析成功", { exact: true });
  return dialog;
}

async function executePageImport(user: UserEvent) {
  await migrationMenu(user, /导入会话/u);
  const dialog = await readPageImport(user);
  const restore = within(dialog).getByRole("button", {
    name: "确认恢复至目标软件",
  });
  await waitFor(() => expect(restore).toBeEnabled());
  await user.click(restore);
  return dialog;
}

describe("session migration page batch export behavior", () => {
  it("previews every frozen selection and exports that same set", async () => {
    const user = userEvent.setup();
    const previews = new Map([
      [sourceA, migrationPreview("codex", "session-a", 1)],
      [sourceB, migrationPreview("codex", "session-b", 2)],
    ]);
    const ports = pagePorts({
      preview: async (_providerId, sourcePath) => {
        const result = previews.get(sourcePath);
        if (!result) throw new Error(`unexpected source: ${sourcePath}`);
        return result;
      },
    });
    renderPage(ports);

    await selectBothSessions(user);
    vi.mocked(ports.sessions.previewSessionMigration).mockClear();
    await user.click(screen.getByRole("button", { name: "预览导出（2）" }));

    await waitFor(() => {
      expect(ports.sessions.previewSessionMigration).toHaveBeenCalledWith(
        "codex",
        sourceA,
      );
      expect(ports.sessions.previewSessionMigration).toHaveBeenCalledWith(
        "codex",
        sourceB,
      );
    });

    const dialog = await screen.findByRole("dialog");
    expect(within(dialog).getByText(/2 条会话，共/)).toBeVisible();
    const picker = within(dialog).getByRole("combobox", {
      name: "选择预览会话",
    });
    expect(within(picker).getAllByRole("option")).toHaveLength(2);
    await user.selectOptions(picker, "1");
    expect(picker).toHaveValue("1");
    expect(within(dialog).getByText(/预览 session-b/)).toBeInTheDocument();

    // Mutating the live page selection after the preview opened must not alter
    // the set that the user reviewed and is about to export.
    fireEvent.click(
      screen.getByText("来源 B", { selector: ".fy-thread-name" }),
    );

    await user.click(
      within(dialog).getByRole("button", { name: "选择保存位置" }),
    );
    await user.click(
      within(dialog).getByRole("button", { name: "确认导出迁移包" }),
    );

    await waitFor(() =>
      expect(ports.sessions.exportSessionPackage).toHaveBeenCalledTimes(1),
    );
    const [items, targetPath] = vi.mocked(ports.sessions.exportSessionPackage)
      .mock.calls[0];
    expect(items).toEqual([
      { providerId: "codex", sourcePath: sourceA },
      { providerId: "codex", sourcePath: sourceB },
    ]);
    expect(targetPath).toBe("/tmp/frozen-export.json");
  });

  it("blocks the whole batch and names the session whose preview fails", async () => {
    const user = userEvent.setup();
    const ports = pagePorts({
      preview: async (_providerId, sourcePath) => {
        if (sourcePath === sourceB) {
          throw {
            code: "finalAnswerIndeterminate",
            detail: { seq: 4, reason: "private source" },
          };
        }
        return migrationPreview("codex", "session-a", 1);
      },
    });
    renderPage(ports);

    await selectBothSessions(user);
    await user.click(screen.getByRole("button", { name: "预览导出（2）" }));

    const alert = await screen.findByRole("alert");
    expect(within(alert).getByText(/来源 B/u)).toBeVisible();
    expect(
      within(alert).getByText(/无法确定最终答复，已阻止整包导出/u),
    ).toBeVisible();
    expect(
      screen.queryByRole("button", { name: "确认导出迁移包" }),
    ).not.toBeInTheDocument();
    expect(ports.sessions.exportSessionPackage).not.toHaveBeenCalled();
  });

  it("refreshes Codex readiness on toolbar and shortcut openings without using cached permission", async () => {
    const user = userEvent.setup();
    const ports = pagePorts({
      preview: async () => migrationPreview("codex", "session-a", 1),
    });
    configureSupportedImport(ports, []);
    const codex = (ready: boolean): LocalProviderProbe => ({
      providerId: "codex",
      installed: true,
      detectedVersion: "0.154.0",
      extractionSupported: true,
      writeSupported: ready,
      reasonCode: ready ? undefined : "targetStoreUnidentified",
    });
    let finishToolbar!: (probe: LocalProviderProbe) => void;
    let finishShortcut!: (probe: LocalProviderProbe) => void;
    const toolbar = new Promise<LocalProviderProbe>((resolve) => {
      finishToolbar = resolve;
    });
    const shortcut = new Promise<LocalProviderProbe>((resolve) => {
      finishShortcut = resolve;
    });
    const otherProbe = ports.sessions.probeLocalProvider;
    const nextCodexProbe = vi
      .fn<() => Promise<LocalProviderProbe>>()
      .mockResolvedValueOnce(codex(true))
      .mockReturnValueOnce(toolbar)
      .mockReturnValueOnce(shortcut)
      .mockResolvedValue(codex(true));
    ports.sessions.probeLocalProvider = vi.fn((provider) =>
      provider === "codex" ? nextCodexProbe() : otherProbe(provider),
    );
    renderPage(ports);
    await screen.findByText("来源 A", {
      exact: true,
      selector: ".fy-thread-name",
    });
    await waitFor(() => expect(nextCodexProbe).toHaveBeenCalledTimes(1));

    await migrationMenu(user, /导入会话/u);
    const first = within(await readPageImport(user));
    const restore = { name: "确认恢复至目标软件" };
    expect(first.getByRole("button", restore)).toBeDisabled();
    expect(first.getByText(/正在重新核验/u)).toBeVisible();
    finishToolbar(codex(false));
    expect(await first.findByText(/启动 Codex，完成首次初始化/u)).toBeVisible();
    expect(first.getByRole("button", restore)).toBeDisabled();

    await user.keyboard("{Escape}");
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
    await user.keyboard("{Control>}i{/Control}");
    const reopened = within(await readPageImport(user));
    expect(reopened.getByRole("button", restore)).toBeDisabled();
    expect(nextCodexProbe).toHaveBeenCalledTimes(3);
    finishShortcut(codex(true));
    await waitFor(() =>
      expect(reopened.getByRole("button", restore)).toBeEnabled(),
    );
    expect(ports.sessions.restoreSessionPackage).not.toHaveBeenCalled();
  });

  it("retains a rejected restore across page dialog reopen and retries only its reconciled binding", async () => {
    const user = userEvent.setup();
    const ports = pagePorts({
      preview: async () => migrationPreview("codex", "session-a", 1),
    });
    configureSupportedImport(ports, []);
    const restore = vi
      .fn<(request: RestoreRequest) => Promise<RestoreAttempt[]>>()
      .mockRejectedValueOnce(new Error("IPC timeout"))
      .mockResolvedValueOnce([]);
    ports.sessions.restoreSessionPackage = restore;
    ports.sessions.reconcileRestoreAttempts = vi.fn(async () => []);
    renderPage(ports);
    await screen.findByText("来源 A", {
      exact: true,
      selector: ".fy-thread-name",
    });

    const dialog = await executePageImport(user);
    expect(
      await within(dialog).findByText("目标恢复调用 · 未收到完整结果"),
    ).toBeVisible();
    const [request] = restore.mock.calls[0];
    await user.keyboard("{Escape}");
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
    await migrationMenu(user, /导入会话/u);
    const reopened = within(await screen.findByRole("dialog"));
    const confirm = reopened.getByRole("button", {
      name: "确认恢复至目标软件",
    });
    expect(confirm).toBeDisabled();
    expect(reopened.getByLabelText("绑定目标机器工作区目录：")).toBeDisabled();
    expect(restore).toHaveBeenCalledTimes(1);

    const review = reopened.getByRole("button", { name: "重新核对导入结果" });
    await user.click(review);
    await waitFor(() => expect(review).toBeEnabled());
    expect(
      reopened.queryByRole("button", { name: "重试同一恢复" }),
    ).not.toBeInTheDocument();
    expect(confirm).toBeDisabled();
    vi.mocked(ports.sessions.listRestoreAttempts).mockResolvedValue([
      restoreAttemptSchema.parse(
        restoreAttemptSample({
          requestId: request.requestId,
          targetWorkspace: request.targetWorkspace,
          stage: "failed",
        }),
      ),
    ]);
    await user.click(review);
    const retry = await reopened.findByRole("button", { name: "重试同一恢复" });
    await waitFor(() => expect(retry).toBeEnabled());
    await user.click(retry);
    expect(restore).toHaveBeenCalledTimes(2);
    expect(restore).toHaveBeenLastCalledWith(request);
  });

  it("does not emit a success toast for an ambiguous restore result", async () => {
    const user = userEvent.setup();
    const ports = pagePorts({
      preview: async (_providerId, sourcePath) =>
        migrationPreview(
          "codex",
          sourcePath === sourceA ? "session-a" : "session-b",
          sourcePath === sourceA ? 1 : 2,
        ),
    });
    configureSupportedImport(ports, [
      restoreAttemptSchema.parse(restoreAttemptSample({ stage: "ambiguous" })),
    ]);
    renderPage(ports);
    await screen.findByText("来源 A", {
      exact: true,
      selector: ".fy-thread-name",
    });

    const dialog = await executePageImport(user);

    expect(
      await within(dialog).findByText("恢复操作待确认", { exact: true }),
    ).toBeVisible();
    expect(
      screen.queryByText("会话恢复写入完成", { exact: true }),
    ).not.toBeInTheDocument();
  });

  it("does not emit a success toast when restore returns no receipts", async () => {
    const user = userEvent.setup();
    const ports = pagePorts({
      preview: async () => migrationPreview("codex", "session-a", 1),
    });
    configureSupportedImport(ports, []);
    renderPage(ports);
    await screen.findByText("来源 A", {
      exact: true,
      selector: ".fy-thread-name",
    });

    const dialog = await executePageImport(user);
    expect(
      await within(dialog).findByText("暂无导入记录", { exact: true }),
    ).toBeVisible();
    expect(
      screen.queryByText("会话恢复写入完成", { exact: true }),
    ).not.toBeInTheDocument();
  });

  it.each(["nativeReadbackVerified", "nativeWritten"] as const)(
    "does not emit a global success toast when only a subset of selected snapshots returns (%s)",
    async (initialStage) => {
      const user = userEvent.setup();
      const ports = pagePorts({
        preview: async () => migrationPreview("codex", "session-a", 1),
      });
      const basePkg = sessionPackageSchema.parse(sessionPackageSample());
      const secondSnapshotId = `fys1:${"2".repeat(64)}`;
      const twoSessionPackage = sessionPackageSchema.parse({
        ...basePkg,
        sessions: [
          basePkg.sessions[0],
          {
            ...basePkg.sessions[0],
            snapshotId: secondSnapshotId,
            origin: {
              ...basePkg.sessions[0].origin,
              originId: "22222222-2222-4222-8222-222222222222",
              sessionId: "session-b",
            },
          },
        ],
      });
      const returnedAttempt = restoreAttemptSchema.parse(
        restoreAttemptSample({
          snapshotId: basePkg.sessions[0].snapshotId,
          stage: initialStage,
        }),
      );
      configureSupportedImport(ports, [returnedAttempt]);
      ports.sessions.readSessionPackage = vi.fn(async () => ({
        package: twoSessionPackage,
        attempts: [],
      }));
      ports.sessions.verifyNativeReadback = vi.fn(async () =>
        restoreAttemptSchema.parse({
          ...returnedAttempt,
          stage: "nativeReadbackVerified",
        }),
      );

      renderPage(ports);
      await screen.findByText("来源 A", {
        exact: true,
        selector: ".fy-thread-name",
      });

      const dialog = await executePageImport(user);
      expect(
        await within(dialog).findByText("尚未收到完整导入结果", {
          exact: true,
        }),
      ).toBeVisible();
      expect(screen.queryByText(/已确认保存/u)).not.toBeInTheDocument();
      expect(
        screen.queryByText("已恢复到 Codex", {
          exact: true,
          selector: ":not(.fy-attempt-stage-pill)",
        }),
      ).not.toBeInTheDocument();
    },
  );

  it("aligns page failure toast retry guidance with retryable batch state and isolates previous package requests across packages", async () => {
    const user = userEvent.setup();
    const ports = pagePorts({
      preview: async () => migrationPreview("codex", "session-a", 1),
    });
    const basePkg = sessionPackageSchema.parse(sessionPackageSample());
    const pkgA = sessionPackageSchema.parse({
      ...basePkg,
      sessions: [
        basePkg.sessions[0],
        {
          ...basePkg.sessions[0],
          snapshotId: `fys1:${"2".repeat(64)}`,
          origin: {
            ...basePkg.sessions[0].origin,
            originId: "22222222-2222-4222-8222-222222222222",
            sessionId: "session-b",
          },
        },
      ],
    });
    const pkgBSnapshot1 = `fys1:${"3".repeat(64)}`;
    const pkgBSnapshot2 = `fys1:${"4".repeat(64)}`;
    const pkgBAttempt = restoreAttemptSchema.parse(
      restoreAttemptSample({
        attemptId: "bbbbbbbb-bbbb-4bbb-8bbb-bbbbbbbbbbb1",
        requestId: "bbbbbbbb-bbbb-4bbb-8bbb-bbbbbbbbbbb2",
        snapshotId: pkgBSnapshot1,
        stage: "nativeWritten",
      }),
    );
    const pkgB = sessionPackageSchema.parse({
      ...basePkg,
      sessions: [
        {
          ...basePkg.sessions[0],
          snapshotId: pkgBSnapshot1,
          origin: {
            ...basePkg.sessions[0].origin,
            originId: "33333333-3333-4333-8333-333333333333",
            sessionId: "session-c",
          },
        },
        {
          ...basePkg.sessions[0],
          snapshotId: pkgBSnapshot2,
          origin: {
            ...basePkg.sessions[0].origin,
            originId: "44444444-4444-4444-8444-444444444444",
            sessionId: "session-d",
          },
        },
      ],
    });

    configureSupportedImport(ports, []);
    let currentPkg: "A" | "B" = "A";
    ports.sessions.readSessionPackage = vi.fn(async () =>
      currentPkg === "A"
        ? { package: pkgA, attempts: [] }
        : { package: pkgB, attempts: [pkgBAttempt] },
    );
    let restoreCall = 0;
    ports.sessions.restoreSessionPackage = vi.fn(
      async (request: {
        snapshotIds: string[];
        requestId: string;
        targetWorkspace: string;
      }) => {
        restoreCall += 1;
        return request.snapshotIds.map((snapshotId: string, idx: number) =>
          restoreAttemptSchema.parse(
            restoreAttemptSample({
              attemptId: `11111111-1111-4111-8111-0000000000${restoreCall}${idx}`,
              requestId: request.requestId,
              snapshotId,
              targetWorkspace: request.targetWorkspace,
              stage: restoreCall === 1 ? "failed" : "nativeReadbackVerified",
            }),
          ),
        );
      },
    );
    ports.sessions.reconcileRestoreAttempts = vi.fn(async () => [pkgBAttempt]);
    ports.sessions.listRestoreAttempts = vi.fn(async () => [pkgBAttempt]);
    ports.sessions.verifyNativeReadback = vi.fn(async () =>
      restoreAttemptSchema.parse({
        ...pkgBAttempt,
        stage: "nativeReadbackVerified",
      }),
    );

    renderPage(ports);
    await screen.findByText("来源 A", {
      exact: true,
      selector: ".fy-thread-name",
    });

    // 1) Package A first fails cleanly on all selected items -> both dialog & page toast show retryable copy
    const dialogA = await executePageImport(user);
    const matches = await screen.findAllByText(
      "所选会话均未写入目标位置，可直接点击「重试同一恢复」重新执行。",
      { exact: true },
    );
    expect(matches.length).toBeGreaterThanOrEqual(2);
    expect(screen.queryByText(/不要重新提交整个批次/u)).not.toBeInTheDocument();

    // Retry Package A to clean completion, then close dialog
    await user.click(
      within(dialogA).getByRole("button", { name: "重试同一恢复" }),
    );
    await screen.findByText(/已确认保存 2 个会话/u);
    await user.click(within(dialogA).getByRole("button", { name: "完成" }));
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());

    // 2) Switch to Package B (which already has 1 pending nativeWritten attempt) and reconcile/verify it
    currentPkg = "B";
    await migrationMenu(user, /导入会话/u);
    const dialogB = await screen.findByRole("dialog");
    await user.click(within(dialogB).getByRole("button", { name: "选择文件" }));
    await user.click(
      within(dialogB).getByRole("button", { name: "解析会话包" }),
    );
    await within(dialogB).findByText("已写入，历史待核对", { exact: true });
    await user.click(
      within(dialogB).getByRole("button", { name: "重新核对导入结果" }),
    );
    expect(await screen.findByText(/已确认保存 1 个会话/u)).toBeVisible();
  });

  it("clears stale retryable page toasts immediately on retry start/loss and resets frozenRequest when switching packages inside the same open dialog with direct-verified reconciliation", async () => {
    const user = userEvent.setup();
    const ports = pagePorts({
      preview: async () => migrationPreview("codex", "session-a", 1),
    });
    const basePkg = sessionPackageSchema.parse(sessionPackageSample());
    const pkgA = sessionPackageSchema.parse({
      ...basePkg,
      sessions: [
        basePkg.sessions[0],
        {
          ...basePkg.sessions[0],
          snapshotId: `fys1:${"5".repeat(64)}`,
          origin: {
            ...basePkg.sessions[0].origin,
            originId: "55555555-5555-4555-8555-555555555555",
            sessionId: "session-e",
          },
        },
      ],
    });
    const pkgBSnapshot = `fys1:${"6".repeat(64)}`;
    const pkgBAttemptPending = restoreAttemptSchema.parse(
      restoreAttemptSample({
        attemptId: "cccccccc-cccc-4ccc-8ccc-ccccccccccc1",
        requestId: "cccccccc-cccc-4ccc-8ccc-ccccccccccc2",
        snapshotId: pkgBSnapshot,
        stage: "needsReconciliation",
      }),
    );
    const pkgBAttemptVerified = restoreAttemptSchema.parse({
      ...pkgBAttemptPending,
      stage: "nativeReadbackVerified",
    });
    const pkgB = sessionPackageSchema.parse({
      ...basePkg,
      sessions: [
        {
          ...basePkg.sessions[0],
          snapshotId: pkgBSnapshot,
          origin: {
            ...basePkg.sessions[0].origin,
            originId: "66666666-6666-4666-8666-666666666666",
            sessionId: "session-f",
          },
        },
      ],
    });

    configureSupportedImport(ports, []);
    let currentPkg: "A" | "B" = "A";
    ports.sessions.pickPackageFile = vi.fn(async () =>
      currentPkg === "A" ? "/tmp/pkg-a.json" : "/tmp/pkg-b.json",
    );
    ports.sessions.readSessionPackage = vi.fn(async () =>
      currentPkg === "A"
        ? { package: pkgA, attempts: [] }
        : { package: pkgB, attempts: [pkgBAttemptPending] },
    );

    let callCount = 0;
    let rejectRetry!: (err: Error) => void;
    ports.sessions.restoreSessionPackage = vi.fn(
      async (request: {
        snapshotIds: string[];
        requestId: string;
        targetWorkspace: string;
      }) => {
        callCount += 1;
        if (callCount === 1) {
          return request.snapshotIds.map((snapshotId: string, idx: number) =>
            restoreAttemptSchema.parse(
              restoreAttemptSample({
                attemptId: `77777777-7777-4777-8777-00000000000${idx}`,
                requestId: request.requestId,
                snapshotId,
                targetWorkspace: request.targetWorkspace,
                stage: "failed",
              }),
            ),
          );
        }
        if (callCount === 2) {
          return new Promise<RestoreAttempt[]>((_resolve, reject) => {
            rejectRetry = reject;
          });
        }
        return request.snapshotIds.map((snapshotId: string, idx: number) =>
          restoreAttemptSchema.parse(
            restoreAttemptSample({
              attemptId: `88888888-8888-4888-8888-00000000000${idx}`,
              requestId: request.requestId,
              snapshotId,
              targetWorkspace: request.targetWorkspace,
              stage: "nativeReadbackVerified",
            }),
          ),
        );
      },
    );

    let reconcileMode: "recoverA" | "verifyB" = "recoverA";
    let lastPkgARequestId = "";
    ports.sessions.reconcileRestoreAttempts = vi.fn(async () => {
      if (reconcileMode === "recoverA") {
        return pkgA.sessions.map((s, idx) =>
          restoreAttemptSchema.parse(
            restoreAttemptSample({
              attemptId: `99999999-9999-4999-8999-00000000000${idx}`,
              requestId: lastPkgARequestId,
              snapshotId: s.snapshotId,
              targetWorkspace: "/tmp/fyagent-session-migration",
              stage: "nativeReadbackVerified",
            }),
          ),
        );
      }
      return [pkgBAttemptVerified];
    });
    ports.sessions.listRestoreAttempts = vi.fn(async () =>
      reconcileMode === "recoverA"
        ? pkgA.sessions.map((s, idx) =>
            restoreAttemptSchema.parse(
              restoreAttemptSample({
                attemptId: `99999999-9999-4999-8999-00000000000${idx}`,
                requestId: lastPkgARequestId,
                snapshotId: s.snapshotId,
                targetWorkspace: "/tmp/fyagent-session-migration",
                stage: "nativeReadbackVerified",
              }),
            ),
          )
        : [pkgBAttemptVerified],
    );

    renderPage(ports);
    await screen.findByText("来源 A", {
      exact: true,
      selector: ".fy-thread-name",
    });

    // 1) Package A fails cleanly -> retryable page toast + dialog banner visible
    const dialog = await executePageImport(user);
    lastPkgARequestId = vi.mocked(ports.sessions.restoreSessionPackage).mock
      .calls[0][0].requestId;
    expect(
      (
        await screen.findAllByText(
          "所选会话均未写入目标位置，可直接点击「重试同一恢复」重新执行。",
          { exact: true },
        )
      ).length,
    ).toBeGreaterThanOrEqual(2);

    // 2) Click retry -> while in-flight ("正在写入…"), stale retryable toast/banner must disappear immediately
    await user.click(
      within(dialog).getByRole("button", { name: "重试同一恢复" }),
    );
    await within(dialog).findByRole("button", { name: "正在写入…" });
    expect(
      screen.queryByText(
        "所选会话均未写入目标位置，可直接点击「重试同一恢复」重新执行。",
        { exact: true },
      ),
    ).not.toBeInTheDocument();

    // Retry loses response -> previous "未写入" card is cleared, confirm stays disabled, and unresolved toast appears
    rejectRetry(new Error("timeout"));
    await waitFor(() =>
      expect(
        screen.getAllByText("目标恢复调用 · 未收到完整结果").length,
      ).toBeGreaterThanOrEqual(2),
    );
    expect(
      within(dialog).queryByText("本次未向目标位置写入会话记录。", {
        exact: true,
      }),
    ).not.toBeInTheDocument();
    expect(
      within(dialog).queryByRole("button", { name: "重试同一恢复" }),
    ).not.toBeInTheDocument();
    expect(
      within(dialog).getByRole("button", { name: "确认恢复至目标软件" }),
    ).toBeDisabled();

    // Reconcile Package A to verified completion (reconcile returns nativeReadbackVerified directly!)
    await user.click(
      within(dialog).getAllByRole("button", { name: "重新核对导入结果" })[0],
    );
    expect(await screen.findByText(/已确认保存 2 个会话/u)).toBeVisible();

    // 3) Stay inside the SAME dialog: click "重新配置" -> "上一步" -> select & parse Package B
    await user.click(within(dialog).getByRole("button", { name: "重新配置" }));
    await user.click(within(dialog).getByRole("button", { name: "上一步" }));
    currentPkg = "B";
    reconcileMode = "verifyB";
    await user.click(within(dialog).getByRole("button", { name: "选择文件" }));
    await user.click(
      within(dialog).getByRole("button", { name: "解析会话包" }),
    );
    await within(dialog).findByText("写入结果待核对", {
      exact: true,
      selector: "strong",
    });
    expect(
      within(dialog).queryByText("尚未收到完整导入结果", { exact: true }),
    ).not.toBeInTheDocument();

    // 4) Reconcile Package B where reconcile returns nativeReadbackVerified directly (no ranAutoVerify)
    await user.click(
      within(dialog).getByRole("button", { name: "重新核对导入结果" }),
    );
    expect(
      await within(dialog).findByText("已恢复到 Codex", {
        exact: true,
        selector: "strong",
      }),
    ).toBeVisible();
    expect(await screen.findByText(/已确认保存 1 个会话/u)).toBeVisible();
  });

  it("shows a probe failure as unknown instead of claiming not installed", async () => {
    const user = userEvent.setup();
    const ports = pagePorts({
      preview: async () => migrationPreview("codex", "session-a", 1),
    });
    ports.sessions.probeLocalProvider = vi.fn(async () => {
      throw new Error(
        JSON.stringify({
          code: "probeUnavailable",
          message: "探测服务暂时不可用",
        }),
      );
    });
    renderPage(ports);

    await screen.findByText("来源 A", {
      exact: true,
      selector: ".fy-thread-name",
    });
    await user.click(
      screen.getByText("来源 A", { exact: true, selector: ".fy-thread-name" }),
    );
    await waitFor(() =>
      expect(ports.sessions.probeLocalProvider).toHaveBeenCalled(),
    );
    expect(screen.queryByText(/探测服务暂时不可用|本地未安装/u)).toBeNull();
    expect(
      screen.queryByRole("button", { name: "查看目标启动说明" }),
    ).toBeNull();
  });

  it("prioritizes an unresolved receipt over an earlier success for the same origin", async () => {
    const user = userEvent.setup();
    const preview = migrationPreview("codex", "session-a", 1);
    const ports = pagePorts({ preview: async () => preview });
    const base = {
      origin: preview.origin,
      snapshotId: preview.snapshotId,
      targetProviderId: "codex",
      targetNativeId: undefined,
    };
    ports.sessions.listRestoreAttempts = vi.fn(async () => [
      restoreAttemptSchema.parse(
        restoreAttemptSample({
          ...base,
          attemptId: "attempt-success",
          stage: "nativeWritten",
        }),
      ),
      restoreAttemptSchema.parse(
        restoreAttemptSample({
          ...base,
          attemptId: "attempt-unresolved",
          stage: "needsReconciliation",
        }),
      ),
    ]);
    renderPage(ports);

    await screen.findByText("来源 A", {
      exact: true,
      selector: ".fy-thread-name",
    });
    await user.click(
      screen.getByText("来源 A", { exact: true, selector: ".fy-thread-name" }),
    );
    expect(
      await screen.findByText("写入结果待核对", {
        exact: true,
        selector: ".fy-status-banner-title",
      }),
    ).toBeVisible();
    expect(
      screen.queryByText("已写入目标会话 · 历史待核对", { exact: true }),
    ).not.toBeInTheDocument();
  });

  it("keeps ordinary local session view clean without diagnostics and no manual attestation form", async () => {
    const user = userEvent.setup();
    const ports = pagePorts({
      preview: async () => {
        throw { code: "extractionRuleVersionMismatch" };
      },
    });
    ports.sessions.getSessionMessages = vi.fn(async () => [
      { role: "user", content: "普通本地会话提问" },
      { role: "assistant", content: "普通本地会话回复" },
    ]);
    renderPage(ports);

    await screen.findByText("来源 A", {
      exact: true,
      selector: ".fy-thread-name",
    });
    await user.click(
      screen.getByText("来源 A", { exact: true, selector: ".fy-thread-name" }),
    );

    expect(await screen.findByText("普通本地会话提问")).toBeVisible();
    expect(screen.getByText("普通本地会话回复")).toBeVisible();

    // No noisy red writeSummary alert or default-expanded 8-row audit table above dialogue
    expect(screen.queryByText(/未调用目标恢复，未写入目标会话/u)).toBeNull();
    expect(
      screen.queryByRole("button", { name: "标记：我已手动续聊" }),
    ).not.toBeInTheDocument();
    expect(
      screen.queryByRole("button", { name: "返回列表", hidden: true }),
    ).not.toBeInTheDocument();

    expect(screen.queryByText("高级诊断")).toBeNull();
    expect(screen.queryByText("上次恢复未完成")).toBeNull();
  });

  it("automatically verifies readback during page import and displays restored target guidance", async () => {
    const user = userEvent.setup();
    const ports = pagePorts({
      preview: async () => migrationPreview("codex", "session-a", 1),
    });
    const written = restoreAttemptSchema.parse(
      restoreAttemptSample({ stage: "nativeWritten" }),
    );
    const verified = restoreAttemptSchema.parse(
      restoreAttemptSample({ stage: "nativeReadbackVerified" }),
    );
    configureSupportedImport(ports, [written]);
    ports.sessions.verifyNativeReadback = vi.fn(async () => verified);

    renderPage(ports);
    await screen.findByText("来源 A", {
      exact: true,
      selector: ".fy-thread-name",
    });

    const dialog = await executePageImport(user);
    await waitFor(() =>
      expect(ports.sessions.verifyNativeReadback).toHaveBeenCalledWith(
        written.attemptId,
      ),
    );
    expect(
      await within(dialog).findByText("已恢复到 Codex", {
        exact: true,
        selector: "strong",
      }),
    ).toBeVisible();
    expect(
      within(dialog).queryByRole("button", { name: "系统读回核验" }),
    ).not.toBeInTheDocument();
  });

  it("treats resolved nativeWritten+lastError as readback failure and keeps per-attempt retry across session switches", async () => {
    const user = userEvent.setup();
    const previewA = migrationPreview("codex", "session-a", 1);
    const previewB = migrationPreview("codex", "session-b", 2);
    const ports = pagePorts({
      preview: async (_providerId, sourcePath) =>
        sourcePath === sourceA ? previewA : previewB,
    });

    const attemptA = restoreAttemptSchema.parse(
      restoreAttemptSample({
        attemptId: "attempt-a",
        origin: previewA.origin,
        snapshotId: previewA.snapshotId,
        targetProviderId: "codex",
        targetNativeId: "session-a",
        stage: "nativeWritten",
      }),
    );
    const attemptAFailedReadback = restoreAttemptSchema.parse({
      ...attemptA,
      lastError: { code: "nativeProtocolFailed", detail: { reason: "SECRET" } },
    });
    const attemptAVerified = restoreAttemptSchema.parse({
      ...attemptA,
      stage: "nativeReadbackVerified",
      lastError: undefined,
    });
    const attemptB = restoreAttemptSchema.parse(
      restoreAttemptSample({
        attemptId: "attempt-b",
        origin: previewB.origin,
        snapshotId: previewB.snapshotId,
        targetProviderId: "codex",
        targetNativeId: "session-b",
        stage: "nativeWritten",
      }),
    );
    const attemptBVerified = restoreAttemptSchema.parse({
      ...attemptB,
      stage: "nativeReadbackVerified",
    });

    let currentAttempts = [attemptA, attemptB];
    ports.sessions.listRestoreAttempts = vi.fn(async () => currentAttempts);
    let aCalls = 0;
    ports.sessions.verifyNativeReadback = vi.fn(async (attemptId: string) => {
      if (attemptId === "attempt-a") {
        aCalls += 1;
        if (aCalls === 1) {
          currentAttempts = [attemptAFailedReadback, currentAttempts[1]];
          return attemptAFailedReadback;
        }
        currentAttempts = [attemptAVerified, currentAttempts[1]];
        return attemptAVerified;
      }
      currentAttempts = [currentAttempts[0], attemptBVerified];
      return attemptBVerified;
    });

    renderPage(ports);
    await screen.findByText("来源 A", {
      exact: true,
      selector: ".fy-thread-name",
    });

    // Select A: auto-verify resolves with nativeWritten + lastError (no throw)
    await user.click(
      screen.getByText("来源 A", { exact: true, selector: ".fy-thread-name" }),
    );
    await screen.findByText("目标历史核对未通过");
    expect(screen.getByRole("button", { name: "重新校验" })).toBeVisible();
    expect(screen.queryByText(/SECRET/u)).toBeNull();

    // Switch to B: B auto-verifies and succeeds, must NOT clear A's retry button
    await user.click(
      screen.getByText("来源 B", { exact: true, selector: ".fy-thread-name" }),
    );
    await screen.findByText("已恢复到 Codex", {
      exact: true,
      selector: ".fy-status-banner-title",
    });

    // Switch back to A: A still retains its failure feedback and retry button
    await user.click(
      screen.getByText("来源 A", { exact: true, selector: ".fy-thread-name" }),
    );
    expect(await screen.findByText("目标历史核对未通过")).toBeVisible();
    const retryBtn = screen.getByRole("button", { name: "重新校验" });
    expect(retryBtn).toBeVisible();

    await user.click(retryBtn);
    await screen.findByText("已恢复到 Codex", {
      exact: true,
      selector: ".fy-status-banner-title",
    });
    expect(aCalls).toBe(2);
  });

  it("binds startup guide to the newly restored attempt instead of the main list selection on launch failure", async () => {
    const user = userEvent.setup();
    const ports = pagePorts({
      preview: async () => migrationPreview("codex", "session-a", 1),
    });

    const rawPkg = structuredClone(sessionPackageSample());
    const opencodeSession = (
      rawPkg.sessions as Array<Record<string, unknown>>
    )[0];
    opencodeSession.origin = {
      ...(opencodeSession.origin as Record<string, unknown>),
      providerId: "opencode",
      originId: "origin-opencode-restored",
      sessionId: "src-opencode-1",
    };

    const restoredOpencode = restoreAttemptSchema.parse(
      restoreAttemptSample({
        attemptId: "attempt-opencode-restored",
        origin: opencodeSession.origin,
        targetProviderId: "opencode",
        targetNativeId: "opencode-native-777",
        stage: "nativeReadbackVerified",
      }),
    );

    ports.sessions.probeLocalProvider = vi.fn(async (providerId) => ({
      providerId,
      installed: true,
      detectedVersion: "1.0.0",
      extractionSupported: true,
      writeSupported: true,
    }));
    ports.sessions.pickPackageFile = vi.fn(
      async () => "/tmp/opencode-pkg.json",
    );
    ports.sessions.readSessionPackage = vi.fn(async () => ({
      package: sessionPackageSchema.parse(rawPkg),
      attempts: [],
    }));
    ports.sessions.restoreSessionPackage = vi.fn(async () => [
      restoredOpencode,
    ]);
    ports.sessions.openRestoredSession = vi.fn(async () => false);

    renderPage(ports);
    // Deliberately select Codex session A on the main list before importing OpenCode B
    await screen.findByText("来源 A", {
      exact: true,
      selector: ".fy-thread-name",
    });
    await user.click(
      screen.getByText("来源 A", { exact: true, selector: ".fy-thread-name" }),
    );

    const importDialog = await executePageImport(user);
    const openTargetBtn = await within(importDialog).findByRole("button", {
      name: "打开目标软件",
    });
    await user.click(openTargetBtn);

    const guideDialog = await screen.findByRole("dialog", {
      name: "目标软件启动说明",
    });
    expect(within(guideDialog).getByText("OpenCode")).toBeVisible();
    expect(within(guideDialog).getByText("opencode-native-777")).toBeVisible();
    expect(within(guideDialog).queryByText("session-a")).toBeNull();
  });

  it("folds historical failed restore details inside collapsed diagnostics on local session view and clears stale extraction alerts on attempt view", async () => {
    const user = userEvent.setup();
    const previewA = migrationPreview("codex", "session-a", 1);
    previewA.messages[0].text = "正文正常问题";
    previewA.messages[1].text = "正文正常回复";
    const ports = pagePorts({
      preview: async (_providerId, sourcePath) => {
        if (sourcePath === sourceB) {
          throw { code: "extractionRuleVersionMismatch" };
        }
        return previewA;
      },
    });
    ports.sessions.probeLocalProvider = vi.fn(async (providerId) => ({
      providerId,
      installed: true,
      detectedVersion: "0.154.0",
      extractionSupported: true,
      writeSupported: true,
    }));
    ports.sessions.getSessionMessages = vi.fn(async () => [
      { role: "user", content: "正文正常问题" },
      { role: "assistant", content: "正文正常回复" },
    ]);

    const failedAttempt = restoreAttemptSchema.parse(
      restoreAttemptSample({
        attemptId: "attempt-failed-history",
        origin: previewA.origin,
        snapshotId: previewA.snapshotId,
        targetProviderId: "codex",
        targetNativeId: "session-a",
        stage: "failed",
        lastError: { code: "database_locked" },
      }),
    );
    const cleanVerifiedAttempt = restoreAttemptSchema.parse(
      restoreAttemptSample({
        attemptId: "attempt-clean-verified",
        targetProviderId: "codex",
        targetNativeId: "restored-clean-1",
        stage: "nativeReadbackVerified",
      }),
    );
    ports.sessions.listRestoreAttempts = vi.fn(async () => [
      failedAttempt,
      cleanVerifiedAttempt,
    ]);

    renderPage(ports);
    await screen.findByText("来源 A", {
      exact: true,
      selector: ".fy-thread-name",
    });

    // 1. Ordinary local session with historical failed attempt:
    //    must NOT expand the 4-line failure banner above the transcript
    await user.click(
      screen.getByText("来源 A", { exact: true, selector: ".fy-thread-name" }),
    );
    await screen.findByText("正文正常问题");
    expect(
      screen.getByText("会话恢复未完成", { exact: true }),
    ).not.toBeVisible();

    const details = screen.getByText("上次恢复未完成").closest("details");
    expect(details).not.toHaveAttribute("open");
    expect(
      within(details as HTMLElement).getByText(/失败阶段未记录/u),
    ).toBeInTheDocument();

    // 2. Open source B (extraction error), then switch to clean verified attempt:
    //    source B's extraction error must NOT leak an anomaly badge onto the verified attempt
    await user.click(
      screen.getByText("来源 B", { exact: true, selector: ".fy-thread-name" }),
    );
    await waitFor(() =>
      expect(screen.queryByText("上次恢复未完成")).toBeNull(),
    );

    await migrationMenu(user, /恢复记录/u);
    await user.click(screen.getByText("目标历史核对通过", { exact: true }));
    await screen.findByText("已恢复到 Codex", {
      exact: true,
      selector: ".fy-status-banner-title",
    });

    const attemptSummary = screen.getByText("高级诊断").closest("summary");
    expect(attemptSummary).not.toBeNull();
    expect(attemptSummary).not.toHaveTextContent("存在异常");
  });

  it("never labels the session by the source CLI version", async () => {
    const user = userEvent.setup();
    const verifiedA = migrationPreview("codex", "session-a", 1);
    verifiedA.origin.cliVersion = "0.166.0";
    verifiedA.extraction.ruleVerifiedVersions = ["=0.154.0", "=0.166.0"];

    const tolerantB = migrationPreview("codex", "session-b", 2);
    tolerantB.origin.cliVersion = "0.180.0";
    tolerantB.extraction.ruleVerifiedVersions = ["=0.154.0", "=0.166.0"];

    const ports = pagePorts({
      preview: async (_providerId, sourcePath) =>
        sourcePath === sourceA ? verifiedA : tolerantB,
    });
    renderPage(ports);

    await screen.findByText("来源 A", {
      exact: true,
      selector: ".fy-thread-name",
    });
    await user.click(
      screen.getByText("来源 A", { exact: true, selector: ".fy-thread-name" }),
    );
    await waitFor(() =>
      expect(ports.sessions.previewSessionMigration).toHaveBeenCalledWith(
        "codex",
        sourceA,
      ),
    );
    expect(screen.queryByText(/兼容模式提取|已按兼容规则提取/u)).toBeNull();

    await user.click(
      screen.getByText("来源 B", { exact: true, selector: ".fy-thread-name" }),
    );
    await waitFor(() =>
      expect(ports.sessions.previewSessionMigration).toHaveBeenCalledWith(
        "codex",
        sourceB,
      ),
    );
    expect(
      screen.queryByText(/兼容模式提取|已按兼容规则提取|0\.180\.0/u),
    ).toBeNull();
  });

  it("uses records returned directly by reconcileRestoreAttempts when listRestoreAttempts refresh fails", async () => {
    const user = userEvent.setup();
    const ports = pagePorts({
      preview: async () => migrationPreview("codex", "session-a", 1),
    });
    configureSupportedImport(ports, []);
    ports.sessions.restoreSessionPackage = vi.fn(async () => {
      throw new Error("ipc timeout");
    });
    ports.sessions.reconcileRestoreAttempts = vi.fn(async () => {
      const req = vi.mocked(ports.sessions.restoreSessionPackage).mock
        .calls[0][0];
      return [
        restoreAttemptSchema.parse(
          restoreAttemptSample({
            attemptId: "aaaaaaaa-1111-4111-8111-111111111111",
            requestId: req.requestId,
            snapshotId: req.snapshotIds[0],
            targetWorkspace: req.targetWorkspace,
            stage: "nativeReadbackVerified",
          }),
        ),
      ];
    });
    renderPage(ports);
    await screen.findByText("来源 A", {
      exact: true,
      selector: ".fy-thread-name",
    });

    const dialog = await executePageImport(user);
    await waitFor(() =>
      expect(
        screen.getAllByText("目标恢复调用 · 未收到完整结果").length,
      ).toBeGreaterThanOrEqual(2),
    );

    // Subsequent listRestoreAttempts refresh throws during reconciliation
    ports.sessions.listRestoreAttempts = vi.fn(async () => {
      throw new Error("transient list refresh failure");
    });

    await user.click(
      within(dialog).getByRole("button", { name: "重新核对导入结果" }),
    );

    expect(
      await within(dialog).findByText("已恢复到 Codex", {
        exact: true,
        selector: "strong",
      }),
    ).toBeVisible();
    expect(await screen.findByText(/已确认保存 1 个会话/u)).toBeVisible();
    expect(
      screen.queryByText("目标恢复调用 · 未收到完整结果"),
    ).not.toBeInTheDocument();
  });

  it("immediately dismisses the unresolved page toast when reconciliation confirms no writes occurred", async () => {
    const user = userEvent.setup();
    const ports = pagePorts({
      preview: async () => migrationPreview("codex", "session-a", 1),
    });
    configureSupportedImport(ports, []);
    ports.sessions.restoreSessionPackage = vi.fn(async () => {
      throw new Error("ipc timeout");
    });
    ports.sessions.reconcileRestoreAttempts = vi.fn(async () => {
      const req = vi.mocked(ports.sessions.restoreSessionPackage).mock
        .calls[0][0];
      return [
        restoreAttemptSchema.parse(
          restoreAttemptSample({
            attemptId: "bbbbbbbb-2222-4222-8222-222222222222",
            requestId: req.requestId,
            snapshotId: req.snapshotIds[0],
            targetWorkspace: req.targetWorkspace,
            stage: "failed",
          }),
        ),
      ];
    });
    ports.sessions.listRestoreAttempts = vi.fn(async () => {
      const req = vi.mocked(ports.sessions.restoreSessionPackage).mock
        .calls[0]?.[0];
      if (!req) return [];
      return [
        restoreAttemptSchema.parse(
          restoreAttemptSample({
            attemptId: "bbbbbbbb-2222-4222-8222-222222222222",
            requestId: req.requestId,
            snapshotId: req.snapshotIds[0],
            targetWorkspace: req.targetWorkspace,
            stage: "failed",
          }),
        ),
      ];
    });
    renderPage(ports);
    await screen.findByText("来源 A", {
      exact: true,
      selector: ".fy-thread-name",
    });

    const dialog = await executePageImport(user);
    await waitFor(() =>
      expect(
        screen.getAllByText("目标恢复调用 · 未收到完整结果").length,
      ).toBeGreaterThanOrEqual(2),
    );

    await user.click(
      within(dialog).getByRole("button", { name: "重新核对导入结果" }),
    );
    const retryBtn = await within(dialog).findByRole("button", {
      name: "重试同一恢复",
    });
    expect(retryBtn).toBeEnabled();
    expect(
      screen.queryByText("目标恢复调用 · 未收到完整结果"),
    ).not.toBeInTheDocument();
  });

  it("does not return stale cached failed attempts when refresh fails and reconcileRestoreAttempts returns empty after a lost retry", async () => {
    const user = userEvent.setup();
    const ports = pagePorts({
      preview: async () => migrationPreview("codex", "session-a", 1),
    });
    configureSupportedImport(ports, []);
    let restoreCalls = 0;
    let firstFailedAttempt: RestoreAttempt | null = null;
    ports.sessions.restoreSessionPackage = vi.fn(
      async (request: RestoreRequest) => {
        restoreCalls += 1;
        if (restoreCalls === 1) {
          firstFailedAttempt = restoreAttemptSchema.parse(
            restoreAttemptSample({
              attemptId: "cccccccc-3333-4333-8333-333333333333",
              requestId: request.requestId,
              snapshotId: request.snapshotIds[0],
              targetWorkspace: request.targetWorkspace,
              stage: "failed",
            }),
          );
          return [firstFailedAttempt];
        }
        throw new Error("retry ipc timeout");
      },
    );
    let listShouldFail = false;
    ports.sessions.listRestoreAttempts = vi.fn(async () => {
      if (listShouldFail) {
        throw new Error("db list failed");
      }
      return firstFailedAttempt ? [firstFailedAttempt] : [];
    });
    ports.sessions.reconcileRestoreAttempts = vi.fn(async () => []);

    renderPage(ports);
    await screen.findByText("来源 A", {
      exact: true,
      selector: ".fy-thread-name",
    });

    const dialog = await executePageImport(user);
    const retryBtn = await within(dialog).findByRole("button", {
      name: "重试同一恢复",
    });
    expect(retryBtn).toBeEnabled();

    // Retry loses response, and subsequent list refresh begins failing while reconcile returns []
    listShouldFail = true;
    await user.click(retryBtn);
    await within(dialog).findByText("目标恢复调用 · 未收到完整结果");

    await user.click(
      within(dialog).getByRole("button", { name: "重新核对导入结果" }),
    );
    await waitFor(() =>
      expect(ports.sessions.reconcileRestoreAttempts).toHaveBeenCalledTimes(1),
    );
    expect(
      within(dialog).queryByText("本次未向目标位置写入会话记录。", {
        exact: true,
      }),
    ).not.toBeInTheDocument();
    expect(
      within(dialog).queryByRole("button", { name: "重试同一恢复" }),
    ).not.toBeInTheDocument();
    expect(
      within(dialog).getByRole("button", { name: "确认恢复至目标软件" }),
    ).toBeDisabled();
  });

  it("does not dismiss the unresolved page toast for a new copy request when reviewing an older failed attempt on the detail pane", async () => {
    const user = userEvent.setup();
    const previewA = migrationPreview("codex", "session-a", 1);
    const pkgSample = sessionPackageSchema.parse(sessionPackageSample());
    const sharedSnapshotId = pkgSample.sessions[0].snapshotId;
    const oldFailedAttempt = restoreAttemptSchema.parse(
      restoreAttemptSample({
        attemptId: "dddddddd-4444-4444-8444-444444444444",
        requestId: "00000000-0000-4000-8000-000000000099",
        origin: pkgSample.sessions[0].origin,
        snapshotId: sharedSnapshotId,
        targetProviderId: "codex",
        targetWorkspace: "/tmp/fyagent-session-migration",
        stage: "failed",
      }),
    );
    const ports = pagePorts({
      preview: async () => previewA,
    });
    configureSupportedImport(ports, [oldFailedAttempt]);
    ports.sessions.restoreSessionPackage = vi.fn(async () => {
      throw new Error("saveAsNewCopy timeout");
    });
    let newCopyResolved: RestoreAttempt | null = null;
    ports.sessions.reconcileRestoreAttempts = vi.fn(async () =>
      newCopyResolved ? [newCopyResolved] : [],
    );
    ports.sessions.listRestoreAttempts = vi.fn(async () =>
      newCopyResolved
        ? [oldFailedAttempt, newCopyResolved]
        : [oldFailedAttempt],
    );

    renderPage(ports);
    await screen.findByText("来源 A", {
      exact: true,
      selector: ".fy-thread-name",
    });

    // Open import dialog, choose "另存为新副本", submit -> loses response and posts page toast
    await migrationMenu(user, /导入会话/u);
    const dialog = await screen.findByRole("dialog");
    await user.click(within(dialog).getByRole("button", { name: "选择文件" }));
    await user.click(
      within(dialog).getByRole("button", { name: "解析会话包" }),
    );
    await user.click(
      await within(dialog).findByRole("radio", { name: /另存为新副本/u }),
    );
    await user.click(
      within(dialog).getByRole("button", { name: "确认恢复至目标软件" }),
    );
    await waitFor(() =>
      expect(
        screen.getAllByText("目标恢复调用 · 未收到完整结果").length,
      ).toBeGreaterThanOrEqual(2),
    );
    const newCopyReq = vi.mocked(ports.sessions.restoreSessionPackage).mock
      .calls[0][0];
    expect(newCopyReq.snapshotIds).toEqual([sharedSnapshotId]);

    // Close dialog, switch to "恢复记录", select historical failed attempt, and click review on detail pane
    await user.keyboard("{Escape}");
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
    await migrationMenu(user, /恢复记录/u);
    await user.click(await screen.findByText("恢复失败", { exact: true }));
    await user.click(screen.getByRole("button", { name: "重新核对导入结果" }));
    await waitFor(() =>
      expect(ports.sessions.reconcileRestoreAttempts).toHaveBeenCalledTimes(1),
    );

    // Because only oldFailedAttempt (same snapshotId + targetProviderId, different requestId) exists, the new copy's unresolved toast MUST stay visible
    expect(
      screen.getByText("目标恢复调用 · 未收到完整结果", { exact: true }),
    ).toBeVisible();

    // Once newCopyReq itself resolves, reviewing from the detail pane dismisses the unresolved toast immediately
    newCopyResolved = restoreAttemptSchema.parse(
      restoreAttemptSample({
        attemptId: "eeeeeeee-5555-4555-8555-555555555555",
        requestId: newCopyReq.requestId,
        origin: pkgSample.sessions[0].origin,
        snapshotId: sharedSnapshotId,
        targetProviderId: "codex",
        targetWorkspace: newCopyReq.targetWorkspace,
        stage: "failed",
      }),
    );
    await user.click(screen.getByRole("button", { name: "重新核对导入结果" }));
    await waitFor(() =>
      expect(
        screen.queryByText("目标恢复调用 · 未收到完整结果"),
      ).not.toBeInTheDocument(),
    );
  });

  it("does not claim no writes occurred when detail-pane review fails after a retry lost its response", async () => {
    const user = userEvent.setup();
    const previewA = migrationPreview("codex", "session-a", 1);
    const pkgSample = sessionPackageSchema.parse(sessionPackageSample());
    const ports = pagePorts({
      preview: async () => previewA,
    });
    configureSupportedImport(ports, []);

    let restoreCalls = 0;
    let firstFailedAttempt: RestoreAttempt | null = null;
    ports.sessions.restoreSessionPackage = vi.fn(
      async (request: RestoreRequest) => {
        restoreCalls += 1;
        if (restoreCalls === 1) {
          firstFailedAttempt = restoreAttemptSchema.parse(
            restoreAttemptSample({
              attemptId: "12121212-1212-4212-8212-121212121212",
              requestId: request.requestId,
              origin: pkgSample.sessions[0].origin,
              snapshotId: request.snapshotIds[0],
              targetWorkspace: request.targetWorkspace,
              stage: "failed",
            }),
          );
          return [firstFailedAttempt];
        }
        throw new Error("retry ipc timeout");
      },
    );
    let listShouldFail = false;
    ports.sessions.listRestoreAttempts = vi.fn(async () => {
      if (listShouldFail) {
        throw new Error("db list failed");
      }
      return firstFailedAttempt ? [firstFailedAttempt] : [];
    });
    ports.sessions.reconcileRestoreAttempts = vi.fn(async () => []);

    renderPage(ports);
    await screen.findByText("来源 A", {
      exact: true,
      selector: ".fy-thread-name",
    });

    const dialog = await executePageImport(user);
    const retryBtn = await within(dialog).findByRole("button", {
      name: "重试同一恢复",
    });
    expect(retryBtn).toBeEnabled();

    // Retry loses response; select the cached attempt in "恢复记录", then fail list refresh while reconcile returns []
    await user.click(retryBtn);
    await within(dialog).findByText("目标恢复调用 · 未收到完整结果");

    await user.keyboard("{Escape}");
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
    await migrationMenu(user, /恢复记录/u);
    await user.click(
      await screen.findByText("写入结果待核对", {
        exact: true,
        selector: ".fy-attempt-stage-badge",
      }),
    );
    listShouldFail = true;
    await user.click(screen.getByRole("button", { name: "重新核对导入结果" }));

    expect(
      await screen.findByText("导入结果核对失败", { exact: true }),
    ).toBeVisible();
    expect(
      screen.getByText("本次选择的目标会话写入结果待核对，可能存在部分写入。", {
        exact: true,
      }),
    ).toBeVisible();
    expect(
      screen.queryByText("本次未向目标位置写入会话记录。", { exact: true }),
    ).not.toBeInTheDocument();
  });

  it("keeps the unresolved page toast and lock when reconciliation returns needsReconciliation in dialog or detail pane", async () => {
    const user = userEvent.setup();
    const previewA = migrationPreview("codex", "session-a", 1);
    const pkgSample = sessionPackageSchema.parse(sessionPackageSample());
    const ports = pagePorts({
      preview: async () => previewA,
    });
    configureSupportedImport(ports, []);

    ports.sessions.restoreSessionPackage = vi.fn(async () => {
      throw new Error("ipc timeout");
    });
    let currentStage: RestoreStage = "needsReconciliation";
    const buildAttempt = () => {
      const req = vi.mocked(ports.sessions.restoreSessionPackage).mock
        .calls[0]?.[0];
      if (!req) return [];
      return [
        restoreAttemptSchema.parse(
          restoreAttemptSample({
            attemptId: "34343434-3434-4434-8434-343434343434",
            requestId: req.requestId,
            origin: pkgSample.sessions[0].origin,
            snapshotId: req.snapshotIds[0],
            targetProviderId: "codex",
            targetWorkspace: req.targetWorkspace,
            stage: currentStage,
          }),
        ),
      ];
    };
    ports.sessions.reconcileRestoreAttempts = vi.fn(async () => buildAttempt());
    ports.sessions.listRestoreAttempts = vi.fn(async () => buildAttempt());

    renderPage(ports);
    await screen.findByText("来源 A", {
      exact: true,
      selector: ".fy-thread-name",
    });

    const dialog = await executePageImport(user);
    await waitFor(() =>
      expect(
        screen.getAllByText("目标恢复调用 · 未收到完整结果").length,
      ).toBeGreaterThanOrEqual(2),
    );

    // 1) Reconcile inside dialog -> returns needsReconciliation -> page toast MUST remain
    await user.click(
      within(dialog).getByRole("button", { name: "重新核对导入结果" }),
    );
    await within(dialog).findByText("写入结果待核对", {
      exact: true,
      selector: "strong",
    });
    expect(
      screen.getByText("目标恢复调用 · 未收到完整结果", { exact: true }),
    ).toBeVisible();

    // 2) Close dialog, switch to "恢复记录", click "重新核对导入结果" on detail pane while still needsReconciliation -> page toast MUST remain
    await user.keyboard("{Escape}");
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
    await migrationMenu(user, /恢复记录/u);
    await user.click(
      await screen.findByText("写入结果待核对", {
        exact: true,
        selector: ".fy-attempt-stage-badge",
      }),
    );
    await user.click(screen.getByRole("button", { name: "重新核对导入结果" }));
    await waitFor(() =>
      expect(ports.sessions.reconcileRestoreAttempts).toHaveBeenCalledTimes(2),
    );
    expect(
      screen.getByText("目标恢复调用 · 未收到完整结果", { exact: true }),
    ).toBeVisible();

    // 3) Once reconciliation resolves out of needsReconciliation (e.g. failed), detail-pane review clears the page toast
    currentStage = "failed";
    await user.click(screen.getByRole("button", { name: "重新核对导入结果" }));
    await waitFor(() =>
      expect(
        screen.queryByText("目标恢复调用 · 未收到完整结果"),
      ).not.toBeInTheDocument(),
    );
  });

  it("keeps deterministic no-write feedback on detail-pane review failure when first restore failed cleanly without an unresolved retry", async () => {
    const user = userEvent.setup();
    const previewA = migrationPreview("codex", "session-a", 1);
    const ports = pagePorts({
      preview: async () => previewA,
    });
    configureSupportedImport(ports, []);
    ports.sessions.readSessionPackage = vi.fn(async () => ({
      package: sessionPackageSchema.parse({
        ...sessionPackageSample(),
        sessions: [previewA],
      }),
      attempts: [],
    }));

    let firstFailedAttempt: RestoreAttempt | null = null;
    ports.sessions.restoreSessionPackage = vi.fn(
      async (request: RestoreRequest) => {
        firstFailedAttempt = restoreAttemptSchema.parse(
          restoreAttemptSample({
            attemptId: "56565656-5656-4656-8656-565656565656",
            requestId: request.requestId,
            origin: previewA.origin,
            snapshotId: request.snapshotIds[0],
            targetProviderId: "codex",
            targetWorkspace: request.targetWorkspace,
            stage: "failed",
          }),
        );
        return [firstFailedAttempt];
      },
    );
    let listShouldFail = false;
    ports.sessions.listRestoreAttempts = vi.fn(async () => {
      if (listShouldFail) {
        throw new Error("db list failed");
      }
      return firstFailedAttempt ? [firstFailedAttempt] : [];
    });
    ports.sessions.reconcileRestoreAttempts = vi.fn(async () => []);

    renderPage(ports);
    await screen.findByText("来源 A", {
      exact: true,
      selector: ".fy-thread-name",
    });

    // First restore fails deterministically; user closes dialog WITHOUT clicking retry
    const dialog = await executePageImport(user);
    await within(dialog).findByRole("button", { name: "重试同一恢复" });
    await user.click(within(dialog).getByRole("button", { name: "完成" }));
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());

    // Open session detail -> advanced diagnostics -> click "重新核对导入结果" while reconcile returns [] and refresh throws
    await user.click(
      screen.getByText("来源 A", { exact: true, selector: ".fy-thread-name" }),
    );
    const summary = await screen.findByText("上次恢复未完成", { exact: true });
    await user.click(summary);
    listShouldFail = true;
    await user.click(screen.getByRole("button", { name: "重新核对导入结果" }));

    expect(
      await screen.findByText("导入结果核对失败", { exact: true }),
    ).toBeVisible();
    expect(
      screen.getByText("本次未向目标位置写入会话记录。", { exact: true }),
    ).toBeVisible();
    expect(screen.queryByText(/可能存在部分写入/u)).not.toBeInTheDocument();
  });

  it("does not alter a settled saveAsNewCopy failed attempt when an unrelated defaultImport loses its response", async () => {
    const user = userEvent.setup();
    const session = sessionPackageSchema.parse(sessionPackageSample())
      .sessions[0];
    const settledCopy = restoreAttemptSchema.parse(
      restoreAttemptSample({
        origin: session.origin,
        snapshotId: session.snapshotId,
        targetProviderId: "codex",
        requestKind: "saveAsNewCopy",
        idempotencySlot: undefined,
        stage: "failed",
      }),
    );
    const ports = pagePorts({
      preview: async () => migrationPreview("codex", "session-a", 1),
    });
    configureSupportedImport(ports, []);
    ports.sessions.listRestoreAttempts = vi.fn(async () => [settledCopy]);
    ports.sessions.restoreSessionPackage = vi.fn(async () => {
      throw new Error("IPC timeout");
    });
    ports.sessions.reconcileRestoreAttempts = vi.fn(async () => {
      throw new Error("review unavailable");
    });

    renderPage(ports);
    await screen.findByText("来源 A", {
      exact: true,
      selector: ".fy-thread-name",
    });
    const dialog = await executePageImport(user);
    await within(dialog).findByText("目标恢复调用 · 未收到完整结果", {
      exact: true,
    });
    await user.keyboard("{Escape}");
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());

    await migrationMenu(user, /恢复记录/u);
    expect(
      screen.queryByText("写入结果待核对", {
        selector: ".fy-attempt-stage-badge",
        exact: true,
      }),
    ).not.toBeInTheDocument();
    await user.click(
      await screen.findByText("恢复失败", {
        selector: ".fy-attempt-stage-badge",
        exact: true,
      }),
    );
    await user.click(screen.getByRole("button", { name: "重新核对导入结果" }));
    expect(
      await screen.findByText("导入结果核对失败", { exact: true }),
    ).toBeVisible();
    expect(
      screen.getAllByText("本次未向目标位置写入会话记录。", { exact: true }),
    ).toHaveLength(2);
    expect(screen.queryByText(/可能存在部分写入/u)).not.toBeInTheDocument();
  });
});

const UNRESOLVED_TOAST = "目标恢复调用 · 未收到完整结果";
const SLOT_OWNER_REQUEST_ID = "44444444-4444-4444-8444-444444444444";

function lastRestoreRequest(
  ports: ReturnType<typeof pagePorts>,
): RestoreRequest | undefined {
  return vi.mocked(ports.sessions.restoreSessionPackage).mock.calls[0]?.[0];
}

describe("issue #493 page deadlock recovery", () => {
  it("does not record an unresolved restore after a missing target directory and imports after one directory pick", async () => {
    const user = userEvent.setup();
    const pkg = sessionPackageSchema.parse(sessionPackageSample());
    const settledFailure = restoreAttemptSchema.parse(
      restoreAttemptSample({
        attemptId: "56565656-5656-4565-8565-565656565656",
        requestId: "00000000-0000-4000-8000-000000000056",
        origin: pkg.sessions[0].origin,
        snapshotId: pkg.sessions[0].snapshotId,
        stage: "failed",
      }),
    );
    const ports = pagePorts({
      preview: async () => migrationPreview("codex", "session-a", 1),
    });
    configureSupportedImport(ports, []);
    ports.sessions.listRestoreAttempts = vi.fn(async () => [settledFailure]);
    ports.sessions.pickDirectory = vi.fn(async () => "D:\\work\\demo");
    const restore = vi
      .fn<(request: RestoreRequest) => Promise<RestoreAttempt[]>>()
      .mockRejectedValueOnce(
        JSON.stringify({
          code: "targetDirectoryNotFound",
          detail: { path: "D:\\missing" },
        }),
      )
      .mockImplementationOnce(async (request) => [
        restoreAttemptSchema.parse(
          restoreAttemptSample({
            requestId: request.requestId,
            snapshotId: request.snapshotIds[0],
            targetWorkspace: request.targetWorkspace,
            stage: "nativeReadbackVerified",
          }),
        ),
      ]);
    ports.sessions.restoreSessionPackage = restore;
    renderPage(ports);
    await screen.findByText("来源 A", {
      exact: true,
      selector: ".fy-thread-name",
    });

    const dialog = await executePageImport(user);
    const workspace = within(dialog).getByLabelText("绑定目标机器工作区目录：");
    await waitFor(() => expect(workspace).toHaveFocus());
    expect(within(dialog).getByText(/目标工作区目录不存在/u)).toBeVisible();
    expect(screen.queryByText(UNRESOLVED_TOAST)).not.toBeInTheDocument();
    expect(screen.queryByText(/可能存在部分写入/u)).not.toBeInTheDocument();

    await user.click(within(dialog).getByRole("button", { name: "选择目录" }));
    expect(workspace).toHaveValue("D:\\work\\demo");
    await user.click(
      within(dialog).getByRole("button", { name: "确认恢复至目标软件" }),
    );
    expect(
      await within(dialog).findByText("已恢复到 Codex", {
        exact: true,
        selector: "strong",
      }),
    ).toBeVisible();
    expect(restore).toHaveBeenCalledTimes(2);
    expect(restore.mock.calls[1][0].targetWorkspace).toBe("D:\\work\\demo");
    expect(ports.sessions.readSessionPackage).toHaveBeenCalledTimes(1);

    await user.click(within(dialog).getByRole("button", { name: "完成" }));
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
    await migrationMenu(user, /恢复记录/u);
    expect(
      await screen.findByText("恢复失败", {
        selector: ".fy-attempt-stage-badge",
        exact: true,
      }),
    ).toBeVisible();
    expect(
      screen.queryByText("写入结果待核对", {
        selector: ".fy-attempt-stage-badge",
        exact: true,
      }),
    ).not.toBeInTheDocument();
  });

  it("explains a store identity rejection without first-launch guidance or an unresolved lock", async () => {
    const user = userEvent.setup();
    const ports = pagePorts({
      preview: async () => migrationPreview("codex", "session-a", 1),
    });
    configureSupportedImport(ports, []);
    ports.sessions.restoreSessionPackage = vi.fn(async () => {
      throw { code: "targetStoreUnidentified" };
    });
    renderPage(ports);
    await screen.findByText("来源 A", {
      exact: true,
      selector: ".fy-thread-name",
    });

    const dialog = await executePageImport(user);
    expect(
      await within(dialog).findByText(/无法识别目标存储身份/u),
    ).toBeVisible();
    expect(
      within(dialog).queryByText(/完成首次初始化/u),
    ).not.toBeInTheDocument();
    expect(screen.queryByText(UNRESOLVED_TOAST)).not.toBeInTheDocument();
    expect(
      within(dialog).getByRole("button", { name: "确认恢复至目标软件" }),
    ).toBeEnabled();
    expect(
      within(dialog).getByLabelText("绑定目标机器工作区目录："),
    ).toBeEnabled();
  });

  it("clears the unresolved toast when the dialog review finds the existing default-slot receipt", async () => {
    const user = userEvent.setup();
    const pkg = sessionPackageSchema.parse(sessionPackageSample());
    const ports = pagePorts({
      preview: async () => migrationPreview("codex", "session-a", 1),
    });
    configureSupportedImport(ports, []);
    ports.sessions.restoreSessionPackage = vi.fn(async () => {
      throw new Error("IPC timeout");
    });
    ports.sessions.reconcileRestoreAttempts = vi.fn(async () => []);
    ports.sessions.listRestoreAttempts = vi.fn(async () => {
      const request = lastRestoreRequest(ports);
      if (!request) return [];
      return [
        restoreAttemptSchema.parse(
          restoreAttemptSample({
            attemptId: "abababab-abab-4bab-8bab-abababababab",
            requestId: SLOT_OWNER_REQUEST_ID,
            requestKind: "defaultImport",
            origin: pkg.sessions[0].origin,
            snapshotId: request.snapshotIds[0],
            stage: "nativeReadbackVerified",
          }),
        ),
      ];
    });
    renderPage(ports);
    await screen.findByText("来源 A", {
      exact: true,
      selector: ".fy-thread-name",
    });

    const dialog = await executePageImport(user);
    await waitFor(() =>
      expect(screen.getAllByText(UNRESOLVED_TOAST).length).toBeGreaterThan(1),
    );
    await user.click(
      within(dialog).getByRole("button", { name: "重新核对导入结果" }),
    );
    expect(
      await within(dialog).findByText("已恢复到 Codex", {
        exact: true,
        selector: "strong",
      }),
    ).toBeVisible();
    await waitFor(() =>
      expect(screen.queryByText(UNRESOLVED_TOAST)).not.toBeInTheDocument(),
    );
    expect(ports.sessions.restoreSessionPackage).toHaveBeenCalledTimes(1);
  });

  it("clears the unresolved toast when the detail-pane review finds the existing default-slot receipt", async () => {
    const user = userEvent.setup();
    const pkg = sessionPackageSchema.parse(sessionPackageSample());
    const ports = pagePorts({
      preview: async () => migrationPreview("codex", "session-a", 1),
    });
    configureSupportedImport(ports, []);
    ports.sessions.restoreSessionPackage = vi.fn(async () => {
      throw new Error("IPC timeout");
    });
    ports.sessions.reconcileRestoreAttempts = vi.fn(async () => []);
    ports.sessions.listRestoreAttempts = vi.fn(async () => {
      const request = lastRestoreRequest(ports);
      if (!request) return [];
      return [
        restoreAttemptSchema.parse(
          restoreAttemptSample({
            attemptId: "bcbcbcbc-bcbc-4cbc-8cbc-bcbcbcbcbcbc",
            requestId: SLOT_OWNER_REQUEST_ID,
            requestKind: "defaultImport",
            origin: pkg.sessions[0].origin,
            snapshotId: request.snapshotIds[0],
            stage: "failed",
          }),
        ),
      ];
    });
    renderPage(ports);
    await screen.findByText("来源 A", {
      exact: true,
      selector: ".fy-thread-name",
    });

    await executePageImport(user);
    await waitFor(() =>
      expect(screen.getAllByText(UNRESOLVED_TOAST).length).toBeGreaterThan(1),
    );
    await user.keyboard("{Escape}");
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
    await migrationMenu(user, /恢复记录/u);
    await user.click(
      await screen.findByText("写入结果待核对", {
        exact: true,
        selector: ".fy-attempt-stage-badge",
      }),
    );
    await user.click(screen.getByRole("button", { name: "重新核对导入结果" }));
    await waitFor(() =>
      expect(screen.queryByText(UNRESOLVED_TOAST)).not.toBeInTheDocument(),
    );
    expect(
      await screen.findByText("恢复失败", {
        exact: true,
        selector: ".fy-attempt-stage-badge",
      }),
    ).toBeVisible();
    expect(ports.sessions.restoreSessionPackage).toHaveBeenCalledTimes(1);
  });

  it("dismisses the unresolved toast once detail-pane readback verifies the written receipt", async () => {
    const user = userEvent.setup();
    const pkg = sessionPackageSchema.parse(sessionPackageSample());
    const ports = pagePorts({
      preview: async () => migrationPreview("codex", "session-a", 1),
    });
    configureSupportedImport(ports, []);
    ports.sessions.restoreSessionPackage = vi.fn(async () => {
      throw new Error("IPC timeout");
    });
    let stage: RestoreStage = "nativeWritten";
    const ownReceipt = () => {
      const request = lastRestoreRequest(ports);
      if (!request) return [];
      return [
        restoreAttemptSchema.parse(
          restoreAttemptSample({
            attemptId: "cdcdcdcd-cdcd-4dcd-8dcd-cdcdcdcdcdcd",
            requestId: request.requestId,
            origin: pkg.sessions[0].origin,
            snapshotId: request.snapshotIds[0],
            targetWorkspace: request.targetWorkspace,
            stage,
          }),
        ),
      ];
    };
    ports.sessions.listRestoreAttempts = vi.fn(async () => ownReceipt());
    ports.sessions.reconcileRestoreAttempts = vi.fn(async () => []);
    ports.sessions.verifyNativeReadback = vi.fn(async () => {
      stage = "nativeReadbackVerified";
      return ownReceipt()[0];
    });
    renderPage(ports);
    await screen.findByText("来源 A", {
      exact: true,
      selector: ".fy-thread-name",
    });

    await executePageImport(user);
    await waitFor(() =>
      expect(screen.getAllByText(UNRESOLVED_TOAST).length).toBeGreaterThan(1),
    );
    await user.keyboard("{Escape}");
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
    expect(screen.getByText(UNRESOLVED_TOAST, { exact: true })).toBeVisible();
    await migrationMenu(user, /恢复记录/u);
    await user.click(
      await screen.findByText("已写入目标会话 · 历史待核对", {
        exact: true,
        selector: ".fy-attempt-stage-badge",
      }),
    );
    await waitFor(() =>
      expect(ports.sessions.verifyNativeReadback).toHaveBeenCalledTimes(1),
    );
    await waitFor(() =>
      expect(screen.queryByText(UNRESOLVED_TOAST)).not.toBeInTheDocument(),
    );
    expect(screen.getAllByText("已恢复到 Codex").length).toBeGreaterThan(0);
    expect(ports.sessions.restoreSessionPackage).toHaveBeenCalledTimes(1);
  });

  it("does NOT dismiss the unresolved toast from stale cached failed attempts when listRestoreAttempts fails during detail-pane readback of a two-session batch", async () => {
    const user = userEvent.setup();
    const pkg = sessionPackageSchema.parse(sessionPackageSample());
    const secondSession = structuredClone(pkg.sessions[0]);
    secondSession.snapshotId = `fys1:${"d".repeat(64)}`;
    secondSession.title = "第二条会话";
    pkg.sessions.push(secondSession);

    const cachedSecondFailed = restoreAttemptSchema.parse(
      restoreAttemptSample({
        attemptId: "dededede-dede-4ede-8ede-dededededede",
        requestId: SLOT_OWNER_REQUEST_ID,
        requestKind: "defaultImport",
        origin: secondSession.origin,
        snapshotId: secondSession.snapshotId,
        stage: "failed",
      }),
    );

    const ports = pagePorts({
      preview: async () => migrationPreview("codex", "session-a", 1),
    });
    configureSupportedImport(ports, []);
    ports.sessions.readSessionPackage = vi.fn(async () => ({
      package: pkg,
      attempts: [],
    }));
    ports.sessions.restoreSessionPackage = vi.fn(async () => {
      throw new Error("IPC timeout");
    });

    let firstStage: RestoreStage = "nativeWritten";
    let listShouldFail = false;
    const buildReceipts = () => {
      const request = lastRestoreRequest(ports);
      if (!request) return [cachedSecondFailed];
      const firstReceipt = restoreAttemptSchema.parse(
        restoreAttemptSample({
          attemptId: "efefefef-efef-4fef-8fef-efefefefefef",
          requestId: request.requestId,
          requestKind: "defaultImport",
          origin: pkg.sessions[0].origin,
          snapshotId: request.snapshotIds[0],
          targetWorkspace: request.targetWorkspace,
          stage: firstStage,
        }),
      );
      return [firstReceipt, cachedSecondFailed];
    };
    ports.sessions.listRestoreAttempts = vi.fn(async () => {
      if (listShouldFail) throw new Error("db list unavailable");
      return buildReceipts();
    });
    ports.sessions.reconcileRestoreAttempts = vi.fn(async () => []);
    ports.sessions.verifyNativeReadback = vi.fn(async () => {
      firstStage = "nativeReadbackVerified";
      return buildReceipts()[0];
    });

    renderPage(ports);
    await screen.findByText("来源 A", {
      exact: true,
      selector: ".fy-thread-name",
    });

    await executePageImport(user);
    await waitFor(() =>
      expect(screen.getAllByText(UNRESOLVED_TOAST).length).toBeGreaterThan(1),
    );
    await user.keyboard("{Escape}");
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
    await migrationMenu(user, /恢复记录/u);

    // Make listRestoreAttempts fail right before verifying attempt 1 so only
    // stale cachedSecondFailed sits in queryClient cache.
    listShouldFail = true;
    await user.click(
      await screen.findByText("已写入目标会话 · 历史待核对", {
        exact: true,
        selector: ".fy-attempt-stage-badge",
      }),
    );
    await waitFor(() =>
      expect(ports.sessions.verifyNativeReadback).toHaveBeenCalledTimes(1),
    );
    // Unresolved error toast MUST NOT be cleared using stale cachedSecondFailed
    expect(screen.getByText(UNRESOLVED_TOAST, { exact: true })).toBeVisible();
  });

  it("keeps the unresolved page toast visible when detail-pane review only sees a non-terminal foreign default-slot row (packageVerified)", async () => {
    const user = userEvent.setup();
    const pkg = sessionPackageSchema.parse(sessionPackageSample());
    const ports = pagePorts({
      preview: async () => migrationPreview("codex", "session-a", 1),
    });
    configureSupportedImport(ports, []);
    ports.sessions.restoreSessionPackage = vi.fn(async () => {
      throw new Error("IPC timeout");
    });
    ports.sessions.reconcileRestoreAttempts = vi.fn(async () => []);
    ports.sessions.listRestoreAttempts = vi.fn(async () => {
      const request = lastRestoreRequest(ports);
      if (!request) return [];
      return [
        restoreAttemptSchema.parse(
          restoreAttemptSample({
            attemptId: "f1f1f1f1-f1f1-41f1-81f1-f1f1f1f1f1f1",
            requestId: SLOT_OWNER_REQUEST_ID,
            requestKind: "defaultImport",
            origin: pkg.sessions[0].origin,
            snapshotId: request.snapshotIds[0],
            stage: "packageVerified",
          }),
        ),
      ];
    });

    renderPage(ports);
    await screen.findByText("来源 A", {
      exact: true,
      selector: ".fy-thread-name",
    });

    await executePageImport(user);
    await waitFor(() =>
      expect(screen.getAllByText(UNRESOLVED_TOAST).length).toBeGreaterThan(1),
    );
    await user.keyboard("{Escape}");
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
    await migrationMenu(user, /恢复记录/u);
    await user.click(
      await screen.findByText("迁移包已核验", {
        exact: true,
        selector: ".fy-attempt-stage-badge",
      }),
    );
    await user.click(screen.getByRole("button", { name: "重新核对导入结果" }));
    await waitFor(() =>
      expect(ports.sessions.reconcileRestoreAttempts).toHaveBeenCalledTimes(1),
    );
    expect(screen.getByText(UNRESOLVED_TOAST, { exact: true })).toBeVisible();
  });
});
