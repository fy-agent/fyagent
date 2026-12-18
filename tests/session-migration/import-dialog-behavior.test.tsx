import {
  act,
  fireEvent,
  render,
  screen,
  waitFor,
  within,
} from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { useState } from "react";
import { beforeEach, describe, expect, it, vi } from "vitest";

import { ImportPackageDialog } from "@/pages/sessions/components/ImportPackageDialog";
import { PersistentSurface } from "@/shared/ui/PersistentSurface";
import type { NativeFileDropEvent } from "@/shared/platform/fileDrop";
import {
  migratableSessionSchema,
  sessionPackageSchema,
  type LocalProviderProbe,
  type ReadSessionPackageResult,
  type RestoreAttempt,
  type RestoreRequest,
  type RestoreStage,
} from "@/shared/features/session-migration";
import { restoreAttemptSample, sessionPackageSample } from "./samples";

const nativeDropListeners = vi.hoisted(
  () => new Set<(event: NativeFileDropEvent) => void>(),
);
vi.mock("@/shared/platform/fileDrop", () => ({
  subscribeNativeFileDrop: (listener: (event: NativeFileDropEvent) => void) => {
    nativeDropListeners.add(listener);
    return () => {
      nativeDropListeners.delete(listener);
    };
  },
}));

function emitNativeDrop(event: NativeFileDropEvent) {
  for (const listener of Array.from(nativeDropListeners)) {
    listener(event);
  }
}

function deferred<T>() {
  let resolve!: (value: T) => void;
  let reject!: (reason?: unknown) => void;
  const promise = new Promise<T>((res, rej) => {
    resolve = res;
    reject = rej;
  });
  return { promise, resolve, reject };
}

function multiProviderPackage(
  firstContentDigest = `fyc1:${"a".repeat(64)}`,
): ReadSessionPackageResult {
  const raw = structuredClone(sessionPackageSample());
  const first = (raw.sessions as Array<Record<string, unknown>>)[0];
  first.title = "Codex 会话";
  first.contentDigest = firstContentDigest;

  const second = structuredClone(first);
  second.snapshotId = `fys1:${"d".repeat(64)}`;
  second.contentDigest = `fyc1:${"e".repeat(64)}`;
  second.title = "Grok 会话";
  second.origin = {
    ...(second.origin as Record<string, unknown>),
    originId: "origin-grokbuild",
    providerId: "grokbuild",
    sessionId: "grok-session",
  };
  raw.sessions = [first, second];

  return {
    package: sessionPackageSchema.parse(raw),
    attempts: [],
  };
}

function probe(
  providerId: string,
  writeSupported: boolean,
): LocalProviderProbe {
  return {
    providerId,
    installed: true,
    detectedVersion: providerId === "codex" ? "0.154.0" : "1.0.34",
    extractionSupported: true,
    writeSupported,
    reasonCode: writeSupported ? undefined : "providerVersionUnsupported",
  };
}

function attempt(stage: RestoreStage): RestoreAttempt {
  return restoreAttemptSample({
    stage,
    lastError:
      stage === "failed"
        ? { code: "database_locked", detail: { path: "/tmp/provider.db" } }
        : undefined,
  }) as unknown as RestoreAttempt;
}

function renderDialog(
  overrides: Partial<{
    onOpenChange: (open: boolean) => void;
    onReadPackage: (path: string) => Promise<ReadSessionPackageResult>;
    onRestore: import("vitest").Mock<
      (request: RestoreRequest) => Promise<RestoreAttempt[]>
    >;
    onPickPackageFile: () => Promise<string | null>;
    onPickDirectory: () => Promise<string | null>;
    localProbes: Record<string, LocalProviderProbe>;
    onReviewRestore: () => Promise<RestoreAttempt[]>;
    onReviewResolved: (attempts: RestoreAttempt[], requestId?: string) => void;
    onVerifyReadback: (attemptId: string) => Promise<RestoreAttempt>;
  }> = {},
) {
  const props = {
    open: true,
    onOpenChange: vi.fn(),
    onReadPackage: vi.fn(async () => multiProviderPackage()),
    onRestore: vi.fn(async () => [attempt("nativeWritten")]),
    onPickPackageFile: vi.fn(async () => "/tmp/multi-provider.json"),
    onPickDirectory: vi.fn(async () => "/tmp/target-workspace"),
    localProbes: {
      codex: probe("codex", true),
      grokbuild: probe("grokbuild", false),
    },
    initialTargetWorkspace: "/tmp/target-workspace",
    originRef: undefined,
    ...overrides,
  };
  return { ...render(<ImportPackageDialog {...props} />), props };
}

async function readPackage(user: ReturnType<typeof userEvent.setup>) {
  await user.click(screen.getByRole("button", { name: "选择文件" }));
  await user.click(screen.getByRole("button", { name: "解析会话包" }));
  await screen.findByText("会话包解析成功", { exact: true });
}

