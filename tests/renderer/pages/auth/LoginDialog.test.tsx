import { useState } from "react";
import { render, screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { describe, expect, it, vi } from "vitest";

import { LoginDialog } from "@/pages/auth/LoginDialog";
import type { ManagedAuthLoginController } from "@/pages/auth/useManagedAuthLoginSession";
import type {
  ManagedAuthAccountSummary,
  ManagedAuthConnectionSummary,
  ManagedAuthConsumer,
  ManagedAuthProviderSummary,
} from "@/shared/features/managed-auth";
import { FeatureProvider } from "@/shared/features/provider";
import { createBrowserFeaturePorts } from "@/shared/platform/browser/features";
import { TooltipProvider } from "@/shared/ui/primitives";
import {
  deviceLoginSessionFixture,
  managedAuthOverviewFixture,
} from "../../fixtures/managedAuth";

function mockController(
  overrides: Partial<ManagedAuthLoginController> = {},
): ManagedAuthLoginController {
  return {
    snapshot: null,
    error: null,
    submitting: false,
    busy: false,
    needsStartCheck: false,
    recoverPendingStart: vi.fn(async () => null),
    start: vi.fn(async () => null),
    resume: vi.fn(),
    refreshSession: vi.fn(async () => null),
    cancel: vi.fn(async () => null),
    reopen: vi.fn(async () => null),
    confirm: vi.fn(async () => null),
    switchMethod: vi.fn(async () => null),
    retry: vi.fn(async () => null),
    invalidateDraft: vi.fn(),
    reset: vi.fn(),
    ...overrides,
  };
}

function renderDialog({
  open = true,
  providers = managedAuthOverviewFixture().providers,
  connections = managedAuthOverviewFixture().connections,
  initialConsumer = null,
  reauthenticateAccount = null,
  controller = mockController(),
  onOpenChange = vi.fn(),
  onFinished = vi.fn(),
}: {
  open?: boolean;
  providers?: ManagedAuthProviderSummary[];
  connections?: readonly ManagedAuthConnectionSummary[];
  initialConsumer?: ManagedAuthConsumer | null;
  reauthenticateAccount?: ManagedAuthAccountSummary | null;
  controller?: ManagedAuthLoginController;
  onOpenChange?: (open: boolean) => void;
  onFinished?: () => void;
} = {}) {
  const ports = createBrowserFeaturePorts();
  return render(
    <TooltipProvider delayDuration={0} skipDelayDuration={0}>
      <FeatureProvider ports={ports}>
        <LoginDialog
          open={open}
          providers={providers}
          connections={connections}
          initialConsumer={initialConsumer}
          reauthenticateAccount={reauthenticateAccount}
          controller={controller}
          onOpenChange={onOpenChange}
          onFinished={onFinished}
        />
      </FeatureProvider>
    </TooltipProvider>,
  );
}

describe("LoginDialog (#497 regressions)", () => {
  it("AC-1: renders in-app login guidance with direct Cancel instead of a blank body for Grok Build", async () => {
    const user = userEvent.setup();
    const onOpenChange = vi.fn();
    renderDialog({
      initialConsumer: "grokbuild",
      onOpenChange,
    });

    const dialog = screen.getByRole("dialog", { name: "添加官方账号" });
    expect(dialog).toHaveTextContent("Grok Build");
    expect(dialog).toHaveTextContent(/请在 Grok Build 应用内完成官方登录/);
    const cancelBtn = within(dialog).getByRole("button", { name: "取消" });
    expect(cancelBtn).toBeVisible();

    const saveOnlyChoice = within(dialog).getByRole("button", {
      name: "选择服务商，仅保存账号",
    });
    await user.click(saveOnlyChoice);
    expect(
      within(dialog).getByRole("group", { name: "账号类型" }),
    ).toBeVisible();
    await user.click(within(dialog).getByRole("button", { name: "下一步" }));
    expect(
      within(dialog).getByRole("radio", { name: "仅保存账号" }),
    ).toBeChecked();

    await user.click(within(dialog).getByRole("button", { name: "取消" }));
    expect(onOpenChange).toHaveBeenCalledWith(false);
  });

  it("AC-1: provides a direct Cancel button on every pre-session step (Step 1, Step 2, Step 3)", async () => {
    const user = userEvent.setup();
    renderDialog({ initialConsumer: null });
    const dialog = screen.getByRole("dialog", { name: "添加官方账号" });

    expect(within(dialog).getByRole("button", { name: "取消" })).toBeVisible();
    await user.click(within(dialog).getByRole("button", { name: "下一步" }));
    expect(within(dialog).getByRole("button", { name: "取消" })).toBeVisible();
    await user.click(within(dialog).getByRole("button", { name: "下一步" }));
    expect(within(dialog).getByRole("button", { name: "取消" })).toBeVisible();
  });

  it("AC-2: never silently replaces target software when switching to an incompatible provider", async () => {
    const user = userEvent.setup();
    const overview = managedAuthOverviewFixture();
    overview.connections[0] = {
      ...overview.connections[0],
      accountId: null,
      authStatus: "disconnected",
      allowedActions: ["connect_account", "refresh"],
    };
    renderDialog({
      providers: overview.providers,
      connections: overview.connections,
      initialConsumer: "codex",
    });

    const dialog = screen.getByRole("dialog", { name: "添加官方账号" });
    expect(
      within(dialog).getByRole("radio", { name: "连接 Codex" }),
    ).toBeChecked();

    await user.click(within(dialog).getByRole("button", { name: "上一步" }));
    await user.click(within(dialog).getByRole("button", { name: /xAI/ }));
    await user.click(within(dialog).getByRole("button", { name: "下一步" }));

    expect(
      within(dialog).getByRole("radio", { name: "仅保存账号" }),
    ).toBeChecked();
    expect(
      within(dialog).getByRole("radio", { name: "连接 OpenCode Desktop" }),
    ).not.toBeChecked();
    expect(dialog).toHaveTextContent(/不支持|仅保存账号/);
  });

  it("AC-2: resets provider, consumer, method, saveOnly, and auto-apply checkbox when closed and reopened without an active session", async () => {
    const user = userEvent.setup();
    const overview = managedAuthOverviewFixture();
    const ports = createBrowserFeaturePorts();

    function ControlledDialog() {
      const [open, setOpen] = useState(true);
      return (
        <TooltipProvider delayDuration={0} skipDelayDuration={0}>
          <FeatureProvider ports={ports}>
            <button type="button" onClick={() => setOpen(true)}>
              重新打开
            </button>
            <LoginDialog
              open={open}
              providers={overview.providers}
              connections={overview.connections}
              initialConsumer="codex"
              reauthenticateAccount={null}
              controller={mockController()}
              onOpenChange={setOpen}
              onFinished={vi.fn()}
            />
          </FeatureProvider>
        </TooltipProvider>
      );
    }

    render(<ControlledDialog />);
    let dialog = screen.getByRole("dialog", { name: "添加官方账号" });
    await user.click(within(dialog).getByRole("radio", { name: "设备码登录" }));
    await user.click(within(dialog).getByRole("radio", { name: "仅保存账号" }));
    await user.click(within(dialog).getByRole("button", { name: "上一步" }));
    await user.click(within(dialog).getByRole("button", { name: /xAI/ }));
    await user.click(within(dialog).getByRole("button", { name: "取消" }));

    await user.click(screen.getByRole("button", { name: "重新打开" }));
    dialog = screen.getByRole("dialog", { name: "添加官方账号" });

    expect(
      within(dialog).getByRole("radio", { name: "连接 Codex" }),
    ).toBeChecked();
    expect(
      within(dialog).getByRole("radio", { name: "浏览器登录（推荐）" }),
    ).toBeChecked();
  });

  it("AC-2: renders a recovery card instead of a blank or dead-end view when all providers are unavailable", () => {
    const unavailableProviders = managedAuthOverviewFixture().providers.map(
      (item) => ({
        ...item,
        available: false,
        loginMethods: [],
        reasonCodes: ["secret_unavailable" as const],
      }),
    );
    renderDialog({
      providers: unavailableProviders,
      initialConsumer: "codex",
    });

    const dialog = screen.getByRole("dialog", { name: "添加官方账号" });
    expect(dialog).toHaveTextContent(/没有可用|不可用/);
    expect(within(dialog).getByRole("button", { name: "取消" })).toBeVisible();
  });

  it("AC-3: locks original account identity and enters recovery when reauthenticating an unavailable provider", () => {
    const overview = managedAuthOverviewFixture();
    const account = overview.accounts[0]; // openai
    const providers = overview.providers.map((item) =>
      item.provider === "openai"
        ? {
            ...item,
            available: false,
            loginMethods: [],
            reasonCodes: ["secret_unavailable" as const],
          }
        : item,
    );

    renderDialog({
      providers,
      connections: overview.connections,
      reauthenticateAccount: account,
    });

    const dialog = screen.getByRole("dialog", {
      name: `重新登录 ${account.login}`,
    });
    expect(dialog).toHaveTextContent(/不可用|无法重新登录/);
    expect(dialog).not.toHaveTextContent("xAI");
    expect(within(dialog).getByRole("button", { name: "取消" })).toBeVisible();
    expect(
      within(dialog).queryByRole("button", { name: "下一步" }),
    ).not.toBeInTheDocument();
  });

  it("AC-3: does not auto-check write authorization checkbox by default and uses shared Checkbox semantics", async () => {
    const user = userEvent.setup();
    const overview = managedAuthOverviewFixture();
    overview.connections[0] = {
      ...overview.connections[0],
      accountId: null,
      authStatus: "disconnected",
      allowedActions: ["connect_account", "refresh"],
    };
    renderDialog({
      providers: overview.providers,
      connections: overview.connections,
      initialConsumer: "codex",
    });

    const dialog = screen.getByRole("dialog", { name: "添加官方账号" });
    const checkbox = within(dialog).getByRole("checkbox");
    expect(checkbox).toHaveClass("fy-control-checkbox");
    expect(checkbox).not.toBeChecked();

    checkbox.focus();
    await user.keyboard("{Enter}");
    expect(checkbox).not.toBeChecked();
    await user.keyboard(" ");
    expect(checkbox).toBeChecked();
  });

  it("AC-3: preserves active session display without offering duplicate start", () => {
    const start = vi.fn(async () => null);
    renderDialog({
      controller: mockController({
        snapshot: deviceLoginSessionFixture(),
        busy: true,
        start,
      }),
    });

    const dialog = screen.getByRole("dialog", { name: "添加官方账号" });
    expect(within(dialog).getByText("ABCD-EFGH")).toBeVisible();
    expect(start).not.toHaveBeenCalled();
  });

  it("AC-2: handles delayed provider loading, provider error retry, and ignores stale g1 async return after switching to g2", async () => {
    const user = userEvent.setup();
    const overview = managedAuthOverviewFixture();
    const ports = createBrowserFeaturePorts();

    // 1. Delayed loading -> resolves cleanly into Step 2 for Codex
    const { rerender } = render(
      <TooltipProvider delayDuration={0} skipDelayDuration={0}>
        <FeatureProvider ports={ports}>
          <LoginDialog
            open
            providers={[]}
            providersLoading
            connections={overview.connections}
            initialConsumer="codex"
            reauthenticateAccount={null}
            controller={mockController()}
            onOpenChange={vi.fn()}
            onFinished={vi.fn()}
          />
        </FeatureProvider>
      </TooltipProvider>,
    );
    const loadingDialog = screen.getByRole("dialog", { name: "添加官方账号" });
    expect(loadingDialog).toHaveTextContent("正在加载可用的官方登录服务商");
    expect(
      within(loadingDialog).getByRole("button", { name: "取消" }),
    ).toBeVisible();

    rerender(
      <TooltipProvider delayDuration={0} skipDelayDuration={0}>
        <FeatureProvider ports={ports}>
          <LoginDialog
            open
            providers={overview.providers}
            providersLoading={false}
            connections={overview.connections}
            initialConsumer="codex"
            reauthenticateAccount={null}
            controller={mockController()}
            onOpenChange={vi.fn()}
            onFinished={vi.fn()}
          />
        </FeatureProvider>
      </TooltipProvider>,
    );
    expect(
      within(screen.getByRole("dialog", { name: "添加官方账号" })).getByRole(
        "radio",
        { name: "连接 Codex" },
      ),
    ).toBeChecked();

    // 2. Provider load error -> shows retry card and recovers on retry
    const onRetryProviders = vi.fn(async () => overview.providers);
    rerender(
      <TooltipProvider delayDuration={0} skipDelayDuration={0}>
        <FeatureProvider ports={ports}>
          <LoginDialog
            open
            providers={[]}
            providersError="服务商能力暂时不可用"
            onRetryProviders={onRetryProviders}
            connections={overview.connections}
            initialConsumer="codex"
            reauthenticateAccount={null}
            controller={mockController()}
            onOpenChange={vi.fn()}
            onFinished={vi.fn()}
          />
        </FeatureProvider>
      </TooltipProvider>,
    );
    const errorDialog = screen.getByRole("dialog", { name: "添加官方账号" });
    expect(errorDialog).toHaveTextContent("服务商能力暂时不可用");
    await user.click(within(errorDialog).getByRole("button", { name: "重试" }));
    expect(onRetryProviders).toHaveBeenCalledTimes(1);

    // 3. Stale async retry from g1 settling after dialog closed & reopened (g2) MUST NOT overwrite g2
    let resolveG1!: (value: ManagedAuthProviderSummary[]) => void;
    const g1Retry = vi.fn(
      () =>
        new Promise<ManagedAuthProviderSummary[]>((resolve) => {
          resolveG1 = resolve;
        }),
    );
    const { rerender: rerenderRace } = render(
      <TooltipProvider delayDuration={0} skipDelayDuration={0}>
        <FeatureProvider ports={ports}>
          <LoginDialog
            open
            providers={[]}
            providersError="初次加载失败"
            onRetryProviders={g1Retry}
            connections={overview.connections}
            initialConsumer={null}
            reauthenticateAccount={null}
            controller={mockController()}
            onOpenChange={vi.fn()}
            onFinished={vi.fn()}
          />
        </FeatureProvider>
      </TooltipProvider>,
    );
    const dialogs = screen.getAllByRole("dialog", { name: "添加官方账号" });
    const raceDialog = dialogs[dialogs.length - 1];
    await user.click(within(raceDialog).getByRole("button", { name: "重试" }));
    expect(g1Retry).toHaveBeenCalledTimes(1);

    // Close and reopen with full providers -> advances to g2, then switch to xAI (g3)
    rerenderRace(
      <TooltipProvider delayDuration={0} skipDelayDuration={0}>
        <FeatureProvider ports={ports}>
          <LoginDialog
            open={false}
            providers={overview.providers}
            connections={overview.connections}
            initialConsumer={null}
            reauthenticateAccount={null}
            controller={mockController()}
            onOpenChange={vi.fn()}
            onFinished={vi.fn()}
          />
        </FeatureProvider>
      </TooltipProvider>,
    );
    rerenderRace(
      <TooltipProvider delayDuration={0} skipDelayDuration={0}>
        <FeatureProvider ports={ports}>
          <LoginDialog
            open
            providers={overview.providers}
            connections={overview.connections}
            initialConsumer={null}
            reauthenticateAccount={null}
            controller={mockController()}
            onOpenChange={vi.fn()}
            onFinished={vi.fn()}
          />
        </FeatureProvider>
      </TooltipProvider>,
    );
    const reopenedDialogs = screen.getAllByRole("dialog", {
      name: "添加官方账号",
    });
    const g2Dialog = reopenedDialogs[reopenedDialogs.length - 1];
    await user.click(within(g2Dialog).getByRole("button", { name: /xAI/ }));

    // Resolve g1 with OpenAI-only unavailable xAI -> must be discarded!
    resolveG1(
      overview.providers.map((item) =>
        item.provider === "openai"
          ? item
          : { ...item, available: false, loginMethods: [] },
      ),
    );
    await user.click(within(g2Dialog).getByRole("button", { name: "下一步" }));
    expect(g2Dialog).toHaveTextContent("xAI 设备码账号");
  });

  it("honors current provider withdrawals after switching draft providers", async () => {
    const user = userEvent.setup();
    const overview = managedAuthOverviewFixture();
    const ports = createBrowserFeaturePorts();
    const controller = mockController();
    const view = (disabled: boolean) => (
      <TooltipProvider delayDuration={0} skipDelayDuration={0}>
        <FeatureProvider ports={ports}>
          <LoginDialog
            open
            providers={
              disabled
                ? overview.providers.map((p) => ({
                    ...p,
                    available: false,
                    loginMethods: [],
                  }))
                : overview.providers
            }
            connections={overview.connections}
            initialConsumer={null}
            reauthenticateAccount={null}
            controller={controller}
            onOpenChange={vi.fn()}
            onFinished={vi.fn()}
          />
        </FeatureProvider>
      </TooltipProvider>
    );
    const { rerender } = render(view(false));
    await user.click(screen.getByRole("button", { name: /xAI/ }));
    rerender(view(true));
    const next = screen.queryByRole("button", { name: "下一步" });
    if (next) expect(next).toBeDisabled();
    expect(controller.start).not.toHaveBeenCalled();
  });

  it("AC-3: shows pending-verification notice and retry action when completed overview readback is unconfirmed", async () => {
    const user = userEvent.setup();
    const onRetryVerification = vi.fn();
    const ports = createBrowserFeaturePorts();
    const completed = deviceLoginSessionFixture({
      stage: "completed",
      terminal: true,
      canCancel: false,
      canRetry: false,
      canSwitchToDeviceCode: false,
      accountId: `ma1:${"1".repeat(32)}`,
    });

    render(
      <TooltipProvider delayDuration={0} skipDelayDuration={0}>
        <FeatureProvider ports={ports}>
          <LoginDialog
            open
            providers={managedAuthOverviewFixture().providers}
            connections={managedAuthOverviewFixture().connections}
            initialConsumer="codex"
            reauthenticateAccount={null}
            controller={mockController({ snapshot: completed })}
            verificationState={{
              status: "pending_verification",
              accountId: completed.accountId!,
            }}
            onRetryVerification={onRetryVerification}
            onOpenChange={vi.fn()}
            onFinished={vi.fn()}
          />
        </FeatureProvider>
      </TooltipProvider>,
    );

    const dialog = screen.getByRole("dialog", { name: "添加官方账号" });
    expect(
      within(dialog).getByRole("heading", { name: "账号状态待核验" }),
    ).toBeVisible();
    await user.click(within(dialog).getByRole("button", { name: "重新核验" }));
    expect(onRetryVerification).toHaveBeenCalledTimes(1);
  });

  it("Review-1: does not claim account saved for cancelled, failed, expired, or still-checking sessions", () => {
    const ports = createBrowserFeaturePorts();
    const overview = managedAuthOverviewFixture();

    for (const stage of ["cancelled", "failed", "expired"] as const) {
      const terminalSession = deviceLoginSessionFixture({
        stage,
        terminal: true,
        canCancel: false,
        canRetry: stage !== "cancelled",
        canSwitchToDeviceCode: false,
        reasonCode:
          stage === "cancelled"
            ? "cancelled"
            : stage === "expired"
              ? "device_code_expired"
              : "login_failed",
        userCode: null,
        verificationUri: null,
        expiresAt: null,
      });
      const { unmount } = render(
        <TooltipProvider delayDuration={0} skipDelayDuration={0}>
          <FeatureProvider ports={ports}>
            <LoginDialog
              open
              providers={overview.providers}
              connections={overview.connections}
              initialConsumer="codex"
              reauthenticateAccount={null}
              controller={mockController({ snapshot: terminalSession })}
              verificationState={{ status: "idle" }}
              onOpenChange={vi.fn()}
              onFinished={vi.fn()}
            />
          </FeatureProvider>
        </TooltipProvider>,
      );
      const dialog = screen.getByRole("dialog", { name: "添加官方账号" });
      expect(dialog).not.toHaveTextContent("已保存用于");
      expect(dialog).not.toHaveTextContent("账号已保存");
      unmount();
    }

    const completedChecking = deviceLoginSessionFixture({
      stage: "completed",
      terminal: true,
      canCancel: false,
      canRetry: false,
      canSwitchToDeviceCode: false,
      accountId: `ma1:${"1".repeat(32)}`,
    });
    render(
      <TooltipProvider delayDuration={0} skipDelayDuration={0}>
        <FeatureProvider ports={ports}>
          <LoginDialog
            open
            providers={overview.providers}
            connections={overview.connections}
            initialConsumer="codex"
            reauthenticateAccount={null}
            controller={mockController({ snapshot: completedChecking })}
            verificationState={{ status: "checking" }}
            onOpenChange={vi.fn()}
            onFinished={vi.fn()}
          />
        </FeatureProvider>
      </TooltipProvider>,
    );
    const checkingDialog = screen.getByRole("dialog", { name: "添加官方账号" });
    expect(checkingDialog).not.toHaveTextContent("账号已保存");
    expect(checkingDialog).not.toHaveTextContent("已保存用于");
    expect(
      within(checkingDialog).getByRole("heading", { name: "正在核验账号状态" }),
    ).toBeVisible();
  });

  it("Review-2: re-enables provider retry after cancelling and reopening while a previous retry is still pending", async () => {
    const user = userEvent.setup();
    const overview = managedAuthOverviewFixture();
    const ports = createBrowserFeaturePorts();
    let resolveFirstRetry!: (value: ManagedAuthProviderSummary[]) => void;
    const onRetryProviders = vi
      .fn<() => Promise<ManagedAuthProviderSummary[]>>()
      .mockImplementationOnce(
        () =>
          new Promise((resolve) => {
            resolveFirstRetry = resolve;
          }),
      )
      .mockImplementationOnce(async () => overview.providers);

    function ControlledRetryDialog() {
      const [open, setOpen] = useState(true);
      return (
        <TooltipProvider delayDuration={0} skipDelayDuration={0}>
          <FeatureProvider ports={ports}>
            <button type="button" onClick={() => setOpen(true)}>
              再次打开
            </button>
            <LoginDialog
              open={open}
              providers={[]}
              providersError="服务商暂时不可用"
              onRetryProviders={onRetryProviders}
              connections={overview.connections}
              initialConsumer="codex"
              reauthenticateAccount={null}
              controller={mockController()}
              onOpenChange={setOpen}
              onFinished={vi.fn()}
            />
          </FeatureProvider>
        </TooltipProvider>
      );
    }

    render(<ControlledRetryDialog />);
    let dialog = screen.getByRole("dialog", { name: "添加官方账号" });
    await user.click(within(dialog).getByRole("button", { name: "重试" }));
    expect(
      within(dialog).getByRole("button", { name: "正在重试…" }),
    ).toBeDisabled();

    await user.click(within(dialog).getByRole("button", { name: "取消" }));
    await user.click(screen.getByRole("button", { name: "再次打开" }));

    dialog = screen.getByRole("dialog", { name: "添加官方账号" });
    const retryBtn = within(dialog).getByRole("button", { name: "重试" });
    expect(retryBtn).toBeEnabled();

    // Settling the superseded first retry must not disable or alter the reopened dialog.
    resolveFirstRetry([]);
    await user.click(retryBtn);
    expect(onRetryProviders).toHaveBeenCalledTimes(2);
  });

  it("Review-8: restores focus to Finish or Retry Verification after checking completes", async () => {
    const ports = createBrowserFeaturePorts();
    const overview = managedAuthOverviewFixture();
    const completed = deviceLoginSessionFixture({
      stage: "completed",
      terminal: true,
      canCancel: false,
      canRetry: false,
      canSwitchToDeviceCode: false,
      accountId: `ma1:${"1".repeat(32)}`,
    });
    const controller = mockController({ snapshot: completed });

    const { rerender } = render(
      <TooltipProvider delayDuration={0} skipDelayDuration={0}>
        <FeatureProvider ports={ports}>
          <LoginDialog
            open
            providers={overview.providers}
            connections={overview.connections}
            initialConsumer="codex"
            reauthenticateAccount={null}
            controller={controller}
            verificationState={{ status: "checking" }}
            onRetryVerification={vi.fn()}
            onOpenChange={vi.fn()}
            onFinished={vi.fn()}
          />
        </FeatureProvider>
      </TooltipProvider>,
    );

    const dialog = screen.getByRole("dialog", { name: "添加官方账号" });
    expect(
      within(dialog).getByRole("button", { name: "正在核验…" }),
    ).toBeDisabled();

    rerender(
      <TooltipProvider delayDuration={0} skipDelayDuration={0}>
        <FeatureProvider ports={ports}>
          <LoginDialog
            open
            providers={overview.providers}
            connections={overview.connections}
            initialConsumer="codex"
            reauthenticateAccount={null}
            controller={controller}
            verificationState={{
              status: "confirmed",
              accountId: completed.accountId!,
            }}
            onRetryVerification={vi.fn()}
            onOpenChange={vi.fn()}
            onFinished={vi.fn()}
          />
        </FeatureProvider>
      </TooltipProvider>,
    );

    const finishButton = within(dialog).getByRole("button", { name: "完成" });
    await vi.waitFor(() => expect(finishButton).toHaveFocus());

    // Checking -> pending_verification restores focus to the recovery button.
    rerender(
      <TooltipProvider delayDuration={0} skipDelayDuration={0}>
        <FeatureProvider ports={ports}>
          <LoginDialog
            open
            providers={overview.providers}
            connections={overview.connections}
            initialConsumer="codex"
            reauthenticateAccount={null}
            controller={controller}
            verificationState={{ status: "checking" }}
            onRetryVerification={vi.fn()}
            onOpenChange={vi.fn()}
            onFinished={vi.fn()}
          />
        </FeatureProvider>
      </TooltipProvider>,
    );
    rerender(
      <TooltipProvider delayDuration={0} skipDelayDuration={0}>
        <FeatureProvider ports={ports}>
          <LoginDialog
            open
            providers={overview.providers}
            connections={overview.connections}
            initialConsumer="codex"
            reauthenticateAccount={null}
            controller={controller}
            verificationState={{
              status: "pending_verification",
              accountId: completed.accountId!,
            }}
            onRetryVerification={vi.fn()}
            onOpenChange={vi.fn()}
            onFinished={vi.fn()}
          />
        </FeatureProvider>
      </TooltipProvider>,
    );

    const retryVerifyButton = within(dialog).getByRole("button", {
      name: "重新核验",
    });
    await vi.waitFor(() => expect(retryVerifyButton).toHaveFocus());
  });
});

it.each([true, false])(
  "saves only a matching identity after deliberate approval (match %s)",
  async (matchesExpected) => {
    const user = userEvent.setup();
    const review = {
      confirmationId: "12345678-1234-4abc-8def-123456789012",
      memberLabel: "p•••@example.org",
      memberTag: "4d3c2b1a",
      workspaceLabel: "a1b2c3d4",
      replacesExisting: false,
      verifiedMember: true,
      matchesExpected,
    };
    const controller = mockController({
      snapshot: deviceLoginSessionFixture({
        stage: "awaiting_confirmation",
        review,
        userCode: null,
        verificationUri: null,
        expiresAt: null,
      }),
    });
    renderDialog({ controller });
    expect(screen.getByText(/p•••@example.org/u)).toBeVisible();
    expect(screen.getByText(/a1b2c3d4/u)).toBeVisible();
    expect(screen.getByText(/4d3c2b1a/u)).toBeVisible();
    expect(
      screen.getByText(
        /登录成功并不代表已确认费用归属。请在服务商官网核对工作区和付款账号。/u,
      ),
    ).toBeVisible();
    expect(
      screen.queryByRole("button", { name: "重新打开官方页面" }),
    ).toBeNull();
    expect(screen.getByRole("button", { name: "取消登录" })).toBeEnabled();
    expect(controller.confirm).not.toHaveBeenCalled();
    if (matchesExpected) {
      await user.click(screen.getByRole("button", { name: "确认保存账号" }));
      expect(controller.confirm).toHaveBeenCalledWith(review.confirmationId);
    } else {
      expect(screen.queryByRole("button", { name: "确认保存账号" })).toBeNull();
      expect(screen.getByText(/与原账号不符/u)).toBeVisible();
    }
  },
);

it("asks which independent login to renew when a member has two uses", async () => {
  const user = userEvent.setup();
  const controller = mockController();
  const account = managedAuthOverviewFixture().accounts[0];
  renderDialog({
    controller,
    reauthenticateAccount: {
      ...account,
      reauthConsumers: ["codex", "fyagent_proxy"],
    },
  });
  expect(screen.getByRole("button", { name: "下一步" })).toBeDisabled();
  await user.click(screen.getByRole("radio", { name: "Codex" }));
  await user.click(screen.getByRole("button", { name: "下一步" }));
  await user.click(screen.getByRole("button", { name: "继续" }));
  expect(controller.start).toHaveBeenCalledWith(
    expect.objectContaining({
      purpose: "reauthenticate",
      accountId: account.accountId,
      consumer: "codex",
    }),
    expect.anything(),
  );
});
