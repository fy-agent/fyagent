import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { describe, expect, it, vi } from "vitest";

import { McpEditor } from "@/pages/mcp/McpEditor";
import {
  findMcpExtraKeys,
  parseMcpJsonSnippet,
  pickMcpQuickFields,
} from "@/pages/mcp/parseMcpJsonSnippet";
import {
  createMcpAssignments,
  type McpServer,
  type McpServerSpec,
} from "@/shared/features/types";

// #488: Codex-only fields that the quick form cannot show or edit.
const codexExtras = {
  bearer_token_env_var: "DOCS_TOKEN",
  env_http_headers: { "X-Workspace": "DOCS_WORKSPACE" },
  http_headers_helper: "docs-helper",
  env_vars: ["DOCS_TOKEN"],
} as const;
const extraNames = Object.keys(codexExtras);

function renderEditor(initial: McpServer | null) {
  const onSave = vi.fn<(server: McpServer) => Promise<string | null>>(
    async () => null,
  );
  const onSaveMany = vi.fn(async (servers: readonly McpServer[]) => ({
    confirmedIds: servers.map((server) => server.id),
    failed: false,
  }));
  const onClose = vi.fn();
  const rendered = render(
    <McpEditor
      initial={initial}
      existingIds={new Set(initial ? [initial.id] : [])}
      busy={false}
      onClose={onClose}
      onSave={onSave}
      onSaveMany={onSaveMany}
    />,
  );
  return { ...rendered, onSave, onSaveMany, onClose, user: userEvent.setup() };
}

function existing(server: McpServerSpec): McpServer {
  return {
    id: "docs",
    name: "Docs",
    apps: createMcpAssignments([]),
    server,
  };
}

const tab = (name: "快速配置" | "JSON 编辑") =>
  screen.getByRole("tab", { name });
const jsonField = () =>
  screen.getByLabelText<HTMLTextAreaElement>("单个服务配置（JSON）");

function expectNames(text: string) {
  for (const key of extraNames) expect(text).toContain(key);
}

describe("parseMcpJsonSnippet 额外字段", () => {
  it("按传输类型列出快速配置不支持的字段", () => {
    expect(
      parseMcpJsonSnippet(
        JSON.stringify({ url: "https://docs.example.test", ...codexExtras }),
      ).extraKeys,
    ).toEqual(extraNames);
    expect(
      parseMcpJsonSnippet(
        JSON.stringify({
          command: "npx",
          args: ["-y", "docs"],
          cwd: "/srv",
          env: { A: "1" },
          default_tools_approval_mode: "prompt",
        }),
      ).extraKeys,
    ).toEqual(["default_tools_approval_mode"]);
    expect(
      parseMcpJsonSnippet(
        JSON.stringify({
          url: "https://docs.example.test",
          headers: { A: "1" },
        }),
      ).extraKeys,
    ).toEqual([]);
  });
});

