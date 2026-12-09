import { render, screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { describe, expect, it, vi } from "vitest";

import { McpEditor } from "@/pages/mcp/McpEditor";
import { parseMcpJsonSnippet } from "@/pages/mcp/parseMcpJsonSnippet";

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

    const multi = parseMcpJsonSnippet(
      JSON.stringify({
        mcpServers: {
          first: { command: "uvx", args: ["mcp-server-time"] },
          second: { url: "https://second.example.com/mcp" },
        },
      }),
    );
    expect(multi.id).toBe("first");
    expect(multi.totalServers).toBe(2);
  });

  it("auto-fills McpEditor quick form from pasted JSON snippet", async () => {
    const user = userEvent.setup();
    const onSave = vi.fn(async () => null);
    render(
      <McpEditor
        originRef={{ current: null }}
        initial={null}
        existingIds={new Set()}
        busy={false}
        onClose={vi.fn()}
        onSave={onSave}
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
      within(dialog).getByRole("button", { name: "解析并填入" }),
    );

    expect(
      within(dialog).getByText(/已解析 「context7」 并自动填入表单/),
    ).toBeVisible();
    expect(within(dialog).getByLabelText("ID")).toHaveValue("context7");
    expect(within(dialog).getByLabelText("名称")).toHaveValue("context7");
    expect(within(dialog).getByLabelText("传输类型")).toHaveValue("http");
    expect(within(dialog).getByLabelText("URL")).toHaveValue(
      "https://mcp.context7.com/mcp",
    );
    expect(
      within(dialog).getByLabelText("请求头（Name: Value 或 Name=Value）"),
    ).toHaveValue("X-API-Key: ctx-key");

    await user.click(within(dialog).getByRole("button", { name: "保存" }));
    expect(onSave).toHaveBeenCalledWith(
      expect.objectContaining({
        id: "context7",
        name: "context7",
        server: {
          type: "http",
          url: "https://mcp.context7.com/mcp",
          headers: { "X-API-Key": "ctx-key" },
        },
      }),
      expect.anything(),
    );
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
    ).toThrow(/env 中「BAD」的值格式无效/);

    expect(() =>
      parseMcpJsonSnippet(
        JSON.stringify({
          url: "https://mcp.example.com/v1",
          headers: { Authorization: ["bad"] },
        }),
      ),
    ).toThrow(/headers 中「Authorization」的值格式无效/);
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
    const onSave = vi.fn(async () => null);
    render(
      <McpEditor
        originRef={{ current: null }}
        initial={null}
        existingIds={new Set()}
        busy={false}
        onClose={vi.fn()}
        onSave={onSave}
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
    expect(onSave).not.toHaveBeenCalled();
  });

  it("keeps lossless JSON advanced mode when pasted args include empty string or newlines (P2-11)", async () => {
    const user = userEvent.setup();
    const onSave = vi.fn(async () => null);
    render(
      <McpEditor
        originRef={{ current: null }}
        initial={null}
        existingIds={new Set()}
        busy={false}
        onClose={vi.fn()}
        onSave={onSave}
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
      within(dialog).getByRole("button", { name: "解析并填入" }),
    );

    expect(within(dialog).getByText(/已保持在 JSON 编辑模式/)).toBeVisible();
    expect(
      within(dialog).getByRole("tab", { name: "JSON 编辑", selected: true }),
    ).toBeVisible();
    await user.click(within(dialog).getByRole("button", { name: "保存" }));
    expect(onSave).toHaveBeenCalledWith(
      expect.objectContaining({
        id: "special-args",
        server: {
          type: "stdio",
          command: "python",
          args: ["-c", "", "line1\nline2"],
        },
      }),
      expect.anything(),
    );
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
        env: { BAD_LEAK: "line1\nline2", NESTED: { nope: true } },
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

  it("resets stale preset metadata on paste and preserves advanced JSON mode for whitespace/empty args, env, and headers", async () => {
    const user = userEvent.setup();
    const onSave = vi.fn(async () => null);
    render(
      <McpEditor
        originRef={{ current: null }}
        initial={null}
        existingIds={new Set()}
        busy={false}
        onClose={vi.fn()}
        onSave={onSave}
      />,
    );

    const dialog = await screen.findByRole("dialog", { name: "添加 MCP" });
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
      within(dialog).getByRole("button", { name: "解析并填入" }),
    );

    // Preset resets to custom and stale preset metadata & auto-filled id/name are cleared.
    expect(presetSelect).toHaveValue("custom");
    expect(within(dialog).getByLabelText("ID")).toHaveValue("");
    expect(within(dialog).getByLabelText("名称")).toHaveValue("");
    expect(within(dialog).getByLabelText("描述")).toHaveValue("");
    expect(within(dialog).getByLabelText("标签（逗号分隔）")).toHaveValue("");
    expect(within(dialog).getByLabelText("主页")).toHaveValue("");
    expect(within(dialog).getByLabelText("文档")).toHaveValue("");
    // Lossless JSON advanced mode stays active for whitespace args / padded env.
    expect(within(dialog).getByText(/已保持在 JSON 编辑模式/)).toBeVisible();
    expect(
      within(dialog).getByRole("tab", { name: "JSON 编辑", selected: true }),
    ).toBeVisible();

    // Manually typed ID/name are preserved across a subsequent bare paste.
    await user.type(within(dialog).getByLabelText("ID"), "manual-id");
    await user.type(within(dialog).getByLabelText("名称"), "Manual Name");
    await user.click(
      within(dialog).getByRole("button", { name: "解析并填入" }),
    );
    expect(within(dialog).getByLabelText("ID")).toHaveValue("manual-id");
    expect(within(dialog).getByLabelText("名称")).toHaveValue("Manual Name");

    await user.click(within(dialog).getByRole("button", { name: "保存" }));
    expect(onSave).toHaveBeenCalledWith(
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
      expect.anything(),
    );
  });

  it("parses OpenCode native local mcp wrapper with command array and environment", () => {
    const parsed = parseMcpJsonSnippet(
      JSON.stringify({
        mcp: {
          "local-docs": {
            type: "local",
            command: ["npx", "-y", "@modelcontextprotocol/server-filesystem", "/tmp"],
            environment: { MCP_TOKEN: "secret-1", DEBUG: true },
          },
        },
      }),
    );
    expect(parsed).toEqual({
      id: "local-docs",
      name: "local-docs",
      totalServers: 1,
      spec: {
        type: "stdio",
        command: "npx",
        args: ["-y", "@modelcontextprotocol/server-filesystem", "/tmp"],
        env: { MCP_TOKEN: "secret-1", DEBUG: "true" },
      },
    });
  });
});
