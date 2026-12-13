import {
  fireEvent,
  render,
  screen,
  waitFor,
  within,
} from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { StrictMode } from "react";
import { MemoryRouter } from "react-router-dom";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import { ModelsPage } from "@/pages/models/Page";
import {
  CredentialVaultPortError,
  isLowercaseUuidV4,
  type CredentialVaultAction,
  type CredentialVaultStatus,
} from "@/shared/features/credential-vault";
import type { FeaturePorts } from "@/shared/features/ports";
import { FeatureProvider } from "@/shared/features/provider";
import {
  NATIVE_ONLY_ERROR,
  createBrowserFeaturePorts,
} from "@/shared/platform/browser/features";
import { TooltipProvider } from "@/shared/ui/primitives";

const PENDING_MIGRATION_UUID = "123e4567-e89b-42d3-a456-426614174000";

function makeStatus(
  overrides: Partial<CredentialVaultStatus> = {},
): CredentialVaultStatus {
  return {
    native: "unavailable",
    vault: {
      state: "absent",
      revision: 0,
      epoch: 0,
      entries: 0,
      retryAfterSeconds: 0,
      idleSeconds: 900,
    },
    wrappingRevision: null,
    hasSession: false,
    connections: [],
    reset: null,
    pendingMigration: null,
    ...overrides,
  };
}

function stubMatchMedia(compact: boolean) {
  Object.defineProperty(window, "matchMedia", {
    writable: true,
    configurable: true,
    value: vi.fn((query: string) => ({
      matches: compact && query.includes("max-width: 1024px"),
      media: query,
      onchange: null,
      addEventListener: vi.fn(),
      removeEventListener: vi.fn(),
      addListener: vi.fn(),
      removeListener: vi.fn(),
      dispatchEvent: vi.fn(),
    })),
  });
}

function makePorts(
  statusImpl: () => Promise<CredentialVaultStatus>,
  performImpl?: (
    action: CredentialVaultAction,
  ) => Promise<CredentialVaultStatus>,
): {
  ports: FeaturePorts;
  statusMock: ReturnType<typeof vi.fn>;
  performMock: ReturnType<typeof vi.fn>;
} {
  const ports = createBrowserFeaturePorts();
  const statusMock = vi.fn(statusImpl);
  const performMock = vi.fn(performImpl ?? (async () => makeStatus()));
  ports.credentialVault = {
    status: statusMock,
    perform: performMock,
  };
  return { ports, statusMock, performMock };
}

function renderModelsPage(ports: FeaturePorts) {
  return render(
    <StrictMode>
      <MemoryRouter initialEntries={["/models?target=claude"]}>
        <TooltipProvider delayDuration={0} skipDelayDuration={0}>
          <FeatureProvider ports={ports}>
            <ModelsPage />
          </FeatureProvider>
        </TooltipProvider>
      </MemoryRouter>
    </StrictMode>,
  );
}

