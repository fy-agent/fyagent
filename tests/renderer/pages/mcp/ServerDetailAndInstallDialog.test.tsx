import { render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { describe, expect, it, vi } from "vitest";

import { InstallDialog } from "@/pages/mcp/InstallDialog";
import { ServerDetail } from "@/pages/mcp/ServerDetail";
import type { McpCatalogItem } from "@/pages/mcp/catalog";
import { FeatureProvider } from "@/shared/features/provider";
import {
  createMcpAssignments,
  type McpServer,
  type RemoteMcpProbeResult,
} from "@/shared/features/types";
import { createBrowserFeaturePorts } from "@/shared/platform/browser/features";

function sampleRemoteServer(overrides: Partial<McpServer> = {}): McpServer {
  return {
    id: "remote-mcp",
    name: "Remote Docs MCP",
    server: {
      type: "http",
      url: "https://mcp.example.com/v1?api_key=super-secret-value",
      headers: { Authorization: "Bearer secret-token" },
    },
    apps: createMcpAssignments(["claude"]),
    ...overrides,
  };
}

function sampleStdioServer(): McpServer {
  return {
    id: "local-mcp",
    name: "Local Stdio MCP",
    server: {
      type: "stdio",
      command: "npx",
      args: ["-y", "@example/mcp"],
    },
    apps: createMcpAssignments(["codex"]),
  };
}

describe("ServerDetail remote MCP handshake", () => {
  it("shows manual remote handshake button only for remote HTTP/SSE servers and displays verified handshake details", async () => {
    const user = userEvent.setup();
    const ports = createBrowserFeaturePorts();
    const probeResult: RemoteMcpProbeResult = {
      category: "handshake_ok",
      ok: true,
      latencyMs: 138,
      httpStatus: 200,
      message: "远程握手成功",
      serverName: "docs-server",
      serverVersion: "2.1.0",
      protocolVersion: "2025-03-26",
      verifiedAtMs: 1764000000000,
      plaintextHttp: false,
    };
    ports.mcp.probeRemote = vi.fn(async () => probeResult);

    const stdio = sampleStdioServer();
    // Imported stdio configurations can carry extra fields of arbitrary type.
    Object.assign(stdio.server, { url: false });
    const { rerender } = render(
      <FeatureProvider ports={ports}>
        <ServerDetail
          server={stdio}
          busy={false}
          onToggle={vi.fn()}
          onEdit={vi.fn()}
          onDelete={vi.fn()}
          onInspect={vi.fn()}
          showAssignment={false}
        />
      </FeatureProvider>,
    );

    expect(
      screen.queryByRole("button", { name: "测试远程连接" }),
    ).not.toBeInTheDocument();
    await user.click(screen.getByRole("button", { name: "安装信息" }));
    expect(screen.getByText("npx")).toBeVisible();
    expect(screen.queryByText("URL")).not.toBeInTheDocument();

    rerender(
      <FeatureProvider ports={ports}>
        <ServerDetail
          server={sampleRemoteServer()}
          busy={false}
          onToggle={vi.fn()}
          onEdit={vi.fn()}
          onDelete={vi.fn()}
          onInspect={vi.fn()}
          showAssignment={false}
        />
      </FeatureProvider>,
    );

    // Must never auto-probe on mount
    expect(ports.mcp.probeRemote).not.toHaveBeenCalled();

    await user.click(screen.getByRole("button", { name: "测试远程连接" }));

    expect(ports.mcp.probeRemote).toHaveBeenCalledWith("remote-mcp");
    const status = await screen.findByTestId("mcp-remote-probe-result");
    expect(status).toHaveTextContent("远程握手通过 · 138 ms");
    expect(status).toHaveTextContent("docs-server 2.1.0");
    expect(status).toHaveTextContent("协议 2025-03-26");
    expect(status).toHaveTextContent("上次核验");
  });

  it("displays the native validation reason when the probe rejects with a string", async () => {
    const user = userEvent.setup();
    const ports = createBrowserFeaturePorts();
    const reason = "远程 MCP URL 不能包含用户名或密码。";
    ports.mcp.probeRemote = vi.fn().mockRejectedValue(reason);
    render(
      <FeatureProvider ports={ports}>
        <ServerDetail
          server={sampleRemoteServer({
            server: { type: "sse", url: "https://user@mcp.example/sse" },
          })}
          busy={false}
          onToggle={vi.fn()}
          onEdit={vi.fn()}
          onDelete={vi.fn()}
          onInspect={vi.fn()}
          showAssignment={false}
        />
      </FeatureProvider>,
    );
    await user.click(screen.getByRole("button", { name: "测试远程连接" }));
    expect(await screen.findByText(reason)).toBeVisible();
  });

  it("warns on plaintext non-loopback http:// remote MCP and discards late responses after switching server", async () => {
    const user = userEvent.setup();
    const ports = createBrowserFeaturePorts();
    let resolveProbe!: (value: RemoteMcpProbeResult) => void;
    ports.mcp.probeRemote = vi.fn(
      () =>
        new Promise<RemoteMcpProbeResult>((resolve) => {
          resolveProbe = resolve;
        }),
    );

    const plaintextServer = sampleRemoteServer({
      id: "plain-http",
      server: {
        type: "http",
        url: "http://mcp.internal.example/mcp",
      },
    });

    const { rerender } = render(
      <FeatureProvider ports={ports}>
        <ServerDetail
          server={plaintextServer}
          busy={false}
          onToggle={vi.fn()}
          onEdit={vi.fn()}
          onDelete={vi.fn()}
          onInspect={vi.fn()}
          showAssignment={false}
        />
      </FeatureProvider>,
    );

    expect(screen.getByText(/明文 HTTP 地址/)).toBeVisible();

    await user.click(screen.getByRole("button", { name: "测试远程连接" }));
    expect(screen.getByRole("button", { name: "正在握手…" })).toBeDisabled();

    rerender(
      <FeatureProvider ports={ports}>
        <ServerDetail
          server={sampleRemoteServer({ id: "other-remote" })}
          busy={false}
          onToggle={vi.fn()}
          onEdit={vi.fn()}
          onDelete={vi.fn()}
          onInspect={vi.fn()}
          showAssignment={false}
        />
      </FeatureProvider>,
    );

    resolveProbe({
      category: "handshake_ok",
      ok: true,
      latencyMs: 88,
      httpStatus: 200,
      message: "远程握手成功",
      serverName: "stale-server",
      serverVersion: "1.0.0",
      protocolVersion: "2025-03-26",
      verifiedAtMs: 1764000001000,
      plaintextHttp: true,
    });

    await waitFor(() => {
      expect(
        screen.queryByTestId("mcp-remote-probe-result"),
      ).not.toBeInTheDocument();
    });
  });
});

describe("InstallDialog pre-install fact preview", () => {
  it("shows redacted command/URL, target tool, env/header key names without secret values, and plaintext HTTP warning", async () => {
    const user = userEvent.setup();
    const item: McpCatalogItem = {
      id: "remote-http-item",
      name: "Demo Remote MCP",
      description: "Demo item",
      categories: ["devtools"],
      tags: ["demo"],
      publisher: "Demo",
      providerGroup: "general",
      provenance: "official",
      requirements: ["none"],
      fields: [
        {
          key: "token",
          label: "API Token",
          type: "password",
          required: true,
        },
      ],
      authLabel: "API Token",
      maturity: "stable",
      installable: true,
      build: (values, apps) => ({
        id: "remote-http-item",
        name: "Demo Remote MCP",
        server: {
          type: "http",
          url: `http://remote.example.com/mcp?token=${String(values.token ?? "")}`,
          headers: {
            Authorization: `Bearer ${String(values.token ?? "")}`,
          },
          env: {
            DEMO_API_TOKEN: String(values.token ?? ""),
          },
        },
        apps: createMcpAssignments(apps),
      }),
    };

    render(
      <InstallDialog
        item={item}
        busy={false}
        overwrite={false}
        defaultTarget="claude"
        onClose={vi.fn()}
        onInstall={vi.fn()}
      />,
    );

    await user.type(screen.getByLabelText(/API Token/), "my-raw-secret-999");
    await user.click(screen.getByRole("button", { name: "下一步" }));

    const preview = await screen.findByTestId("mcp-install-facts-preview");
    expect(preview).toHaveTextContent("Claude Code");
    expect(preview).toHaveTextContent("remote.example.com · 敏感字段 3 项");
    expect(preview).not.toHaveTextContent("/mcp?");
    expect(preview).not.toHaveTextContent("DEMO_API_TOKEN");
    expect(preview).not.toHaveTextContent("Authorization");
    expect(preview).toHaveTextContent("明文 HTTP 远程 MCP 地址");
    // Secret value MUST NOT appear anywhere in pre-install preview!
    expect(preview).not.toHaveTextContent("my-raw-secret-999");
  });
});
