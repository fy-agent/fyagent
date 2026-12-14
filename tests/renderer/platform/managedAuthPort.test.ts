import { beforeEach, describe, expect, it, vi } from "vitest";

import { createManagedAuthPort } from "@/shared/platform/tauri/feature-ports/managedAuth";
import {
  ACCOUNT_REVISION,
  CODEX_CONNECTION_ID,
  CONNECTION_REVISION,
  CONNECTION_PREVIEW_ID,
  connectionPreviewFixture,
  OPENAI_ACCOUNT_ID,
  PREVIEW_ID,
  SESSION_ID,
  accountQuotaFixture,
  deviceLoginSessionFixture,
  managedAuthOverviewFixture,
  mutationResultFixture,
  removalPreviewFixture,
} from "../fixtures/managedAuth";

const { invoke } = vi.hoisted(() => ({ invoke: vi.fn() }));
vi.mock("@tauri-apps/api/core", () => ({ invoke }));

describe("Tauri managed auth port", () => {
  beforeEach(() => invoke.mockReset());

  it("uses only closed commands and bounded payloads", async () => {
    const port = createManagedAuthPort();

    invoke.mockResolvedValueOnce(managedAuthOverviewFixture());
    await port.getOverview();
    expect(invoke).toHaveBeenLastCalledWith("managed_auth_get_overview");

    invoke.mockResolvedValueOnce(accountQuotaFixture(OPENAI_ACCOUNT_ID));
    await port.getAccountQuota(OPENAI_ACCOUNT_ID);
    expect(invoke).toHaveBeenLastCalledWith("managed_auth_get_account_quota", {
      accountId: OPENAI_ACCOUNT_ID,
    });

    invoke.mockResolvedValueOnce(deviceLoginSessionFixture());
    await port.startLogin({
      provider: "openai",
      purpose: "connect_consumer",
      consumer: "codex",
      method: "device_code",
      accountId: null,
    });
    expect(invoke).toHaveBeenLastCalledWith("managed_auth_start_login", {
      request: {
        provider: "openai",
        purpose: "connect_consumer",
        consumer: "codex",
        method: "device_code",
        accountId: null,
      },
    });

    invoke.mockResolvedValueOnce(deviceLoginSessionFixture());
    await port.getLoginSession(SESSION_ID);
    expect(invoke).toHaveBeenLastCalledWith("managed_auth_get_login_session", {
      sessionId: SESSION_ID,
    });

    const confirmationId = "12345678-1234-4abc-8def-123456789012";
    invoke.mockResolvedValueOnce(
      deviceLoginSessionFixture({
        stage: "saving_account",
        canCancel: false,
        userCode: null,
        verificationUri: null,
        expiresAt: null,
      }),
    );
    await port.confirmLogin(SESSION_ID, confirmationId);
    expect(invoke).toHaveBeenLastCalledWith("managed_auth_confirm_login", {
      sessionId: SESSION_ID,
      confirmationId,
    });
    await expect(port.confirmLogin(SESSION_ID, "bad")).rejects.toThrow();

    invoke.mockResolvedValueOnce(
      deviceLoginSessionFixture({
        stage: "cancelled",
        canCancel: false,
        reasonCode: "cancelled",
        terminal: true,
      }),
    );
    await port.cancelLogin(SESSION_ID);
    expect(invoke).toHaveBeenLastCalledWith("managed_auth_cancel_login", {
      sessionId: SESSION_ID,
    });

    invoke.mockResolvedValueOnce(mutationResultFixture());
    await port.setDefaultAccount(OPENAI_ACCOUNT_ID, ACCOUNT_REVISION);
    expect(invoke).toHaveBeenLastCalledWith(
      "managed_auth_set_default_account",
      {
        request: {
          accountId: OPENAI_ACCOUNT_ID,
          expectedRevision: ACCOUNT_REVISION,
        },
      },
    );

    invoke.mockResolvedValueOnce(removalPreviewFixture());
    await port.previewAccountRemoval(OPENAI_ACCOUNT_ID, ACCOUNT_REVISION);
    expect(invoke).toHaveBeenLastCalledWith(
      "managed_auth_preview_account_removal",
      {
        request: {
          accountId: OPENAI_ACCOUNT_ID,
          expectedRevision: ACCOUNT_REVISION,
        },
      },
    );

    invoke.mockResolvedValueOnce(mutationResultFixture());
    await port.removeAccount(PREVIEW_ID, OPENAI_ACCOUNT_ID, ACCOUNT_REVISION);
    expect(invoke).toHaveBeenLastCalledWith("managed_auth_remove_account", {
      request: {
        previewId: PREVIEW_ID,
        accountId: OPENAI_ACCOUNT_ID,
        expectedRevision: ACCOUNT_REVISION,
      },
    });

    invoke.mockResolvedValueOnce(mutationResultFixture());
    await port.applyConnectionAction(
      {
        connectionId: CODEX_CONNECTION_ID,
        expectedRevision: CONNECTION_REVISION,
        action: "disconnect",
        accountId: null,
      },
      "323e4567-e89b-42d3-a456-426614174000",
    );
    expect(invoke).toHaveBeenLastCalledWith(
      "managed_auth_apply_connection_action",
      {
        previewId: "323e4567-e89b-42d3-a456-426614174000",
        request: {
          connectionId: CODEX_CONNECTION_ID,
          expectedRevision: CONNECTION_REVISION,
          action: "disconnect",
          accountId: null,
        },
      },
    );
  });

  it.each([
    ["adopt_external", null],
    ["reapply_account", OPENAI_ACCOUNT_ID],
  ] as const)(
    "requires an account only for reapplication and binds %s to a preview",
    async (action, accountId) => {
      const port = createManagedAuthPort();
      const request = {
        connectionId: CODEX_CONNECTION_ID,
        expectedRevision: CONNECTION_REVISION,
        action,
        accountId,
      };
      const wrong = {
        ...request,
        accountId: accountId === null ? OPENAI_ACCOUNT_ID : null,
      };
      await expect(port.previewConnectionAction(wrong)).rejects.toThrow(
        "账号与认证请求无效",
      );
      await expect(
        port.applyConnectionAction(wrong, CONNECTION_PREVIEW_ID),
      ).rejects.toThrow();
      await expect(port.applyConnectionAction(request)).rejects.toThrow(
        "账号与认证请求无效",
      );
      expect(invoke).not.toHaveBeenCalled();

      const preview = connectionPreviewFixture(request);
      if (action === "adopt_external") {
        invoke.mockResolvedValueOnce({ ...preview });
        await expect(port.previewConnectionAction(request)).rejects.toThrow(
          "账号与认证数据不可用",
        );
        preview.writeTargets = [];
      }
      invoke.mockResolvedValueOnce(preview);
      const result = await port.previewConnectionAction(request);
      expect(invoke).toHaveBeenLastCalledWith(
        "managed_auth_preview_connection_action",
        { request },
      );
      invoke.mockResolvedValueOnce(mutationResultFixture());
      await port.applyConnectionAction(request, result.previewId);
      expect(invoke).toHaveBeenLastCalledWith(
        "managed_auth_apply_connection_action",
        { request, previewId: CONNECTION_PREVIEW_ID },
      );
    },
  );

  it("rejects malformed requests before IPC and excess response fields", async () => {
    const port = createManagedAuthPort();
    await expect(port.getLoginSession("not-a-session")).rejects.toThrow(
      "账号与认证请求无效",
    );
    await expect(port.getAccountQuota("not-an-account")).rejects.toThrow(
      "账号与认证请求无效",
    );
    expect(invoke).not.toHaveBeenCalled();

    invoke.mockResolvedValueOnce({
      ...managedAuthOverviewFixture(),
      token: "sentinel",
    });
    await expect(port.getOverview()).rejects.toThrow("账号与认证数据不可用");
  });
});