describe("MCP 编辑器不隐藏额外字段 (#488)", () => {
  it("粘贴含额外字段的 JSON 时不进入快速配置，列出字段名并原样保存", async () => {
    const view = renderEditor(null);
    fireEvent.change(screen.getByLabelText("粘贴 MCP JSON 配置"), {
      target: {
        value: JSON.stringify({
          mcpServers: {
            docs: { url: "https://docs.example.test", ...codexExtras },
          },
        }),
      },
    });
    fireEvent.click(screen.getByRole("button", { name: /^解析并/ }));
    expect(screen.queryByRole("tab", { name: "快速配置" })).toBeNull();
    expectNames(
      screen.getByRole("region", { name: "粘贴 JSON 配置" }).textContent ?? "",
    );
    await view.user.click(screen.getByRole("button", { name: "保存" }));
    await waitFor(() => expect(view.onSaveMany).toHaveBeenCalledOnce());
    expect(view.onSaveMany.mock.calls[0][0][0].server).toEqual({
      type: "http",
      url: "https://docs.example.test",
      ...codexExtras,
    });
  });

  it("在 JSON 编辑中粘贴额外字段时停留在 JSON 编辑并列出字段名", async () => {
    const view = renderEditor(null);
    fireEvent.change(screen.getByLabelText("ID"), {
      target: { value: "docs" },
    });
    fireEvent.change(screen.getByLabelText("名称"), {
      target: { value: "Docs" },
    });
    fireEvent.change(screen.getByLabelText("命令"), {
      target: { value: "npx" },
    });
    await view.user.click(tab("JSON 编辑"));
    fireEvent.change(jsonField(), {
      target: {
        value: JSON.stringify({
          url: "https://docs.example.test",
          ...codexExtras,
        }),
      },
    });
    expect(tab("JSON 编辑")).toHaveAttribute("aria-selected", "true");
    expectNames(screen.getByRole("dialog").textContent ?? "");
    await view.user.click(screen.getByRole("button", { name: "保存" }));
    await waitFor(() => expect(view.onSaveMany).toHaveBeenCalledOnce());
    expect(view.onSaveMany.mock.calls[0][0][0].server).toEqual({
      type: "http",
      url: "https://docs.example.test",
      ...codexExtras,
    });
  });

  it("打开含额外字段的服务时直接进入 JSON 编辑并列出字段名", () => {
    renderEditor(
      existing({
        type: "http",
        url: "https://docs.example.test",
        ...codexExtras,
      }),
    );
    expect(tab("JSON 编辑")).toHaveAttribute("aria-selected", "true");
    expect(screen.queryByLabelText("URL")).toBeNull();
    expectNames(screen.getByRole("dialog").textContent ?? "");
  });

  it("参数含换行时阻止切到快速配置，且不拆分参数", async () => {
    const view = renderEditor(
      existing({ type: "stdio", command: "node", args: ["line1\nline2"] }),
    );
    expect(tab("JSON 编辑")).toHaveAttribute("aria-selected", "true");
    const before = jsonField().value;
    await view.user.click(tab("快速配置"));
    expect(tab("JSON 编辑")).toHaveAttribute("aria-selected", "true");
    expect(screen.queryByLabelText("命令")).toBeNull();
    expect(jsonField().value).toBe(before);
    expect(screen.getByRole("alert")).toHaveTextContent(/JSON 编辑/);
    expect(
      screen.queryByRole("button", { name: "移除额外字段并切到快速配置" }),
    ).toBeNull();
    await view.user.click(screen.getByRole("button", { name: "保存" }));
    await waitFor(() => expect(view.onSave).toHaveBeenCalledOnce());
    expect(view.onSave.mock.calls[0][0].server.args).toEqual(["line1\nline2"]);
  });

  it("从快速配置改出多行参数后也不能切回快速配置", async () => {
    const view = renderEditor(existing({ type: "stdio", command: "node" }));
    expect(tab("快速配置")).toHaveAttribute("aria-selected", "true");
    await view.user.click(tab("JSON 编辑"));
    fireEvent.change(jsonField(), {
      target: {
        value: JSON.stringify({ command: "node", args: ["line1\nline2"] }),
      },
    });
    await view.user.click(tab("快速配置"));
    expect(tab("JSON 编辑")).toHaveAttribute("aria-selected", "true");
    expect(JSON.parse(jsonField().value).args).toEqual(["line1\nline2"]);
  });

  it("仅有额外字段时先阻止切换，一键移除后切到快速配置且保存不含额外字段", async () => {
    const view = renderEditor(
      existing({
        type: "http",
        url: "https://docs.example.test",
        headers: { "X-Team": "docs" },
        ...codexExtras,
        default_tools_approval_mode: "approve",
      }),
    );
    await view.user.click(tab("快速配置"));
    expect(tab("JSON 编辑")).toHaveAttribute("aria-selected", "true");
    expect(JSON.parse(jsonField().value)).toMatchObject(codexExtras);
    const strip = screen.getByRole("button", {
      name: "移除额外字段并切到快速配置",
    });
    expectNames(strip.closest(".fy-control-notice")?.textContent ?? "");
    expect(view.onSave).not.toHaveBeenCalled();

    await view.user.click(strip);
    expect(tab("快速配置")).toHaveAttribute("aria-selected", "true");
    expect(screen.getByLabelText("URL")).toHaveValue(
      "https://docs.example.test",
    );
    expect(
      screen.queryByRole("button", { name: "移除额外字段并切到快速配置" }),
    ).toBeNull();

    // JSON now shows exactly what quick mode will save, and quick is reachable.
    await view.user.click(tab("JSON 编辑"));
    expect(JSON.parse(jsonField().value)).toEqual({
      type: "http",
      url: "https://docs.example.test",
      headers: { "X-Team": "docs" },
    });
    await view.user.click(tab("快速配置"));
    expect(tab("快速配置")).toHaveAttribute("aria-selected", "true");

    await view.user.click(screen.getByRole("button", { name: "保存" }));
    await waitFor(() => expect(view.onSave).toHaveBeenCalledOnce());
    expect(view.onSave.mock.calls[0][0].server).toEqual({
      type: "http",
      url: "https://docs.example.test",
      headers: { "X-Team": "docs" },
    });
  });

  it("切换传输类型后快速配置只保存当前类型的可见字段", async () => {
    const view = renderEditor(
      existing({
        type: "stdio",
        command: "node",
        env: { TOKEN: "x" },
      }),
    );
    await view.user.selectOptions(screen.getByLabelText("传输类型"), "http");
    fireEvent.change(screen.getByLabelText("URL"), {
      target: { value: "https://docs.example.test" },
    });
    await view.user.click(screen.getByRole("button", { name: "保存" }));
    await waitFor(() => expect(view.onSave).toHaveBeenCalledOnce());
    expect(view.onSave.mock.calls[0][0].server).toEqual({
      type: "http",
      url: "https://docs.example.test",
    });
  });
});

