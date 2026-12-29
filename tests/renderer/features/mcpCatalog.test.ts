import { describe, expect, it } from "vitest";

import {
  MCP_CATALOG,
  catalogRequiresConfig,
  catalogSearchText,
  findCatalogItem,
  catalogRecipeIdentity,
  type McpInstallValues,
} from "@/pages/mcp/catalog";
import { DEFAULT_NEW_APPS } from "@/pages/mcp/constants";
import { mcpPresets } from "@/shared/features/presets";
import { UserFacingError } from "@/shared/features/helpers";
import {
  mcpUrlSearchToken,
  redactMcpArgs,
} from "@/shared/features/mcpSecurity";

function item(id: string) {
  const catalogItem = MCP_CATALOG.find((entry) => entry.id === id);
  if (!catalogItem) throw new Error(`missing catalog item ${id}`);
  return catalogItem;
}

describe("MCP curated catalog", () => {
  it("ships only installable curated items", () => {
    expect(MCP_CATALOG.map((entry) => entry.id)).toEqual([
      "amap",
      "baidu-map",
      "feishu",
      "dingtalk",
      "yunxiao",
      "context7",
      "playwright",
      "filesystem",
      "time",
      "memory",
      "fetch",
      "gitee",
      "tencent-docs",
      "tapd",
      "caiyun-weather",
      "aliyun-websearch",
      "yuque",
      "apifox",
      "antv-chart",
      "sequential-thinking",
      "chrome-devtools",
      "git",
      "markitdown",
      "edgeone-pages",
      "howtocook",
      "train-12306",
      "duckduckgo",
      "keenable",
      "aimlapi",
      "martllm",
      "health-vietnam",
      "battle-training",
      "cloudbase",
      "aliyun-dms",
      "aliyun-dataworks",
      "aliyun-ack",
      "aliyun-rds",
      "aliyun-cloudops",
      "dbhub",
      "starrocks",
    ]);
    expect(MCP_CATALOG).toHaveLength(40);
    expect(MCP_CATALOG.every((entry) => entry.installable)).toBe(true);
    expect(catalogRequiresConfig(item("playwright"))).toBe(false);
    expect(catalogRequiresConfig(item("antv-chart"))).toBe(false);
    expect(catalogRequiresConfig(item("amap"))).toBe(true);
    expect(catalogRequiresConfig(item("gitee"))).toBe(true);
    expect(findCatalogItem("time")?.name).toBe("Time");
    expect(findCatalogItem("unknown-server")).toBeUndefined();
    expect(findCatalogItem("tencent-maps")).toBeUndefined();
    expect(findCatalogItem("minimax")).toBeUndefined();
  });

  it("keeps new manual MCP entries unassigned until a target is chosen", () => {
    expect(DEFAULT_NEW_APPS).toEqual([]);
  });

  it("adds eight sourced FDE recipes without conflating configuration review with connectivity", () => {
    const ids = [
      "cloudbase",
      "aliyun-dms",
      "aliyun-dataworks",
      "aliyun-ack",
      "aliyun-rds",
      "aliyun-cloudops",
      "dbhub",
      "starrocks",
    ];
    for (const id of ids) {
      const entry = item(id);
      expect(entry.provenance).toBe("official");
      expect(entry.maturity).toBe("verify");
      expect(entry.categories).toContain("fde");
      expect(entry.docs).toMatch(/^https:\/\//u);
      expect(entry.risk).toBeTruthy();
      const values: McpInstallValues = {};
      for (const field of entry.fields)
        values[field.key] = `private-${field.key}`;
      for (const platform of ["macos", "windows"] as const) {
        const server = entry.build(values, ["codex"], platform);
        expect(server.apps.codex).toBe(true);
        expect(server.apps.claude).toBe(false);
        expect(catalogRecipeIdentity(entry, platform)).toBeTruthy();
        const publicText = `${JSON.stringify(server.server.args)} ${catalogSearchText(entry)}`;
        for (const value of Object.values(values))
          expect(publicText).not.toContain(value);
      }
      if (entry.fields.some((field) => field.required)) {
        expect(() => entry.build({}, ["codex"], "macos")).toThrow(
          UserFacingError,
        );
      }
      expect(() => entry.build(values, [], "macos")).toThrow(UserFacingError);
    }
    expect(
      MCP_CATALOG.filter((entry) => entry.categories.includes("fde")).map(
        (entry) => entry.id,
      ),
    ).toEqual([
      "amap",
      "feishu",
      "dingtalk",
      "yunxiao",
      "gitee",
      "tencent-docs",
      "tapd",
      "aliyun-websearch",
      "yuque",
      "apifox",
      "antv-chart",
      "edgeone-pages",
      "cloudbase",
      "aliyun-dms",
      "aliyun-dataworks",
      "aliyun-ack",
      "aliyun-rds",
      "aliyun-cloudops",
      "dbhub",
      "starrocks",
    ]);
    expect(item("cloudbase").authLabel).toContain("登录");
  });

  it("keeps least-privilege filters and actual upstream authentication names", () => {
    const values = {
      accessKeyId: "id",
      accessKeySecret: "secret",
      region: "cn-hangzhou",
      connectionString: "db@host:3306",
      securityToken: "sts",
    };
    const dms = item("aliyun-dms").build(values, ["codex"], "macos").server;
    expect(dms.env).toEqual({
      ALIBABA_CLOUD_ACCESS_KEY_ID: "id",
      ALIBABA_CLOUD_ACCESS_KEY_SECRET: "secret",
      ALIBABA_CLOUD_SECURITY_TOKEN: "sts",
      CONNECTION_STRING: "db@host:3306",
    });
    expect(
      item("aliyun-dataworks").build(values, ["codex"], "windows").server.env,
    ).toEqual({
      ALIBABA_CLOUD_ACCESS_KEY_ID: "id",
      ALIBABA_CLOUD_ACCESS_KEY_SECRET: "secret",
      REGION: "cn-hangzhou",
      TOOL_NAMES: "ListProjects",
    });
    const ack = item("aliyun-ack").build(values, ["codex"], "macos").server;
    expect(ack.env).toEqual({
      ACCESS_KEY_ID: "id",
      ACCESS_KEY_SECRET: "secret",
      KUBECONFIG_MODE: "ACK_PRIVATE",
    });
    expect(ack.args).not.toContain("--allow-write");
    const rds = item("aliyun-rds").build(values, ["codex"], "macos").server;
    expect(rds.env).toMatchObject({
      SERVER_TRANSPORT: "stdio",
      ENABLE_WRITE_TOOLS: "false",
      ALIBABA_CLOUD_SECURITY_TOKEN: "sts",
    });
    expect(item("aliyun-rds").privilege).toBe("cloud");
    expect(
      item("aliyun-cloudops").build(values, ["codex"], "windows").server.args,
    ).toEqual([
      "alibaba-cloud-ops-mcp-server@latest",
      "--transport",
      "stdio",
      "--env",
      "domestic",
      "--services",
      "ecs",
      "--visible-tools",
      "ECS_DescribeInstances",
    ]);
  });

  it("keeps database DSNs out of argv and does not invent a readonly flag", () => {
    const dbhub = item("dbhub").build(
      { dsn: "postgres://user:secret@host/db" },
      ["codex"],
      "windows",
    ).server;
    expect(dbhub.args).toEqual([
      "/c",
      "npx",
      "-y",
      "@bytebase/dbhub@latest",
      "--transport",
      "stdio",
    ]);
    expect(dbhub.env).toEqual({ DSN: "postgres://user:secret@host/db" });
    expect(item("dbhub").privilege).toBe("write");
    const starrocks = item("starrocks").build(
      { connectionString: "user:secret@host:9030/db", sslCa: "/cert/ca.pem" },
      ["codex"],
      "macos",
    ).server;
    expect(starrocks.command).toBe("uv");
    expect(starrocks.args).toEqual([
      "run",
      "--with",
      "mcp-server-starrocks",
      "mcp-server-starrocks",
      "--mode",
      "stdio",
    ]);
    expect(starrocks.env).toEqual({
      STARROCKS_URL: "user:secret@host:9030/db",
      STARROCKS_SSL_CA: "/cert/ca.pem",
      STARROCKS_SSL_VERIFY_CERT: "true",
      STARROCKS_SSL_VERIFY_IDENTITY: "true",
    });
    expect(
      item("starrocks").build(
        { connectionString: "user:secret@host/db" },
        ["codex"],
        "macos",
      ).server.env,
    ).not.toHaveProperty("STARROCKS_SSL_VERIFY_CERT");
  });

  it("builds Windows and macOS npx commands", () => {
    const playwright = item("playwright");
    expect(playwright.build({}, ["claude"], "windows").server).toEqual({
      type: "stdio",
      command: "cmd",
      args: ["/c", "npx", "-y", "@playwright/mcp@latest"],
    });
    expect(playwright.build({}, ["claude"], "macos").server).toEqual({
      type: "stdio",
      command: "npx",
      args: ["-y", "@playwright/mcp@latest"],
    });
    expect(playwright.build({}, ["claude"], "unknown").server).toEqual({
      type: "stdio",
      command: "npx",
      args: ["-y", "@playwright/mcp@latest"],
    });
  });

  it("requires business fields before building credentialed items", () => {
    expect(() => item("amap").build({}, ["claude"], "macos")).toThrow(
      UserFacingError,
    );
    expect(() =>
      item("filesystem").build({ paths: [] }, ["claude"], "macos"),
    ).toThrow(UserFacingError);
    expect(() =>
      item("dingtalk").build(
        {
          clientId: "id",
          clientSecret: "secret",
          profiles: ["ALL"],
        },
        ["claude"],
        "macos",
      ),
    ).toThrow(UserFacingError);
  });

  it("puts the Amap key in the URL and keeps it out of the search token", () => {
    const server = item("amap").build(
      { key: "amap-query-secret" },
      ["claude"],
      "macos",
    );
    expect(server.server).toEqual({
      type: "http",
      url: "https://mcp.amap.com/mcp?key=amap-query-secret",
    });
    expect(mcpUrlSearchToken(server.server.url ?? "")).toBe(
      "https://mcp.amap.com/mcp",
    );
  });

  it("masks the Feishu app secret in display args", () => {
    const server = item("feishu").build(
      { appId: "cli_app", appSecret: "feishu-app-secret" },
      ["claude"],
      "windows",
    );
    expect(server.server.command).toBe("cmd");
    expect(redactMcpArgs(server.server.args ?? [])).toEqual([
      "/c",
      "npx",
      "-y",
      "@larksuiteoapi/lark-mcp",
      "mcp",
      "-a",
      "cli_app",
      "-s",
      "••••••",
    ]);
    expect(
      Object.entries(server.apps)
        .filter(([, enabled]) => enabled)
        .map(([id]) => id),
    ).toEqual(["claude"]);
  });

  it("stores Baidu and DingTalk secrets in env rather than the command line", () => {
    const baidu = item("baidu-map").build(
      { apiKey: "baidu-ak" },
      ["claude"],
      "macos",
    );
    expect(baidu.server.env).toEqual({ BAIDU_MAP_API_KEY: "baidu-ak" });
    const dingtalk = item("dingtalk").build(
      {
        clientId: "ding-id",
        clientSecret: "ding-secret",
        profiles: ["chatbot", "calendar"],
      },
      ["claude"],
      "macos",
    );
    expect(dingtalk.server.env).toEqual({
      DINGTALK_Client_ID: "ding-id",
      DINGTALK_Client_Secret: "ding-secret",
      ACTIVE_PROFILES: "chatbot,calendar",
    });
    expect(dingtalk.server.env?.ACTIVE_PROFILES).not.toBe("ALL");
  });

  it("builds Yunxiao and Context7 as Streamable HTTP", () => {
    const yunxiao = item("yunxiao").build(
      { token: "yunxiao-token", toolsets: ["codeup", "flow"] },
      ["claude"],
      "macos",
    );
    expect(yunxiao.server).toEqual({
      type: "http",
      url: "https://openapi-rdc.aliyuncs.com/ai/mcp?toolsets=codeup%2Cflow",
      headers: { Authorization: "Bearer yunxiao-token" },
    });
    const context7 = item("context7").build({}, ["claude"], "macos");
    expect(context7.server).toEqual({
      type: "http",
      url: "https://mcp.context7.com/mcp",
    });
  });

  it("keeps time and fetch catalog commands aligned with presets", () => {
    const time = item("time").build({}, ["claude"], "windows");
    const fetch = item("fetch").build({}, ["claude"], "windows");
    expect(mcpPresets.find((preset) => preset.id === "time")?.server).toEqual(
      time.server,
    );
    expect(mcpPresets.find((preset) => preset.id === "fetch")?.server).toEqual(
      fetch.server,
    );
    expect(item("memory").build({}, ["claude"], "windows").server).toEqual({
      type: "stdio",
      command: "cmd",
      args: ["/c", "npx", "-y", "@modelcontextprotocol/server-memory"],
    });
  });

  it("builds China P0 HTTP recipes without putting secrets in search text", () => {
    const gitee = item("gitee").build(
      { token: "gitee-pat", access: "readonly" },
      ["claude"],
      "macos",
    );
    expect(gitee.server).toEqual({
      type: "http",
      url: "https://api.gitee.com/mcp",
      headers: {
        Authorization: "Bearer gitee-pat",
        "X-MCP-Enabled-Tools": expect.stringContaining("list_user_repos"),
      },
    });
    expect(catalogSearchText(item("gitee"))).not.toContain("gitee-pat");
    expect(
      item("gitee").build(
        { token: "gitee-pat", access: "full" },
        ["claude"],
        "macos",
      ).server.headers,
    ).toEqual({ Authorization: "Bearer gitee-pat" });

    const docs = item("tencent-docs").build(
      { token: "docs-mcp-token" },
      ["claude"],
      "macos",
    );
    expect(docs.server).toEqual({
      type: "http",
      url: "https://docs.qq.com/openapi/mcp",
      headers: { Authorization: "docs-mcp-token" },
    });

    const weather = item("caiyun-weather").build(
      { apiKey: "caiyun-key" },
      ["claude"],
      "macos",
    );
    expect(weather.server).toEqual({
      type: "http",
      url: "https://mcp-weather.caiyunapp.com/mcp",
      headers: { "X-Caiyun-API-Key": "caiyun-key" },
    });

    const search = item("aliyun-websearch").build(
      { apiKey: "sk-websearch" },
      ["claude"],
      "macos",
    );
    expect(search.server).toEqual({
      type: "http",
      url: "https://dashscope.aliyuncs.com/api/v1/mcps/WebSearch/mcp",
      headers: { Authorization: "Bearer sk-websearch" },
    });
    expect(mcpUrlSearchToken(search.server.url ?? "")).toBe(
      "https://dashscope.aliyuncs.com/api/v1/mcps/WebSearch/mcp",
    );
  });

  it("builds TAPD, Yuque, Apifox, and zero-config stdio recipes", () => {
    expect(
      item("tapd").build(
        { token: "tapd-token", workspaceId: "101" },
        ["claude"],
        "windows",
      ).server,
    ).toEqual({
      type: "stdio",
      command: "uvx",
      args: ["mcp-server-tapd"],
      env: {
        TAPD_ACCESS_TOKEN: "tapd-token",
        TAPD_DEFAULT_WORKSPACE_ID: "101",
      },
    });
    expect(
      item("yuque").build({ token: "yuque-token" }, ["claude"], "macos").server,
    ).toEqual({
      type: "stdio",
      command: "npx",
      args: ["-y", "yuque-mcp"],
      env: { YUQUE_PERSONAL_TOKEN: "yuque-token" },
    });
    expect(
      item("apifox").build(
        { token: "apifox-token", projectId: "123456" },
        ["claude"],
        "windows",
      ).server,
    ).toEqual({
      type: "stdio",
      command: "cmd",
      args: [
        "/c",
        "npx",
        "-y",
        "apifox-mcp-server@latest",
        "--project-id=123456",
      ],
      env: { APIFOX_ACCESS_TOKEN: "apifox-token" },
    });
    expect(item("antv-chart").build({}, ["claude"], "windows").server).toEqual({
      type: "stdio",
      command: "cmd",
      args: ["/c", "npx", "-y", "@antv/mcp-server-chart"],
    });
    expect(
      item("sequential-thinking").build({}, ["claude"], "macos").server,
    ).toEqual({
      type: "stdio",
      command: "npx",
      args: ["-y", "@modelcontextprotocol/server-sequential-thinking"],
    });
    expect(
      item("chrome-devtools").build({}, ["claude"], "windows").server,
    ).toEqual({
      type: "stdio",
      command: "cmd",
      args: ["/c", "npx", "-y", "chrome-devtools-mcp@latest"],
    });
    expect(item("git").build({}, ["claude"], "macos").server).toEqual({
      type: "stdio",
      command: "uvx",
      args: ["mcp-server-git"],
    });
    expect(item("markitdown").build({}, ["claude"], "windows").server).toEqual({
      type: "stdio",
      command: "uvx",
      args: ["markitdown-mcp"],
    });
    expect(item("edgeone-pages").build({}, ["claude"], "macos").server).toEqual(
      {
        type: "http",
        url: "https://mcp-on-edge.edgeone.site/mcp-server",
      },
    );
    expect(item("howtocook").build({}, ["claude"], "macos").server).toEqual({
      type: "stdio",
      command: "npx",
      args: ["-y", "howtocook-mcp"],
    });
    expect(item("train-12306").build({}, ["claude"], "windows").server).toEqual(
      {
        type: "stdio",
        command: "cmd",
        args: ["/c", "npx", "-y", "12306-mcp"],
      },
    );
    expect(item("duckduckgo").build({}, ["claude"], "macos").server).toEqual({
      type: "stdio",
      command: "uvx",
      args: ["duckduckgo-mcp-server"],
      env: { DDG_REGION: "cn-zh" },
    });
    expect(item("keenable").categories).toEqual(["basics"]);
    expect(item("keenable").providerGroup).toBe("general");
    expect(item("keenable").privilege).toBe("read");
    expect(item("keenable").build({}, ["claude"], "macos").server).toEqual({
      type: "http",
      url: "https://api.keenable.ai/mcp",
      headers: {
        "X-Keenable-Title": "FyAgent",
      },
    });
    const keyedKeenable = item("keenable").build(
      { apiKey: "kn-secret-123" },
      ["codex"],
      "windows",
    );
    expect(keyedKeenable.server).toEqual({
      type: "http",
      url: "https://api.keenable.ai/mcp",
      headers: {
        "X-Keenable-Title": "FyAgent",
        Authorization: "Bearer kn-secret-123",
      },
    });
    expect(catalogSearchText(item("keenable"))).not.toContain("kn-secret-123");
  });

  it("builds AI/ML API with a cleaned Bearer key and no leaked secret", () => {
    const aiml = item("aimlapi");
    expect(aiml.categories).toEqual(["multimodal", "basics"]);
    expect(aiml.categories).not.toContain("fde");
    expect(aiml.docs).toBe("https://aimlapi.com/app/keys");
    expect(aiml.providerGroup).toBe("general");
    expect(aiml.privilege).toBe("read");
    expect(aiml.fields).toEqual([
      expect.objectContaining({
        key: "apiKey",
        type: "password",
        required: true,
      }),
    ]);

    for (const values of [
      {},
      { apiKey: "" },
      { apiKey: "   \n" },
      { apiKey: ["sk-live-123"] },
    ] as McpInstallValues[]) {
      expect(() => aiml.build(values, ["claude"], "windows")).toThrow(
        new UserFacingError("请填写 API Key"),
      );
    }
    for (const values of [
      { apiKey: "Bearer   " },
      { apiKey: "Bearer" },
      { apiKey: "Bearer\t  \n" },
      { apiKey: '"Bearer "' },
      { apiKey: "`Bearer `" },
      { apiKey: "''" },
      { apiKey: "``" },
    ] as McpInstallValues[]) {
      expect(() => aiml.build(values, ["claude"], "windows")).toThrow(
        new UserFacingError("请填写 AI/ML API 的 API Key"),
      );
    }
    expect(() => aiml.build({ apiKey: "sk-live-123" }, [], "windows")).toThrow(
      UserFacingError,
    );

    const invalidMessage =
      "AI/ML API 的 API Key 包含无效字符，请直接粘贴密钥本身，不要包含空格、换行或引号。";
    for (const malformed of [
      "sk-abc\r\nX-Injected: 1",
      "sk-abc\nX-Injected: 1",
      "sk-abc\rX-Injected: 1",
      "Bearer\r\nX-Injected:1",
      "Bearer \r\nX-Injected:1",
      '"Bearer sk-abc\r\nX-Injected: 1"',
      "sk-abc def",
      "sk-abc\tdef",
      "sk-abc\u00A0def",
      "sk-abc\u200Bdef",
      "sk-abc\u2028def",
      "sk-abc\0def",
      "sk-abc\x1fdef",
      "sk-abc\x7fdef",
      "sk-密钥",
      '"sk-abc',
      'sk-abc"',
      "'sk-abc\"",
      "`sk-abc",
      "sk-abc`",
      'Bearer "sk-abc',
      '"sk-abc" "sk-def"',
      '"sk-abc"sk-def"',
      '"',
      '"""',
      "“sk-abc”",
      "Authorization: Bearer sk-abc",
    ]) {
      let thrown: unknown;
      try {
        aiml.build({ apiKey: malformed }, ["claude"], "windows");
      } catch (error) {
        thrown = error;
      }
      expect(thrown, JSON.stringify(malformed)).toBeInstanceOf(UserFacingError);
      expect((thrown as Error).message, JSON.stringify(malformed)).toBe(
        invalidMessage,
      );
      expect((thrown as Error).message).not.toContain("sk-abc");
    }

    const expected = {
      type: "http",
      url: "https://mcp.aimlapi.com/mcp",
      headers: { Authorization: "Bearer sk-live-123" },
    };
    for (const pasted of [
      "sk-live-123",
      "Bearer sk-live-123",
      "Bearer\tsk-live-123",
      "bearer   sk-live-123\n",
      "\r\n  Bearer\tsk-live-123  \r\n",
      '"Bearer sk-live-123"',
      "'sk-live-123'",
      '"sk-live-123"',
      "`sk-live-123`",
      "`Bearer sk-live-123`",
      "Bearer `sk-live-123`",
      "  BEARER Bearer   sk-live-123  ",
      'Bearer "sk-live-123"',
      "'`Bearer sk-live-123`'",
    ]) {
      for (const platform of ["macos", "windows"] as const) {
        expect(
          aiml.build({ apiKey: pasted }, ["claude", "codex"], platform).server,
        ).toEqual(expected);
      }
    }

    expect(
      aiml.build({ apiKey: "bearer-token-123" }, ["claude"], "windows").server,
    ).toEqual({
      type: "http",
      url: "https://mcp.aimlapi.com/mcp",
      headers: { Authorization: "Bearer bearer-token-123" },
    });

    expect(catalogSearchText(aiml)).not.toContain("sk-live-123");
    expect(JSON.stringify({ ...aiml, build: undefined })).not.toContain(
      "sk-live-123",
    );
  });

  it("builds the billable MartLLM endpoint with one sanitized Bearer key", () => {
    const mart = item("martllm");
    expect(mart.categories).toEqual(["multimodal", "basics"]);
    expect(mart.docs).toBe("https://martllm.com/docs/mcp");
    expect(mart.privilege).toBe("write");
    expect(mart.risk).toContain("发送到 MartLLM");
    expect(mart.risk).toContain("账户余额");
    expect(mart.fields).toEqual([
      expect.objectContaining({
        key: "apiKey",
        type: "password",
        required: true,
        placeholder: "mart_...",
        help: expect.stringContaining("https://martllm.com/dashboard/keys"),
      }),
    ]);

    expect(() => mart.build({}, ["claude"], "windows")).toThrow(
      new UserFacingError("请填写 API Key"),
    );
    expect(() =>
      mart.build({ apiKey: "Bearer " }, ["claude"], "windows"),
    ).toThrow(new UserFacingError("请填写 MartLLM 的 API Key"));
    expect(() =>
      mart.build(
        { apiKey: "mart_test\r\nX-Injected: 1" },
        ["claude"],
        "windows",
      ),
    ).toThrow(
      new UserFacingError(
        "MartLLM 的 API Key 包含无效字符，请直接粘贴密钥本身，不要包含空格、换行或引号。",
      ),
    );

    const key = "mart_synthetic_test";
    for (const apiKey of [key, `Bearer ${key}`, `  "BEARER Bearer ${key}"  `]) {
      for (const platform of ["macos", "windows"] as const) {
        const { server, ...metadata } = mart.build(
          { apiKey },
          ["codex"],
          platform,
        );
        expect(server).toEqual({
          type: "http",
          url: "https://api.martllm.com/mcp",
          headers: { Authorization: `Bearer ${key}` },
        });
        expect(JSON.stringify(metadata)).not.toContain(key);
      }
    }
    expect(catalogSearchText(mart)).not.toContain(key);
  });

  it("builds Health Vietnam zero-auth read-only clinical MCP preset", () => {
    const hv = item("health-vietnam");
    expect(hv.categories).toEqual(["basics"]);
    expect(hv.providerGroup).toBe("general");
    expect(hv.provenance).toBe("official");
    expect(hv.privilege).toBe("read");
    expect(hv.fields).toEqual([]);
    expect(catalogRequiresConfig(hv)).toBe(false);
    expect(() => hv.build({}, [], "macos")).toThrow(UserFacingError);
    for (const platform of ["macos", "windows"] as const) {
      expect(hv.build({}, ["claude", "codex"], platform).server).toEqual({
        type: "http",
        url: "https://healthvietnam.com/mcp",
      });
    }
  });

  it("builds battle.training remote HTTP MCP preset with write privilege", () => {
    const bt = item("battle-training");
    expect(bt.categories).toEqual(["devtools"]);
    expect(bt.providerGroup).toBe("general");
    expect(bt.provenance).toBe("official");
    expect(bt.privilege).toBe("write");
    expect(bt.fields).toEqual([]);
    expect(catalogRequiresConfig(bt)).toBe(false);
    expect(() => bt.build({}, [], "macos")).toThrow(UserFacingError);
    for (const platform of ["macos", "windows"] as const) {
      expect(bt.build({}, ["claude", "codex"], platform).server).toEqual({
        type: "http",
        url: "https://api.battle.training/mcp",
      });
    }
  });
});
