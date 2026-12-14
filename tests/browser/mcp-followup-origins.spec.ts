import { expect, test } from "@playwright/test";
import {
  installRichTauriFeatureFixture,
  featureFixtureCalls,
} from "./support/features";
import {
  expectHealthyPage,
  monitorPageHealth,
  openRendererPage,
} from "./support";

for (const flow of ["discovery", "editor"] as const) {
  test(`MCP ${flow} shows the non-blocking WorkBuddy trust notice after saving`, async ({
    page,
  }) => {
    await installRichTauriFeatureFixture(page);
    const health = monitorPageHealth(page);
    await openRendererPage(page, "/mcp");
    if (flow === "discovery") {
      await page.getByRole("tab", { name: "发现", exact: true }).click();
      const card = page.locator("article").filter({
        has: page.getByRole("heading", { name: "Time", exact: true }),
      });
      await card.getByRole("button", { name: "安装", exact: true }).click();
      const dialog = page.getByRole("dialog", { name: "安装 Time" });
      await expect(
        dialog.getByRole("button", { name: "下一步", exact: true }),
      ).toHaveCount(0);
      await expect(
        dialog.getByTestId("mcp-unmanaged-overwrite-warning"),
      ).toBeVisible();
      const workbuddy = dialog.getByRole("checkbox", {
        name: "WorkBuddy",
        exact: true,
      });
      if ((await workbuddy.getAttribute("aria-checked")) !== "true") {
        await workbuddy.click();
      }
      await dialog.getByRole("button", { name: "安装", exact: true }).click();
    } else {
      await page
        .getByRole("button", { name: "添加 MCP", exact: true })
        .first()
        .click();
      const editor = page.getByRole("dialog", {
        name: "添加 MCP",
        exact: true,
      });
      await editor
        .getByRole("textbox", { name: "ID", exact: true })
        .fill("fixture-origin-save");
      await editor
        .getByRole("textbox", { name: "名称", exact: true })
        .fill("Origin Save Fixture");
      await editor
        .getByRole("textbox", { name: "命令", exact: true })
        .fill("fixture-command");
      await editor
        .getByRole("switch", { name: "WorkBuddy MCP 分配", exact: true })
        .check();
      await editor.getByRole("button", { name: "保存", exact: true }).click();
    }
    await expect(page.getByRole("dialog")).toHaveCount(0);
    const notice = page.getByRole("status", {
      name: "WorkBuddy 信任提示",
      exact: true,
    });
    await expect(notice).toBeVisible();
    await expect(notice).toContainText("连接器 → 自定义连接器");
    const calls = await featureFixtureCalls(page);
    const writes = calls.filter(
      ({ command }) =>
        command === "preview_user_config_write" ||
        command === "upsert_mcp_server",
    );
    expect(writes.map((call) => call.command)).toEqual([
      "preview_user_config_write",
      "upsert_mcp_server",
    ]);
    const id = flow === "discovery" ? "time" : "fixture-origin-save";
    const [preview, save] = writes;
    expect(save.payload).toMatchObject({
      server: { id, apps: { workbuddy: true } },
      createOnly: true,
      write: { targetId: "mcp.upsert" },
    });
    expect(preview.payload.request).toEqual({
      targetId: "mcp.upsert",
      server: save.payload.server,
      createOnly: true,
    });
    expect(
      calls
        .slice(calls.indexOf(save) + 1)
        .some((call) => call.command === "get_mcp_servers"),
    ).toBe(true);
    await notice.getByRole("button", { name: "知道了", exact: true }).click();
    await expect(notice).toHaveCount(0);
    await expectHealthyPage(page, health);
  });
}