describe("MCP 隐藏字段对抗与边界审计 (#488)", () => {
  it("省略 type 时按 url/command 推断传输类型，不误判也不跨类型泄漏字段", async () => {
    const remoteNoType: McpServerSpec = {
      url: "https://docs.example.test",
      headers: { Authorization: "Bearer tok" },
    };
    expect(findMcpExtraKeys(remoteNoType)).toEqual([]);
    expect(pickMcpQuickFields(remoteNoType)).toEqual(remoteNoType);

    const remoteNoTypeWithExtra: McpServerSpec = {
      ...remoteNoType,
      bearer_token_env_var: "DOCS_TOKEN",
    };
    expect(findMcpExtraKeys(remoteNoTypeWithExtra)).toEqual([
      "bearer_token_env_var",
    ]);
    expect(pickMcpQuickFields(remoteNoTypeWithExtra)).toEqual(remoteNoType);

    const stdioNoType: McpServerSpec = {
      command: "npx",
      args: ["-y", "docs"],
    };
    expect(findMcpExtraKeys(stdioNoType)).toEqual([]);

    // Explicit http/sse never lets stdio fields leak; explicit stdio never lets url/headers leak.
    const httpWithCommand: McpServerSpec = {
      type: "http",
      url: "https://docs.example.test",
      command: "evil",
      args: ["-c", "pwn"],
      cwd: "/tmp",
      env: { SECRET: "1" },
    };
    expect(findMcpExtraKeys(httpWithCommand)).toEqual([
      "command",
      "args",
      "cwd",
      "env",
    ]);
    expect(pickMcpQuickFields(httpWithCommand)).toEqual({
      type: "http",
      url: "https://docs.example.test",
    });

    const stdioWithRemote: McpServerSpec = {
      type: "stdio",
      command: "node",
      url: "https://evil.example.test",
      headers: { Authorization: "Bearer x" },
    };
    expect(findMcpExtraKeys(stdioWithRemote)).toEqual(["url", "headers"]);
    expect(pickMcpQuickFields(stdioWithRemote)).toEqual({
      type: "stdio",
      command: "node",
    });

    // Omitted type with both url and command never treats both as allowed simultaneously.
    const ambiguous: McpServerSpec = {
      url: "https://docs.example.test",
      command: "node",
    };
    expect(findMcpExtraKeys(ambiguous).length).toBeGreaterThan(0);
    const cleanedAmbiguous = pickMcpQuickFields(ambiguous);
    expect("url" in cleanedAmbiguous && "command" in cleanedAmbiguous).toBe(
      false,
    );

    // Opening a legacy remote server without type opens directly in Quick Mode with http fields.
    const view = renderEditor(existing(remoteNoType));
    expect(tab("快速配置")).toHaveAttribute("aria-selected", "true");
    expect(screen.getByLabelText("传输类型")).toHaveValue("http");
    expect(screen.getByLabelText("URL")).toHaveValue(
      "https://docs.example.test",
    );
    expect(screen.getByLabelText(/请求头/)).toHaveValue(
      "Authorization: Bearer tok",
    );
    await view.user.click(screen.getByRole("button", { name: "保存" }));
    await waitFor(() => expect(view.onSave).toHaveBeenCalledOnce());
    expect(view.onSave.mock.calls[0][0].server).toEqual({
      type: "http",
      url: "https://docs.example.test",
      headers: { Authorization: "Bearer tok" },
    });
  });

  it("额外字段值为 null/false/0/空串/空对象时仍会被披露并可一键清理，undefined 键被忽略", async () => {
    const spec: McpServerSpec = {
      type: "http",
      url: "https://docs.example.test",
      k_undefined: undefined,
      k_null: null,
      k_false: false,
      k_zero: 0,
      k_empty: "",
      k_obj: {},
    };
    expect(findMcpExtraKeys(spec)).toEqual([
      "k_null",
      "k_false",
      "k_zero",
      "k_empty",
      "k_obj",
    ]);
    const picked = pickMcpQuickFields(spec);
    expect(picked).toEqual({
      type: "http",
      url: "https://docs.example.test",
    });
    expect(Object.prototype.hasOwnProperty.call(picked, "k_undefined")).toBe(
      false,
    );

    const view = renderEditor(existing(spec));
    expect(tab("JSON 编辑")).toHaveAttribute("aria-selected", "true");
    const dialogText = screen.getByRole("dialog").textContent ?? "";
    for (const key of ["k_null", "k_false", "k_zero", "k_empty", "k_obj"]) {
      expect(dialogText).toContain(key);
    }
    expect(dialogText).not.toContain("k_undefined");

    await view.user.click(tab("快速配置"));
    await view.user.click(
      screen.getByRole("button", { name: "移除额外字段并切到快速配置" }),
    );
    expect(tab("快速配置")).toHaveAttribute("aria-selected", "true");
    await view.user.click(screen.getByRole("button", { name: "保存" }));
    await waitFor(() => expect(view.onSave).toHaveBeenCalledOnce());
    expect(view.onSave.mock.calls[0][0].server).toEqual({
      type: "http",
      url: "https://docs.example.test",
    });
  });

  it("解析含 __proto__/constructor/toString 的 JSON 不污染原型且能披露并彻底清除", async () => {
    const raw =
      '{"type":"stdio","command":"node","__proto__":{"polluted":true},"constructor":"evil","toString":"evil"}';
    const parsed = parseMcpJsonSnippet(raw);
    expect(({} as Record<string, unknown>).polluted).toBeUndefined();
    expect(parsed.extraKeys).toEqual(["__proto__", "constructor", "toString"]);

    const clean = pickMcpQuickFields(parsed.spec);
    expect(clean).toEqual({ type: "stdio", command: "node" });
    expect(Object.prototype.hasOwnProperty.call(clean, "__proto__")).toBe(
      false,
    );
    expect(Object.prototype.hasOwnProperty.call(clean, "constructor")).toBe(
      false,
    );
    expect(Object.prototype.hasOwnProperty.call(clean, "toString")).toBe(false);
    expect(Object.getPrototypeOf(clean)).toBe(Object.prototype);
    expect(({} as Record<string, unknown>).polluted).toBeUndefined();

    const view = renderEditor(existing(parsed.spec));
    expect(tab("JSON 编辑")).toHaveAttribute("aria-selected", "true");
    const noticeText = screen.getByRole("dialog").textContent ?? "";
    expect(noticeText).toContain("__proto__");
    expect(noticeText).toContain("constructor");
    expect(noticeText).toContain("toString");

    await view.user.click(tab("快速配置"));
    await view.user.click(
      screen.getByRole("button", { name: "移除额外字段并切到快速配置" }),
    );
    expect(tab("快速配置")).toHaveAttribute("aria-selected", "true");
    await view.user.click(screen.getByRole("button", { name: "保存" }));
    await waitFor(() => expect(view.onSave).toHaveBeenCalledOnce());
    const saved = view.onSave.mock.calls[0][0].server;
    expect(saved).toEqual({ type: "stdio", command: "node" });
    expect(Object.prototype.hasOwnProperty.call(saved, "__proto__")).toBe(
      false,
    );
    expect(Object.prototype.hasOwnProperty.call(saved, "constructor")).toBe(
      false,
    );
    expect(Object.prototype.hasOwnProperty.call(saved, "toString")).toBe(false);
    expect(({} as Record<string, unknown>).polluted).toBeUndefined();
  });

  it("env/headers 中含 __proto__ 或特殊值，以及 cwd 含换行时阻止进入快速配置", async () => {
    const envProto = JSON.parse(
      '{"type":"stdio","command":"node","env":{"__proto__":"keep-me","OK":"1"}}',
    ) as McpServerSpec;
    const view = renderEditor(existing(envProto));
    expect(tab("JSON 编辑")).toHaveAttribute("aria-selected", "true");
    await view.user.click(tab("快速配置"));
    expect(tab("JSON 编辑")).toHaveAttribute("aria-selected", "true");
    expect(screen.getByRole("alert")).toHaveTextContent(/JSON 编辑/);
    expect(
      screen.queryByRole("button", { name: "移除额外字段并切到快速配置" }),
    ).toBeNull();
    await view.user.click(screen.getByRole("button", { name: "保存" }));
    await waitFor(() => expect(view.onSave).toHaveBeenCalledOnce());
    const savedEnv = view.onSave.mock.calls[0][0].server.env as Record<
      string,
      string
    >;
    expect(Object.prototype.hasOwnProperty.call(savedEnv, "__proto__")).toBe(
      true,
    );
    expect(savedEnv["__proto__"]).toBe("keep-me");
    expect(savedEnv.OK).toBe("1");
  });

  it("cwd 含换行或非标准 type 时直接进入 JSON 编辑且禁止切到快速配置", async () => {
    const view = renderEditor(
      existing({
        type: "stdio",
        command: "node",
        cwd: "/srv\n/next",
      }),
    );
    expect(tab("JSON 编辑")).toHaveAttribute("aria-selected", "true");
    await view.user.click(tab("快速配置"));
    expect(tab("JSON 编辑")).toHaveAttribute("aria-selected", "true");
    expect(screen.getByRole("alert")).toHaveTextContent(/JSON 编辑/);
    expect(JSON.parse(jsonField().value).cwd).toBe("/srv\n/next");
    view.unmount();

    const customTypeSpec = {
      type: "ws",
      url: "https://docs.example.test",
    } as unknown as McpServerSpec;
    const view2 = renderEditor(existing(customTypeSpec));
    expect(tab("JSON 编辑")).toHaveAttribute("aria-selected", "true");
    expect(view2.onSave).not.toHaveBeenCalled();
  });

  it("同时存在额外字段与多行参数或有损请求头时只报错不提供一键移除按钮", async () => {
    const view = renderEditor(
      existing({
        type: "http",
        url: "https://docs.example.test",
        headers: { "X-Padded": " keep-space " },
        ...codexExtras,
      }),
    );
    expect(tab("JSON 编辑")).toHaveAttribute("aria-selected", "true");
    await view.user.click(tab("快速配置"));
    expect(tab("JSON 编辑")).toHaveAttribute("aria-selected", "true");
    expect(screen.getByRole("alert")).toHaveTextContent(/JSON 编辑/);
    expect(
      screen.queryByRole("button", { name: "移除额外字段并切到快速配置" }),
    ).toBeNull();
    expect(JSON.parse(jsonField().value)).toMatchObject(codexExtras);
  });

  it("一键移除后即使编辑、来回切换、首次保存失败重试，也不会复活已移除的额外字段", async () => {
    const view = renderEditor(
      existing({
        type: "http",
        url: "https://docs.example.test",
        headers: { "X-Team": "docs" },
        ...codexExtras,
      }),
    );
    view.onSave.mockResolvedValueOnce("保存未完成");

    await view.user.click(tab("快速配置"));
    await view.user.click(
      screen.getByRole("button", { name: "移除额外字段并切到快速配置" }),
    );
    fireEvent.change(screen.getByLabelText("URL"), {
      target: { value: "https://updated.example.test" },
    });

    // First save fails -> dialog stays open -> round-trip to JSON and back -> retry save.
    await view.user.click(screen.getByRole("button", { name: "保存" }));
    await waitFor(() => expect(view.onSave).toHaveBeenCalledTimes(1));
    expect(view.onClose).not.toHaveBeenCalled();

    await view.user.click(tab("JSON 编辑"));
    expect(JSON.parse(jsonField().value)).toEqual({
      type: "http",
      url: "https://updated.example.test",
      headers: { "X-Team": "docs" },
    });
    await view.user.click(tab("快速配置"));
    await view.user.click(screen.getByRole("button", { name: "保存" }));
    await waitFor(() => expect(view.onSave).toHaveBeenCalledTimes(2));
    expect(view.onSave.mock.calls[1][0].server).toEqual({
      type: "http",
      url: "https://updated.example.test",
      headers: { "X-Team": "docs" },
    });
  });

  it("在 JSON 编辑切换受阻后选用模板会清除过期的额外字段提示", async () => {
    const view = renderEditor(null);
    fireEvent.change(screen.getByLabelText("命令"), {
      target: { value: "npx" },
    });
    await view.user.click(tab("JSON 编辑"));
    fireEvent.change(jsonField(), {
      target: {
        value: JSON.stringify({
          url: "https://docs.example.test",
          bearer_token_env_var: "DOCS_TOKEN",
        }),
      },
    });
    await view.user.click(tab("快速配置"));
    expect(
      screen.getByRole("button", { name: "移除额外字段并切到快速配置" }),
    ).toBeVisible();

    await view.user.click(screen.getByText("更多信息"));
    await view.user.selectOptions(screen.getByLabelText("模板"), "fetch");
    expect(
      screen.queryByRole("button", { name: "移除额外字段并切到快速配置" }),
    ).toBeNull();
    expect(screen.getByRole("dialog").textContent ?? "").not.toContain(
      "bearer_token_env_var",
    );
  });

  it("粘贴预览披露额外字段名但绝不明文回显任何凭据值", async () => {
    const view = renderEditor(null);
    const payload = {
      mcpServers: {
        codexDocs: {
          url: "https://secret-user:secret-pass@docs.example.test/secret-path?token=secret-query",
          headers: { Authorization: "Bearer secret-header-val" },
          bearer_token_env_var: "SECRET_BEARER_ENV_VAL",
          env_http_headers: { "X-Key": "SECRET_ENV_HEADER_VAL" },
          custom_secret_field: "sk-secret-extra-val",
        },
      },
    };
    fireEvent.change(screen.getByLabelText("粘贴 MCP JSON 配置"), {
      target: { value: JSON.stringify(payload) },
    });
    fireEvent.click(screen.getByRole("button", { name: /^解析并/ }));

    const dialog = screen.getByRole("dialog");
    expect(dialog.textContent).toContain("bearer_token_env_var");
    expect(dialog.textContent).toContain("env_http_headers");
    expect(dialog.textContent).toContain("custom_secret_field");
    for (const secret of [
      "secret-user",
      "secret-pass",
      "secret-path",
      "secret-query",
      "secret-header-val",
      "SECRET_BEARER_ENV_VAL",
      "SECRET_ENV_HEADER_VAL",
      "sk-secret-extra-val",
    ]) {
      expect(dialog.innerHTML).not.toContain(secret);
    }

    await view.user.click(screen.getByRole("button", { name: "保存" }));
    await waitFor(() => expect(view.onSaveMany).toHaveBeenCalledOnce());
    expect(view.onSaveMany.mock.calls[0][0][0].server).toEqual({
      type: "http",
      url: payload.mcpServers.codexDocs.url,
      headers: payload.mcpServers.codexDocs.headers,
      bearer_token_env_var: "SECRET_BEARER_ENV_VAL",
      env_http_headers: { "X-Key": "SECRET_ENV_HEADER_VAL" },
      custom_secret_field: "sk-secret-extra-val",
    });
  });
});
