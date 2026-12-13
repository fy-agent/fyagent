import { render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { MemoryRouter } from "react-router-dom";
import { expect, it, vi } from "vitest";
import { ModelsPage } from "@/pages/models/Page";

import { FeatureProvider } from "@/shared/features/provider";
import { WriteReceiptCommandError } from "@/shared/features/write-receipts";
import { createBrowserFeaturePorts } from "@/shared/platform/browser/features";
import { TooltipProvider } from "@/shared/ui/primitives";

it("500B Grok 单项恢复失败后，抽屉完成核对解锁时表单可以重新提交", async () => {
  const user = userEvent.setup();
  const ports = createBrowserFeaturePorts();
  const path = "~/.grok/config.toml";
  ports.providers.getSummary = vi.fn(async () => ({
    providers: {},
    currentId: "",
    writeTargets: [
      { path, backupPath: path + ".fyagent.backup", exists: true },
    ],
    recoveryRevision: "b".repeat(64),
    live: {
      target: "grokbuild" as const,
      state: "not_configured" as const,
      exists: true as const,
      connection: null,
    },
  }));

  const save = vi.fn().mockRejectedValue(
    new WriteReceiptCommandError({
      code: "ROLLBACK_PARTIAL_STATE_UNKNOWN",
      receipt: {
        targetId: "grokbuild",
        stage: "Rollback",
        reason: "rollback_failed",
        outcome: "rollback_failed",
        beforeRevision: "unversioned",
      },
    }),
  );
  ports.providers.applyQuickSetupWithResult = save;
  render(
    <MemoryRouter initialEntries={["/models?target=grokbuild"]}>
      <TooltipProvider delayDuration={0} skipDelayDuration={0}>
        <FeatureProvider ports={ports}>
          <ModelsPage />
        </FeatureProvider>
      </TooltipProvider>
    </MemoryRouter>,
  );
  await screen.findByTestId("provider-status");
  await user.type(
    screen.getByLabelText("服务地址"),
    "https://sample.invalid/v1",
  );
  await user.type(screen.getByLabelText("API Key"), "test-placeholder");
  await user.type(screen.getByLabelText("模型 ID"), "grok-4");
  const button = () =>
    screen.getByRole("button", { name: "保存并设为当前配置" });
  await user.click(button());
  await waitFor(() => expect(save).toHaveBeenCalledTimes(1));
  expect(
    await screen.findByRole("button", { name: "暂时无法确认当前设置" }),
  ).toBeDisabled();
  await user.click(screen.getByRole("button", { name: "一键配置主流大模型" }));
  const dialog = await screen.findByRole("dialog", {
    name: "一键配置主流大模型",
  });
  await user.click(
    await within(dialog).findByRole("button", { name: "重新检查" }),
  );
  await user.click(
    await within(dialog).findByRole("button", {
      name: /已核对 .*Grok.*，解除限制/,
    }),
  );
  await waitFor(() =>
    expect(within(dialog).queryByText("恢复失败，已暂停写入")).toBeNull(),
  );
  await user.click(within(dialog).getByRole("button", { name: "关闭" }));
  await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
  await user.type(screen.getByLabelText("模型 ID"), "-next");
  expect(button()).toBeEnabled();
  await user.click(button());
  expect(save).toHaveBeenCalledTimes(2);
});
