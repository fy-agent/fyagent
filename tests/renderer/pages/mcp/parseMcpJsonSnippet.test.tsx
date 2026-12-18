import { render, screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { describe, expect, it, vi } from "vitest";

import type { McpServer } from "@/shared/features/types";
import { McpEditor } from "@/pages/mcp/McpEditor";
import {
  parseMcpJsonSnippet,
  parseMcpJsonSnippets,
} from "@/pages/mcp/parseMcpJsonSnippet";

describe("parseMcpJsonSnippet", () => {
  it("parses standard mcpServers stdio configuration", () => {
    const result = parseMcpJsonSnippet(
      JSON.stringify({
        mcpServers: {
          "GitHub Tools": {
            command: "npx",
            args: ["-y", "@modelcontextprotocol/server-github"],
            env: { GITHUB_TOKEN: "ghp_demo" },
          },
        },
      }),
    );

    expect(result).toEqual({
      id: "github-tools",
      name: "GitHub Tools",
      totalServers: 1,
      extraKeys: [],
      spec: {
        type: "stdio",
        command: "npx",
        args: ["-y", "@modelcontextprotocol/server-github"],
        env: { GITHUB_TOKEN: "ghp_demo" },
      },
    });
  });

  it("parses streamable-http snippet with headers and missing outer braces", () => {
    const result = parseMcpJsonSnippet(`
      "docs-mcp": {
        "type": "streamable-http",
        "url": "https://mcp.example.com/v1",
        "headers": {
          "Authorization": "Bearer secret-token",
          "X-Workspace": "demo"
        }
      },
    `);

    expect(result).toEqual({
      id: "docs-mcp",
      name: "docs-mcp",
      totalServers: 1,
      extraKeys: [],
      spec: {
        type: "http",
        url: "https://mcp.example.com/v1",
        headers: {
          Authorization: "Bearer secret-token",
          "X-Workspace": "demo",
        },
      },
    });
  });

  it("parses bare HTTP serverUrl configuration and reports multi-server count", () => {
    const bare = parseMcpJsonSnippet(
      JSON.stringify({
        serverUrl: "https://api.example.com/mcp",
        http_headers: { "X-Api-Key": "k-123" },
      }),
    );
    expect(bare.spec).toEqual({
      type: "http",
      url: "https://api.example.com/mcp",
      headers: { "X-Api-Key": "k-123" },
    });

    const multi = parseMcpJsonSnippets(
      JSON.stringify({
        mcpServers: {
          first: { command: "uvx", args: ["mcp-server-time"] },
          second: { url: "https://second.example.com/mcp" },
        },
      }),
    );
    expect(multi.map((entry) => entry.id)).toEqual(["first", "second"]);
    expect(multi.every((entry) => entry.totalServers === 2)).toBe(true);
  });

  it("keeps secrets out of the preview and submits the exact HTTP headers", async () => {
    const user = userEvent.setup();
    const onSaveMany = vi.fn(async (servers: readonly McpServer[]) => ({
      confirmedIds: servers.map((server) => server.id),
      failed: false,
    }));
    render(
      <McpEditor
        originRef={{ current: null }}
        initial={null}
        existingIds={new Set()}
        busy={false}
        onClose={vi.fn()}
        onSave={vi.fn()}
        onSaveMany={onSaveMany}
      />,
    );

    const dialog = await screen.findByRole("dialog", { name: "添加 MCP" });
    const pasteBox = within(dialog).getByRole("textbox", {
      name: "粘贴 MCP JSON 配置",
    });
    await user.click(pasteBox);
    await user.paste(
      JSON.stringify({
        mcpServers: {
          context7: {
            type: "streamable-http",
            url: "https://mcp.context7.com/mcp",
            headers: { "X-API-Key": "ctx-key" },
          },
        },
      }),
    );
    await user.click(
      within(dialog).getByRole("button", { name: "解析并预览" }),
    );

    expect(
      within(dialog).getByText(/mcp.context7.com · 敏感字段 1 项/),
    ).toBeVisible();
    expect(dialog.innerHTML).not.toContain("ctx-key");
    expect(within(dialog).queryByLabelText("URL")).not.toBeInTheDocument();
    expect(within(dialog).queryByLabelText(/请求头/)).not.toBeInTheDocument();

    await user.click(within(dialog).getByRole("button", { name: "保存" }));
    expect(onSaveMany).toHaveBeenCalledWith([
      expect.objectContaining({
        id: "context7",
        name: "context7",
        server: {
          type: "http",
          url: "https://mcp.context7.com/mcp",
          headers: { "X-API-Key": "ctx-key" },
        },
      }),
    ]);
  });

  it("rejects malformed args, env, and headers values instead of silently filtering them (P2-7)", () => {
    expect(() =>
      parseMcpJsonSnippet(
        JSON.stringify({
          command: "npx",
          args: ["-y", { bad: true }],
        }),
      ),
    ).toThrow(/args 第 2 项格式无效/);

    expect(() =>
      parseMcpJsonSnippet(
        JSON.stringify({
          command: "npx",
          env: { OK: "1", BAD: { nested: "nope" } },
        }),
      ),
    ).toThrow(/env 中第 2 项的值格式无效/);

    expect(() =>
      parseMcpJsonSnippet(
        JSON.stringify({
          url: "https://mcp.example.com/v1",
          headers: { Authorization: ["bad"] },
        }),
      ),
    ).toThrow(/headers 中第 1 项的值格式无效/);
  });

  it("preserves explicit transport='sse' alongside type='remote' (P2-8)", () => {
    const parsed = parseMcpJsonSnippet(
      JSON.stringify({
        type: "remote",
        transport: "sse",
        url: "https://mcp.example.com/sse",
      }),
    );
    expect(parsed.spec).toEqual({
      type: "sse",
      url: "https://mcp.example.com/sse",
    });
  });

  it("prioritizes http_headers over empty or legacy headers to match Codex (P2-9)", () => {
    const parsedEmptyLegacy = parseMcpJsonSnippet(
      JSON.stringify({
        url: "https://mcp.example.com/v1",
        headers: {},
        http_headers: { Authorization: "Bearer codex-token" },
      }),
    );
    expect(parsedEmptyLegacy.spec.headers).toEqual({
      Authorization: "Bearer codex-token",
    });

    const parsedConflict = parseMcpJsonSnippet(
      JSON.stringify({
        url: "https://mcp.example.com/v1",
        headers: { Authorization: "Bearer old", "X-Legacy": "1" },
        http_headers: { Authorization: "Bearer fresh" },
      }),
    );
    expect(parsedConflict.spec.headers).toEqual({
      Authorization: "Bearer fresh",
      "X-Legacy": "1",
    });
  });

  it("rejects non-HTTP(S) URLs in both JSON paste and McpEditor quick form (P2-10)", async () => {
    expect(() =>
      parseMcpJsonSnippet(
        JSON.stringify({
          type: "http",
          url: "ftp://files.example.com/mcp",
        }),
      ),
    ).toThrow(/仅支持 http:\/\/ 或 https:\/\/ 协议/);

    const user = userEvent.setup();
    const onSaveMany = vi.fn(async (servers: readonly McpServer[]) => ({
      confirmedIds: servers.map((server) => server.id),
      failed: false,
    }));
    render(
      <McpEditor
        originRef={{ current: null }}
        initial={null}
        existingIds={new Set()}
        busy={false}
        onClose={vi.fn()}
        onSave={vi.fn()}
        onSaveMany={onSaveMany}
      />,
    );
    const dialog = await screen.findByRole("dialog", { name: "添加 MCP" });
    await user.type(within(dialog).getByLabelText("ID"), "ftp-test");
    await user.type(within(dialog).getByLabelText("名称"), "FTP Test");
    await user.selectOptions(within(dialog).getByLabelText("传输类型"), "http");
    await user.type(
      within(dialog).getByLabelText("URL"),
      "ftp://files.example.com/mcp",
    );
    await user.click(within(dialog).getByRole("button", { name: "保存" }));
    expect(
      within(dialog).getByText(/连接地址仅支持 http:\/\/ 或 https:\/\/ 协议/),
    ).toBeVisible();
    expect(onSaveMany).not.toHaveBeenCalled();
  });

  it("keeps pasted empty and multiline arguments intact without rendering them (P2-11)", async () => {
    const user = userEvent.setup();
    const onSaveMany = vi.fn(async (servers: readonly McpServer[]) => ({
      confirmedIds: servers.map((server) => server.id),
      failed: false,
    }));
    render(
      <McpEditor
        originRef={{ current: null }}
        initial={null}
        existingIds={new Set()}
        busy={false}
        onClose={vi.fn()}
        onSave={vi.fn()}
        onSaveMany={onSaveMany}
      />,
    );

    const dialog = await screen.findByRole("dialog", { name: "添加 MCP" });
    const pasteBox = within(dialog).getByRole("textbox", {
      name: "粘贴 MCP JSON 配置",
    });
    await user.click(pasteBox);
    await user.paste(
      JSON.stringify({
        mcpServers: {
          "special-args": {
            command: "python",
            args: ["-c", "", "line1\nline2"],
          },
        },
      }),
    );
    await user.click(
      within(dialog).getByRole("button", { name: "解析并预览" }),
    );

    expect(dialog.innerHTML).not.toContain("line1");
    expect(within(dialog).getByText(/python · 敏感字段 3 项/)).toBeVisible();
    await user.click(within(dialog).getByRole("button", { name: "保存" }));
    expect(onSaveMany).toHaveBeenCalledWith([
      expect.objectContaining({
        id: "special-args",
        server: {
          type: "stdio",
          command: "python",
          args: ["-c", "", "line1\nline2"],
        },
      }),
    ]);
  });

  it("strips Markdown code fences and trailing commas in objects and arrays without touching string literals", () => {
    const fenced = parseMcpJsonSnippet(`
\`\`\`json
{
  "command": "npx",
  "args": ["-y", "keep, }", "keep, ]",],
  "env": {
    "NOTE": "hello, }",
  },
},
\`\`\`
    `);
    expect(fenced).toEqual({
      totalServers: 1,
      extraKeys: [],
      spec: {
        type: "stdio",
        command: "npx",
        args: ["-y", "keep, }", "keep, ]"],
        env: { NOTE: "hello, }" },
      },
    });

    const trailingWrapped = parseMcpJsonSnippet(`
      {
        "mcpServers": {
          "demo": {
            "command": "uvx",
            "args": ["mcp-demo",],
          },
        },
      },
    `);
    expect(trailingWrapped.id).toBe("demo");
    expect(trailingWrapped.spec).toEqual({
      type: "stdio",
      command: "uvx",
      args: ["mcp-demo"],
    });
  });

  it("supports VS Code servers and OpenCode mcp wrappers while filtering out non-server metadata objects", () => {
    const vscode = parseMcpJsonSnippet(
      JSON.stringify({
        inputs: [{ type: "promptString", id: "token" }],
        servers: {
          _meta: { version: 1, note: "ignore me" },
          github: {
            command: "npx",
            args: ["-y", "@modelcontextprotocol/server-github"],
          },
        },
      }),
    );
    expect(vscode).toEqual({
      id: "github",
      name: "github",
      totalServers: 1,
      extraKeys: [],
      spec: {
        type: "stdio",
        command: "npx",
        args: ["-y", "@modelcontextprotocol/server-github"],
      },
    });

    const opencode = parseMcpJsonSnippet(
      JSON.stringify({
        mcp: {
          meta: { schema: "v1" },
          context7: {
            type: "remote",
            url: "https://mcp.context7.com/mcp",
          },
        },
      }),
    );
    expect(opencode).toEqual({
      id: "context7",
      name: "context7",
      totalServers: 1,
      extraKeys: [],
      spec: {
        type: "http",
        url: "https://mcp.context7.com/mcp",
      },
    });

    // A single named entry literally named "mcp" still parses as a named server.
    const namedMcp = parseMcpJsonSnippet(
      JSON.stringify({
        mcp: {
          command: "npx",
          args: ["-y", "my-mcp"],
        },
      }),
    );
    expect(namedMcp.id).toBe("mcp");
    expect(namedMcp.totalServers).toBe(1);
  });

  it("strips env from HTTP/SSE specs and falls back when url is an empty string", () => {
    const parsed = parseMcpJsonSnippet(
      JSON.stringify({
        type: "http",
        url: "   ",
        serverUrl: "https://mcp.example.com/fallback",
        env: { BAD_LEAK: "line1\nline2" },
        headers: { Authorization: "Bearer tok" },
      }),
    );
    expect(parsed.spec).toEqual({
      type: "http",
      url: "https://mcp.example.com/fallback",
      headers: { Authorization: "Bearer tok" },
    });
    expect("env" in parsed.spec).toBe(false);
  });

  it("resets stale preset metadata on paste and preserves whitespace or empty args, env and headers", async () => {
    const user = userEvent.setup();
    const onSaveMany = vi.fn(async (servers: readonly McpServer[]) => ({
      confirmedIds: servers.map((server) => server.id),
      failed: false,
    }));
    render(
      <McpEditor
        originRef={{ current: null }}
        initial={null}
        existingIds={new Set()}
        busy={false}
        onClose={vi.fn()}
        onSave={vi.fn()}
        onSaveMany={onSaveMany}
      />,
    );

    const dialog = await screen.findByRole("dialog", { name: "添加 MCP" });
    const details = within(dialog).getByText("更多信息").closest("details")!;
    expect(details.open).toBe(false);
    await user.click(within(dialog).getByText("更多信息"));
    // First select a preset that fills id, name, tags, homepage, docs.
    const presetSelect = within(dialog).getByLabelText("模板");
    const nonCustomOption = Array.from(
      presetSelect.querySelectorAll("option"),
    ).find((option) => option.value !== "custom");
    expect(nonCustomOption).toBeTruthy();
    await user.selectOptions(presetSelect, nonCustomOption!.value);
    expect(within(dialog).getByLabelText("ID")).toHaveValue(
      nonCustomOption!.value,
    );

    // Paste a bare snippet with whitespace-only arg & padded env value.
    const pasteBox = within(dialog).getByRole("textbox", {
      name: "粘贴 MCP JSON 配置",
    });
    await user.click(pasteBox);
    await user.paste(
      JSON.stringify({
        command: "node",
        args: ["   "],
        env: { " PADDED ": " value ", EMPTY_VAL: "" },
      }),
    );
    await user.click(
      within(dialog).getByRole("button", { name: "解析并预览" }),
    );

    expect(within(dialog).getByLabelText("ID")).toHaveValue("");
    expect(within(dialog).getByLabelText("名称")).toHaveValue("");
    expect(dialog.innerHTML).not.toContain("PADDED");
    expect(within(dialog).getByText(/node · 敏感字段 3 项/)).toBeVisible();
    await user.click(within(dialog).getByRole("button", { name: "重新粘贴" }));
    expect(within(dialog).getByLabelText("模板")).toHaveValue("custom");
    for (const label of ["描述", "标签（逗号分隔）", "主页", "文档"]) {
      expect(within(dialog).getByLabelText(label)).toHaveValue("");
    }

    // Manually typed ID/name are preserved across a subsequent bare paste.
    await user.type(within(dialog).getByLabelText("ID"), "manual-id");
    await user.type(within(dialog).getByLabelText("名称"), "Manual Name");
    await user.click(within(dialog).getByLabelText("粘贴 MCP JSON 配置"));
    await user.paste(
      JSON.stringify({
        command: "node",
        args: ["   "],
        env: { " PADDED ": " value ", EMPTY_VAL: "" },
      }),
    );
    await user.click(
      within(dialog).getByRole("button", { name: "解析并预览" }),
    );
    expect(within(dialog).getByLabelText("ID")).toHaveValue("manual-id");
    expect(within(dialog).getByLabelText("名称")).toHaveValue("Manual Name");

    await user.click(within(dialog).getByRole("button", { name: "保存" }));
    expect(onSaveMany).toHaveBeenCalledWith([
      expect.objectContaining({
        id: "manual-id",
        name: "Manual Name",
        server: {
          type: "stdio",
          command: "node",
          args: ["   "],
          env: { " PADDED ": " value ", EMPTY_VAL: "" },
        },
      }),
    ]);
  });

  it("parses OpenCode native local mcp wrapper with command array and environment", () => {
    const parsed = parseMcpJsonSnippet(
      JSON.stringify({
        mcp: {
          "local-docs": {
            type: "local",
            command: [
              "npx",
              "-y",
              "@modelcontextprotocol/server-filesystem",
              "/tmp",
            ],
            environment: { MCP_TOKEN: "secret-1", DEBUG: true },
          },
        },
      }),
    );
    expect(parsed).toEqual({
      id: "local-docs",
      name: "local-docs",
      totalServers: 1,
      extraKeys: [],
      spec: {
        type: "stdio",
        command: "npx",
        args: ["-y", "@modelcontextprotocol/server-filesystem", "/tmp"],
        env: { MCP_TOKEN: "secret-1", DEBUG: "true" },
      },
    });
  });
});
