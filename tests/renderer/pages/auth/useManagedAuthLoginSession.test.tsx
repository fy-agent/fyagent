import { act, renderHook } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";

import {
  parseManagedAuthLoginSession,
  parseManagedAuthOverview,
  type ManagedAuthPort,
  type StartManagedAuthLoginRequest,
} from "@/shared/features/managed-auth";
import { useManagedAuthLoginSession } from "@/pages/auth/useManagedAuthLoginSession";
import {
  deviceLoginSessionFixture,
  managedAuthOverviewFixture,
  OPENAI_ACCOUNT_ID,
  XAI_ACCOUNT_ID,
  GROK_CONNECTION_ID,
  CODEX_CONNECTION_ID,
  OPERATION_ID,
} from "../../fixtures/managedAuth";

const deviceLoginRequest: StartManagedAuthLoginRequest = {
  provider: "openai",
  purpose: "connect_consumer",
  consumer: "codex",
  method: "device_code",
  accountId: null,
};

function loginPort(overrides: Partial<ManagedAuthPort> = {}): ManagedAuthPort {
  return {
    getOverview: vi.fn(),
    getAccountQuota: vi.fn(),
    startLogin: vi.fn(async () => deviceLoginSessionFixture()),
    getLoginSession: vi.fn(async () => deviceLoginSessionFixture()),
    cancelLogin: vi.fn(),
    reopenLogin: vi.fn(),
    confirmLogin: vi.fn(),
    switchLoginMethod: vi.fn(),
    setDefaultAccount: vi.fn(),
    previewAccountRemoval: vi.fn(),
    removeAccount: vi.fn(),
    applyConnectionAction: vi.fn(),
    previewConnectionAction: vi.fn(),
    ...overrides,
  };
}

