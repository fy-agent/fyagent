import { fireEvent, render, screen } from "@testing-library/react";
import { describe, expect, it, vi } from "vitest";

import { AgentInstallConfirmation } from "@/pages/agents/AgentInstallConfirmation";
import type { AgentLifecycleActionView } from "@/pages/agents/useAgentLifecycleAction";
import type { AgentInstallPreflight } from "@/shared/features/agent-install-readiness";
import { installPreflightFixture } from "../../../fixtures/agentInstallPreflight";

function show(preflight: AgentInstallPreflight) {
  const confirm = vi.fn();
  const dismissPreflight = vi.fn();
  render(
    <AgentInstallConfirmation
      name="QoderWork"
      lifecycle={
        {
          preflight,
          confirm,
          dismissPreflight,
        } as unknown as AgentLifecycleActionView
      }
    />,
  );
  return { confirm, dismissPreflight };
}

describe("Agent install space confirmation", () => {
  it("discloses the estimated volume and requires explicit confirmation without 3x algorithm copy", () => {
    const actions = show(
      installPreflightFixture({ agentId: "qoderwork", action: "install" }),
    );
    expect(screen.getByText(/预计需预留 6.0 GiB/)).toHaveTextContent(
      "当前可用 10.0 GiB",
    );
    expect(screen.queryByText(/3 倍/)).not.toBeInTheDocument();
    expect(actions.confirm).not.toHaveBeenCalled();
    fireEvent.click(screen.getByRole("button", { name: "开始安装" }));
    expect(actions.confirm).toHaveBeenCalledOnce();
  });

  it("shows exact-source estimated budget separately from available space", () => {
    show({
      ...installPreflightFixture({ agentId: "qoderwork", action: "install" }),
      artifactSizeBytes: 1024 ** 3,
      requiredBytes: 3 * 1024 ** 3,
      spaceBudgetBasis: "source_size",
    });
    expect(screen.getByText(/预计需预留 3.0 GiB/)).toBeVisible();
    expect(screen.queryByText(/3 倍/)).not.toBeInTheDocument();
  });

  it("discloses the selected update and authorization while cancellation starts no action", () => {
    const actions = show({
      ...installPreflightFixture({ agentId: "qoderwork", action: "update" }),
      versionOrChannel: "1.2.4",
      targetLabel: "系统应用程序文件夹",
      execution: "system_authorization",
    });
    expect(
      screen.getByRole("dialog", { name: "更新 QoderWork" }),
    ).toBeVisible();
    expect(screen.getByText(/QoderWork · 1.2.4/)).toBeVisible();
    expect(screen.getByText(/拒绝授权将取消安装/)).toBeVisible();
    fireEvent.click(screen.getByText("安装位置与来源"));
    expect(screen.getByText("系统应用程序文件夹")).toBeVisible();
    expect(screen.getByText(/更新所选位置，保留现有配置/)).toBeVisible();
    fireEvent.click(screen.getByRole("button", { name: "暂不开始" }));
    expect(actions.dismissPreflight).toHaveBeenCalledOnce();
    expect(actions.confirm).not.toHaveBeenCalled();
  });

  it("does not claim an unknown CLI budget is sufficient", () => {
    show({
      ...installPreflightFixture({
        agentId: "claude-code",
        surface: "cli",
        action: "install",
      }),
      downloadUrl: null,
      requiredBytes: null,
      runtime: "node_npm",
      spaceBudgetBasis: "cli_unknown",
    });
    expect(screen.getByText(/安装体积未知/)).toBeVisible();
    expect(screen.getByText(/磁盘剩余空间仅供参考/)).toBeVisible();
    expect(screen.queryByText(/预计需预留 6.0/)).not.toBeInTheDocument();
  });

  it("shows package reserve budget for npm CLI installation without 3x algorithm copy", () => {
    show({
      ...installPreflightFixture({
        agentId: "claude-code",
        surface: "cli",
        action: "install",
      }),
      downloadUrl: null,
      artifactSizeBytes: 217880104,
      requiredBytes: 217880104 * 3,
      runtime: "node_npm",
      spaceBudgetBasis: "package_reserve",
    });
    expect(screen.getByText(/预计需预留 0.6 GiB/)).toBeVisible();
    expect(screen.queryByText(/3 倍/)).not.toBeInTheDocument();
  });

  it("keeps a prerelease out of the recommended install label and collapses Windows troubleshooting by default", () => {
    show({
      ...installPreflightFixture({ agentId: "opencode", action: "install" }),
      versionOrChannel: "2.0.20-nightly.1",
      platform: "windows",
    });
    expect(
      screen.getByText(
        /QoderWork · 2\.0\.20-nightly\.1（预发版，不在推荐安装名单）/,
      ),
    ).toBeVisible();
    const summary = screen.getByText("登录卡住或终端找不到命令？");
    const details = summary.closest("details");
    expect(details).not.toBeNull();
    expect(details).not.toHaveAttribute("open");
    fireEvent.click(summary);
    expect(screen.getByText(/环境变量/)).toBeVisible();
  });

  it("keeps a stable version on the recommended install label", () => {
    show({
      ...installPreflightFixture({ agentId: "opencode", action: "install" }),
      versionOrChannel: "2.0.20",
    });
    expect(screen.getByText(/· 2\.0\.20/)).toBeVisible();
    expect(screen.queryByText(/不在推荐安装名单/)).not.toBeInTheDocument();
  });
});