describe("CredentialVault management panel and ModelsPage entry", () => {
  const originalMatchMedia = window.matchMedia;

  beforeEach(() => {
    stubMatchMedia(false);
  });

  afterEach(() => {
    Object.defineProperty(window, "matchMedia", {
      writable: true,
      configurable: true,
      value: originalMatchMedia,
    });
  });

  it("does not read credential vault status on startup or opening ModelsPage, only after user opens panel", async () => {
    const user = userEvent.setup();
    const { ports, statusMock, performMock } = makePorts(async () =>
      makeStatus(),
    );
    renderModelsPage(ports);

    // Wait a tick to ensure no mount effect probes credentialVault
    await waitFor(() => {
      expect(
        screen.getByRole("button", { name: "加密凭据仓" }),
      ).toBeInTheDocument();
    });
    expect(statusMock).not.toHaveBeenCalled();
    expect(performMock).not.toHaveBeenCalled();

    await user.click(screen.getByRole("button", { name: "加密凭据仓" }));

    const dialog = await screen.findByRole("dialog", {
      name: "本地加密凭据仓",
    });
    expect(dialog).toBeInTheDocument();
    await waitFor(() => {
      expect(statusMock).toHaveBeenCalledTimes(1);
    });
  });

  it("moves focus into the tools menu before a second key in the same frame", () => {
    stubMatchMedia(true);
    const { ports } = makePorts(async () => makeStatus({ native: "ready" }));
    renderModelsPage(ports);
    const trigger = screen.getByRole("button", { name: "更多 ▾" });
    trigger.focus();
    fireEvent.keyDown(trigger, { key: "ArrowDown" });
    const items = screen.getAllByRole("menuitem");
    expect(items[0]).toHaveFocus();
    fireEvent.keyDown(items[0]!, { key: "End" });
    expect(items.at(-1)).toHaveFocus();
  });

  it("is keyboard reachable in narrow-screen 更多 ▾ menu and returns focus on Escape", async () => {
    stubMatchMedia(true);
    const user = userEvent.setup();
    const { ports, statusMock } = makePorts(async () =>
      makeStatus({ native: "ready" }),
    );
    renderModelsPage(ports);

    const moreButton = screen.getByRole("button", { name: "更多 ▾" });
    expect(
      screen.queryByRole("button", { name: "加密凭据仓" }),
    ).not.toBeInTheDocument();
    expect(statusMock).not.toHaveBeenCalled();

    moreButton.focus();
    await user.keyboard("{ArrowDown}");
    const menu = await screen.findByRole("menu", { name: "模型管理更多工具" });
    const vaultMenuItem = within(menu).getByRole("menuitem", {
      name: "加密凭据仓",
    });

    await user.keyboard("{End}");
    expect(vaultMenuItem).toHaveFocus();
    await user.keyboard("{Enter}");

    const dialog = await screen.findByRole("dialog", {
      name: "本地加密凭据仓",
    });
    expect(dialog).toBeInTheDocument();
    await waitFor(() => {
      expect(statusMock).toHaveBeenCalledTimes(1);
    });

    await user.keyboard("{Escape}");
    await waitFor(() => {
      expect(
        screen.queryByRole("dialog", { name: "本地加密凭据仓" }),
      ).not.toBeInTheDocument();
    });
  });

  it("allows creating a vault ONLY when native === unavailable, validates passphrase/confirm/risk, locks after create, and clears passphrases", async () => {
    const user = userEvent.setup();
    let current = makeStatus({ native: "unavailable" });
    const { ports, statusMock, performMock } = makePorts(
      async () => current,
      async (action) => {
        if (action.kind === "create") {
          current = makeStatus({
            native: "unavailable",
            vault: {
              state: "locked",
              revision: 1,
              epoch: 1,
              entries: 0,
              retryAfterSeconds: 0,
              idleSeconds: 900,
            },
          });
        }
        return current;
      },
    );

    renderModelsPage(ports);
    await user.click(screen.getByRole("button", { name: "加密凭据仓" }));
    const dialog = await screen.findByRole("dialog", {
      name: "本地加密凭据仓",
    });

    const passInput =
      await within(dialog).findByLabelText("主口令（至少 12 个字符）");
    const confirmInput = within(dialog).getByLabelText("确认主口令");
    const riskCheckbox = within(dialog).getByRole("checkbox", {
      name: /忘记后无法找回/,
    });
    const createBtn = within(dialog).getByRole("button", {
      name: "创建本地加密仓",
    });

    // Short passphrase rejected locally and cleared immediately
    await user.type(passInput, "too-short");
    await user.type(confirmInput, "too-short");
    await user.click(riskCheckbox);
    await user.click(createBtn);

    expect(performMock).not.toHaveBeenCalled();
    expect(within(dialog).getByRole("alert")).toHaveTextContent("12");
    expect(passInput).toHaveValue("");
    expect(confirmInput).toHaveValue("");

    // Mismatch rejected and cleared
    await user.type(passInput, "valid-passphrase-1234");
    await user.type(confirmInput, "different-passphrase-5678");
    await user.click(createBtn);
    expect(performMock).not.toHaveBeenCalled();
    expect(within(dialog).getByRole("alert")).toHaveTextContent("不一致");
    expect(passInput).toHaveValue("");
    expect(confirmInput).toHaveValue("");

    // Unchecked risk box rejected and cleared
    await user.click(riskCheckbox); // uncheck
    await user.type(passInput, "valid-passphrase-1234");
    await user.type(confirmInput, "valid-passphrase-1234");
    await user.click(createBtn);
    expect(performMock).not.toHaveBeenCalled();
    expect(within(dialog).getByRole("alert")).toHaveTextContent("风险确认");
    expect(passInput).toHaveValue("");

    // Valid submit -> invokes create, reads back locked state, clears passphrases
    await user.click(riskCheckbox);
    await user.type(passInput, "valid-passphrase-1234");
    await user.type(confirmInput, "valid-passphrase-1234");
    await user.click(createBtn);

    await waitFor(() => {
      expect(performMock).toHaveBeenCalledTimes(1);
    });
    const sentAction = performMock.mock.calls[0][0] as CredentialVaultAction;
    expect(sentAction.kind).toBe("create");
    if (sentAction.kind === "create") {
      expect(isLowercaseUuidV4(sentAction.operationId)).toBe(true);
      expect(sentAction.revision).toBe(0);
      expect(sentAction.passphrase).toBe("valid-passphrase-1234");
      expect(sentAction.riskAcknowledged).toBe(true);
    }

    // Confirmed readback called after perform
    await waitFor(() => {
      expect(statusMock).toHaveBeenCalledTimes(2);
    });
    expect(within(dialog).getByText("已锁定")).toBeInTheDocument();
    expect(within(dialog).getByLabelText("主口令")).toHaveValue("");
  });

  it("blocks creating a vault when native is ready, locked, denied, or missing", async () => {
    const user = userEvent.setup();
    for (const native of ["ready", "locked", "denied", "missing"] as const) {
      const { ports } = makePorts(async () =>
        makeStatus({
          native,
          vault: { ...makeStatus().vault, state: "absent" },
        }),
      );
      const { unmount } = renderModelsPage(ports);
      await user.click(screen.getByRole("button", { name: "加密凭据仓" }));
      const dialog = await screen.findByRole("dialog", {
        name: "本地加密凭据仓",
      });
      await waitFor(() => {
        expect(within(dialog).getByText("未创建")).toBeInTheDocument();
      });
      expect(
        within(dialog).queryByRole("button", { name: "创建本地加密仓" }),
      ).not.toBeInTheDocument();
      unmount();
    }
  });

  it("handles unlock failure without auto-replay, clears passphrase, displays cooldown and manual refresh", async () => {
    const user = userEvent.setup();
    let current = makeStatus({
      native: "unavailable",
      vault: {
        state: "locked",
        revision: 2,
        epoch: 1,
        entries: 3,
        retryAfterSeconds: 0,
        idleSeconds: 900,
      },
    });

    const { ports, statusMock, performMock } = makePorts(
      async () => current,
      async () => {
        current = makeStatus({
          native: "unavailable",
          vault: {
            state: "cooldown",
            revision: 2,
            epoch: 1,
            entries: 3,
            retryAfterSeconds: 45,
            idleSeconds: 900,
          },
        });
        throw new CredentialVaultPortError("cooldown");
      },
    );

    renderModelsPage(ports);
    await user.click(screen.getByRole("button", { name: "加密凭据仓" }));
    const dialog = await screen.findByRole("dialog", {
      name: "本地加密凭据仓",
    });

    const unlockInput = await within(dialog).findByLabelText("主口令");
    await user.type(unlockInput, "wrong-passphrase-value");
    await user.click(
      within(dialog).getByRole("button", { name: "解锁加密仓" }),
    );

    await waitFor(() => {
      expect(performMock).toHaveBeenCalledTimes(1);
    });
    // Cooldown shown, no auto replay of perform
    expect(await within(dialog).findByText("冷却中")).toBeInTheDocument();
    expect(within(dialog).getByText(/45 秒/)).toBeInTheDocument();
    expect(within(dialog).getByRole("alert")).toHaveTextContent("冷却");
    expect(performMock).toHaveBeenCalledTimes(1);

    // Manual refresh transitions back when cooldown finishes
    current = makeStatus({
      native: "unavailable",
      vault: {
        state: "locked",
        revision: 2,
        epoch: 1,
        entries: 3,
        retryAfterSeconds: 0,
        idleSeconds: 900,
      },
    });
    const refreshCallsBefore = statusMock.mock.calls.length;
    await user.click(within(dialog).getByRole("button", { name: "刷新状态" }));
    await waitFor(() => {
      expect(statusMock.mock.calls.length).toBeGreaterThan(refreshCallsBefore);
    });
    expect(within(dialog).getByText("已锁定")).toBeInTheDocument();
    expect(within(dialog).getByLabelText("主口令")).toHaveValue("");
  });

  it("supports unlocked controls: lock, clearSession, setIdle (1-60 min), changePassphrase, and wrapping key hint only when supported", async () => {
    const user = userEvent.setup();
    let current = makeStatus({
      native: "ready",
      vault: {
        state: "unlocked",
        revision: 5,
        epoch: 1,
        entries: 2,
        retryAfterSeconds: 0,
        idleSeconds: 900,
      },
      wrappingRevision: 3,
      hasSession: true,
    });

    const { ports, performMock } = makePorts(
      async () => current,
      async (action) => {
        if (action.kind === "clearSession") {
          current = { ...current, hasSession: false };
        } else if (action.kind === "setIdle") {
          current = {
            ...current,
            vault: { ...current.vault, idleSeconds: action.seconds },
          };
        } else if (action.kind === "changePassphrase") {
          current = {
            ...current,
            vault: { ...current.vault, revision: current.vault.revision + 1 },
          };
        } else if (action.kind === "lock") {
          current = {
            ...current,
            vault: { ...current.vault, state: "locked" },
          };
        }
        return current;
      },
    );

    renderModelsPage(ports);
    await user.click(screen.getByRole("button", { name: "加密凭据仓" }));
    const dialog = await screen.findByRole("dialog", {
      name: "本地加密凭据仓",
    });

    // Wrapping key hint visible when wrappingRevision !== null
    expect(
      await within(dialog).findByText(/后续新建受管连接时可按需选用/),
    ).toBeInTheDocument();

    // Clear session
    await user.click(
      within(dialog).getByRole("button", { name: "清除本次临时密钥" }),
    );
    await waitFor(() => {
      expect(performMock).toHaveBeenCalledWith({ kind: "clearSession" });
    });

    // Invalid idle minutes rejected locally
    const idleInput = within(dialog).getByLabelText("空闲自动锁定时长（分钟）");
    await user.clear(idleInput);
    await user.type(idleInput, "65");
    await user.click(
      within(dialog).getByRole("button", { name: "应用空闲时长" }),
    );
    expect(within(dialog).getByRole("alert")).toHaveTextContent("1 至 60");

    // Valid idle minutes -> setIdle seconds
    await user.clear(idleInput);
    await user.type(idleInput, "20");
    await user.click(
      within(dialog).getByRole("button", { name: "应用空闲时长" }),
    );
    await waitFor(() => {
      expect(performMock).toHaveBeenCalledWith({
        kind: "setIdle",
        seconds: 1200,
      });
    });

    // Change passphrase requires confirm + risk acknowledgement
    await user.click(
      within(dialog).getByRole("button", { name: "修改主口令" }),
    );
    const newPassInput =
      within(dialog).getByLabelText("新主口令（至少 12 个字符）");
    const confirmNewPassInput = within(dialog).getByLabelText("确认新主口令");
    const changeRiskBox = within(dialog).getByRole("checkbox", {
      name: /新主口令仅用于本机解密/,
    });
    await user.type(newPassInput, "updated-strong-passphrase-123");
    await user.type(confirmNewPassInput, "updated-strong-passphrase-123");
    await user.click(changeRiskBox);
    await user.click(
      within(dialog).getByRole("button", { name: "更新主口令" }),
    );

    await waitFor(() => {
      expect(
        performMock.mock.calls.some(
          ([action]) =>
            (action as CredentialVaultAction).kind === "changePassphrase",
        ),
      ).toBe(true);
    });
    const changeCall = performMock.mock.calls.find(
      ([action]) =>
        (action as CredentialVaultAction).kind === "changePassphrase",
    )?.[0] as CredentialVaultAction | undefined;
    expect(changeCall?.kind).toBe("changePassphrase");
    if (changeCall?.kind === "changePassphrase") {
      expect(isLowercaseUuidV4(changeCall.operationId)).toBe(true);
      expect(changeCall.revision).toBe(5);
      expect(changeCall.riskAcknowledged).toBe(true);
    }

    // Lock vault
    await user.click(within(dialog).getByRole("button", { name: "立即锁仓" }));
    await waitFor(() => {
      expect(performMock).toHaveBeenCalledWith({ kind: "lock" });
    });
    expect(await within(dialog).findByText("已锁定")).toBeInTheDocument();
  });

  it("hides wrapping key hint when wrappingRevision is null and restricts migration to Ready with explicit per-provider confirmation and pendingMigration exact resume", async () => {
    const user = userEvent.setup();

    // Case 1: native !== ready -> no migrate button
    const unavailablePorts = makePorts(async () =>
      makeStatus({
        native: "unavailable",
        vault: {
          state: "unlocked",
          revision: 3,
          epoch: 1,
          entries: 1,
          retryAfterSeconds: 0,
          idleSeconds: 900,
        },
        wrappingRevision: null,
        connections: [
          {
            providerId: "p1",
            name: "Claude Main",
            storage: "localVault",
            canMigrate: true,
          },
        ],
      }),
    );
    const firstRender = renderModelsPage(unavailablePorts.ports);
    await user.click(screen.getByRole("button", { name: "加密凭据仓" }));
    const dialog1 = await screen.findByRole("dialog", {
      name: "本地加密凭据仓",
    });
    await waitFor(() => {
      expect(within(dialog1).getByText("Claude Main")).toBeInTheDocument();
    });
    expect(within(dialog1).queryByText(/包装密钥/)).not.toBeInTheDocument();
    expect(
      within(dialog1).queryByRole("button", { name: "迁回系统钥匙串" }),
    ).not.toBeInTheDocument();
    firstRender.unmount();

    // Case 2: native === ready + pendingMigration -> only resume pending with original operationId & revision, then allow migrating second provider via explicit confirmation
    let current = makeStatus({
      native: "ready",
      vault: {
        state: "unlocked",
        revision: 9,
        epoch: 1,
        entries: 2,
        retryAfterSeconds: 0,
        idleSeconds: 900,
      },
      wrappingRevision: null,
      connections: [
        {
          providerId: "p1",
          name: "Claude Main",
          storage: "localVault",
          canMigrate: true,
        },
        {
          providerId: "p2",
          name: "Codex Backup",
          storage: "localVault",
          canMigrate: true,
        },
      ],
      pendingMigration: {
        providerId: "p1",
        revision: 8,
        operationId: PENDING_MIGRATION_UUID,
      },
    });

    const { ports, performMock } = makePorts(
      async () => current,
      async (action) => {
        if (action.kind === "migrate" && action.providerId === "p1") {
          current = {
            ...current,
            vault: { ...current.vault, revision: 10 },
            pendingMigration: null,
            connections: [
              {
                providerId: "p1",
                name: "Claude Main",
                storage: "native",
                canMigrate: false,
              },
              {
                providerId: "p2",
                name: "Codex Backup",
                storage: "localVault",
                canMigrate: true,
              },
            ],
          };
        } else if (action.kind === "migrate" && action.providerId === "p2") {
          current = {
            ...current,
            vault: { ...current.vault, revision: 11 },
            connections: current.connections.map((item) =>
              item.providerId === "p2"
                ? { ...item, storage: "native", canMigrate: false }
                : item,
            ),
          };
        }
        return current;
      },
    );

    renderModelsPage(ports);
    await user.click(screen.getByRole("button", { name: "加密凭据仓" }));
    const dialog2 = await screen.findByRole("dialog", {
      name: "本地加密凭据仓",
    });

    expect(
      await within(dialog2).findByText("有未完成的凭据迁移"),
    ).toBeInTheDocument();

    // Starting migration for p2 must be disabled while pendingMigration exists
    const p2Row = within(dialog2).getByText("Codex Backup").closest("li")!;
    expect(
      within(p2Row).getByRole("button", { name: "迁回系统钥匙串" }),
    ).toBeDisabled();

    // Resume p1 requires explicit confirmation and reuses original operationId & revision
    await user.click(
      within(dialog2).getByRole("button", { name: "继续迁回系统钥匙串" }),
    );
    expect(performMock).not.toHaveBeenCalled();
    await user.click(within(dialog2).getByRole("button", { name: "确认迁回" }));

    await waitFor(() => {
      expect(performMock).toHaveBeenCalledWith({
        kind: "migrate",
        operationId: PENDING_MIGRATION_UUID,
        revision: 8,
        providerId: "p1",
      });
    });

    // Now migrate p2 with explicit per-provider confirmation and a new UUID v4 + revision 10
    const p2RowAfter = (
      await within(dialog2).findByText("Codex Backup")
    ).closest("li")!;
    await user.click(
      within(p2RowAfter).getByRole("button", { name: "迁回系统钥匙串" }),
    );
    expect(performMock).toHaveBeenCalledTimes(1); // Not yet confirmed
    await user.click(within(dialog2).getByRole("button", { name: "确认迁回" }));

    await waitFor(() => {
      expect(performMock).toHaveBeenCalledTimes(2);
    });
    const secondMigrate = performMock.mock.calls[1][0] as Extract<
      CredentialVaultAction,
      { kind: "migrate" }
    >;
    expect(secondMigrate.kind).toBe("migrate");
    expect(secondMigrate.providerId).toBe("p2");
    expect(secondMigrate.revision).toBe(10);
    expect(isLowercaseUuidV4(secondMigrate.operationId)).toBe(true);
    expect(secondMigrate.operationId).not.toBe(PENDING_MIGRATION_UUID);
  });

  it("lists full reset impact (connections, custom headers, unmatched records) and requires explicit acknowledgement stating provider keys are not revoked", async () => {
    const user = userEvent.setup();
    let current = makeStatus({
      native: "unavailable",
      vault: {
        state: "locked",
        revision: 6,
        epoch: 1,
        entries: 5,
        retryAfterSeconds: 0,
        idleSeconds: 900,
      },
      connections: [
        {
          providerId: "prov-a",
          name: "生产网关 A",
          storage: "localVault",
          canMigrate: false,
        },
      ],
    });

    const { ports, performMock } = makePorts(
      async () => current,
      async (action) => {
        if (action.kind === "prepareReset") {
          current = {
            ...current,
            reset: {
              confirmationId: "reset-confirm-abc",
              expectedRevision: 6,
              providerIds: ["prov-a", "prov-orphan"],
              headers: 4,
              unmatched: 2,
            },
          };
        } else if (action.kind === "reset") {
          current = makeStatus({
            native: "unavailable",
            vault: {
              state: "absent",
              revision: 7,
              epoch: 2,
              entries: 0,
              retryAfterSeconds: 0,
              idleSeconds: 900,
            },
          });
        }
        return current;
      },
    );

    renderModelsPage(ports);
    await user.click(screen.getByRole("button", { name: "加密凭据仓" }));
    const dialog = await screen.findByRole("dialog", {
      name: "本地加密凭据仓",
    });

    await user.click(
      await within(dialog).findByRole("button", { name: "忘记口令并准备重置" }),
    );
    await waitFor(() => {
      expect(performMock).toHaveBeenCalledWith({ kind: "prepareReset" });
    });

    // Full impact review rendered
    const resetReview = await within(dialog).findByTestId(
      "credential-vault-reset-review",
    );
    expect(
      within(resetReview).getByText("确认重置本地加密仓"),
    ).toBeInTheDocument();
    expect(within(resetReview).getByText(/生产网关 A/)).toBeInTheDocument();
    expect(within(resetReview).getByText(/prov-orphan/)).toBeInTheDocument();
    expect(
      within(resetReview).getByText(/自定义敏感请求头：4 项/),
    ).toBeInTheDocument();
    expect(
      within(resetReview).getByText(/未匹配记录：2 条/),
    ).toBeInTheDocument();
    expect(
      within(resetReview).getByText(/不会在模型服务商处撤销你的 API Key/),
    ).toBeInTheDocument();

    const confirmResetBtn = within(resetReview).getByRole("button", {
      name: "确认永久重置",
    });
    expect(confirmResetBtn).toBeDisabled();

    await user.click(
      within(resetReview).getByRole("checkbox", {
        name: /本地重置不会在服务商处撤销 API Key/,
      }),
    );
    expect(confirmResetBtn).toBeEnabled();
    await user.click(confirmResetBtn);

    await waitFor(() => {
      expect(performMock).toHaveBeenCalledTimes(2);
    });
    const resetCall = performMock.mock.calls[1][0] as Extract<
      CredentialVaultAction,
      { kind: "reset" }
    >;
    expect(resetCall.kind).toBe("reset");
    expect(isLowercaseUuidV4(resetCall.operationId)).toBe(true);
    expect(resetCall.revision).toBe(6);
    expect(resetCall.confirmationId).toBe("reset-confirm-abc");
    expect(resetCall.acknowledged).toBe(true);

    expect(await within(dialog).findByText("未创建")).toBeInTheDocument();
  });

  it("shows browser-disabled message cleanly and never displays raw backend error text", async () => {
    const user = userEvent.setup();
    const { ports } = makePorts(async () => {
      throw new Error(NATIVE_ONLY_ERROR);
    });
    renderModelsPage(ports);

    await user.click(screen.getByRole("button", { name: "加密凭据仓" }));
    const dialog = await screen.findByRole("dialog", {
      name: "本地加密凭据仓",
    });

    expect(await within(dialog).findByRole("alert")).toHaveTextContent(
      "仅支持在桌面应用中使用",
    );
  });

  it("prevents double submit, clears passphrase on dialog close, and handles post-action readback failure without replaying", async () => {
    const user = userEvent.setup();
    let resolveUnlock!: (value: CredentialVaultStatus) => void;
    const unlockedStatus = makeStatus({
      native: "unavailable",
      vault: {
        state: "unlocked",
        revision: 3,
        epoch: 1,
        entries: 1,
        retryAfterSeconds: 0,
        idleSeconds: 900,
      },
    });
    const lockedStatus = makeStatus({
      native: "unavailable",
      vault: {
        state: "locked",
        revision: 3,
        epoch: 1,
        entries: 1,
        retryAfterSeconds: 0,
        idleSeconds: 900,
      },
    });

    let statusCalls = 0;
    const { ports, performMock } = makePorts(
      async () => {
        statusCalls += 1;
        if (statusCalls === 1) return lockedStatus;
        if (statusCalls === 2) {
          throw new Error("raw-db-socket-error-must-not-leak");
        }
        return lockedStatus;
      },
      async () =>
        new Promise<CredentialVaultStatus>((resolve) => {
          resolveUnlock = resolve;
        }),
    );

    renderModelsPage(ports);
    await user.click(screen.getByRole("button", { name: "加密凭据仓" }));
    const dialog = await screen.findByRole("dialog", {
      name: "本地加密凭据仓",
    });

    const passInput = await within(dialog).findByLabelText("主口令");
    await user.type(passInput, "secret-in-memory-1234");
    const unlockBtn = within(dialog).getByRole("button", {
      name: "解锁加密仓",
    });

    // Submit once -> button disables while in flight, preventing double submit
    await user.click(unlockBtn);
    expect(performMock).toHaveBeenCalledTimes(1);
    expect(unlockBtn).toBeDisabled();

    // Resolve perform -> follow-up status() fails -> shows warning without leaking raw error or replaying perform
    resolveUnlock(unlockedStatus);
    expect(
      await within(dialog).findByText("操作已提交，但刷新最新状态失败"),
    ).toBeInTheDocument();
    expect(dialog).not.toHaveTextContent("raw-db-socket-error");
    expect(performMock).toHaveBeenCalledTimes(1);

    // Close and reopen -> fresh session with empty passphrase
    await user.click(within(dialog).getByRole("button", { name: "关闭" }));
    await waitFor(() => {
      expect(
        screen.queryByRole("dialog", { name: "本地加密凭据仓" }),
      ).not.toBeInTheDocument();
    });
    await user.click(screen.getByRole("button", { name: "加密凭据仓" }));
    const reopened = await screen.findByRole("dialog", {
      name: "本地加密凭据仓",
    });
    expect(await within(reopened).findByLabelText("主口令")).toHaveValue("");
  });

  it("blocks stale reset confirmation when vault revision diverged from expectedRevision", async () => {
    const user = userEvent.setup();
    const { ports, performMock } = makePorts(async () =>
      makeStatus({
        native: "unavailable",
        vault: {
          state: "locked",
          revision: 9,
          epoch: 1,
          entries: 2,
          retryAfterSeconds: 0,
          idleSeconds: 900,
        },
        reset: {
          confirmationId: "stale-reset-1",
          expectedRevision: 8,
          providerIds: ["p1"],
          headers: 1,
          unmatched: 0,
        },
      }),
    );

    renderModelsPage(ports);
    await user.click(screen.getByRole("button", { name: "加密凭据仓" }));
    const dialog = await screen.findByRole("dialog", {
      name: "本地加密凭据仓",
    });

    const resetReview = await within(dialog).findByTestId(
      "credential-vault-reset-review",
    );
    expect(
      within(resetReview).queryByRole("button", { name: "确认永久重置" }),
    ).not.toBeInTheDocument();
    expect(
      within(resetReview).getByRole("button", { name: "重新准备重置" }),
    ).toBeEnabled();
    expect(performMock).not.toHaveBeenCalled();
  });
});
