import { act, render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { useQueryClient, type QueryClient } from "@tanstack/react-query";
import { MemoryRouter } from "react-router-dom";
import { beforeEach, describe, expect, it, onTestFinished, vi } from "vitest";

import { SessionsPage } from "@/pages/sessions/Page";
import type { ImportPackageDialogProps } from "@/pages/sessions/components/ImportPackageDialog";
import { FeatureProvider } from "@/shared/features/provider";
import { featureKeys } from "@/shared/features/queries";
import {
  localProviderProbeSchema,
  migratableSessionSchema,
  restoreAttemptSchema,
  restoreRequestSchema,
  sessionMessageSchema,
  sessionMetaSchema,
  sessionPackageSchema,
  type RestoreRequest,
} from "@/shared/features/session-migration";
import { createBrowserFeaturePorts } from "@/shared/platform/browser/features";
import { PersistentSurface } from "@/shared/ui/PersistentSurface";
import {
  restoreAttemptSample,
  sessionPackageSample,
} from "../../../session-migration/samples";

vi.mock("@/shared/platform/runtime", () => ({
  detectRuntime: () => ({ isNative: true }),
}));

// Exercise the Page's real operation delegates and QueryClient independently
// of the dialog lifecycle already covered by failure-lifecycle.test.tsx.
const delegates = vi.hoisted(() => ({
  import: null as ImportPackageDialogProps | null,
}));
vi.mock("@/pages/sessions/components/ImportPackageDialog", () => ({
  ImportPackageDialog: (props: ImportPackageDialogProps) => {
    delegates.import = props;
    return null;
  },
}));

function pagePorts() {
  const ports = createBrowserFeaturePorts();
  ports.sessions.listSessions = vi.fn(async () => [
    sessionMetaSchema.parse({
      providerId: "codex",
      sessionId: "synthetic-session",
      sourcePath: "/isolated/session.jsonl",
      projectDir: "/isolated/workspace",
      title: "可见性样本",
    }),
  ]);
  ports.sessions.listRestoreAttempts = vi.fn(async () => []);
  ports.sessions.probeLocalProvider = vi.fn(async (providerId) =>
    localProviderProbeSchema.parse({
      providerId,
      installed: false,
      extractionSupported: false,
      writeSupported: false,
    }),
  );
  ports.sessions.getSessionMessages = vi.fn(async () => [
    sessionMessageSchema.parse({ role: "user", content: "读取样本" }),
  ]);
  ports.sessions.previewSessionMigration = vi.fn(async () =>
    migratableSessionSchema.parse(
      sessionPackageSchema.parse(sessionPackageSample()).sessions[0],
    ),
  );
  return ports;
}

function renderPage(ports: ReturnType<typeof pagePorts>, active = true) {
  let client!: QueryClient;
  function QueryAccess() {
    client = useQueryClient();
    return null;
  }
  function Harness({ visible }: { visible: boolean }) {
    return (
      <MemoryRouter>
        <FeatureProvider ports={ports}>
          <QueryAccess />
          <PersistentSurface active={visible}>
            <SessionsPage />
          </PersistentSurface>
        </FeatureProvider>
      </MemoryRouter>
    );
  }
  const view = render(<Harness visible={active} />);
  return {
    client: () => client,
    visibility: (visible: boolean) =>
      view.rerender(<Harness visible={visible} />),
  };
}

async function settledReads(ports: ReturnType<typeof pagePorts>) {
  await screen.findByText("可见性样本", { selector: ".fy-thread-name" });
  await waitFor(() => {
    expect(ports.sessions.listRestoreAttempts).toHaveBeenCalledTimes(1);
    expect(ports.sessions.probeLocalProvider).toHaveBeenCalledTimes(7);
  });
}

const request: RestoreRequest = restoreRequestSchema.parse({
  packagePath: "/isolated/package.json",
  requestId: "33333333-3333-4333-8333-333333333333",
  snapshotIds: ["fys1:" + "b".repeat(64)],
  targetProviderId: "codex",
  targetWorkspace: "/isolated/workspace",
  requestKind: "defaultImport",
});

async function openImportDelegates() {
  const user = userEvent.setup();
  await user.click(screen.getByRole("button", { name: "会话迁移" }));
  await user.click(await screen.findByRole("button", { name: /导入会话/ }));
  await waitFor(() => expect(delegates.import?.open).toBe(true));
  await waitFor(() => expect(delegates.import?.localProbes).toBeTruthy());
  const props = delegates.import!;
  if (!props.onReviewRestore || !props.onVerifyReadback)
    throw new Error("Page receipt readback delegates missing");
  return {
    onRestore: props.onRestore,
    onReviewRestore: props.onReviewRestore,
    onVerifyReadback: props.onVerifyReadback,
  };
}

describe("Sessions visibility query ownership", () => {
  beforeEach(() => {
    delegates.import = null;
  });
  it("keeps the local empty state actionable and scans only after an explicit retry", async () => {
    const ports = pagePorts();
    vi.mocked(ports.sessions.listSessions).mockResolvedValueOnce([]);
    const user = userEvent.setup();
    renderPage(ports);
    expect(await screen.findByText("还没有找到本机会话")).toBeVisible();
    expect(screen.getByRole("searchbox", { name: "搜索会话" })).toBeVisible();
    expect(screen.getByLabelText("按软件筛选")).toBeVisible();
    expect(screen.queryByText(/请从左侧选择/)).not.toBeInTheDocument();
    expect(screen.getByText(/默认扫描位置/)).toBeVisible();
    expect(screen.getByText(/自定义目录/)).toBeVisible();
    expect(screen.getByText(/\.codex\/sessions/)).toBeVisible();
    expect(screen.getByText(/\.claude\/projects/)).toBeVisible();
    expect(screen.getByText("Grok Build")).toBeVisible();
    expect(screen.getByRole("button", { name: "会话迁移" })).toBeEnabled();
    expect(ports.sessions.getSessionMessages).not.toHaveBeenCalled();
    const retry = screen.getByRole("button", { name: "重新扫描" });
    retry.focus();
    // Motion also dispatches a pointer event when focus moves to search.
    vi.stubGlobal("PointerEvent", MouseEvent);
    onTestFinished(() => {
      vi.unstubAllGlobals();
    });
    await user.keyboard("{Enter}");
    expect(
      await screen.findByText("可见性样本", { selector: ".fy-thread-name" }),
    ).toBeVisible();
    expect(retry).toHaveFocus();
    expect(ports.sessions.listSessions).toHaveBeenCalledTimes(2);
    expect(ports.sessions.probeLocalProvider).toHaveBeenCalledTimes(7);
    expect(screen.queryByText(/默认扫描位置/)).not.toBeInTheDocument();
    expect(screen.getByRole("searchbox", { name: "搜索会话" })).toBeVisible();
    await user.type(screen.getByRole("searchbox"), "missing");
    expect(screen.getByText("没有找到相关会话")).toBeVisible();
    expect(screen.queryByText("还没有找到本机会话")).not.toBeInTheDocument();
    expect(screen.queryByText(/请从左侧选择/)).not.toBeInTheDocument();
    expect(screen.getByRole("searchbox", { name: "搜索会话" })).toBeVisible();
    await user.clear(screen.getByRole("searchbox"));
    await user.click(screen.getByRole("button", { name: "会话迁移" }));
    expect(
      await screen.findByRole("button", { name: /导出会话/ }),
    ).toBeEnabled();
  });

  it("defers hidden reads, stops stale observations, and resumes them with the same search draft", async () => {
    const user = userEvent.setup();
    const ports = pagePorts();
    const view = renderPage(ports, false);
    await act(async () => {
      await view.client().invalidateQueries();
    });
    expect(ports.sessions.listSessions).not.toHaveBeenCalled();
    expect(ports.sessions.listRestoreAttempts).not.toHaveBeenCalled();
    expect(ports.sessions.probeLocalProvider).not.toHaveBeenCalled();

    view.visibility(true);
    await settledReads(ports);
    const search = screen.getByRole("searchbox", { name: "搜索会话" });
    await user.type(search, "可见性");
    await user.click(
      screen.getByText("可见性样本", { selector: ".fy-thread-name" }),
    );
    await waitFor(() => {
      expect(ports.sessions.getSessionMessages).toHaveBeenCalledTimes(1);
      expect(ports.sessions.previewSessionMigration).toHaveBeenCalledTimes(1);
    });
    view.visibility(false);
    await act(async () => {
      await view.client().invalidateQueries();
    });
    expect(ports.sessions.listSessions).toHaveBeenCalledTimes(1);
    expect(ports.sessions.listRestoreAttempts).toHaveBeenCalledTimes(1);
    expect(ports.sessions.probeLocalProvider).toHaveBeenCalledTimes(7);
    expect(ports.sessions.getSessionMessages).toHaveBeenCalledTimes(1);
    expect(ports.sessions.previewSessionMigration).toHaveBeenCalledTimes(1);

    view.visibility(true);
    await waitFor(() => {
      expect(ports.sessions.listSessions).toHaveBeenCalledTimes(2);
      expect(ports.sessions.listRestoreAttempts).toHaveBeenCalledTimes(2);
      expect(ports.sessions.probeLocalProvider).toHaveBeenCalledTimes(14);
      expect(ports.sessions.getSessionMessages).toHaveBeenCalledTimes(2);
      expect(ports.sessions.previewSessionMigration).toHaveBeenCalledTimes(2);
    });
    expect(screen.getByRole("searchbox", { name: "搜索会话" })).toBe(search);
    expect(search).toHaveValue("可见性");
  });

  it.each([
    "restore",
    "restore-rejection",
    "verify",
    "review",
    "review-rejection",
  ] as const)(
    "keeps %s terminal readback fresh after the page becomes hidden",
    async (operation) => {
      const ports = pagePorts();
      const view = renderPage(ports);
      await settledReads(ports);
      const receipt = restoreAttemptSchema.parse(restoreAttemptSample());
      let release!: () => void;
      const pending = new Promise<void>((resolve) => {
        release = resolve;
      });
      const rejected = { code: "nativeProtocolFailed" };
      ports.sessions.restoreSessionPackage = vi.fn(async () => {
        await pending;
        if (operation === "restore-rejection") throw rejected;
        return [receipt];
      });
      ports.sessions.verifyNativeReadback = vi.fn(async () => {
        await pending;
        return receipt;
      });
      ports.sessions.reconcileRestoreAttempts = vi.fn(async () => {
        await pending;
        if (operation === "review-rejection") throw rejected;
        return [receipt];
      });
      const callbacks = await openImportDelegates();
      let result: unknown;
      let error: unknown;
      let settled!: Promise<void>;
      await act(async () => {
        const work =
          operation === "verify"
            ? callbacks.onVerifyReadback(receipt.attemptId)
            : operation === "review" || operation === "review-rejection"
              ? callbacks.onReviewRestore()
              : callbacks.onRestore(request);
        settled = work.then(
          (value) => {
            result = value;
          },
          (reason: unknown) => {
            error = reason;
          },
        );
      });
      view.visibility(false);
      if (operation === "review-rejection") {
        // Reproduce a wall-clock adjustment between the cached read and
        // reconciliation. The persisted receipt must still replace the cache.
        view.client().setQueryData(featureKeys.sessionRestoreAttempts, [], {
          updatedAt: Date.now() + 60_000,
        });
      }
      vi.mocked(ports.sessions.listRestoreAttempts).mockResolvedValue([
        receipt,
      ]);
      await act(async () => {
        release();
        await settled;
      });
      // The terminal operation must reread even a fresh or future-dated cache.
      expect(ports.sessions.listRestoreAttempts).toHaveBeenCalledTimes(2);
      expect(
        view.client().getQueryData(featureKeys.sessionRestoreAttempts),
      ).toEqual([receipt]);
      expect(ports.sessions.listSessions).toHaveBeenCalledTimes(1);
      expect(ports.sessions.probeLocalProvider).toHaveBeenCalledTimes(14);
      if (
        operation === "restore-rejection" ||
        operation === "review-rejection"
      ) {
        expect(error).toBe(rejected);
        expect(result).toBeUndefined();
      } else {
        expect(error).toBeUndefined();
        expect(result).toEqual(operation === "verify" ? receipt : [receipt]);
      }
    },
  );

  it("automatically verifies a nativeWritten receipt and rereads it when finishing while hidden", async () => {
    const user = userEvent.setup();
    const ports = pagePorts();
    const before = restoreAttemptSchema.parse(restoreAttemptSample());
    const after = restoreAttemptSchema.parse(
      restoreAttemptSample({ stage: "nativeReadbackVerified" }),
    );
    vi.mocked(ports.sessions.listRestoreAttempts).mockResolvedValue([before]);
    let release!: () => void;
    const pending = new Promise<void>((resolve) => {
      release = resolve;
    });
    ports.sessions.verifyNativeReadback = vi.fn(async () => {
      await pending;
      return after;
    });
    const view = renderPage(ports);
    await settledReads(ports);
    await user.click(
      screen.getByText("可见性样本", { selector: ".fy-thread-name" }),
    );
    await waitFor(() =>
      expect(ports.sessions.verifyNativeReadback).toHaveBeenCalledTimes(1),
    );
    expect(
      screen.queryByRole("button", { name: "系统读回核验" }),
    ).not.toBeInTheDocument();
    expect(
      screen.queryByRole("button", { name: "标记：我已手动续聊" }),
    ).not.toBeInTheDocument();

    view.visibility(false);
    vi.mocked(ports.sessions.listRestoreAttempts).mockResolvedValue([after]);
    await act(async () => {
      release();
    });
    await waitFor(() => {
      expect(ports.sessions.listRestoreAttempts).toHaveBeenCalledTimes(2);
      expect(
        view.client().getQueryData(featureKeys.sessionRestoreAttempts),
      ).toEqual([after]);
    });
    expect(ports.sessions.listSessions).toHaveBeenCalledTimes(1);
    expect(ports.sessions.probeLocalProvider).toHaveBeenCalledTimes(7);
  });

  it.each([
    "restore",
    "restore-rejection",
    "verify",
    "verify-rejection",
  ] as const)(
    "preserves %s facts and exposes a hidden receipt read failure",
    async (operation) => {
      const ports = pagePorts();
      const receipt = restoreAttemptSchema.parse(restoreAttemptSample());
      vi.mocked(ports.sessions.listRestoreAttempts).mockResolvedValue([
        receipt,
      ]);
      const view = renderPage(ports);
      await settledReads(ports);
      view
        .client()
        .setQueryDefaults(featureKeys.sessionRestoreAttempts, { retry: false });
      const operationError = new Error("original operation rejected");
      const readError = new Error("persisted receipt read failed");
      ports.sessions.restoreSessionPackage = vi.fn(async () => {
        if (operation === "restore-rejection") throw operationError;
        return [receipt];
      });
      ports.sessions.verifyNativeReadback = vi.fn(async () => {
        if (operation === "verify-rejection") throw operationError;
        return receipt;
      });
      vi.mocked(ports.sessions.listRestoreAttempts).mockRejectedValue(
        readError,
      );
      const callbacks = await openImportDelegates();
      view.visibility(false);
      let result: unknown;
      let error: unknown;
      await act(async () => {
        try {
          result = operation.startsWith("verify")
            ? await callbacks.onVerifyReadback(receipt.attemptId)
            : await callbacks.onRestore(request);
        } catch (reason) {
          error = reason;
        }
      });
      const state = view
        .client()
        .getQueryState(featureKeys.sessionRestoreAttempts);
      expect(state?.status).toBe("error");
      expect(state?.error).toBe(readError);
      expect(state?.data).toEqual([receipt]);
      expect(receipt.stage).toBe("nativeWritten");
      expect(ports.sessions.listRestoreAttempts).toHaveBeenCalledTimes(2);
      expect(ports.sessions.listSessions).toHaveBeenCalledTimes(1);
      expect(ports.sessions.probeLocalProvider).toHaveBeenCalledTimes(14);
      if (operation.endsWith("rejection")) {
        expect(error).toBe(operationError);
        expect(result).toBeUndefined();
      } else {
        expect(error).toBeUndefined();
        expect(result).toEqual(operation === "verify" ? receipt : [receipt]);
      }
    },
  );

  it("replaces an in-flight receipt read after hidden restore and rejects its late stale result", async () => {
    const ports = pagePorts();
    const before = restoreAttemptSchema.parse(restoreAttemptSample());
    const after = restoreAttemptSchema.parse(
      restoreAttemptSample({ stage: "nativeReadbackVerified" }),
    );
    vi.mocked(ports.sessions.listRestoreAttempts).mockResolvedValue([before]);
    const view = renderPage(ports);
    await settledReads(ports);
    let releaseOldRead!: () => void;
    const oldReadGate = new Promise<void>((resolve) => {
      releaseOldRead = resolve;
    });
    vi.mocked(ports.sessions.listRestoreAttempts)
      .mockImplementationOnce(async () => {
        await oldReadGate;
        return [before];
      })
      .mockResolvedValue([after]);
    let oldRead!: Promise<unknown>;
    await act(async () => {
      oldRead = view
        .client()
        .fetchQuery({
          queryKey: featureKeys.sessionRestoreAttempts,
          queryFn: () => ports.sessions.listRestoreAttempts(),
          staleTime: 0,
        })
        .catch((error: unknown) => error);
    });
    expect(ports.sessions.listRestoreAttempts).toHaveBeenCalledTimes(2);
    let releaseRestore!: () => void;
    const restoreGate = new Promise<void>((resolve) => {
      releaseRestore = resolve;
    });
    ports.sessions.restoreSessionPackage = vi.fn(async () => {
      await restoreGate;
      return [after];
    });
    const callbacks = await openImportDelegates();
    let restored!: Promise<unknown>;
    await act(async () => {
      restored = callbacks.onRestore(request);
    });
    view.visibility(false);
    await act(async () => {
      releaseRestore();
      expect(await restored).toEqual([after]);
    });
    expect(ports.sessions.listRestoreAttempts).toHaveBeenCalledTimes(3);
    expect(
      view.client().getQueryData(featureKeys.sessionRestoreAttempts),
    ).toEqual([after]);
    await act(async () => {
      releaseOldRead();
      await oldRead;
    });
    expect(
      view.client().getQueryData(featureKeys.sessionRestoreAttempts),
    ).toEqual([after]);
    expect(ports.sessions.restoreSessionPackage).toHaveBeenCalledTimes(1);
    expect(ports.sessions.listSessions).toHaveBeenCalledTimes(1);
    expect(ports.sessions.probeLocalProvider).toHaveBeenCalledTimes(14);
  });
});
