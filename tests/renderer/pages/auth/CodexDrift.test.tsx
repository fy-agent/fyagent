import { act, render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { MemoryRouter } from "react-router-dom";
import { describe, expect, it, vi } from "vitest";

import { AuthPage } from "@/pages/auth/Page";
import type {
  ManagedAuthConnectionAction,
  ManagedAuthPort,
} from "@/shared/features/managed-auth";
import { FeatureProvider } from "@/shared/features/provider";
import { createBrowserFeaturePorts } from "@/shared/platform/browser/features";
import { TooltipProvider } from "@/shared/ui/primitives";
import {
  CODEX_CONNECTION_ID,
  CONNECTION_REVISION,
  connectionPreviewFixture,
  managedAuthOverviewFixture,
  mutationResultFixture,
} from "../../fixtures/managedAuth";

const chosen = `ma1:${"9".repeat(32)}`;
const driftError = {
  contractVersion: 1,
  reasonCode: "external_change_detected",
};
const exitError = { contractVersion: 1, reasonCode: "codex_exit_required" };
const exitCopy = "请先完全退出 Codex，账号尚未切换。退出后重新预览。";
const button = (name: string) => screen.getByRole("button", { name });
const findButton = (name: string) => screen.findByRole("button", { name });

function original() {
  const overview = managedAuthOverviewFixture();
  for (const [id, login] of [
    [`ma1:${"a".repeat(32)}`, "other@example.org"],
    [chosen, "chosen@example.org"],
  ]) {
    overview.accounts.push({
      ...overview.accounts[0],
      accountId: id,
      isDefault: false,
      login,
      connectedConsumerCount: 0,
    });
  }
  return overview;
}

function changed(
  actions: ManagedAuthConnectionAction[] = [
    "adopt_external",
    "reapply_account",
  ],
) {
  const overview = original();
  overview.accounts[0].connectedConsumerCount--;
  overview.connections[0] = {
    ...overview.connections[0],
    revision: `mr1:${"c".repeat(64)}`,
    accountId: null,
    authStatus: "disconnected",
    allowedActions: [...actions, "refresh"],
    reasonCodes: ["external_change_detected"],
  };
  return overview;
}

function setup(first = original(), next = changed()) {
  const user = userEvent.setup();
  const ports = createBrowserFeaturePorts();
  const getOverview = vi
    .fn<ManagedAuthPort["getOverview"]>(async () => next)
    .mockResolvedValueOnce(first);
  let sequence = 0;
  const preview = vi.fn<ManagedAuthPort["previewConnectionAction"]>(
    async (request) => ({
      ...connectionPreviewFixture(request),
      previewId: `123e4567-e89b-42d3-a456-${String(++sequence).padStart(12, "0")}`,
      ...(request.action === "adopt_external" ? { writeTargets: [] } : {}),
    }),
  );
  const apply = vi.fn<ManagedAuthPort["applyConnectionAction"]>();
  Object.assign(ports.managedAuth, {
    getOverview,
    previewConnectionAction: preview,
    applyConnectionAction: apply,
  });
  render(
    <MemoryRouter initialEntries={["/auth?consumer=codex&view=connections"]}>
      <TooltipProvider>
        <FeatureProvider ports={ports}>
          <AuthPage />
        </FeatureProvider>
      </TooltipProvider>
    </MemoryRouter>,
  );

  async function choose() {
    await user.click(await findButton("切换账号"));
    await user.click(screen.getByRole("radio", { name: /chosen@example.org/ }));
  }
  async function confirm() {
    const confirm = await findButton("确认");
    await waitFor(() => expect(confirm).toBeEnabled());
    await user.click(confirm);
  }
  return { user, choose, confirm, preview, apply, getOverview };
}

describe("Codex external login changes", () => {
  it("discards a failed preview and cancels the choice without writing", async () => {
    const { user, choose, getOverview, preview, apply } = setup();
    preview.mockImplementation(async (request) => {
      if (request.accountId === chosen) throw driftError;
      return connectionPreviewFixture(request);
    });
    await choose();
    const cancel = await findButton("取消并保持现状");
    expect(getOverview).toHaveBeenCalledTimes(2);
    expect(button("采用外部登录")).toBeEnabled();
    expect(button("重新应用所选账号")).toBeEnabled();
    expect(screen.queryByRole("button", { name: "确认" })).toBeNull();
    expect(cancel).toHaveFocus();
    await user.click(cancel);
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
    await waitFor(() =>
      expect(screen.getByRole("tab", { name: /软件连接/ })).toHaveFocus(),
    );
    expect(preview).toHaveBeenCalledTimes(2);
    expect(apply).not.toHaveBeenCalled();
  });

  it("keeps the actual selected account across revision changes and stops again on a second conflict", async () => {
    const next = changed();
    const { user, choose, confirm, getOverview, preview, apply } = setup(
      original(),
      next,
    );
    apply.mockRejectedValue(driftError);
    await choose();
    await confirm();
    await user.click(await findButton("重新应用所选账号"));
    const request = {
      connectionId: CODEX_CONNECTION_ID,
      expectedRevision: next.connections[0].revision,
      action: "reapply_account",
      accountId: chosen,
    };
    await waitFor(() => expect(preview).toHaveBeenLastCalledWith(request));
    const dialog = screen.getByRole("dialog");
    expect(dialog).toHaveTextContent("chosen@example.org");
    expect(dialog).toHaveTextContent("替换 Codex 当前的外部登录");
    expect(dialog).toHaveTextContent("不会导入外部账号");
    expect(dialog).toHaveTextContent(/原.*账号.*重新登录/);
    expect(within(dialog).queryByText("other@example.org")).toBeNull();
    expect(apply).toHaveBeenCalledTimes(1);
    const third = changed(["adopt_external"]);
    third.connections[0].revision = `mr1:${"e".repeat(64)}`;
    getOverview.mockResolvedValueOnce(third);
    await confirm();
    await findButton("取消并保持现状");
    expect(getOverview).toHaveBeenCalledTimes(3);
    expect(
      screen.queryByRole("button", { name: "重新应用所选账号" }),
    ).toBeNull();
    expect(preview).toHaveBeenCalledTimes(3);
    expect(apply).toHaveBeenCalledTimes(2);
    expect(apply.mock.calls[0][0]).toMatchObject({
      accountId: chosen,
      action: "switch_account",
      expectedRevision: CONNECTION_REVISION,
    });
    expect(apply.mock.calls[1][0]).toEqual(request);
    expect(apply.mock.calls[1][1]).not.toEqual(apply.mock.calls[0][1]);
  });

  it("previews adoption without an account, explains its scope, and trusts only the returned overview", async () => {
    const { user, choose, confirm, preview, apply } = setup();
    const adopted = changed(["reapply_account"]);
    adopted.accounts[0].health = "requires_reauth";
    adopted.connections[0].reasonCodes = ["native_only"];
    apply
      .mockRejectedValueOnce(driftError)
      .mockResolvedValueOnce(mutationResultFixture(adopted));
    await choose();
    await confirm();
    await user.click(await findButton("采用外部登录"));
    const dialog = screen.getByRole("dialog");
    expect(dialog).toHaveTextContent(/不会导入/);
    expect(dialog).toHaveTextContent(/原.*账号.*重新登录/);
    expect(
      await within(dialog).findByText(/本次不修改软件的认证或配置文件/),
    ).toBeVisible();
    expect(apply).toHaveBeenCalledTimes(1);
    expect(preview.mock.calls.at(-1)?.[0]).toMatchObject({
      action: "adopt_external",
      accountId: null,
    });
    await confirm();
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
    expect(apply).toHaveBeenCalledTimes(2);
    expect(apply.mock.calls[1][0]).toEqual(preview.mock.calls.at(-1)?.[0]);
    const result = screen.getByRole("article", {
      name: "Codex · OpenAI 操作结果",
    });
    expect(result).toHaveTextContent(
      "已保留 Codex 当前登录状态，未导入外部账号。原关联账号需要重新登录。",
    );
    expect(result).not.toHaveTextContent(/计费|账单|已导入|已连接/);
    expect(screen.queryByRole("button", { name: "采用外部登录" })).toBeNull();
    await waitFor(() =>
      expect(screen.getByRole("tab", { name: /软件连接/ })).toHaveFocus(),
    );
    const detail = screen.getByRole("region", { name: "Codex 连接详情" });
    expect(detail).toHaveTextContent("当前登录仅保留在 Codex 中");
    expect(detail).not.toHaveTextContent(
      /在外部变更|登录 OpenAI 账号|只能在 FyAgent 桌面应用/,
    );
    await user.click(button("重新应用所选账号"));
    expect(preview).toHaveBeenCalledTimes(3);
    expect(button("确认")).toBeDisabled();
  });

  it("shows a retained Codex login with just refresh when no other account is available", async () => {
    const retained = changed([]);
    retained.accounts = retained.accounts.filter(
      (account) => account.provider !== "openai" || account.isDefault,
    );
    retained.accounts[0].health = "requires_reauth";
    retained.connections[0].reasonCodes = ["native_only"];
    const { preview, apply } = setup(retained, retained);
    const detail = await screen.findByRole("region", {
      name: "Codex 连接详情",
    });
    expect(detail).toHaveTextContent("当前登录仅保留在 Codex 中");
    expect(detail).not.toHaveTextContent(
      /请先登录|登录 OpenAI 账号|在外部变更|只能在 FyAgent 桌面|采用外部登录|改用已保存的账号|重新应用所选账号/,
    );
    const card = within(detail).getByRole("article");
    expect(within(card).getAllByRole("button")).toEqual([
      within(card).getByRole("button", { name: "刷新状态" }),
    ]);
    expect(preview).not.toHaveBeenCalled();
    expect(apply).not.toHaveBeenCalled();
  });

  it("retains an external logout without suggesting an account was imported or a conflict is pending", async () => {
    const { user, choose, confirm, apply } = setup();
    const loggedOut = changed(["connect_account"]);
    loggedOut.connections[0].reasonCodes = [];
    loggedOut.connections[0].officialSessionPreserved = false;
    apply
      .mockRejectedValueOnce(driftError)
      .mockResolvedValueOnce(mutationResultFixture(loggedOut));
    await choose();
    await confirm();
    await user.click(await findButton("采用外部登录"));
    await confirm();
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
    expect(
      screen.getByRole("region", { name: "Codex 连接详情" }),
    ).not.toHaveTextContent(
      /在外部变更|重新应用所选账号|当前登录仅保留|采用外部登录/,
    );
    expect(apply).toHaveBeenCalledTimes(2);
  });

  it("never substitutes the first account when the selected one disappeared", async () => {
    const next = changed();
    next.accounts = next.accounts.filter(
      (account) => account.accountId !== chosen,
    );
    const { choose, confirm, preview, apply } = setup(original(), next);
    apply.mockRejectedValueOnce(driftError);
    await choose();
    await confirm();
    await findButton("取消并保持现状");
    expect(screen.getByRole("dialog")).toHaveTextContent(/所选账号.*不可用/);
    expect(
      screen.queryByRole("button", { name: "重新应用所选账号" }),
    ).toBeNull();
    expect(apply).toHaveBeenCalledTimes(1);
    expect(preview).toHaveBeenCalledTimes(2);
  });

  it("offers sign-out guidance instead of reopening a blocked adoption", async () => {
    const next = changed();
    const { user, getOverview, preview, apply } = setup(next, next);
    preview.mockImplementationOnce(async (request) => ({
      ...connectionPreviewFixture(request),
      canApply: false,
      writeTargets: [],
      reasonCodes: ["external_change_detected", "identity_mismatch"],
    }));
    await user.click(await findButton("采用外部登录"));
    expect(await screen.findByText(/在 Codex .*退出.*外部登录/)).toBeVisible();
    expect(button("确认")).toBeDisabled();
    expect(getOverview).toHaveBeenCalledTimes(1);
    await user.click(button("重新读取连接"));
    await findButton("取消并保持现状");
    expect(getOverview).toHaveBeenCalledTimes(2);
    expect(preview).toHaveBeenCalledTimes(1);
    expect(apply).not.toHaveBeenCalled();
  });

  it("keeps the native login when the selected account itself needs fresh authorization", async () => {
    const next = changed(["reapply_account"]);
    const { user, getOverview, preview, apply } = setup(next, next);
    preview.mockRejectedValueOnce({
      contractVersion: 1,
      reasonCode: "requires_reauth",
    });
    await user.click(await findButton("重新应用所选账号"));
    await user.click(screen.getByRole("radio", { name: /chosen@example.org/ }));
    expect(await screen.findByText(/请重新登录所选账号/)).toBeVisible();
    expect(button("确认")).toBeDisabled();
    expect(screen.queryByText(/退出当前外部登录/)).toBeNull();
    expect(screen.queryByRole("button", { name: "重新读取连接" })).toBeNull();
    await user.click(screen.getByRole("radio", { name: /other@example.org/ }));
    await waitFor(() => expect(button("确认")).toBeEnabled());
    expect(preview).toHaveBeenCalledTimes(2);
    expect(getOverview).toHaveBeenCalledTimes(1);
    expect(apply).not.toHaveBeenCalled();
  });

  it("requires a direct choice when opened without a remembered account and waits for a manual reread after logout", async () => {
    const next = changed(["reapply_account"]);
    const { user, getOverview, preview, apply } = setup(next, next);
    preview.mockImplementationOnce(async (request) => ({
      ...connectionPreviewFixture(request),
      canApply: false,
      writeTargets: [],
      reasonCodes: ["external_change_detected"],
    }));
    expect(await findButton("重新应用所选账号")).toBeEnabled();
    expect(screen.queryByRole("button", { name: "采用外部登录" })).toBeNull();
    await user.click(button("重新应用所选账号"));
    expect(screen.getByRole("button", { name: "确认" })).toBeDisabled();
    for (const radio of screen.getAllByRole("radio"))
      expect(radio).not.toBeChecked();
    expect(preview).not.toHaveBeenCalled();
    await user.click(screen.getByRole("radio", { name: /chosen@example.org/ }));
    expect(await screen.findByText(/在 Codex .*退出.*外部登录/)).toBeVisible();
    expect(button("确认")).toBeDisabled();
    expect(getOverview).toHaveBeenCalledTimes(1);
    await user.click(button("重新读取连接"));
    await findButton("取消并保持现状");
    expect(getOverview).toHaveBeenCalledTimes(2);
    expect(preview).toHaveBeenCalledTimes(1);
    expect(apply).not.toHaveBeenCalled();
  });

  it("does not offer drift mutations while reading, after a failed read or in non-file mode", async () => {
    const next = changed([]);
    next.connections[0].credentialManager = "unavailable";
    next.connections[0].reasonCodes = ["native_projection_unavailable"];
    const { user, choose, confirm, getOverview, preview, apply } = setup(
      original(),
      next,
    );
    let fail!: (error: Error) => void;
    // Overview reads retry once. Neither attempt can authorize an old preview.
    getOverview
      .mockImplementationOnce(
        () =>
          new Promise((_, reject) => {
            fail = reject;
          }),
      )
      .mockRejectedValueOnce(new Error("synthetic"));
    apply.mockRejectedValueOnce(driftError);
    await choose();
    await confirm();
    await findButton("取消并保持现状");
    expect(screen.queryByRole("button", { name: "采用外部登录" })).toBeNull();
    await act(async () => fail(new Error("synthetic")));
    await screen.findByText(
      "无法读取最新登录，请重新读取。",
      {},
      { timeout: 2000 },
    );
    expect(getOverview).toHaveBeenCalledTimes(3);
    expect(
      screen.queryByRole("button", { name: "重新应用所选账号" }),
    ).toBeNull();
    await user.click(button("重新读取连接"));
    await screen.findByText(/请在 Codex 中核对后重新读取/);
    expect(getOverview).toHaveBeenCalledTimes(4);
    expect(screen.queryByRole("button", { name: "采用外部登录" })).toBeNull();
    expect(
      screen.queryByRole("button", { name: "重新应用所选账号" }),
    ).toBeNull();
    expect(preview).toHaveBeenCalledTimes(2);
    expect(apply).toHaveBeenCalledTimes(1);
  });

  it("drops a late overview after cancelling the drift dialog", async () => {
    const { user, choose, preview, apply, getOverview } = setup();
    let release!: (overview: ReturnType<typeof original>) => void;
    getOverview.mockImplementationOnce(
      () =>
        new Promise((resolve) => {
          release = resolve;
        }),
    );
    preview.mockImplementation(async (request) => ({
      ...connectionPreviewFixture(request),
      canApply: request.accountId !== chosen,
      reasonCodes:
        request.accountId === chosen ? ["external_change_detected"] : [],
    }));
    await choose();
    await user.click(await findButton("取消并保持现状"));
    await act(async () => release(changed()));
    await findButton("采用外部登录");
    expect(screen.queryByRole("dialog")).toBeNull();
    expect(preview).toHaveBeenCalledTimes(2);
    expect(apply).not.toHaveBeenCalled();
  });

  it("invalidates a declined adoption preview and rechecks the remaining choice with the same account", async () => {
    const { user, choose, confirm, preview, apply, getOverview } = setup();
    apply.mockRejectedValueOnce(driftError);
    await choose();
    await confirm();
    await findButton("采用外部登录");
    getOverview.mockResolvedValueOnce(changed(["reapply_account"]));
    preview.mockImplementationOnce(async (request) => ({
      ...connectionPreviewFixture(request),
      writeTargets: [],
      canApply: false,
      reasonCodes: ["external_change_detected"],
    }));
    await user.click(button("采用外部登录"));
    expect(await findButton("取消并保持现状")).toBeVisible();
    await waitFor(() => expect(getOverview).toHaveBeenCalledTimes(3));
    expect(screen.queryByRole("button", { name: "采用外部登录" })).toBeNull();
    expect(preview).toHaveBeenCalledTimes(3);
    expect(apply).toHaveBeenCalledTimes(1);
    await user.click(await findButton("重新应用所选账号"));
    await waitFor(() =>
      expect(preview.mock.calls.at(-1)?.[0]).toMatchObject({
        accountId: chosen,
        action: "reapply_account",
      }),
    );
    expect(apply).toHaveBeenCalledTimes(1);
  });

  it.each([true, false])(
    "requires explicit consent again after external logout with prior binding %s",
    async (binding) => {
      const readback = changed(
        binding ? ["reapply_account"] : ["connect_account"],
      );
      readback.connections[0].revision = `mr1:${"e".repeat(64)}`;
      if (!binding) readback.connections[0].reasonCodes = [];
      const { user, choose, confirm, getOverview, preview, apply } = setup();
      apply.mockRejectedValueOnce(driftError);
      await choose();
      await confirm();
      await findButton("重新应用所选账号");
      preview.mockImplementationOnce(async (request) => ({
        ...connectionPreviewFixture(request),
        writeTargets: [],
        canApply: false,
        reasonCodes: ["external_change_detected"],
      }));
      getOverview.mockResolvedValueOnce(readback);
      await user.click(button("重新应用所选账号"));
      await user.click(await findButton("重新读取连接"));
      await findButton("取消并保持现状");
      expect(preview).toHaveBeenCalledTimes(3);
      expect(apply).toHaveBeenCalledTimes(1);
      if (!binding) {
        expect(await screen.findByText(/请取消后重新连接账号/)).toBeVisible();
        expect(
          screen.queryByRole("button", { name: "重新应用所选账号" }),
        ).toBeNull();
        return;
      }
      await user.click(await findButton("重新应用所选账号"));
      await waitFor(() =>
        expect(preview.mock.calls.at(-1)?.[0]).toMatchObject({
          action: "reapply_account",
          accountId: chosen,
          expectedRevision: readback.connections[0].revision,
        }),
      );
      expect(apply).toHaveBeenCalledTimes(1);
      const saved = original();
      saved.connections[0].accountId = chosen;
      saved.connections[0].authStatus = "pending_restart";
      saved.connections[0].pendingRestart = true;
      saved.connections[0].reasonCodes = ["pending_restart"];
      saved.accounts[0].connectedConsumerCount--;
      saved.accounts[saved.accounts.length - 1].connectedConsumerCount++;
      apply.mockResolvedValueOnce({
        ...mutationResultFixture(saved),
        reasonCode: "pending_restart",
        pendingRestartConsumers: ["codex"],
      });
      await confirm();
      await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
      expect(apply).toHaveBeenCalledTimes(2);
      expect(apply.mock.calls[1][0]).toEqual(preview.mock.calls.at(-1)?.[0]);
      expect(
        screen.getByRole("article", { name: "Codex · OpenAI 操作结果" }),
      ).toHaveTextContent("配置已写入，等待重启");
      expect(document.body).not.toHaveTextContent(exitCopy);
    },
  );

  it.each(["preview", "apply"] as const)(
    "distinguishes exit-before-write during %s from an already written pending restart",
    async (stage) => {
      const { choose, confirm, preview, apply } = setup(original(), original());
      if (stage === "preview") {
        preview.mockImplementation(async (request) => ({
          ...connectionPreviewFixture(request),
          canApply: false,
          reasonCodes: ["codex_exit_required"],
        }));
      } else apply.mockRejectedValueOnce(exitError);
      await choose();
      if (stage === "apply") await confirm();
      await waitFor(() =>
        expect(screen.getAllByText(exitCopy).length).toBeGreaterThan(0),
      );
      expect(document.body).not.toHaveTextContent("配置已写入");
      if (stage === "preview") expect(button("确认")).toBeDisabled();
      expect(apply).toHaveBeenCalledTimes(stage === "apply" ? 1 : 0);
    },
  );
});