describe("useManagedAuthLoginSession", () => {
  afterEach(() => {
    vi.useRealTimers();
  });

  it.each([
    {
      label: "secret unavailable",
      cause: { contractVersion: 1, reasonCode: "secret_unavailable" },
      expected: "系统凭据库暂时不可用。",
    },
    {
      label: "operation conflict",
      cause: { contractVersion: 1, reasonCode: "operation_conflict" },
      expected: "已有账号操作正在进行，请先完成或取消。",
    },
    {
      label: "raw native error",
      cause: new Error("token=private-token C:/private/auth.json"),
      expected: "请稍后重试。",
    },
    {
      label: "command error with forbidden fields",
      cause: {
        contractVersion: 1,
        reasonCode: "secret_unavailable",
        token: "private-token",
      },
      expected: "请稍后重试。",
    },
  ])(
    "retains the request after $label without exposing raw errors",
    async ({ cause, expected }) => {
      const preparing = deviceLoginSessionFixture({
        stage: "preparing",
        userCode: null,
        verificationUri: null,
        expiresAt: null,
      });
      const startLogin = vi
        .fn<ManagedAuthPort["startLogin"]>()
        .mockRejectedValueOnce(cause)
        .mockImplementationOnce(async () =>
          parseManagedAuthLoginSession(preparing),
        );
      const getOverview = vi.fn(async () => managedAuthOverviewFixture());
      const port = loginPort({ startLogin, getOverview });
      const { result } = renderHook(() =>
        useManagedAuthLoginSession({ port, active: true }),
      );

      await act(async () => {
        expect(await result.current.start(deviceLoginRequest)).toBeNull();
      });
      expect(result.current.snapshot).toBeNull();
      expect(result.current.error).toBe(expected);
      expect(result.current.submitting).toBe(false);
      expect(result.current.busy).toBe(false);

      await act(async () => {
        await result.current.retry();
      });
      expect(getOverview).toHaveBeenCalledTimes(1);
      expect(startLogin).toHaveBeenLastCalledWith(deviceLoginRequest);
      expect(startLogin).toHaveBeenCalledTimes(2);
      expect(result.current.snapshot?.stage).toBe("preparing");
      expect(result.current.error).toBeNull();
    },
  );

  it("AC-3: does not start twice when checking the lost reply fails, then resumes on retry", async () => {
    const session = deviceLoginSessionFixture();
    const startLogin = vi
      .fn()
      .mockRejectedValue(new Error("private-start-error"));
    const getOverview = vi
      .fn<ManagedAuthPort["getOverview"]>()
      .mockRejectedValueOnce(new Error("private-read-error"))
      .mockResolvedValueOnce({
        ...managedAuthOverviewFixture(),
        activeSessions: [session],
      });
    const port = loginPort({ startLogin, getOverview });
    const { result } = renderHook(() =>
      useManagedAuthLoginSession({ port, active: true }),
    );
    await act(async () => {
      await result.current.start(deviceLoginRequest);
    });
    await act(async () => {
      await result.current.retry();
    });
    expect(startLogin).toHaveBeenCalledTimes(1);
    expect(getOverview).toHaveBeenCalledTimes(1);
    expect(result.current.error).toBeTruthy();
    expect(result.current.error).not.toContain("private-");
    expect(result.current.snapshot).toBeNull();
    await act(async () => {
      await result.current.retry();
    });
    expect(getOverview).toHaveBeenCalledTimes(2);
    expect(startLogin).toHaveBeenCalledTimes(1);
    expect(result.current.snapshot).toEqual(session);
    expect(result.current.error).toBeNull();
  });

  it.each([
    { purpose: "reauthenticate", accountId: XAI_ACCOUNT_ID },
    { purpose: "save_only", consumer: null, accountId: null },
    { consumer: "opencode" },
    {
      provider: "xai",
      officialHost: "auth.x.ai",
      verificationUri: "https://auth.x.ai/device",
    },
    { connectionId: GROK_CONNECTION_ID },
  ] as const)(
    "AC-3: does not replace the pending reauthentication with another account or slot %o",
    async (overrides) => {
      const request = {
        ...deviceLoginRequest,
        purpose: "reauthenticate" as const,
        accountId: OPENAI_ACCOUNT_ID,
      };
      const session = deviceLoginSessionFixture({ ...request, ...overrides });
      const startLogin = vi.fn().mockRejectedValue(new Error("lost"));
      const getOverview = vi.fn(async () => ({
        ...managedAuthOverviewFixture(),
        activeSessions: [session],
      }));
      const port = loginPort({ startLogin, getOverview });
      const { result } = renderHook(() =>
        useManagedAuthLoginSession({ port, active: true }),
      );
      await act(async () => {
        await result.current.start(request);
      });
      await act(async () => {
        await result.current.retry();
      });
      expect(startLogin).toHaveBeenCalledTimes(1);
      expect(getOverview).toHaveBeenCalledTimes(1);
      expect(result.current.snapshot).toBeNull();
      expect(result.current.error).toBeTruthy();
    },
  );

  it.each(["closed", "hidden", "unmounted"] as const)(
    "AC-3: ignores a delayed empty read after the dialog is %s",
    async (state) => {
      let finish!: () => void;
      const wait = new Promise<void>((resolve) => {
        finish = resolve;
      });
      const startLogin = vi.fn().mockRejectedValue(new Error("lost"));
      const getOverview = vi.fn(async () => {
        await wait;
        return managedAuthOverviewFixture();
      });
      const port = loginPort({ startLogin, getOverview });
      const { result, unmount, rerender } = renderHook(
        (active) => useManagedAuthLoginSession({ port, active }),
        { initialProps: true },
      );
      await act(async () => {
        await result.current.start(deviceLoginRequest);
      });
      let first!: Promise<unknown>;
      act(() => {
        first = result.current.retry();
      });
      await act(async () => {
        await result.current.start(deviceLoginRequest);
      });
      expect(getOverview).toHaveBeenCalledTimes(1);
      if (state === "unmounted") unmount();
      if (state === "hidden") rerender(false);
      if (state === "closed")
        act(() => {
          result.current.reset();
        });
      await act(async () => {
        finish();
        await first;
      });
      expect(startLogin).toHaveBeenCalledTimes(1);
      expect(result.current.snapshot).toBeNull();
    },
  );

  it("AC-3: keeps a closed draft empty offline, rejects ambiguous sessions and recovers one reauthentication slot", async () => {
    const request = {
      ...deviceLoginRequest,
      purpose: "reauthenticate" as const,
      accountId: OPENAI_ACCOUNT_ID,
    };
    const session = deviceLoginSessionFixture({
      ...request,
      connectionId: CODEX_CONNECTION_ID,
    });
    const overview = managedAuthOverviewFixture();
    const startLogin = vi.fn().mockRejectedValue(new Error("lost"));
    const getOverview = vi
      .fn<ManagedAuthPort["getOverview"]>()
      .mockRejectedValueOnce({ contractVersion: 1, reasonCode: "native_only" })
      .mockResolvedValueOnce({
        ...overview,
        activeSessions: [session, { ...session, sessionId: OPERATION_ID }],
      })
      .mockResolvedValueOnce(
        parseManagedAuthOverview({
          ...overview,
          accounts: [
            {
              ...overview.accounts[0],
              provider: "xai",
              connectedConsumerCount: 0,
            },
          ],
          connections: [],
          activeSessions: [{ ...session, connectionId: null }],
        }),
      )
      .mockResolvedValueOnce({ ...overview, activeSessions: [session] });
    const port = loginPort({ startLogin, getOverview });
    const { result } = renderHook(() =>
      useManagedAuthLoginSession({ port, active: true }),
    );
    await act(async () => {
      await result.current.start(request);
    });
    act(() => result.current.reset());
    await act(async () => {
      await result.current.recoverPendingStart();
    });
    expect(result.current.error).toBe("此状态只能在 FyAgent 桌面应用中读取。");
    expect(result.current.snapshot).toBeNull();
    await act(async () => {
      await result.current.recoverPendingStart();
    });
    expect(result.current.error).toBe("已有账号操作正在进行，请先完成或取消。");
    expect(result.current.snapshot).toBeNull();
    await act(async () => {
      await result.current.recoverPendingStart();
    });
    expect(result.current.snapshot).toBeNull();
    await act(async () => {
      await result.current.recoverPendingStart();
    });
    expect(result.current.snapshot).toEqual(session);
    expect(result.current.error).toBeNull();
    expect(startLogin).toHaveBeenCalledTimes(1);
  });

  it("polls a parsed Preparing session and ignores a late poll after backend cancellation", async () => {
    vi.useFakeTimers();
    let completeLatePoll: (value: unknown) => void = () => {
      throw new Error("The delayed poll was not initialized");
    };
    const latePoll = new Promise<unknown>((resolve) => {
      completeLatePoll = resolve;
    });
    const awaitingUser = deviceLoginSessionFixture();
    const getLoginSession = vi
      .fn<ManagedAuthPort["getLoginSession"]>()
      .mockImplementationOnce(async () =>
        parseManagedAuthLoginSession(awaitingUser),
      )
      .mockImplementationOnce(async () =>
        parseManagedAuthLoginSession(await latePoll),
      );
    const cancelled = deviceLoginSessionFixture({
      stage: "cancelled",
      terminal: true,
      canCancel: false,
      reasonCode: "cancelled",
      userCode: null,
      verificationUri: null,
      expiresAt: null,
    });
    const cancelLogin = vi.fn(async () =>
      parseManagedAuthLoginSession(cancelled),
    );
    const onTerminal = vi.fn();
    const port = loginPort({
      startLogin: vi.fn(async () =>
        parseManagedAuthLoginSession(
          deviceLoginSessionFixture({
            stage: "preparing",
            userCode: null,
            verificationUri: null,
            expiresAt: null,
          }),
        ),
      ),
      getLoginSession,
      cancelLogin,
    });
    const { result } = renderHook(() =>
      useManagedAuthLoginSession({ port, active: true, onTerminal }),
    );

    await act(async () => {
      await result.current.start(deviceLoginRequest);
    });
    expect(result.current.snapshot?.stage).toBe("preparing");
    expect(result.current.error).toBeNull();

    await act(async () => {
      await vi.advanceTimersByTimeAsync(1_000);
    });
    expect(result.current.snapshot?.stage).toBe("awaiting_user");
    expect(result.current.snapshot?.userCode).toBe("ABCD-EFGH");
    expect(getLoginSession).toHaveBeenCalledWith(awaitingUser.sessionId);

    await act(async () => {
      await vi.advanceTimersByTimeAsync(1_000);
    });
    expect(getLoginSession).toHaveBeenCalledTimes(2);
    await act(async () => {
      await result.current.cancel();
    });
    expect(cancelLogin).toHaveBeenCalledWith(awaitingUser.sessionId);
    expect(result.current.snapshot?.stage).toBe("cancelled");
    expect(onTerminal).toHaveBeenCalledTimes(1);

    await act(async () => {
      completeLatePoll(awaitingUser);
      await vi.advanceTimersByTimeAsync(3_000);
    });
    expect(result.current.snapshot?.stage).toBe("cancelled");
    expect(result.current.error).toBeNull();
    expect(getLoginSession).toHaveBeenCalledTimes(2);
    expect(onTerminal).toHaveBeenCalledTimes(1);
  });

  it("pauses polling while the persistent route is hidden and resumes afterward", async () => {
    vi.useFakeTimers();
    const getLoginSession = vi.fn(async () => deviceLoginSessionFixture());
    const port = loginPort({ getLoginSession });
    const { result, rerender } = renderHook(
      ({ active }: { active: boolean }) =>
        useManagedAuthLoginSession({ port, active }),
      { initialProps: { active: true } },
    );

    await act(async () => {
      await result.current.start({
        provider: "openai",
        purpose: "connect_consumer",
        consumer: "codex",
        method: "device_code",
        accountId: null,
      });
    });

    await act(async () => {
      await vi.advanceTimersByTimeAsync(1_000);
    });
    expect(getLoginSession).toHaveBeenCalledTimes(1);

    rerender({ active: false });
    getLoginSession.mockClear();
    await act(async () => {
      await vi.advanceTimersByTimeAsync(3_000);
    });
    expect(getLoginSession).not.toHaveBeenCalled();

    rerender({ active: true });
    await act(async () => {
      await vi.advanceTimersByTimeAsync(1_000);
    });
    expect(getLoginSession).toHaveBeenCalledTimes(1);
  });

  it("AC-3: discards a late reopen/switchMethod response that settles after cancel returned a terminal snapshot", async () => {
    let resolveLateSwitch!: (
      value: ReturnType<typeof deviceLoginSessionFixture>,
    ) => void;
    const lateSwitch = new Promise<
      ReturnType<typeof deviceLoginSessionFixture>
    >((resolve) => {
      resolveLateSwitch = resolve;
    });
    const browserSession = deviceLoginSessionFixture({
      method: "browser_loopback",
      canSwitchToDeviceCode: true,
      userCode: null,
      verificationUri: null,
      expiresAt: null,
    });
    const deviceSession = deviceLoginSessionFixture({
      method: "device_code",
      canSwitchToDeviceCode: false,
    });
    const cancelledSession = deviceLoginSessionFixture({
      method: "browser_loopback",
      stage: "cancelled",
      terminal: true,
      canCancel: false,
      canSwitchToDeviceCode: false,
      reasonCode: "cancelled",
      userCode: null,
      verificationUri: null,
      expiresAt: null,
    });
    const port = loginPort({
      startLogin: vi.fn(async () => browserSession),
      switchLoginMethod: vi.fn(() => lateSwitch),
      cancelLogin: vi.fn(async () => cancelledSession),
    });
    const { result } = renderHook(() =>
      useManagedAuthLoginSession({ port, active: true }),
    );

    await act(async () => {
      await result.current.start({
        ...deviceLoginRequest,
        method: "browser_loopback",
      });
    });

    let switchPromise!: Promise<unknown>;
    act(() => {
      switchPromise = result.current.switchMethod("device_code");
    });
    await act(async () => {
      await result.current.cancel();
    });
    expect(result.current.snapshot?.stage).toBe("cancelled");
    expect(result.current.snapshot?.terminal).toBe(true);

    await act(async () => {
      resolveLateSwitch(deviceSession);
      await switchPromise;
    });
    expect(result.current.snapshot?.stage).toBe("cancelled");
    expect(result.current.snapshot?.terminal).toBe(true);
  });

  it("does not let a scheduled browser poll run during a switch to device code", async () => {
    vi.useFakeTimers();
    const browser = deviceLoginSessionFixture({
      method: "browser_loopback",
      canSwitchToDeviceCode: true,
      userCode: null,
      verificationUri: null,
      expiresAt: null,
    });
    const device = deviceLoginSessionFixture();
    let finishSwitch!: (s: typeof device) => void;
    let finishRead!: (s: typeof browser) => void;
    const late = new Promise<typeof browser>((r) => {
      finishRead = r;
    });
    const change = new Promise<typeof device>((r) => {
      finishSwitch = r;
    });
    const port = loginPort({
      startLogin: vi.fn(async () => browser),
      getLoginSession: vi.fn(() => late),
      switchLoginMethod: vi.fn(() => change),
    });
    const { result } = renderHook(() =>
      useManagedAuthLoginSession({ port, active: true }),
    );
    await act(async () => {
      await result.current.start({
        ...deviceLoginRequest,
        method: "browser_loopback",
      });
    });
    await act(async () => {
      await vi.advanceTimersByTimeAsync(999);
    });
    let changed!: Promise<unknown>;
    act(() => {
      changed = result.current.switchMethod("device_code");
    });
    await act(async () => {
      await vi.advanceTimersByTimeAsync(1);
    });
    await act(async () => {
      finishSwitch(device);
      await changed;
    });
    await act(async () => {
      finishRead(browser);
      await late;
    });
    expect(result.current.snapshot?.method).toBe("device_code");
    expect(port.getLoginSession).not.toHaveBeenCalled();
  });

  it("AC-3: discards an older in-flight reopen response that settles after switchMethod returned device_code", async () => {
    let resolveLateReopen!: (
      value: ReturnType<typeof deviceLoginSessionFixture>,
    ) => void;
    const lateReopen = new Promise<
      ReturnType<typeof deviceLoginSessionFixture>
    >((resolve) => {
      resolveLateReopen = resolve;
    });
    const browserSession = deviceLoginSessionFixture({
      method: "browser_loopback",
      canSwitchToDeviceCode: true,
      userCode: null,
      verificationUri: null,
      expiresAt: null,
    });
    const deviceSession = deviceLoginSessionFixture({
      method: "device_code",
      canSwitchToDeviceCode: false,
    });
    const port = loginPort({
      startLogin: vi.fn(async () => browserSession),
      reopenLogin: vi.fn(() => lateReopen),
      switchLoginMethod: vi.fn(async () => deviceSession),
    });
    const { result } = renderHook(() =>
      useManagedAuthLoginSession({ port, active: true }),
    );

    await act(async () => {
      await result.current.start({
        ...deviceLoginRequest,
        method: "browser_loopback",
      });
    });

    let reopenPromise!: Promise<unknown>;
    act(() => {
      reopenPromise = result.current.reopen();
    });
    await act(async () => {
      await result.current.switchMethod("device_code");
    });
    expect(result.current.snapshot?.method).toBe("device_code");

    await act(async () => {
      resolveLateReopen(browserSession);
      await reopenPromise;
    });
    expect(result.current.snapshot?.method).toBe("device_code");
    expect(result.current.snapshot?.userCode).toBe("ABCD-EFGH");
  });

  it("AC-3: refreshSession reads getLoginSession by the same sessionId and blocks duplicate start while active", async () => {
    const initial = deviceLoginSessionFixture({
      stage: "preparing",
      userCode: null,
      verificationUri: null,
      expiresAt: null,
    });
    const refreshed = deviceLoginSessionFixture({ stage: "awaiting_user" });
    const startLogin = vi.fn(async () => initial);
    const getLoginSession = vi.fn(async () => refreshed);
    const port = loginPort({ startLogin, getLoginSession });
    const { result } = renderHook(() =>
      useManagedAuthLoginSession({ port, active: true }),
    );

    await act(async () => {
      await result.current.start(deviceLoginRequest);
    });
    expect(startLogin).toHaveBeenCalledTimes(1);

    await act(async () => {
      await result.current.refreshSession();
    });
    expect(getLoginSession).toHaveBeenCalledWith(initial.sessionId);
    expect(result.current.snapshot?.stage).toBe("awaiting_user");

    // Calling start() while non-terminal must NOT invoke startLogin again.
    await act(async () => {
      await result.current.start(deviceLoginRequest);
    });
    expect(startLogin).toHaveBeenCalledTimes(1);
    expect(getLoginSession).toHaveBeenCalledTimes(2);
  });

  it("AC-2: ignores stale start rejection from draftGeneration g1 after moving to g2", async () => {
    let rejectG1!: (reason: unknown) => void;
    const g1Promise = new Promise<ReturnType<typeof deviceLoginSessionFixture>>(
      (_, reject) => {
        rejectG1 = reject;
      },
    );
    const port = loginPort({
      startLogin: vi.fn(() => g1Promise),
    });
    const { result } = renderHook(() =>
      useManagedAuthLoginSession({ port, active: true }),
    );

    let startPromise!: Promise<unknown>;
    act(() => {
      startPromise = result.current.start(deviceLoginRequest, {
        draftGeneration: 1,
      });
    });

    // User switches provider / closes dialog -> draft moves to g2
    act(() => {
      result.current.invalidateDraft(2);
    });

    await act(async () => {
      rejectG1({ contractVersion: 1, reasonCode: "secret_unavailable" });
      await startPromise;
    });

    expect(result.current.error).toBeNull();
    expect(result.current.snapshot).toBeNull();
  });

  it("Review-4: rereads session and resumes polling after a cancel/switchMethod/reopen IPC rejection", async () => {
    vi.useFakeTimers();
    const awaiting = deviceLoginSessionFixture({ stage: "awaiting_user" });
    const completed = deviceLoginSessionFixture({
      stage: "completed",
      terminal: true,
      canCancel: false,
      canRetry: false,
      canSwitchToDeviceCode: false,
      accountId: `ma1:${"1".repeat(32)}`,
    });
    const getLoginSession = vi
      .fn<ManagedAuthPort["getLoginSession"]>()
      .mockResolvedValueOnce(awaiting)
      .mockResolvedValueOnce(completed);
    const cancelLogin = vi
      .fn<ManagedAuthPort["cancelLogin"]>()
      .mockRejectedValueOnce({
        contractVersion: 1,
        reasonCode: "observer_unavailable",
      });
    const onTerminal = vi.fn();
    const port = loginPort({
      startLogin: vi.fn(async () => awaiting),
      getLoginSession,
      cancelLogin,
    });
    const { result } = renderHook(() =>
      useManagedAuthLoginSession({ port, active: true, onTerminal }),
    );

    await act(async () => {
      await result.current.start(deviceLoginRequest);
    });

    await act(async () => {
      await result.current.cancel();
    });
    expect(result.current.error).toBe("暂时无法读取最新状态，请稍后重试。");
    // Immediate targeted reread ran on action failure.
    expect(getLoginSession).toHaveBeenCalledTimes(1);
    expect(getLoginSession).toHaveBeenCalledWith(awaiting.sessionId);

    // Polling MUST remain alive and pick up the next backend stage transition.
    await act(async () => {
      await vi.advanceTimersByTimeAsync(1_000);
    });
    expect(getLoginSession).toHaveBeenCalledTimes(2);
    expect(result.current.snapshot?.stage).toBe("completed");
    expect(onTerminal).toHaveBeenCalledTimes(1);
  });

  it("Review-5: constructs retry request from current session after switchMethod and clears stale lastRequest across reset/resume", async () => {
    const browserSession = deviceLoginSessionFixture({
      method: "browser_loopback",
      canSwitchToDeviceCode: true,
      userCode: null,
      verificationUri: null,
      expiresAt: null,
    });
    const deviceSession = deviceLoginSessionFixture({
      method: "device_code",
      canSwitchToDeviceCode: false,
    });
    const expiredDeviceSession = deviceLoginSessionFixture({
      method: "device_code",
      stage: "expired",
      terminal: true,
      canCancel: false,
      canRetry: true,
      canSwitchToDeviceCode: false,
      reasonCode: "device_code_expired",
      userCode: null,
      verificationUri: null,
      expiresAt: null,
    });
    const startLogin = vi
      .fn<ManagedAuthPort["startLogin"]>()
      .mockResolvedValueOnce(browserSession)
      .mockResolvedValueOnce(deviceSession)
      .mockResolvedValueOnce(
        deviceLoginSessionFixture({
          provider: "xai",
          purpose: "save_only",
          consumer: null,
          method: "device_code",
          officialHost: "auth.x.ai",
          verificationUri: "https://auth.x.ai/device",
        }),
      );
    const port = loginPort({
      startLogin,
      switchLoginMethod: vi.fn(async () => deviceSession),
      getLoginSession: vi.fn(async () => expiredDeviceSession),
    });
    const { result } = renderHook(() =>
      useManagedAuthLoginSession({ port, active: true }),
    );

    // 1. Browser login -> switch to device_code -> expire -> retry must request device_code with accountId=null.
    await act(async () => {
      await result.current.start({
        provider: "openai",
        purpose: "connect_consumer",
        consumer: "codex",
        method: "browser_loopback",
        accountId: null,
      });
    });
    await act(async () => {
      await result.current.switchMethod("device_code");
    });
    await act(async () => {
      await result.current.refreshSession();
    });
    expect(result.current.snapshot?.stage).toBe("expired");
    await act(async () => {
      await result.current.retry();
    });
    expect(startLogin).toHaveBeenNthCalledWith(2, {
      provider: "openai",
      purpose: "connect_consumer",
      consumer: "codex",
      method: "device_code",
      accountId: null,
    });

    // 2. Finish & reset, then resume a different xAI save_only expired session -> retry must NOT reuse prior OpenAI/Codex request.
    await act(async () => {
      await result.current.refreshSession();
    });
    act(() => {
      result.current.reset();
    });
    const otherExpired = deviceLoginSessionFixture({
      sessionId: "999e4567-e89b-42d3-a456-426614174000",
      provider: "xai",
      purpose: "save_only",
      consumer: null,
      method: "device_code",
      stage: "expired",
      terminal: true,
      canCancel: false,
      canRetry: true,
      canSwitchToDeviceCode: false,
      officialHost: "auth.x.ai",
      userCode: null,
      verificationUri: null,
      expiresAt: null,
      accountId: null,
      reasonCode: "device_code_expired",
    });
    act(() => {
      result.current.resume(otherExpired);
    });
    await act(async () => {
      await result.current.retry();
    });
    expect(startLogin).toHaveBeenNthCalledWith(3, {
      provider: "xai",
      purpose: "save_only",
      consumer: null,
      method: "device_code",
      accountId: null,
    });
  });
});