describe("session package import behavior", () => {
  beforeEach(() => {
    nativeDropListeners.clear();
  });
  it.each([true, false])(
    "gates Gemini restore by write support (%s), not extraction",
    async (writeSupported) => {
      const user = userEvent.setup();
      const sample = multiProviderPackage();
      const source = sample.package.sessions[0];
      const { props } = renderDialog({
        onReadPackage: async () => ({
          package: sessionPackageSchema.parse({
            ...sample.package,
            sessions: [
              { ...source, origin: { ...source.origin, providerId: "gemini" } },
            ],
          }),
          attempts: [],
        }),
        localProbes: {
          gemini: {
            ...probe("gemini", writeSupported),
            detectedVersion: "0.46.0",
            extractionSupported: false,
            reasonCode: "extractionRuleUnavailable",
          },
        },
      });
      await readPackage(user);
      const restore = screen.getByRole("button", {
        name: "确认恢复至目标软件",
      });
      if (writeSupported) {
        expect(restore).toBeEnabled();
        await user.click(restore);
        expect(props.onRestore).toHaveBeenCalledWith(
          expect.objectContaining({ targetProviderId: "gemini" }),
        );
      } else {
        expect(restore).toBeDisabled();
        expect(props.onRestore).not.toHaveBeenCalled();
      }
    },
  );

  it("focuses and requests scrolling to the new failure alert", async () => {
    const user = userEvent.setup();
    const scroll = vi.fn();
    const original = Object.getOwnPropertyDescriptor(
      HTMLElement.prototype,
      "scrollIntoView",
    );
    Object.defineProperty(HTMLElement.prototype, "scrollIntoView", {
      configurable: true,
      value: scroll,
    });
    try {
      renderDialog({
        onReadPackage: async () => {
          throw { code: "packageMalformed" };
        },
      });
      await user.click(screen.getByRole("button", { name: "选择文件" }));
      await user.click(screen.getByRole("button", { name: "解析会话包" }));
      const alert = await screen.findByRole("alert");
      expect(alert).toHaveFocus();
      expect(scroll).toHaveBeenCalledWith({ block: "nearest" });
      expect(scroll.mock.contexts).toContain(alert);
    } finally {
      if (original) {
        Object.defineProperty(
          HTMLElement.prototype,
          "scrollIntoView",
          original,
        );
      } else {
        Reflect.deleteProperty(HTMLElement.prototype, "scrollIntoView");
      }
    }
  });

  it("filters snapshots by provider and disables an unsupported local target", async () => {
    const user = userEvent.setup();
    const { props } = renderDialog();
    await readPackage(user);

    const restore = screen.getByRole("button", {
      name: "确认恢复至目标软件",
    });
    expect(restore).toBeEnabled();

    await user.selectOptions(
      screen.getByLabelText("恢复至目标软件（与包内来源一一对应）："),
      "grokbuild",
    );
    expect(restore).toBeDisabled();
    expect(
      screen.getByText("当前客户端版本尚未支持恢复迁移", { exact: true }),
    ).toBeVisible();
    expect(screen.getByText("Grok 会话", { exact: false })).toBeVisible();
    expect(screen.queryByText("Codex 会话", { exact: false })).toBeNull();
    expect(screen.getByText(/2 条消息/u)).toBeVisible();
    expect(screen.queryByText(/2 轮问答/u)).toBeNull();
    expect(props.onRestore).not.toHaveBeenCalled();

    await user.selectOptions(
      screen.getByLabelText("恢复至目标软件（与包内来源一一对应）："),
      "codex",
    );
    await user.click(restore);
    await waitFor(() => expect(props.onRestore).toHaveBeenCalledTimes(1));
    expect(props.onRestore).toHaveBeenCalledWith(
      expect.objectContaining({
        targetProviderId: "codex",
        snapshotIds: [`fys1:${"b".repeat(64)}`],
      }),
    );
  });

  it.each(["extractionRuleUnavailable", "extractionRuleVersionMismatch"])(
    "restores a validated package with a verified writer despite %s",
    async (reasonCode) => {
      const user = userEvent.setup();
      const { props } = renderDialog({
        localProbes: {
          codex: {
            ...probe("codex", true),
            extractionSupported: false,
            reasonCode,
          },
        },
      });
      await readPackage(user);
      const restore = screen.getByRole("button", {
        name: "确认恢复至目标软件",
      });
      expect(restore).toBeEnabled();
      await user.click(restore);
      await waitFor(() => expect(props.onRestore).toHaveBeenCalledTimes(1));
      expect(props.onRestore).toHaveBeenCalledWith(
        expect.objectContaining({
          targetProviderId: "codex",
          snapshotIds: [`fys1:${"b".repeat(64)}`],
        }),
      );
    },
  );

  it("keeps an unverified writer disabled even when extraction is supported", async () => {
    const user = userEvent.setup();
    const { props } = renderDialog({
      localProbes: {
        codex: { ...probe("codex", false), detectedVersion: "unknown" },
      },
    });
    await readPackage(user);
    expect(
      screen.getByRole("button", { name: "确认恢复至目标软件" }),
    ).toBeDisabled();
    expect(props.onRestore).not.toHaveBeenCalled();
  });

  it("keeps restore disabled when no local probe result exists", async () => {
    const user = userEvent.setup();
    renderDialog({ localProbes: {} });
    await readPackage(user);

    expect(
      screen.getByRole("button", { name: "确认恢复至目标软件" }),
    ).toBeDisabled();
    expect(
      screen.getByText("尚未探测到该客户端的安装状态", { exact: true }),
    ).toBeVisible();
  });

  it("blocks blind retries after a missing restore response, including changed copy parameters", async () => {
    const user = userEvent.setup();
    const onRestore = vi.fn(async () => {
      throw new Error("SECRET /private/provider.db");
    });
    const onReviewRestore = vi.fn(async () => []);
    const { props } = renderDialog({ onRestore, onReviewRestore });
    await readPackage(user);
    const restore = screen.getByRole("button", { name: "确认恢复至目标软件" });
    await user.click(restore);
    await screen.findByText("目标恢复调用 · 未收到完整结果");
    expect(restore).toBeDisabled();
    expect(screen.getByRole("button", { name: "上一步" })).toBeDisabled();
    expect(screen.getByLabelText("绑定目标机器工作区目录：")).toHaveValue(
      "/tmp/target-workspace",
    );
    await user.click(screen.getByRole("radio", { name: /另存为新副本/u }));
    await user.click(restore);
    await user.click(screen.getByRole("button", { name: "重新核对导入结果" }));
    await waitFor(() => expect(onReviewRestore).toHaveBeenCalledTimes(1));
    expect(restore).toBeDisabled();
    expect(props.onRestore).toHaveBeenCalledTimes(1);
    expect(screen.queryByText(/SECRET|private\/provider/u)).toBeNull();
  });

  it("coalesces repeated clicks while one restore request is pending", async () => {
    const user = userEvent.setup();
    const pending = deferred<RestoreAttempt[]>();
    const onRestore = vi.fn(() => pending.promise);
    const { props } = renderDialog({ onRestore });
    await readPackage(user);

    const restore = screen.getByRole("button", {
      name: "确认恢复至目标软件",
    });
    await user.dblClick(restore);
    expect(props.onRestore).toHaveBeenCalledTimes(1);
    expect(restore).toBeDisabled();
    expect(screen.getByRole("button", { name: "上一步" })).toBeDisabled();
    await user.keyboard("{Escape}");
    expect(props.onOpenChange).not.toHaveBeenCalled();
    expect(screen.getByRole("dialog")).toBeVisible();

    pending.resolve([attempt("nativeWritten")]);
    await screen.findByText("已写入，待读回验证", { exact: true });
  });

  it("retries only the same complete request after receipts prove no side effect", async () => {
    const user = userEvent.setup();
    let count = 0;
    const onRestore = vi.fn(async (request: RestoreRequest) => [
      {
        ...attempt(count++ === 0 ? "failed" : "nativeWritten"),
        requestId: request.requestId,
        snapshotId: request.snapshotIds[0],
      },
    ]);
    renderDialog({ onRestore });
    await readPackage(user);
    await user.click(
      screen.getByRole("button", { name: "确认恢复至目标软件" }),
    );
    await screen.findByText("本次未向目标位置写入会话记录。");
    expect(
      screen.getByText(
        "所选会话均未写入目标位置，可直接点击「重试同一恢复」重新执行。",
        { exact: true },
      ),
    ).toBeVisible();
    expect(screen.queryByText(/不要重新提交整个批次/u)).not.toBeInTheDocument();
    expect(screen.getByRole("button", { name: "重新配置" })).toBeDisabled();
    await user.click(screen.getByRole("button", { name: "重试同一恢复" }));
    await screen.findByText("已写入，待读回验证", { exact: true });
    expect(onRestore.mock.calls[1][0]).toEqual(onRestore.mock.calls[0][0]);
  });

  it("does not tell the user to click retry directly when the target client becomes unsupported", async () => {
    const user = userEvent.setup();
    const onRestore = vi.fn(async (request: RestoreRequest) => [
      {
        ...attempt("failed"),
        requestId: request.requestId,
        snapshotId: request.snapshotIds[0],
      },
    ]);
    const props = {
      onReadPackage: vi.fn(async () => multiProviderPackage()),
      onRestore,
      onPickPackageFile: vi.fn(async () => "/tmp/package.json"),
      onPickDirectory: vi.fn(async () => "/tmp/target-workspace"),
      initialTargetWorkspace: "/tmp/target-workspace",
      originRef: undefined,
    };
    const { rerender } = render(
      <ImportPackageDialog
        {...props}
        open
        onOpenChange={vi.fn()}
        localProbes={{ codex: probe("codex", true) }}
      />,
    );
    await readPackage(user);
    await user.click(
      screen.getByRole("button", { name: "确认恢复至目标软件" }),
    );
    await screen.findByText(
      "所选会话均未写入目标位置，可直接点击「重试同一恢复」重新执行。",
      { exact: true },
    );

    rerender(
      <ImportPackageDialog
        {...props}
        open
        onOpenChange={vi.fn()}
        localProbes={{ codex: probe("codex", false) }}
      />,
    );
    expect(screen.getByRole("button", { name: "重试同一恢复" })).toBeDisabled();
    expect(
      screen.queryByText(
        "所选会话均未写入目标位置，可直接点击「重试同一恢复」重新执行。",
        { exact: true },
      ),
    ).not.toBeInTheDocument();
  });

  it("clears previous failed restoreResult and disables retry when a retry loses its response", async () => {
    const user = userEvent.setup();
    let count = 0;
    const onRestore = vi.fn(async (request: RestoreRequest) => {
      count += 1;
      if (count > 1) throw new Error("timeout");
      return [
        {
          ...attempt("failed"),
          requestId: request.requestId,
          snapshotId: request.snapshotIds[0],
        },
      ];
    });
    renderDialog({ onRestore });
    await readPackage(user);
    await user.click(
      screen.getByRole("button", { name: "确认恢复至目标软件" }),
    );
    expect(
      await screen.findByText("本次未向目标位置写入会话记录。", {
        exact: true,
      }),
    ).toBeVisible();
    const retryBtn = await screen.findByRole("button", {
      name: "重试同一恢复",
    });
    expect(retryBtn).toBeEnabled();

    await user.click(retryBtn);
    await screen.findByText("目标恢复调用 · 未收到完整结果");
    expect(
      screen.getByText("本次选择的目标会话写入结果待核对，可能存在部分写入。"),
    ).toBeVisible();
    expect(
      screen.queryByText("本次未向目标位置写入会话记录。", { exact: true }),
    ).not.toBeInTheDocument();
    expect(
      screen.queryByRole("button", { name: "重试同一恢复" }),
    ).not.toBeInTheDocument();
    expect(
      screen.getByRole("button", { name: "确认恢复至目标软件" }),
    ).toBeDisabled();
    expect(
      screen.queryByText(
        "所选会话均未写入目标位置，可直接点击「重试同一恢复」重新执行。",
        { exact: true },
      ),
    ).not.toBeInTheDocument();
  });

  it("does not claim no restore was invoked or written when probe fails while an unconfirmed request is pending", async () => {
    const user = userEvent.setup();
    let count = 0;
    const onRestore = vi.fn(async (request: RestoreRequest) => {
      count += 1;
      if (count > 1) throw new Error("timeout");
      return [
        {
          ...attempt("failed"),
          requestId: request.requestId,
          snapshotId: request.snapshotIds[0],
        },
      ];
    });
    const props = {
      onReadPackage: vi.fn(async () => multiProviderPackage()),
      onRestore,
      onPickPackageFile: vi.fn(async () => "/tmp/package.json"),
      onPickDirectory: vi.fn(async () => "/tmp/target-workspace"),
      initialTargetWorkspace: "/tmp/target-workspace",
      originRef: undefined,
    };
    const { rerender } = render(
      <ImportPackageDialog
        {...props}
        open
        onOpenChange={vi.fn()}
        localProbes={{ codex: probe("codex", true) }}
      />,
    );
    await readPackage(user);
    await user.click(
      screen.getByRole("button", { name: "确认恢复至目标软件" }),
    );
    await user.click(
      await screen.findByRole("button", { name: "重试同一恢复" }),
    );
    await screen.findByText("目标恢复调用 · 未收到完整结果");

    // Simulate reopening dialog: probe initially null, then probe fails
    rerender(
      <ImportPackageDialog
        {...props}
        open
        onOpenChange={vi.fn()}
        localProbes={null}
      />,
    );
    expect(
      screen.getByText(
        "正在检测目标软件状态；本轮导入结果待核对，请勿重复提交。",
      ),
    ).toBeVisible();
    expect(
      screen.queryByText(/未调用目标恢复|未写入目标会话|尚未调用目标恢复/u),
    ).not.toBeInTheDocument();

    rerender(
      <ImportPackageDialog
        {...props}
        open
        onOpenChange={vi.fn()}
        localProbes={{ codex: probe("codex", false) }}
      />,
    );
    expect(
      screen.getByText(
        "当前无法连接目标软件，请先检查软件状态后再重新核对导入结果。",
      ),
    ).toBeVisible();
    expect(
      screen.queryByText(/未调用目标恢复|未写入目标会话|尚未调用目标恢复/u),
    ).not.toBeInTheDocument();
  });

  it("does not fire onReviewResolved when reconciliation returns needsReconciliation records", async () => {
    const user = userEvent.setup();
    const onRestore = vi.fn(
      async (_value: RestoreRequest): Promise<RestoreAttempt[]> => {
        throw new Error("timeout");
      },
    );
    const onReviewRestore = vi.fn(async () => {
      const request = onRestore.mock.calls[0][0];
      return [
        {
          ...attempt("needsReconciliation"),
          requestId: request.requestId,
          snapshotId: request.snapshotIds[0],
        },
      ];
    });
    const onReviewResolved = vi.fn();
    renderDialog({ onRestore, onReviewRestore, onReviewResolved });
    await readPackage(user);
    await user.click(
      screen.getByRole("button", { name: "确认恢复至目标软件" }),
    );
    await screen.findByText("目标恢复调用 · 未收到完整结果");

    await user.click(screen.getByRole("button", { name: "重新核对导入结果" }));
    await screen.findByText("写入结果待核对", {
      exact: true,
      selector: "strong",
    });
    expect(screen.getByRole("button", { name: "重新配置" })).toBeDisabled();
    expect(onReviewResolved).not.toHaveBeenCalled();
  });

  it("resolves a missing response from the matching receipt instead of writing again", async () => {
    const user = userEvent.setup();
    const onRestore = vi.fn(
      async (_value: RestoreRequest): Promise<RestoreAttempt[]> => {
        throw new Error("timeout");
      },
    );
    const onReviewRestore = vi.fn(async () => {
      const request = onRestore.mock.calls[0][0];
      return [
        {
          ...attempt("nativeWritten"),
          requestId: request.requestId,
          snapshotId: request.snapshotIds[0],
        },
      ];
    });
    const onVerifyReadback = vi.fn(async () => {
      throw { code: "nativeProtocolFailed", detail: { reason: "SECRET" } };
    });
    renderDialog({ onRestore, onReviewRestore, onVerifyReadback });
    await readPackage(user);
    await user.click(
      screen.getByRole("button", { name: "确认恢复至目标软件" }),
    );
    await screen.findByText("目标恢复调用 · 未收到完整结果");
    await user.click(screen.getByRole("button", { name: "重新核对导入结果" }));
    await screen.findByText("目标读回调用失败");
    expect(onVerifyReadback).toHaveBeenCalledTimes(1);
    expect(
      screen.queryByRole("button", { name: "系统读回核验" }),
    ).not.toBeInTheDocument();
    expect(screen.getByRole("button", { name: "重新校验" })).toBeVisible();
    expect(
      screen.getAllByText("已写入目标会话，完整历史尚未通过目标读回。").length,
    ).toBeGreaterThan(0);
    expect(screen.getByRole("button", { name: "重新配置" })).toBeDisabled();
    expect(onRestore).toHaveBeenCalledTimes(1);
    expect(screen.queryByText(/SECRET/u)).toBeNull();
  });

  it("automatically runs readback after native write and shows target open guidance", async () => {
    const user = userEvent.setup();
    const written = attempt("nativeWritten");
    const verified = attempt("nativeReadbackVerified");
    const onVerifyReadback = vi.fn(async () => verified);
    const { props } = renderDialog({
      onRestore: vi.fn(async () => [written]),
      onVerifyReadback,
    });
    await readPackage(user);
    await user.click(
      screen.getByRole("button", { name: "确认恢复至目标软件" }),
    );

    await waitFor(() => expect(onVerifyReadback).toHaveBeenCalledTimes(1));
    expect(onVerifyReadback).toHaveBeenCalledWith(written.attemptId);
    expect(
      await screen.findByText("已恢复到 Codex", {
        exact: true,
        selector: "strong",
      }),
    ).toBeVisible();
    expect(screen.getByText(/打开 Codex 桌面端历史抽屉/u)).toBeVisible();
    expect(
      screen.queryByRole("button", { name: "系统读回核验" }),
    ).not.toBeInTheDocument();
    expect(props.onRestore).toHaveBeenCalledTimes(1);
  });

  it("supports drag-and-drop package auto-recognition and rejects unsupported extensions", async () => {
    const onReadPackage = vi.fn(async () => multiProviderPackage());
    renderDialog({ onReadPackage });

    const dropzone = screen.getByTestId("import-package-dropzone");
    fireEvent.dragOver(dropzone, {
      dataTransfer: { dropEffect: "none" },
    });
    expect(dropzone).toHaveAttribute("data-drag-over", "true");
    expect(screen.getByText("松开鼠标，立即识别会话包")).toBeVisible();

    const unsupportedFile = new File(["oops"], "screenshot.png", {
      type: "image/png",
    });
    Object.defineProperty(unsupportedFile, "path", {
      value: "/tmp/screenshot.png",
    });
    fireEvent.drop(dropzone, {
      dataTransfer: {
        files: [unsupportedFile],
        getData: () => "",
      },
    });
    expect(dropzone).toHaveAttribute("data-drag-over", "false");
    expect(await screen.findByRole("alert")).toHaveTextContent(
      "仅支持 .json 或 .fyagent-session",
    );
    expect(onReadPackage).not.toHaveBeenCalled();

    const packageFile = new File(["{}"], "codex.fyagent-session", {
      type: "application/json",
    });
    Object.defineProperty(packageFile, "path", {
      value: "/tmp/codex.fyagent-session",
    });
    fireEvent.drop(dropzone, {
      dataTransfer: {
        files: [packageFile],
        getData: () => "",
      },
    });

    await screen.findByText("会话包解析成功", { exact: true });
    expect(onReadPackage).toHaveBeenCalledWith("/tmp/codex.fyagent-session");
  });

  it.each([
    ["needsReconciliation", "写入结果待核对"],
    ["ambiguous", "恢复操作待确认"],
    ["failed", "恢复未完全成功"],
  ] as const)(
    "does not present %s as a green success",
    async (stage, expectedHeading) => {
      const user = userEvent.setup();
      renderDialog({
        onRestore: vi.fn(async () => [attempt(stage)]),
      });
      await readPackage(user);
      await user.click(
        screen.getByRole("button", { name: "确认恢复至目标软件" }),
      );

      expect(
        await screen.findByText(expectedHeading, {
          exact: true,
          selector: "strong",
        }),
      ).toBeVisible();
      expect(
        screen.queryByText("恢复执行完成", { exact: true }),
      ).not.toBeInTheDocument();
      if (stage === "failed") {
        expect(screen.getByText(/目标数据库正在被占用/u)).toBeInTheDocument();
        expect(screen.getByText(/不要重新提交整个批次/u)).toBeInTheDocument();
        expect(screen.queryByText(/"database_locked"/u)).toBeNull();
      }
    },
  );

  it("renders a JSON-string native error as a readable message", async () => {
    const user = userEvent.setup();
    renderDialog({
      onRestore: vi.fn(async () => {
        throw new Error(
          JSON.stringify({
            code: "database_locked",
            detail: { path: "/tmp/provider.db" },
          }),
        );
      }),
    });
    await readPackage(user);
    await user.click(
      screen.getByRole("button", { name: "确认恢复至目标软件" }),
    );

    const alert = await screen.findByRole("alert");
    expect(alert).toHaveFocus();
    expect(
      within(alert).getByText("目标数据库正在被占用，请先关闭目标客户端", {
        exact: true,
      }),
    ).toBeVisible();
    expect(alert).not.toHaveTextContent("database_locked");
    expect(alert).not.toHaveTextContent('{"code"');
  });

  it("rejects an empty restore receipt list instead of showing success", async () => {
    const user = userEvent.setup();
    renderDialog({ onRestore: vi.fn(async () => []) });
    await readPackage(user);
    await user.click(
      screen.getByRole("button", { name: "确认恢复至目标软件" }),
    );

    expect(
      await screen.findByText("暂无导入记录", { exact: true }),
    ).toBeVisible();
    expect(
      screen.queryByText("恢复执行完成", { exact: true }),
    ).not.toBeInTheDocument();
  });

  it("shows incomplete summary title instead of empty-record title when partial results do not cover all selected snapshots", async () => {
    const user = userEvent.setup();
    renderDialog({
      onRestore: vi.fn(async () => [
        {
          ...attempt("nativeReadbackVerified"),
          snapshotId: `fys1:${"9".repeat(64)}`,
        },
      ]),
    });
    await readPackage(user);
    await user.click(
      screen.getByRole("button", { name: "确认恢复至目标软件" }),
    );

    expect(
      await screen.findByText("尚未收到完整导入结果", { exact: true }),
    ).toBeVisible();
    expect(
      screen.queryByText("暂无导入记录", { exact: true }),
    ).not.toBeInTheDocument();
  });

  it("preserves an unconfirmed request when the controlled dialog closes and reopens", async () => {
    const user = userEvent.setup();
    const onRestore = vi.fn(async () => {
      throw new Error("timeout");
    });
    const props = {
      onReadPackage: vi.fn(async () => multiProviderPackage()),
      onRestore,
      onPickPackageFile: vi.fn(async () => "/tmp/package.json"),
      onPickDirectory: vi.fn(async () => "/tmp/target-workspace"),
      localProbes: { codex: probe("codex", true) },
      initialTargetWorkspace: "/tmp/target-workspace",
      originRef: undefined,
    };
    function Harness() {
      const [open, setOpen] = useState(true);
      const [workspace, setWorkspace] = useState(props.initialTargetWorkspace);
      return (
        <>
          <button
            onClick={() => {
              setWorkspace("/tmp/other-session");
              setOpen(true);
            }}
          >
            重新打开
          </button>
          <ImportPackageDialog
            {...props}
            initialTargetWorkspace={workspace}
            open={open}
            onOpenChange={setOpen}
          />
        </>
      );
    }
    render(<Harness />);
    await readPackage(user);
    await user.click(
      screen.getByRole("button", { name: "确认恢复至目标软件" }),
    );
    await screen.findByText("目标恢复调用 · 未收到完整结果");
    await user.keyboard("{Escape}");
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
    await user.click(screen.getByRole("button", { name: "重新打开" }));
    await screen.findByRole("dialog");
    expect(
      screen.getByRole("button", { name: "确认恢复至目标软件" }),
    ).toBeDisabled();
    expect(screen.getByLabelText("绑定目标机器工作区目录：")).toHaveValue(
      "/tmp/target-workspace",
    );
    expect(onRestore).toHaveBeenCalledTimes(1);
  });

  it("starts each fresh controlled opening from the current workspace and default copy policy", async () => {
    const user = userEvent.setup();
    const { props, rerender } = renderDialog();
    await readPackage(user);
    await user.click(screen.getByRole("radio", { name: /另存为新副本/u }));
    await user.clear(screen.getByLabelText("绑定目标机器工作区目录："));
    await user.type(
      screen.getByLabelText("绑定目标机器工作区目录："),
      "/tmp/discarded-draft",
    );
    await user.keyboard("{Escape}");
    expect(props.onOpenChange).toHaveBeenCalledWith(false);
    rerender(<ImportPackageDialog {...props} open={false} />);
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
    rerender(
      <ImportPackageDialog
        {...props}
        initialTargetWorkspace="/tmp/current-session"
      />,
    );
    await readPackage(user);
    expect(screen.getByLabelText("绑定目标机器工作区目录：")).toHaveValue(
      "/tmp/current-session",
    );
    expect(screen.getByRole("radio", { name: /默认策略/u })).toBeChecked();
    expect(props.onRestore).not.toHaveBeenCalled();
  });

  it.each(["missingSnapshot", "foreignRequest", "differentKind"] as const)(
    "keeps the original request locked after %s receipts",
    async (mismatch) => {
      const user = userEvent.setup();
      const readResult = multiProviderPackage();
      const copy = structuredClone(readResult.package.sessions[0]);
      copy.snapshotId = `fys1:${"c".repeat(64)}`;
      readResult.package.sessions.push(copy);
      const onRestore = vi.fn(
        async (_request: RestoreRequest): Promise<RestoreAttempt[]> => {
          throw new Error("timeout");
        },
      );
      const onReviewRestore = vi.fn(async () => {
        const request = onRestore.mock.calls[0][0];
        const selected =
          mismatch === "missingSnapshot"
            ? request.snapshotIds.slice(0, 1)
            : request.snapshotIds;
        return selected.map((snapshotId, index) => ({
          ...attempt("failed"),
          attemptId: `receipt-${index}`,
          snapshotId,
          requestId:
            mismatch === "foreignRequest"
              ? "foreign-request"
              : request.requestId,
          requestKind:
            mismatch === "differentKind"
              ? ("saveAsNewCopy" as const)
              : request.requestKind,
        }));
      });
      renderDialog({
        onReadPackage: vi.fn(async () => readResult),
        onRestore,
        onReviewRestore,
      });
      await readPackage(user);
      await user.click(
        screen.getByRole("button", { name: "确认恢复至目标软件" }),
      );
      await screen.findByText("目标恢复调用 · 未收到完整结果");
      await user.click(
        screen.getByRole("button", { name: "重新核对导入结果" }),
      );
      await waitFor(() => expect(onReviewRestore).toHaveBeenCalledTimes(1));
      await waitFor(() =>
        expect(screen.queryByRole("button", { name: "正在核对…" })).toBeNull(),
      );
      expect(screen.queryByRole("button", { name: "重试同一恢复" })).toBeNull();
      const reconfigure = screen.queryByRole("button", { name: "重新配置" });
      if (reconfigure) expect(reconfigure).toBeDisabled();
      else
        expect(
          screen.getByRole("button", { name: "确认恢复至目标软件" }),
        ).toBeDisabled();
      expect(onRestore).toHaveBeenCalledTimes(1);
    },
  );

  it.each(["sourceUnreadable", "packageMalformed", "packageUnknownField"])(
    "keeps the path and returns focus for %s without a target write",
    async (code) => {
      const user = userEvent.setup();
      const onReadPackage = vi
        .fn<(path: string) => Promise<ReadSessionPackageResult>>()
        .mockRejectedValueOnce({
          code,
          detail: { reason: "SECRET", path: "/private/source" },
        })
        .mockResolvedValueOnce(multiProviderPackage());
      const { props } = renderDialog({ onReadPackage });
      await user.type(
        screen.getByLabelText("迁移包文件 (.json)："),
        "/tmp/broken.json",
      );
      await user.click(screen.getByRole("button", { name: "解析会话包" }));
      const alert = await screen.findByRole("alert");
      expect(alert).toHaveTextContent("未调用目标恢复，未写入目标会话");
      expect(alert).not.toHaveTextContent("SECRET");
      await user.click(screen.getByRole("button", { name: "返回编辑位置" }));
      const input = screen.getByLabelText("迁移包文件 (.json)：");
      expect(input).toHaveFocus();
      expect(input).toHaveValue("/tmp/broken.json");
      await user.clear(input);
      await user.type(input, "/tmp/fixed.json");
      await user.click(screen.getByRole("button", { name: "解析会话包" }));
      await screen.findByText("会话包解析成功", { exact: true });
      expect(onReadPackage).toHaveBeenLastCalledWith("/tmp/fixed.json");
      expect(props.onRestore).not.toHaveBeenCalled();
    },
  );

  it("keeps every partial result visible and refuses batch reconfiguration", async () => {
    const user = userEvent.setup();
    const readResult = multiProviderPackage();
    const copy = structuredClone(readResult.package.sessions[0]);
    copy.snapshotId = `fys1:${"c".repeat(64)}`;
    readResult.package.sessions.push(copy);
    renderDialog({
      onReadPackage: vi.fn(async () => readResult),
      onRestore: vi.fn(async () => [
        attempt("nativeReadbackVerified"),
        {
          ...attempt("needsReconciliation"),
          attemptId: "partial-2",
          snapshotId: copy.snapshotId,
        },
      ]),
    });
    await readPackage(user);
    await user.click(
      screen.getByRole("button", { name: "确认恢复至目标软件" }),
    );
    await screen.findByText("写入结果待核对", {
      exact: true,
      selector: "strong",
    });
    expect(
      screen.getByText("已写入，目标完整历史已通过系统读回。"),
    ).toBeVisible();
    expect(screen.getByText(/目标会话完整写入状态待核对/u)).toBeVisible();
    expect(screen.getByRole("button", { name: "重新配置" })).toBeDisabled();
  });

  it("ignores an old package read after close and reopen", async () => {
    const user = userEvent.setup();
    const stale = deferred<ReadSessionPackageResult>();
    const current = deferred<ReadSessionPackageResult>();
    const onReadPackage = vi.fn((path: string) =>
      path.includes("stale") ? stale.promise : current.promise,
    );
    const pickPaths = ["/tmp/stale.json", "/tmp/current.json"];

    function Harness() {
      const [open, setOpen] = useState(true);
      return (
        <>
          <button type="button" onClick={() => setOpen(true)}>
            重新打开导入
          </button>
          <ImportPackageDialog
            open={open}
            onOpenChange={setOpen}
            onReadPackage={onReadPackage}
            onRestore={vi.fn(async () => [attempt("nativeWritten")])}
            onPickPackageFile={vi.fn(async () => pickPaths.shift() ?? null)}
            onPickDirectory={vi.fn(async () => "/tmp/workspace")}
            localProbes={{ codex: probe("codex", true) }}
            initialTargetWorkspace="/tmp/workspace"
            originRef={undefined}
          />
        </>
      );
    }

    render(<Harness />);
    await user.click(screen.getByRole("button", { name: "选择文件" }));
    await user.click(screen.getByRole("button", { name: "解析会话包" }));
    await user.keyboard("{Escape}");
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());

    await user.click(screen.getByRole("button", { name: "重新打开导入" }));
    await user.click(screen.getByRole("button", { name: "选择文件" }));
    await user.click(screen.getByRole("button", { name: "解析会话包" }));
    current.resolve(multiProviderPackage());
    await screen.findByText("会话包解析成功", { exact: true });

    const staleResult = multiProviderPackage();
    staleResult.package.sessions = [
      migratableSessionSchema.parse({
        ...staleResult.package.sessions[0],
        title: "过期异步结果",
      }),
    ];
    stale.resolve(staleResult);

    await waitFor(() =>
      expect(
        screen.queryByText("过期异步结果", { exact: false }),
      ).not.toBeInTheDocument(),
    );
    expect(screen.getByText("Codex 会话", { exact: false })).toBeVisible();
  });

  it("isolates native drag-and-drop listeners when the persistent surface is hidden", async () => {
    const onReadPackage = vi.fn(async () => multiProviderPackage());
    const props = {
      open: true,
      onOpenChange: vi.fn(),
      onReadPackage,
      onRestore: vi.fn(async () => [attempt("nativeWritten")]),
      onPickPackageFile: vi.fn(async () => "/tmp/multi-provider.json"),
      onPickDirectory: vi.fn(async () => "/tmp/target-workspace"),
      localProbes: { codex: probe("codex", true) },
      initialTargetWorkspace: "/tmp/target-workspace",
      originRef: undefined,
    };

    const view = render(
      <PersistentSurface active>
        <ImportPackageDialog {...props} />
      </PersistentSurface>,
    );
    expect(nativeDropListeners.size).toBe(1);

    view.rerender(
      <PersistentSurface active={false}>
        <ImportPackageDialog {...props} />
      </PersistentSurface>,
    );
    expect(nativeDropListeners.size).toBe(0);

    act(() => {
      emitNativeDrop({ type: "drop", paths: ["/tmp/background-drop.json"] });
    });
    expect(onReadPackage).not.toHaveBeenCalled();

    view.rerender(
      <PersistentSurface active>
        <ImportPackageDialog {...props} />
      </PersistentSurface>,
    );
    expect(nativeDropListeners.size).toBe(1);
    act(() => {
      emitNativeDrop({ type: "drop", paths: ["/tmp/foreground-drop.json"] });
    });
    await screen.findByText("会话包解析成功", { exact: true });
    expect(onReadPackage).toHaveBeenCalledTimes(1);
    expect(onReadPackage).toHaveBeenCalledWith("/tmp/foreground-drop.json");
  });

  it("deduplicates a single drop arriving through both native and DOM events before rerender", async () => {
    const pending = deferred<ReadSessionPackageResult>();
    const onReadPackage = vi.fn(() => pending.promise);
    renderDialog({ onReadPackage });

    const dropzone = screen.getByTestId("import-package-dropzone");
    const droppedFile = new File(["{}"], "same-pkg.json", {
      type: "application/json",
    });
    Object.defineProperty(droppedFile, "path", { value: "/tmp/same-pkg.json" });

    act(() => {
      emitNativeDrop({ type: "drop", paths: ["/tmp/same-pkg.json"] });
      fireEvent.drop(dropzone, {
        dataTransfer: {
          files: [droppedFile],
          getData: () => "",
        },
      });
    });

    expect(onReadPackage).toHaveBeenCalledTimes(1);
    expect(onReadPackage).toHaveBeenCalledWith("/tmp/same-pkg.json");

    pending.resolve(multiProviderPackage());
    await screen.findByText("会话包解析成功", { exact: true });
  });

  it("rejects remote UNC file:// hosts and refuses to mix a pathless File with an unrelated text/uri-list", async () => {
    const onReadPackage = vi.fn(async () => multiProviderPackage());
    renderDialog({ onReadPackage });
    const dropzone = screen.getByTestId("import-package-dropzone");

    // UNC remote host must never be truncated to /share/session.json
    fireEvent.drop(dropzone, {
      dataTransfer: {
        files: [],
        getData: (type: string) =>
          type === "text/uri-list" ? "file://server/share/session.json" : "",
      },
    });
    expect(await screen.findByRole("alert")).toHaveTextContent(
      /网络共享路径|远程文件地址/u,
    );
    expect(onReadPackage).not.toHaveBeenCalled();

    // Standard HTML5 File without .path must NOT fall back to an unrelated URI
    const pathlessFile = new File(["{}"], "real-drop.json", {
      type: "application/json",
    });
    fireEvent.drop(dropzone, {
      dataTransfer: {
        files: [pathlessFile],
        getData: (type: string) =>
          type === "text/uri-list" ? "file:///tmp/wrong-other.json" : "",
      },
    });
    const fileAlert = await screen.findByRole("alert");
    expect(fileAlert).toHaveTextContent("real-drop.json");
    expect(fileAlert).toHaveTextContent(/点击「选择文件」/u);
    expect(onReadPackage).not.toHaveBeenCalled();

    // Empty files + local file:// URI succeeds
    fireEvent.drop(dropzone, {
      dataTransfer: {
        files: [],
        getData: (type: string) =>
          type === "text/uri-list"
            ? "file://localhost/tmp/local-uri-pkg.json"
            : "",
      },
    });
    await screen.findByText("会话包解析成功", { exact: true });
    expect(onReadPackage).toHaveBeenCalledTimes(1);
    expect(onReadPackage).toHaveBeenCalledWith("/tmp/local-uri-pkg.json");
  });

  it("treats a resolved nativeWritten receipt carrying lastError as a readback failure with retry", async () => {
    const user = userEvent.setup();
    const written = attempt("nativeWritten");
    const stillWrittenWithError: RestoreAttempt = {
      ...written,
      lastError: { code: "nativeProtocolFailed", detail: { reason: "SECRET" } },
    };
    const verified = attempt("nativeReadbackVerified");
    const onVerifyReadback = vi
      .fn<(attemptId: string) => Promise<RestoreAttempt>>()
      .mockResolvedValueOnce(stillWrittenWithError)
      .mockResolvedValueOnce(verified);

    renderDialog({
      onRestore: vi.fn(async () => [written]),
      onVerifyReadback,
    });
    await readPackage(user);
    await user.click(
      screen.getByRole("button", { name: "确认恢复至目标软件" }),
    );

    await screen.findByText("目标读回校验失败");
    expect(screen.queryByText(/SECRET/u)).toBeNull();
    const retryBtn = screen.getByRole("button", { name: "重新校验" });
    expect(retryBtn).toBeVisible();

    await user.click(retryBtn);
    expect(
      await screen.findByText("已恢复到 Codex", {
        exact: true,
        selector: "strong",
      }),
    ).toBeVisible();
    expect(onVerifyReadback).toHaveBeenCalledTimes(2);
  });
});

function twoCodexSnapshotPackage(): ReadSessionPackageResult {
  const readResult = multiProviderPackage();
  const copy = structuredClone(readResult.package.sessions[0]);
  copy.snapshotId = `fys1:${"c".repeat(64)}`;
  copy.title = "Codex 第二个会话";
  readResult.package.sessions.push(copy);
  return readResult;
}

describe("issue #493 import deadlock recovery", () => {
  beforeEach(() => {
    nativeDropListeners.clear();
  });

  it("keeps the loaded package editable and focuses the workspace after a missing target directory", async () => {
    const user = userEvent.setup();
    const onReadPackage = vi.fn(async () => multiProviderPackage());
    const onPickDirectory = vi.fn(async () => "D:\\work\\demo");
    const onRestore = vi
      .fn<(request: RestoreRequest) => Promise<RestoreAttempt[]>>()
      .mockRejectedValueOnce({
        code: "targetDirectoryNotFound",
        detail: { path: "D:\\missing" },
      })
      .mockImplementationOnce(async (request) => [
        {
          ...attempt("nativeReadbackVerified"),
          requestId: request.requestId,
          snapshotId: request.snapshotIds[0],
        },
      ]);
    const onReviewRestore = vi.fn(async () => []);
    renderDialog({
      onReadPackage,
      onPickDirectory,
      onRestore,
      onReviewRestore,
    });
    await readPackage(user);
    await user.click(
      screen.getByRole("button", { name: "确认恢复至目标软件" }),
    );

    const workspace = screen.getByLabelText("绑定目标机器工作区目录：");
    await waitFor(() => expect(workspace).toHaveFocus());
    expect(workspace).toBeEnabled();
    expect(screen.getByRole("alert")).toHaveTextContent("目标工作区目录不存在");
    expect(screen.getByRole("alert")).toHaveTextContent("本次未写入任何会话");
    expect(screen.queryByText("目标恢复调用 · 未收到完整结果")).toBeNull();
    expect(screen.queryByText(/可能存在部分写入/u)).toBeNull();
    expect(
      screen.queryByRole("button", { name: "重新核对导入结果" }),
    ).toBeNull();
    expect(screen.getByText("会话包解析成功", { exact: true })).toBeVisible();
    expect(screen.getByText(/已选 1 \//u)).toBeVisible();
    expect(screen.getByRole("button", { name: "上一步" })).toBeEnabled();
    expect(screen.getByRole("button", { name: "选择目录" })).toBeEnabled();

    await user.click(screen.getByRole("button", { name: "选择目录" }));
    expect(workspace).toHaveValue("D:\\work\\demo");
    const confirm = screen.getByRole("button", { name: "确认恢复至目标软件" });
    expect(confirm).toBeEnabled();
    await user.click(confirm);

    expect(
      await screen.findByText("已恢复到 Codex", {
        exact: true,
        selector: "strong",
      }),
    ).toBeVisible();
    expect(onReadPackage).toHaveBeenCalledTimes(1);
    expect(onRestore).toHaveBeenCalledTimes(2);
    expect(onReviewRestore).not.toHaveBeenCalled();
    const [first] = onRestore.mock.calls[0];
    const [second] = onRestore.mock.calls[1];
    expect(second.targetWorkspace).toBe("D:\\work\\demo");
    expect(second.snapshotIds).toEqual(first.snapshotIds);
    expect(second.requestId).not.toBe(first.requestId);
  });

  it.each([
    "targetDirectoryNotFound",
    "providerMismatch",
    "providerVersionUnsupported",
    "targetStoreUnidentified",
    "sourceSnapshotConflict",
    "packageMalformed",
    "packageSchemaUnsupported",
    "packageUnknownField",
    "identityFieldInvalid",
  ])(
    "keeps the draft editable after the pre-write rejection %s",
    async (code) => {
      const user = userEvent.setup();
      const onRestore = vi.fn(async (): Promise<RestoreAttempt[]> => {
        throw { code, detail: { reason: "SECRET /private/provider.db" } };
      });
      const { props } = renderDialog({ onRestore });
      await readPackage(user);
      await user.click(
        screen.getByRole("button", { name: "确认恢复至目标软件" }),
      );
      const alert = await screen.findByRole("alert");
      expect(alert).toHaveTextContent("本次未写入任何会话");
      expect(alert).not.toHaveTextContent(/SECRET|private\/provider/u);
      expect(
        screen.getByRole("button", { name: "确认恢复至目标软件" }),
      ).toBeEnabled();
      expect(screen.getByRole("button", { name: "上一步" })).toBeEnabled();
      expect(screen.getByLabelText("绑定目标机器工作区目录：")).toBeEnabled();
      expect(
        screen.getByRole("radio", { name: /另存为新副本/u }),
      ).toBeEnabled();
      await user.keyboard("{Escape}");
      expect(props.onOpenChange).toHaveBeenCalledWith(false);
      expect(screen.getByTestId("import-package-dropzone")).toBeVisible();
    },
  );

  it.each([
    "receiptStoreFailed",
    "attemptNotFound",
    "idempotencySlotTaken",
    "reconciliationRequired",
    "nativeImportFailed",
  ])(
    "keeps the request locked after the unconfirmed rejection %s",
    async (code) => {
      const user = userEvent.setup();
      const onRestore = vi.fn(async (): Promise<RestoreAttempt[]> => {
        throw { code };
      });
      renderDialog({ onRestore, onReviewRestore: vi.fn(async () => []) });
      await readPackage(user);
      await user.click(
        screen.getByRole("button", { name: "确认恢复至目标软件" }),
      );
      await screen.findByText("目标恢复调用 · 未收到完整结果");
      expect(
        screen.getByRole("button", { name: "确认恢复至目标软件" }),
      ).toBeDisabled();
      expect(screen.getByLabelText("绑定目标机器工作区目录：")).toBeDisabled();
      expect(screen.getByRole("button", { name: "上一步" })).toBeDisabled();
    },
  );

  it.each(["Escape", "完成"] as const)(
    "starts fresh after closing a mixed verified and failed batch with %s",
    async (closeWith) => {
      const user = userEvent.setup();
      const onRestore = vi.fn(async (request: RestoreRequest) => [
        {
          ...attempt("nativeReadbackVerified"),
          attemptId: "verified-1",
          requestId: request.requestId,
          snapshotId: request.snapshotIds[0],
        },
        {
          ...attempt("failed"),
          attemptId: "failed-2",
          requestId: request.requestId,
          snapshotId: request.snapshotIds[1],
        },
      ]);
      function Harness() {
        const [open, setOpen] = useState(true);
        return (
          <>
            <button type="button" onClick={() => setOpen(true)}>
              重新打开导入
            </button>
            <ImportPackageDialog
              open={open}
              onOpenChange={setOpen}
              onReadPackage={vi.fn(async () => twoCodexSnapshotPackage())}
              onRestore={onRestore}
              onPickPackageFile={vi.fn(async () => "/tmp/two.json")}
              onPickDirectory={vi.fn(async () => "/tmp/target-workspace")}
              localProbes={{ codex: probe("codex", true) }}
              initialTargetWorkspace="/tmp/target-workspace"
              originRef={undefined}
              onReviewRestore={vi.fn(async () => [])}
            />
          </>
        );
      }
      render(<Harness />);
      await readPackage(user);
      await user.click(
        screen.getByRole("button", { name: "确认恢复至目标软件" }),
      );
      await screen.findByText("本次未向目标位置写入会话记录。");
      expect(screen.getByRole("button", { name: "重新配置" })).toBeDisabled();
      expect(screen.queryByRole("button", { name: "重试同一恢复" })).toBeNull();

      if (closeWith === "Escape") await user.keyboard("{Escape}");
      else await user.click(screen.getByRole("button", { name: "完成" }));
      await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
      await user.click(screen.getByRole("button", { name: "重新打开导入" }));
      await screen.findByRole("dialog");
      expect(screen.getByTestId("import-package-dropzone")).toBeVisible();
      expect(screen.getByLabelText("迁移包文件 (.json)：")).toHaveValue("");
      expect(screen.queryByText("会话包解析成功")).toBeNull();
      expect(screen.queryByText("本次未向目标位置写入会话记录。")).toBeNull();
      expect(onRestore).toHaveBeenCalledTimes(1);
    },
  );

  it("starts fresh after a historical unresolved package reconciles to failed", async () => {
    const user = userEvent.setup();
    const sample = multiProviderPackage();
    const historical = {
      ...attempt("needsReconciliation"),
      attemptId: "historical-1",
      requestId: "historical-request",
      snapshotId: sample.package.sessions[0].snapshotId,
    };
    const { props } = renderDialog({
      onReadPackage: vi.fn(async () => ({ ...sample, attempts: [historical] })),
      onReviewRestore: vi.fn(async () => [
        { ...historical, stage: "failed" as const },
      ]),
    });
    await user.click(screen.getByRole("button", { name: "选择文件" }));
    await user.click(screen.getByRole("button", { name: "解析会话包" }));
    await screen.findByText("写入结果待核对", {
      exact: true,
      selector: "strong",
    });
    await user.click(screen.getByRole("button", { name: "重新核对导入结果" }));
    await screen.findByText("本次未向目标位置写入会话记录。");
    await user.click(screen.getByRole("button", { name: "完成" }));
    expect(props.onOpenChange).toHaveBeenCalledWith(false);
    expect(screen.getByTestId("import-package-dropzone")).toBeVisible();
    expect(props.onRestore).not.toHaveBeenCalled();
  });

  it("unlocks a lost defaultImport reply from the existing default-slot receipt", async () => {
    const user = userEvent.setup();
    const onRestore = vi.fn(
      async (_request: RestoreRequest): Promise<RestoreAttempt[]> => {
        throw new Error("IPC timeout");
      },
    );
    const onReviewRestore = vi.fn(async () => {
      const [request] = onRestore.mock.calls[0];
      return [
        {
          ...attempt("nativeReadbackVerified"),
          attemptId: "slot-owner",
          requestId: "req-A",
          requestKind: "defaultImport" as const,
          snapshotId: request.snapshotIds[0],
        },
      ];
    });
    const onReviewResolved = vi.fn();
    const { props } = renderDialog({
      onRestore,
      onReviewRestore,
      onReviewResolved,
    });
    await readPackage(user);
    await user.click(
      screen.getByRole("button", { name: "确认恢复至目标软件" }),
    );
    await screen.findByText("目标恢复调用 · 未收到完整结果");
    await user.click(screen.getByRole("button", { name: "重新核对导入结果" }));

    expect(
      await screen.findByText("已恢复到 Codex", {
        exact: true,
        selector: "strong",
      }),
    ).toBeVisible();
    const [request] = onRestore.mock.calls[0];
    expect(onReviewResolved).toHaveBeenCalledWith(
      [expect.objectContaining({ attemptId: "slot-owner" })],
      request.requestId,
    );
    expect(screen.queryByText("目标恢复调用 · 未收到完整结果")).toBeNull();
    expect(screen.getByRole("button", { name: "完成" })).toBeEnabled();
    await user.click(screen.getByRole("button", { name: "完成" }));
    expect(props.onOpenChange).toHaveBeenCalledWith(false);
    expect(screen.getByTestId("import-package-dropzone")).toBeVisible();
    expect(onRestore).toHaveBeenCalledTimes(1);
  });

  it("never offers a blind retry for a foreign failed default-slot receipt", async () => {
    const user = userEvent.setup();
    const onRestore = vi.fn(
      async (_request: RestoreRequest): Promise<RestoreAttempt[]> => {
        throw new Error("IPC timeout");
      },
    );
    const onReviewRestore = vi.fn(async () => {
      const [request] = onRestore.mock.calls[0];
      return [
        {
          ...attempt("failed"),
          attemptId: "slot-owner",
          requestId: "req-A",
          requestKind: "defaultImport" as const,
          snapshotId: request.snapshotIds[0],
        },
      ];
    });
    const { props } = renderDialog({ onRestore, onReviewRestore });
    await readPackage(user);
    await user.click(
      screen.getByRole("button", { name: "确认恢复至目标软件" }),
    );
    await screen.findByText("目标恢复调用 · 未收到完整结果");
    await user.click(screen.getByRole("button", { name: "重新核对导入结果" }));
    await screen.findByText("本次未向目标位置写入会话记录。");
    expect(screen.queryByRole("button", { name: "重试同一恢复" })).toBeNull();
    expect(screen.getByRole("button", { name: "重新配置" })).toBeDisabled();
    await user.keyboard("{Escape}");
    expect(props.onOpenChange).toHaveBeenCalledWith(false);
    expect(screen.getByTestId("import-package-dropzone")).toBeVisible();
    expect(onRestore).toHaveBeenCalledTimes(1);
  });

  it("does not let a default-slot receipt resolve a lost saveAsNewCopy reply", async () => {
    const user = userEvent.setup();
    const onRestore = vi.fn(
      async (_request: RestoreRequest): Promise<RestoreAttempt[]> => {
        throw new Error("IPC timeout");
      },
    );
    const onReviewRestore = vi.fn(async () => {
      const [request] = onRestore.mock.calls[0];
      return [
        {
          ...attempt("nativeReadbackVerified"),
          attemptId: "slot-owner",
          requestId: "req-A",
          requestKind: "defaultImport" as const,
          snapshotId: request.snapshotIds[0],
        },
      ];
    });
    const onReviewResolved = vi.fn();
    renderDialog({ onRestore, onReviewRestore, onReviewResolved });
    await readPackage(user);
    await user.click(screen.getByRole("radio", { name: /另存为新副本/u }));
    await user.click(
      screen.getByRole("button", { name: "确认恢复至目标软件" }),
    );
    await screen.findByText("目标恢复调用 · 未收到完整结果");
    await user.click(screen.getByRole("button", { name: "重新核对导入结果" }));
    await waitFor(() => expect(onReviewRestore).toHaveBeenCalledTimes(1));
    await waitFor(() =>
      expect(screen.queryByRole("button", { name: "正在核对…" })).toBeNull(),
    );
    expect(onReviewResolved).not.toHaveBeenCalled();
    expect(
      screen.getByRole("button", { name: "确认恢复至目标软件" }),
    ).toBeDisabled();
    expect(screen.queryByText("已恢复到 Codex")).toBeNull();
  });

  it("keeps a separate readback retry on every remaining written card", async () => {
    const user = userEvent.setup();
    const onRestore = vi.fn(async (request: RestoreRequest) => [
      {
        ...attempt("nativeWritten"),
        attemptId: "written-1",
        requestId: request.requestId,
        snapshotId: request.snapshotIds[0],
      },
      {
        ...attempt("nativeWritten"),
        attemptId: "written-2",
        requestId: request.requestId,
        snapshotId: request.snapshotIds[1],
      },
    ]);
    const onVerifyReadback = vi
      .fn<(attemptId: string) => Promise<RestoreAttempt>>()
      .mockRejectedValueOnce({ code: "nativeProtocolFailed" })
      .mockRejectedValueOnce({ code: "nativeProtocolFailed" })
      .mockImplementation(async (attemptId) => ({
        ...attempt("nativeReadbackVerified"),
        attemptId,
        requestId: onRestore.mock.calls[0][0].requestId,
        snapshotId:
          attemptId === "written-1"
            ? onRestore.mock.calls[0][0].snapshotIds[0]
            : onRestore.mock.calls[0][0].snapshotIds[1],
      }));
    renderDialog({
      onReadPackage: vi.fn(async () => twoCodexSnapshotPackage()),
      onRestore,
      onVerifyReadback,
    });
    await readPackage(user);
    await user.click(
      screen.getByRole("button", { name: "确认恢复至目标软件" }),
    );
    await screen.findByText("目标读回调用失败");
    const retries = screen.getAllByRole("button", { name: "重新校验" });
    expect(retries).toHaveLength(2);

    await user.click(retries[0]);
    await waitFor(() => expect(onVerifyReadback).toHaveBeenCalledTimes(3));
    expect(onVerifyReadback).toHaveBeenLastCalledWith("written-1");
    await waitFor(() =>
      expect(screen.getAllByRole("button", { name: "重新校验" })).toHaveLength(
        1,
      ),
    );
    expect(screen.getByRole("alert")).toHaveTextContent("目标读回调用失败");

    await user.click(screen.getByRole("button", { name: "重新校验" }));
    expect(
      await screen.findByText("已恢复到 Codex", {
        exact: true,
        selector: "strong",
      }),
    ).toBeVisible();
    expect(onVerifyReadback).toHaveBeenLastCalledWith("written-2");
    expect(screen.queryByRole("button", { name: "重新校验" })).toBeNull();
    expect(onRestore).toHaveBeenCalledTimes(1);
  });

  it("handles same-request retry hitting targetDirectoryNotFound without misleading configure-step copy or unresolved deadlock", async () => {
    const user = userEvent.setup();
    const onRestore = vi
      .fn<(request: RestoreRequest) => Promise<RestoreAttempt[]>>()
      .mockImplementationOnce(async (request) => [
        {
          ...attempt("failed"),
          attemptId: "failed-1",
          requestId: request.requestId,
          snapshotId: request.snapshotIds[0],
        },
      ])
      .mockRejectedValueOnce({
        code: "targetDirectoryNotFound",
        detail: { path: "/tmp/target-workspace" },
      });

    function Harness() {
      const [open, setOpen] = useState(true);
      return (
        <>
          <button type="button" onClick={() => setOpen(true)}>
            重新打开导入
          </button>
          <ImportPackageDialog
            open={open}
            onOpenChange={setOpen}
            onReadPackage={vi.fn(async () => multiProviderPackage())}
            onRestore={onRestore}
            onPickPackageFile={vi.fn(async () => "/tmp/multi-provider.json")}
            onPickDirectory={vi.fn(async () => "/tmp/new-workspace")}
            localProbes={{ codex: probe("codex", true) }}
            initialTargetWorkspace="/tmp/target-workspace"
            originRef={undefined}
            onReviewRestore={vi.fn(async () => [])}
          />
        </>
      );
    }

    render(<Harness />);
    await readPackage(user);
    await user.click(
      screen.getByRole("button", { name: "确认恢复至目标软件" }),
    );
    const retryBtn = await screen.findByRole("button", {
      name: "重试同一恢复",
    });
    await user.click(retryBtn);

    const alert = await screen.findByRole("alert");
    expect(alert).toHaveTextContent("目标工作区目录不存在");
    expect(alert).toHaveTextContent("本次未写入任何会话");
    expect(alert).not.toHaveTextContent("点击「选择目录」");
    expect(alert).not.toHaveTextContent("请点击「上一步」");
    expect(
      screen.queryByRole("button", { name: "返回编辑位置" }),
    ).toBeNull();
    expect(screen.getByRole("button", { name: "重新配置" })).toBeDisabled();
    expect(
      screen.getByRole("button", { name: "重试同一恢复" }),
    ).toBeEnabled();
    expect(onRestore.mock.calls[1][0].requestId).toBe(
      onRestore.mock.calls[0][0].requestId,
    );

    await user.click(screen.getByRole("button", { name: "完成" }));
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
    await user.click(screen.getByRole("button", { name: "重新打开导入" }));
    await screen.findByRole("dialog");
    expect(screen.getByTestId("import-package-dropzone")).toBeVisible();
  });

  it.each([
    "providerNotInstalled",
    "capabilityProbeFailed",
    "packageTooLarge",
    "jsonTooDeep",
    "messageTooLarge",
    "tooManyMessages",
    "sessionTooLarge",
    "tooManySessions",
    "extractionRuleUnavailable",
  ])(
    "keeps the draft editable and mints a fresh requestId after pre-claim rejection %s",
    async (code) => {
      const user = userEvent.setup();
      const onRestore = vi
        .fn<(request: RestoreRequest) => Promise<RestoreAttempt[]>>()
        .mockRejectedValueOnce({ code })
        .mockImplementationOnce(async (request) => [
          {
            ...attempt("nativeReadbackVerified"),
            requestId: request.requestId,
            snapshotId: request.snapshotIds[0],
          },
        ]);
      renderDialog({ onRestore });
      await readPackage(user);
      await user.click(
        screen.getByRole("button", { name: "确认恢复至目标软件" }),
      );
      const alert = await screen.findByRole("alert");
      expect(alert).toHaveTextContent("本次未写入任何会话");
      expect(
        screen.getByRole("button", { name: "确认恢复至目标软件" }),
      ).toBeEnabled();

      await user.click(
        screen.getByRole("button", { name: "确认恢复至目标软件" }),
      );
      expect(
        await screen.findByText("已恢复到 Codex", {
          exact: true,
          selector: "strong",
        }),
      ).toBeVisible();
      expect(onRestore).toHaveBeenCalledTimes(2);
      expect(onRestore.mock.calls[1][0].requestId).not.toBe(
        onRestore.mock.calls[0][0].requestId,
      );
    },
  );

  it.each(["packageVerified", "nativeWritten"] as const)(
    "does NOT reset on close when any row in a mixed batch is still unresolved (%s)",
    async (unresolvedStage) => {
      const user = userEvent.setup();
      const onRestore = vi.fn(async (request: RestoreRequest) => [
        {
          ...attempt("nativeReadbackVerified"),
          attemptId: "verified-1",
          requestId: request.requestId,
          snapshotId: request.snapshotIds[0],
        },
        {
          ...attempt(unresolvedStage),
          attemptId: "unresolved-2",
          requestId: request.requestId,
          snapshotId: request.snapshotIds[1],
        },
      ]);
      function Harness() {
        const [open, setOpen] = useState(true);
        return (
          <>
            <button type="button" onClick={() => setOpen(true)}>
              重新打开导入
            </button>
            <ImportPackageDialog
              open={open}
              onOpenChange={setOpen}
              onReadPackage={vi.fn(async () => twoCodexSnapshotPackage())}
              onRestore={onRestore}
              onPickPackageFile={vi.fn(async () => "/tmp/two.json")}
              onPickDirectory={vi.fn(async () => "/tmp/target-workspace")}
              localProbes={{ codex: probe("codex", true) }}
              initialTargetWorkspace="/tmp/target-workspace"
              originRef={undefined}
              onReviewRestore={vi.fn(async () => [])}
            />
          </>
        );
      }

      render(<Harness />);
      await readPackage(user);
      await user.click(
        screen.getByRole("button", { name: "确认恢复至目标软件" }),
      );
      await screen.findByRole("button", { name: "重新核对导入结果" });
      await user.click(screen.getByRole("button", { name: "完成" }));
      await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());

      await user.click(screen.getByRole("button", { name: "重新打开导入" }));
      await screen.findByRole("dialog");
      expect(screen.queryByTestId("import-package-dropzone")).toBeNull();
      expect(screen.getByRole("button", { name: "重新配置" })).toBeDisabled();
      expect(
        screen.getByRole("button", { name: "重新核对导入结果" }),
      ).toBeEnabled();
    },
  );

  it("does NOT reset on close when finalAttempts omits one of the selected snapshots", async () => {
    const user = userEvent.setup();
    const onRestore = vi.fn(async (request: RestoreRequest) => [
      {
        ...attempt("nativeReadbackVerified"),
        attemptId: "only-first",
        requestId: request.requestId,
        snapshotId: request.snapshotIds[0],
      },
    ]);
    function Harness() {
      const [open, setOpen] = useState(true);
      return (
        <>
          <button type="button" onClick={() => setOpen(true)}>
            重新打开导入
          </button>
          <ImportPackageDialog
            open={open}
            onOpenChange={setOpen}
            onReadPackage={vi.fn(async () => twoCodexSnapshotPackage())}
            onRestore={onRestore}
            onPickPackageFile={vi.fn(async () => "/tmp/two.json")}
            onPickDirectory={vi.fn(async () => "/tmp/target-workspace")}
            localProbes={{ codex: probe("codex", true) }}
            initialTargetWorkspace="/tmp/target-workspace"
            originRef={undefined}
            onReviewRestore={vi.fn(async () => [])}
          />
        </>
      );
    }

    render(<Harness />);
    await readPackage(user);
    await user.click(
      screen.getByRole("button", { name: "确认恢复至目标软件" }),
    );
    await screen.findByText("尚未收到完整导入结果");
    await user.keyboard("{Escape}");
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());

    await user.click(screen.getByRole("button", { name: "重新打开导入" }));
    await screen.findByRole("dialog");
    expect(screen.queryByTestId("import-package-dropzone")).toBeNull();
    expect(screen.getByText("尚未收到完整导入结果")).toBeVisible();
  });

  it("stays locked when a lost defaultImport matches a foreign non-terminal default-slot row (packageVerified or failing nativeWritten)", async () => {
    for (const stage of ["packageVerified", "nativeWritten"] as const) {
      const user = userEvent.setup();
      const onRestore = vi.fn(
        async (_request: RestoreRequest): Promise<RestoreAttempt[]> => {
          throw new Error("IPC timeout");
        },
      );
      const onReviewRestore = vi.fn(async () => {
        const [request] = onRestore.mock.calls[0];
        return [
          {
            ...attempt(stage),
            attemptId: `slot-${stage}`,
            requestId: "req-other",
            requestKind: "defaultImport" as const,
            snapshotId: request.snapshotIds[0],
          },
        ];
      });
      const onVerifyReadback = vi.fn(async () => {
        throw { code: "nativeProtocolFailed" };
      });
      const onReviewResolved = vi.fn();
      const { props, unmount } = renderDialog({
        onRestore,
        onReviewRestore,
        onVerifyReadback,
        onReviewResolved,
      });

      await readPackage(user);
      await user.click(
        screen.getByRole("button", { name: "确认恢复至目标软件" }),
      );
      await screen.findByText("目标恢复调用 · 未收到完整结果");
      await user.click(
        screen.getByRole("button", { name: "重新核对导入结果" }),
      );

      await waitFor(() => expect(onReviewRestore).toHaveBeenCalledTimes(1));
      await waitFor(() =>
        expect(screen.queryByRole("button", { name: "正在核对…" })).toBeNull(),
      );
      expect(onReviewResolved).not.toHaveBeenCalled();
      expect(screen.getByRole("button", { name: "重新配置" })).toBeDisabled();

      await user.click(screen.getByRole("button", { name: "完成" }));
      expect(props.onOpenChange).toHaveBeenCalledWith(false);
      // Closing MUST NOT reset back to dropzone while the matched slot row is unresolved
      expect(screen.queryByTestId("import-package-dropzone")).toBeNull();
      unmount();
    }
  });

  it("fails closed when a lost defaultImport sees foreign default-slot rows across different target stores", async () => {
    const user = userEvent.setup();
    const onRestore = vi.fn(
      async (_request: RestoreRequest): Promise<RestoreAttempt[]> => {
        throw new Error("IPC timeout");
      },
    );
    const onReviewRestore = vi.fn(async () => {
      const [request] = onRestore.mock.calls[0];
      return [
        {
          ...attempt("nativeReadbackVerified"),
          attemptId: "own-snap-1",
          requestId: request.requestId,
          requestKind: "defaultImport" as const,
          targetStoreId: "store-NEW",
          snapshotId: request.snapshotIds[0],
        },
        {
          ...attempt("nativeReadbackVerified"),
          attemptId: "stale-store-snap-2",
          requestId: "req-old-store",
          requestKind: "defaultImport" as const,
          targetStoreId: "store-OLD",
          snapshotId: request.snapshotIds[1],
        },
      ];
    });
    const onReviewResolved = vi.fn();
    renderDialog({
      onReadPackage: vi.fn(async () => twoCodexSnapshotPackage()),
      onRestore,
      onReviewRestore,
      onReviewResolved,
    });
    await readPackage(user);
    await user.click(
      screen.getByRole("button", { name: "确认恢复至目标软件" }),
    );
    await screen.findByText("目标恢复调用 · 未收到完整结果");
    await user.click(screen.getByRole("button", { name: "重新核对导入结果" }));

    await waitFor(() => expect(onReviewRestore).toHaveBeenCalledTimes(1));
    await waitFor(() =>
      expect(screen.queryByRole("button", { name: "正在核对…" })).toBeNull(),
    );
    expect(onReviewResolved).not.toHaveBeenCalled();
    expect(
      screen.getByRole("button", { name: "确认恢复至目标软件" }),
    ).toBeDisabled();
  });

  it("fails closed when a single-snapshot lost defaultImport has ambiguous default-slot rows in two target stores", async () => {
    const user = userEvent.setup();
    const onRestore = vi.fn(
      async (_request: RestoreRequest): Promise<RestoreAttempt[]> => {
        throw new Error("IPC timeout");
      },
    );
    const onReviewRestore = vi.fn(async () => {
      const [request] = onRestore.mock.calls[0];
      return [
        {
          ...attempt("nativeReadbackVerified"),
          attemptId: "slot-store-1",
          requestId: "req-store-1",
          requestKind: "defaultImport" as const,
          targetStoreId: "store-1",
          snapshotId: request.snapshotIds[0],
        },
        {
          ...attempt("nativeReadbackVerified"),
          attemptId: "slot-store-2",
          requestId: "req-store-2",
          requestKind: "defaultImport" as const,
          targetStoreId: "store-2",
          snapshotId: request.snapshotIds[0],
        },
      ];
    });
    const onReviewResolved = vi.fn();
    renderDialog({ onRestore, onReviewRestore, onReviewResolved });
    await readPackage(user);
    await user.click(
      screen.getByRole("button", { name: "确认恢复至目标软件" }),
    );
    await screen.findByText("目标恢复调用 · 未收到完整结果");
    await user.click(screen.getByRole("button", { name: "重新核对导入结果" }));

    await waitFor(() => expect(onReviewRestore).toHaveBeenCalledTimes(1));
    await waitFor(() =>
      expect(screen.queryByRole("button", { name: "正在核对…" })).toBeNull(),
    );
    expect(onReviewResolved).not.toHaveBeenCalled();
    expect(screen.queryByText("已恢复到 Codex")).toBeNull();
  });

  it("isolates concurrent readback retries across two nativeWritten cards without clobbering, deduplicates same-card double-click, and blocks close mid-flight", async () => {
    const user = userEvent.setup();
    const verify1 = deferred<RestoreAttempt>();
    const verify2 = deferred<RestoreAttempt>();
    const onRestore = vi.fn(async (request: RestoreRequest) => [
      {
        ...attempt("nativeWritten"),
        attemptId: "written-1",
        requestId: request.requestId,
        snapshotId: request.snapshotIds[0],
      },
      {
        ...attempt("nativeWritten"),
        attemptId: "written-2",
        requestId: request.requestId,
        snapshotId: request.snapshotIds[1],
      },
    ]);
    const onVerifyReadback = vi
      .fn<(attemptId: string) => Promise<RestoreAttempt>>()
      .mockRejectedValueOnce({ code: "nativeProtocolFailed" })
      .mockRejectedValueOnce({ code: "nativeProtocolFailed" })
      .mockImplementation((attemptId) => {
        if (attemptId === "written-1") return verify1.promise;
        if (attemptId === "written-2") return verify2.promise;
        throw new Error(`unexpected attemptId: ${attemptId}`);
      });
    const onReviewResolved = vi.fn();
    const { props } = renderDialog({
      onReadPackage: vi.fn(async () => twoCodexSnapshotPackage()),
      onRestore,
      onVerifyReadback,
      onReviewResolved,
    });
    await readPackage(user);
    await user.click(
      screen.getByRole("button", { name: "确认恢复至目标软件" }),
    );
    await screen.findByText("目标读回调用失败");

    const retries = screen.getAllByRole("button", { name: "重新校验" });
    expect(retries).toHaveLength(2);

    // Double-click card 1 AND click card 2 synchronously in the same tick
    fireEvent.click(retries[0]);
    fireEvent.click(retries[0]);
    fireEvent.click(retries[1]);

    // Card 1 deduplicated to 1 call; card 2 started concurrently -> 2 initial + 2 retries = 4
    expect(onVerifyReadback).toHaveBeenCalledTimes(4);
    expect(
      onVerifyReadback.mock.calls.slice(2).map(([id]) => id),
    ).toEqual(["written-1", "written-2"]);

    // Mid-flight close MUST be blocked (Escape + header X button + 完成 button)
    await waitFor(() =>
      expect(screen.getByRole("button", { name: "关闭窗口" })).toBeDisabled(),
    );
    expect(screen.getByRole("button", { name: "完成" })).toBeDisabled();
    await user.keyboard("{Escape}");
    expect(props.onOpenChange).not.toHaveBeenCalled();

    const [req] = onRestore.mock.calls[0];
    // Resolve card 1 FIRST; card 2 is still in flight so dialog MUST remain non-closable
    await act(async () => {
      verify1.resolve({
        ...attempt("nativeReadbackVerified"),
        attemptId: "written-1",
        requestId: req.requestId,
        snapshotId: req.snapshotIds[0],
      });
      await Promise.resolve();
    });
    expect(onReviewResolved).not.toHaveBeenCalled();
    expect(screen.getByRole("button", { name: "关闭窗口" })).toBeDisabled();
    await user.keyboard("{Escape}");
    expect(props.onOpenChange).not.toHaveBeenCalled();

    // Resolve card 2 SECOND; MUST NOT clobber card 1 back to nativeWritten
    await act(async () => {
      verify2.resolve({
        ...attempt("nativeReadbackVerified"),
        attemptId: "written-2",
        requestId: req.requestId,
        snapshotId: req.snapshotIds[1],
      });
      await Promise.resolve();
    });

    expect(
      await screen.findByText("已恢复到 Codex", {
        exact: true,
        selector: "strong",
      }),
    ).toBeVisible();
    expect(screen.queryByRole("button", { name: "重新校验" })).toBeNull();
    expect(screen.queryByRole("alert")).toBeNull();
    expect(onReviewResolved).toHaveBeenCalledTimes(1);
    expect(onReviewResolved).toHaveBeenCalledWith(
      [
        expect.objectContaining({
          attemptId: "written-1",
          stage: "nativeReadbackVerified",
        }),
        expect.objectContaining({
          attemptId: "written-2",
          stage: "nativeReadbackVerified",
        }),
      ],
      req.requestId,
    );
    expect(screen.getByRole("button", { name: "完成" })).toBeEnabled();
    expect(screen.getByRole("button", { name: "关闭窗口" })).toBeEnabled();
  });

  it("blocks same-tick Escape and disables header close while restore is in flight", async () => {
    const user = userEvent.setup();
    const pendingRestore = deferred<RestoreAttempt[]>();
    const onRestore = vi.fn((_request: RestoreRequest) => pendingRestore.promise);
    const { props } = renderDialog({ onRestore });
    await readPackage(user);

    const confirm = screen.getByRole("button", { name: "确认恢复至目标软件" });
    // Fire confirm + Escape synchronously before React re-renders isRestoring=true
    fireEvent.click(confirm);
    fireEvent.click(confirm);
    fireEvent.keyDown(screen.getByRole("dialog"), { key: "Escape" });

    expect(onRestore).toHaveBeenCalledTimes(1);
    expect(props.onOpenChange).not.toHaveBeenCalled();
    await waitFor(() =>
      expect(screen.getByRole("button", { name: "关闭窗口" })).toBeDisabled(),
    );

    const [req] = onRestore.mock.calls[0];
    await act(async () => {
      pendingRestore.resolve([
        {
          ...attempt("nativeReadbackVerified"),
          requestId: req.requestId,
          snapshotId: req.snapshotIds[0],
        },
      ]);
      await Promise.resolve();
    });
    expect(
      await screen.findByText("已恢复到 Codex", {
        exact: true,
        selector: "strong",
      }),
    ).toBeVisible();
  });

  it("keeps card 2 isolated with its own error and retry button when card 1 passes and card 2 throws concurrently", async () => {
    const user = userEvent.setup();
    const verify1 = deferred<RestoreAttempt>();
    const verify2 = deferred<RestoreAttempt>();
    const onRestore = vi.fn(async (request: RestoreRequest) => [
      {
        ...attempt("nativeWritten"),
        attemptId: "written-1",
        requestId: request.requestId,
        snapshotId: request.snapshotIds[0],
        lastError: { code: "nativeProtocolFailed" },
      },
      {
        ...attempt("nativeWritten"),
        attemptId: "written-2",
        requestId: request.requestId,
        snapshotId: request.snapshotIds[1],
        lastError: { code: "nativeProtocolFailed" },
      },
    ]);
    const onVerifyReadback = vi
      .fn<(attemptId: string) => Promise<RestoreAttempt>>()
      .mockRejectedValueOnce({ code: "nativeProtocolFailed" })
      .mockRejectedValueOnce({ code: "nativeProtocolFailed" })
      .mockImplementation((attemptId) => {
        if (attemptId === "written-1") return verify1.promise;
        if (attemptId === "written-2") return verify2.promise;
        throw new Error(`unexpected attemptId: ${attemptId}`);
      });
    renderDialog({
      onReadPackage: vi.fn(async () => twoCodexSnapshotPackage()),
      onRestore,
      onVerifyReadback,
    });
    await readPackage(user);
    await user.click(
      screen.getByRole("button", { name: "确认恢复至目标软件" }),
    );
    await screen.findByText("目标读回调用失败");

    const retries = screen.getAllByRole("button", { name: "重新校验" });
    fireEvent.click(retries[0]);
    fireEvent.click(retries[1]);

    const [req] = onRestore.mock.calls[0];
    await act(async () => {
      verify1.resolve({
        ...attempt("nativeReadbackVerified"),
        attemptId: "written-1",
        requestId: req.requestId,
        snapshotId: req.snapshotIds[0],
        lastError: undefined,
      });
      verify2.reject({ code: "database_locked" });
      await Promise.resolve();
    });

    await waitFor(() =>
      expect(screen.getAllByRole("button", { name: "重新校验" })).toHaveLength(
        1,
      ),
    );
    expect(screen.getByText("已恢复到 Codex")).toBeVisible();
    // Fresh per-card error supersedes older persisted attempt.lastError
    expect(screen.getByRole("alert")).toHaveTextContent("目标数据库正在被占用");
    expect(screen.getByText(/失败原因: 目标数据库正在被占用/u)).toBeVisible();
  });

  it("stays locked when reviewing a historical unresolved package drops a second unresolved attempt for the same snapshot", async () => {
    const user = userEvent.setup();
    const sample = multiProviderPackage();
    const snapId = sample.package.sessions[0].snapshotId;
    const verified = {
      ...attempt("nativeReadbackVerified"),
      attemptId: "hist-verified",
      requestId: "req-hist-1",
      snapshotId: snapId,
    };
    const unresolved = {
      ...attempt("needsReconciliation"),
      attemptId: "hist-unresolved",
      requestId: "req-hist-2",
      requestKind: "saveAsNewCopy" as const,
      idempotencySlot: undefined,
      snapshotId: snapId,
    };
    const onReviewResolved = vi.fn();
    const { props } = renderDialog({
      onReadPackage: vi.fn(async () => ({
        ...sample,
        attempts: [verified, unresolved],
      })),
      // Only returns the verified copy, dropping hist-unresolved
      onReviewRestore: vi.fn(async () => [verified]),
      onReviewResolved,
    });

    await user.click(screen.getByRole("button", { name: "选择文件" }));
    await user.click(screen.getByRole("button", { name: "解析会话包" }));
    await screen.findByText("写入结果待核对", {
      exact: true,
      selector: "strong",
    });
    await user.click(screen.getByRole("button", { name: "重新核对导入结果" }));
    await waitFor(() =>
      expect(screen.queryByRole("button", { name: "正在核对…" })).toBeNull(),
    );
    expect(onReviewResolved).not.toHaveBeenCalled();
    expect(screen.getByRole("button", { name: "重新配置" })).toBeDisabled();
    await user.click(screen.getByRole("button", { name: "完成" }));
    expect(props.onOpenChange).toHaveBeenCalledWith(false);
    expect(screen.queryByTestId("import-package-dropzone")).toBeNull();
  });

  it("fails closed when a foreign defaultImport row lacks an idempotencySlot", async () => {
    const user = userEvent.setup();
    const onRestore = vi.fn(
      async (_request: RestoreRequest): Promise<RestoreAttempt[]> => {
        throw new Error("IPC timeout");
      },
    );
    const onReviewRestore = vi.fn(async () => {
      const [request] = onRestore.mock.calls[0];
      return [
        {
          ...attempt("nativeReadbackVerified"),
          attemptId: "slotless-foreign",
          requestId: "req-foreign",
          requestKind: "defaultImport" as const,
          idempotencySlot: undefined,
          snapshotId: request.snapshotIds[0],
        },
      ];
    });
    const onReviewResolved = vi.fn();
    renderDialog({ onRestore, onReviewRestore, onReviewResolved });
    await readPackage(user);
    await user.click(
      screen.getByRole("button", { name: "确认恢复至目标软件" }),
    );
    await screen.findByText("目标恢复调用 · 未收到完整结果");
    await user.click(screen.getByRole("button", { name: "重新核对导入结果" }));
    await waitFor(() => expect(onReviewRestore).toHaveBeenCalledTimes(1));
    await waitFor(() =>
      expect(screen.queryByRole("button", { name: "正在核对…" })).toBeNull(),
    );
    expect(onReviewResolved).not.toHaveBeenCalled();
    expect(screen.queryByText("已恢复到 Codex")).toBeNull();
  });
});
