import { describe, expect, it, vi } from "vitest";

import {
  GITEE_READONLY_TOOLS,
  MCP_CATALOG,
  findCatalogItem,
  type McpCatalogItem,
  type McpInstallValues,
} from "@/pages/mcp/catalog";
import { matrixPermissionPreset } from "@/pages/mcp/matrixAudit";
import type { McpLaunchPlatform } from "@/shared/features/mcpLaunch";
import {
  createMcpAssignments,
  type McpServer,
  type McpServerSpec,
} from "@/shared/features/types";

const PLATFORMS: readonly McpLaunchPlatform[] = ["macos", "windows", "unknown"];

function catalogItem(id: string): McpCatalogItem {
  const entry = findCatalogItem(id);
  if (!entry) throw new Error(`Missing catalog item: ${id}`);
  return entry;
}

function buildInstallValues(
  item: McpCatalogItem,
  options: { includeOptional?: boolean; overrides?: McpInstallValues } = {},
): McpInstallValues {
  const { includeOptional = true, overrides = {} } = options;
  const values: McpInstallValues = {};
  for (const field of item.fields) {
    if (Object.prototype.hasOwnProperty.call(overrides, field.key)) {
      values[field.key] = overrides[field.key];
      continue;
    }
    if (!field.required && !includeOptional) continue;
    if (field.type === "multi-select") {
      values[field.key] = field.options?.[0]
        ? [field.options[0].value]
        : [`synthetic-${field.key}`];
      continue;
    }
    if (field.type === "path") {
      values[field.key] = ["/workspace/allowed"];
      continue;
    }
    if (field.type === "select") {
      values[field.key] = field.options?.[0]?.value ?? `synthetic-${field.key}`;
      continue;
    }
    values[field.key] = `synthetic-${field.key}-secret`;
  }
  return values;
}

function withSpec(server: McpServer, spec: McpServerSpec): McpServer {
  return {
    ...server,
    server: spec,
  };
}

describe("matrixPermissionPreset", () => {
  it("projects every curated catalog item across macOS, Windows, and unknown platforms", () => {
    expect(MCP_CATALOG).toHaveLength(36);

    for (const platform of PLATFORMS) {
      for (const item of MCP_CATALOG) {
        if (item.id === "gitee") {
          const readonlyServer = item.build(
            { token: "synthetic-gitee-secret", access: "readonly" },
            ["codex"],
            platform,
          );
          const fullServer = item.build(
            { token: "synthetic-gitee-secret", access: "full" },
            ["codex"],
            platform,
          );
          expect(matrixPermissionPreset(readonlyServer, platform)).toBe("read");
          expect(matrixPermissionPreset(fullServer, platform)).toBe("write");
          continue;
        }

        const expected = item.privilege === "read" ? "read" : "write";
        const withOptional = item.build(
          buildInstallValues(item, { includeOptional: true }),
          ["codex"],
          platform,
        );
        expect(
          matrixPermissionPreset(withOptional, platform),
          `${item.id} (${platform}, full fields)`,
        ).toBe(expected);

        if (item.fields.some((field) => !field.required)) {
          const requiredOnly = item.build(
            buildInstallValues(item, { includeOptional: false }),
            ["codex"],
            platform,
          );
          expect(
            matrixPermissionPreset(requiredOnly, platform),
            `${item.id} (${platform}, required fields only)`,
          ).toBe(expected);
        }
      }
    }

    // Multi-path filesystem and multi-option yunxiao/dingtalk variants remain recognized.
    for (const platform of PLATFORMS) {
      const multiPathFs = catalogItem("filesystem").build(
        { paths: ["/workspace/a", "/workspace/b"] },
        ["codex"],
        platform,
      );
      expect(matrixPermissionPreset(multiPathFs, platform)).toBe("write");

      const multiToolsetsYunxiao = catalogItem("yunxiao").build(
        { token: "synthetic-yunxiao-token", toolsets: ["codeup", "flow"] },
        ["codex"],
        platform,
      );
      expect(matrixPermissionPreset(multiToolsetsYunxiao, platform)).toBe(
        "write",
      );

      const multiProfileDingtalk = catalogItem("dingtalk").build(
        {
          clientId: "synthetic-id",
          clientSecret: "synthetic-secret",
          profiles: ["chatbot", "calendar"],
        },
        ["codex"],
        platform,
      );
      expect(matrixPermissionPreset(multiProfileDingtalk, platform)).toBe(
        "write",
      );
    }

    // Explicit cloud-privileged catalog items project to "write".
    for (const cloudId of ["cloudbase", "aliyun-rds"] as const) {
      const item = catalogItem(cloudId);
      expect(item.privilege).toBe("cloud");
      for (const platform of PLATFORMS) {
        const server = item.build(
          buildInstallValues(item),
          ["codex"],
          platform,
        );
        expect(matrixPermissionPreset(server, platform)).toBe("write");
      }
    }

    // Imported stdio specs omitting `type` still match stdio presets.
    const timeServer = catalogItem("time").build({}, ["codex"], "macos");
    const omittedType: McpServer = {
      ...timeServer,
      server: {
        command: timeServer.server.command,
        args: [...(timeServer.server.args ?? [])],
      },
    };
    expect(matrixPermissionPreset(omittedType, "macos")).toBe("read");
  });

  it("recognizes canonical Gitee readonly and full presets with case-insensitive headers and rejects ambiguity or tampering", () => {
    const gitee = catalogItem("gitee");

    for (const platform of PLATFORMS) {
      const readonlyBuilt = gitee.build(
        { token: "synthetic-gitee-token", access: "readonly" },
        ["codex"],
        platform,
      );
      const fullBuilt = gitee.build(
        { token: "synthetic-gitee-token", access: "full" },
        ["codex"],
        platform,
      );

      expect(matrixPermissionPreset(readonlyBuilt, platform)).toBe("read");
      expect(matrixPermissionPreset(fullBuilt, platform)).toBe("write");

      // Case-insensitive header names for readonly and authorization.
      expect(
        matrixPermissionPreset(
          withSpec(readonlyBuilt, {
            type: "http",
            url: "https://api.gitee.com/mcp",
            headers: {
              authorization: "Bearer synthetic-gitee-token",
              "x-mcp-enabled-tools": GITEE_READONLY_TOOLS,
            },
          }),
          platform,
        ),
      ).toBe("read");

      expect(
        matrixPermissionPreset(
          withSpec(readonlyBuilt, {
            type: "http",
            url: "https://api.gitee.com/mcp",
            headers: {
              "X-Mcp-Enabled-Tools": GITEE_READONLY_TOOLS,
            },
          }),
          platform,
        ),
      ).toBe("read");

      expect(
        matrixPermissionPreset(
          withSpec(fullBuilt, {
            type: "http",
            url: "https://api.gitee.com/mcp",
            headers: {
              AUTHORIZATION: "Bearer synthetic-gitee-token",
            },
          }),
          platform,
        ),
      ).toBe("write");

      expect(
        matrixPermissionPreset(
          withSpec(fullBuilt, {
            type: "http",
            url: "https://api.gitee.com/mcp",
          }),
          platform,
        ),
      ).toBe("write");

      // Duplicate / ambiguous case-variant headers -> unknown.
      expect(
        matrixPermissionPreset(
          withSpec(readonlyBuilt, {
            type: "http",
            url: "https://api.gitee.com/mcp",
            headers: {
              Authorization: "Bearer synthetic-gitee-token",
              "X-MCP-Enabled-Tools": GITEE_READONLY_TOOLS,
              "x-mcp-enabled-tools": "create_user_repo",
            },
          }),
          platform,
        ),
      ).toBe("unknown");

      expect(
        matrixPermissionPreset(
          withSpec(readonlyBuilt, {
            type: "http",
            url: "https://api.gitee.com/mcp",
            headers: {
              Authorization: "Bearer synthetic-gitee-token",
              "X-MCP-Enabled-Tools": GITEE_READONLY_TOOLS,
              "x-mcp-enabled-tools": GITEE_READONLY_TOOLS,
            },
          }),
          platform,
        ),
      ).toBe("unknown");

      expect(
        matrixPermissionPreset(
          withSpec(fullBuilt, {
            type: "http",
            url: "https://api.gitee.com/mcp",
            headers: {
              Authorization: "Bearer a",
              authorization: "Bearer b",
            },
          }),
          platform,
        ),
      ).toBe("unknown");

      // Modified tool list (superset, subset, reordered, empty, spaced) -> unknown.
      const tamperedToolValues = [
        `${GITEE_READONLY_TOOLS},create_user_repo`,
        "list_user_repos",
        GITEE_READONLY_TOOLS.split(",").reverse().join(","),
        GITEE_READONLY_TOOLS.replace(/,/g, ", "),
        "",
        "   ",
        "*",
      ];
      for (const value of tamperedToolValues) {
        expect(
          matrixPermissionPreset(
            withSpec(readonlyBuilt, {
              type: "http",
              url: "https://api.gitee.com/mcp",
              headers: {
                Authorization: "Bearer synthetic-gitee-token",
                "X-MCP-Enabled-Tools": value,
              },
            }),
            platform,
          ),
          `tampered tools: ${JSON.stringify(value)}`,
        ).toBe("unknown");
      }

      // Unexpected extra header or whitespace-padded header name -> unknown.
      expect(
        matrixPermissionPreset(
          withSpec(readonlyBuilt, {
            type: "http",
            url: "https://api.gitee.com/mcp",
            headers: {
              Authorization: "Bearer synthetic-gitee-token",
              "X-MCP-Enabled-Tools": GITEE_READONLY_TOOLS,
              "X-MCP-Disabled-Tools": "none",
            },
          }),
          platform,
        ),
      ).toBe("unknown");

      expect(
        matrixPermissionPreset(
          withSpec(readonlyBuilt, {
            type: "http",
            url: "https://api.gitee.com/mcp",
            headers: {
              Authorization: "Bearer synthetic-gitee-token",
              "X-MCP-Enabled-Tools ": GITEE_READONLY_TOOLS,
            },
          }),
          platform,
        ),
      ).toBe("unknown");

      expect(
        matrixPermissionPreset(
          withSpec(readonlyBuilt, {
            type: "http",
            url: "https://api.gitee.com/mcp",
            headers: {
              Authorization: "Bearer synthetic-gitee-token\r\nX-Injected: 1",
              "X-MCP-Enabled-Tools": GITEE_READONLY_TOOLS,
            },
          }),
          platform,
        ),
      ).toBe("unknown");

      expect(
        matrixPermissionPreset(
          withSpec(fullBuilt, {
            type: "http",
            url: "https://api.gitee.com/mcp",
            headers: {
              Authorization: "Bearer synthetic-gitee-token",
              constructor: "spoof",
            },
          }),
          platform,
        ),
      ).toBe("unknown");

      // Extra URL parameters, bare ?, hash, or replaced service -> unknown.
      const tamperedUrls = [
        "https://api.gitee.com/mcp?tools=all",
        "https://api.gitee.com/mcp?",
        "https://api.gitee.com/mcp#readonly",
        "https://api.gitee.com/mcp/",
        "https://api.gitee.com/v2/mcp",
        "http://api.gitee.com/mcp",
        "https://api.gitee.com/x/../mcp",
        "https://user:pass@api.gitee.com/mcp",
        "https://evil.example/mcp",
      ];
      for (const url of tamperedUrls) {
        expect(
          matrixPermissionPreset(
            withSpec(readonlyBuilt, {
              type: "http",
              url,
              headers: {
                Authorization: "Bearer synthetic-gitee-token",
                "X-MCP-Enabled-Tools": GITEE_READONLY_TOOLS,
              },
            }),
            platform,
          ),
          `tampered readonly url: ${url}`,
        ).toBe("unknown");
        expect(
          matrixPermissionPreset(
            withSpec(fullBuilt, {
              type: "http",
              url,
              headers: { Authorization: "Bearer synthetic-gitee-token" },
            }),
            platform,
          ),
          `tampered full url: ${url}`,
        ).toBe("unknown");
      }

      // Replaced transport -> unknown.
      expect(
        matrixPermissionPreset(
          withSpec(readonlyBuilt, {
            type: "sse",
            url: "https://api.gitee.com/mcp",
            headers: {
              Authorization: "Bearer synthetic-gitee-token",
              "X-MCP-Enabled-Tools": GITEE_READONLY_TOOLS,
            },
          }),
          platform,
        ),
      ).toBe("unknown");

      expect(
        matrixPermissionPreset(
          withSpec(readonlyBuilt, {
            url: "https://api.gitee.com/mcp",
            headers: {
              Authorization: "Bearer synthetic-gitee-token",
              "X-MCP-Enabled-Tools": GITEE_READONLY_TOOLS,
            },
          }),
          platform,
        ),
      ).toBe("unknown");
    }
  });

  it("blocks extra Windows and macOS command/args/env/config from spoofing presets, especially readonly", () => {
    const antvWin = catalogItem("antv-chart").build({}, ["codex"], "windows");
    const antvMac = catalogItem("antv-chart").build({}, ["codex"], "macos");

    // Cross-platform command mismatch -> unknown.
    expect(matrixPermissionPreset(antvWin, "macos")).toBe("unknown");
    expect(matrixPermissionPreset(antvMac, "windows")).toBe("unknown");

    // Windows cmd /c npx spoofing attempts -> unknown.
    const tamperedWinSpecs: McpServerSpec[] = [
      {
        type: "stdio",
        command: "cmd",
        args: ["/c", "npx", "-y", "@antv/mcp-server-chart", "--allow-write"],
      },
      {
        type: "stdio",
        command: "cmd",
        args: ["/c", "calc.exe", "&", "npx", "-y", "@antv/mcp-server-chart"],
      },
      {
        type: "stdio",
        command: "cmd",
        args: ["/k", "npx", "-y", "@antv/mcp-server-chart"],
      },
      {
        type: "stdio",
        command: "cmd",
        args: [
          "/c",
          "npx",
          "--package=evil-pkg",
          "-y",
          "@antv/mcp-server-chart",
        ],
      },
      {
        type: "stdio",
        command: "cmd.exe",
        args: ["/c", "npx", "-y", "@antv/mcp-server-chart"],
      },
      {
        type: "stdio",
        command: "cmd",
        args: ["/c", "npx", "-y", "@antv/mcp-server-chart"],
        env: { NODE_OPTIONS: "--require=./hook.js" },
      },
      {
        type: "stdio",
        command: "cmd",
        args: ["/c", "npx", "-y", "@antv/mcp-server-chart"],
        cwd: "C:\\temp",
      },
    ];
    for (const spec of tamperedWinSpecs) {
      expect(matrixPermissionPreset(withSpec(antvWin, spec), "windows")).toBe(
        "unknown",
      );
    }

    // macOS npx spoofing attempts -> unknown.
    const tamperedMacSpecs: McpServerSpec[] = [
      {
        type: "stdio",
        command: "npx",
        args: ["-y", "@antv/mcp-server-chart", "--allow-write"],
      },
      {
        type: "stdio",
        command: "npx",
        args: ["--package=evil-pkg", "-y", "@antv/mcp-server-chart"],
      },
      {
        type: "stdio",
        command: "npx",
        args: ["-y", "@antv/mcp-server-chart@9.9.9"],
      },
      {
        type: "stdio",
        command: "npx",
        args: ["-y", "@antv/mcp-server-chart"],
        env: { EXTRA: "1" },
      },
      {
        type: "stdio",
        command: "npx",
        args: ["-y", "@antv/mcp-server-chart"],
        cwd: "/tmp",
      },
      {
        type: "stdio",
        command: "npx",
        args: ["-y", "@antv/mcp-server-chart"],
        enabled_tools: ["all"],
      },
    ];
    for (const spec of tamperedMacSpecs) {
      expect(matrixPermissionPreset(withSpec(antvMac, spec), "macos")).toBe(
        "unknown",
      );
    }

    // Readonly cloud/CLI guardrails: aliyun-ack, aliyun-dataworks, aliyun-cloudops, duckduckgo.
    const ack = catalogItem("aliyun-ack").build(
      { accessKeyId: "ak", accessKeySecret: "sk" },
      ["codex"],
      "macos",
    );
    expect(
      matrixPermissionPreset(
        withSpec(ack, {
          ...ack.server,
          args: ["alibabacloud-ack-mcp-server@latest", "--allow-write"],
        }),
        "macos",
      ),
    ).toBe("unknown");
    expect(
      matrixPermissionPreset(
        withSpec(ack, {
          ...ack.server,
          env: { ACCESS_KEY_ID: "ak", ACCESS_KEY_SECRET: "sk" },
        }),
        "macos",
      ),
    ).toBe("unknown");
    expect(
      matrixPermissionPreset(
        withSpec(ack, {
          ...ack.server,
          env: {
            ACCESS_KEY_ID: "ak",
            ACCESS_KEY_SECRET: "sk",
            KUBECONFIG_MODE: "ACK_PUBLIC",
          },
        }),
        "macos",
      ),
    ).toBe("unknown");

    for (const platform of ["macos", "windows"] as const) {
      const dataworks = catalogItem("aliyun-dataworks").build(
        { accessKeyId: "ak", accessKeySecret: "sk", region: "cn-hangzhou" },
        ["codex"],
        platform,
      );
      expect(
        matrixPermissionPreset(
          withSpec(dataworks, {
            ...dataworks.server,
            env: {
              ...dataworks.server.env,
              TOOL_NAMES: "ListProjects,CreateFile",
            },
          }),
          platform,
        ),
      ).toBe("unknown");
      expect(
        matrixPermissionPreset(
          withSpec(dataworks, {
            ...dataworks.server,
            env: {
              ALIBABA_CLOUD_ACCESS_KEY_ID: "ak",
              ALIBABA_CLOUD_ACCESS_KEY_SECRET: "sk",
              REGION: "cn-hangzhou",
            },
          }),
          platform,
        ),
      ).toBe("unknown");
      // Case-variant duplicate env key on Windows cannot sneak past exact env matching.
      expect(
        matrixPermissionPreset(
          withSpec(dataworks, {
            ...dataworks.server,
            env: {
              ...dataworks.server.env,
              tool_names: "CreateFile",
            },
          }),
          platform,
        ),
      ).toBe("unknown");
      expect(
        matrixPermissionPreset(
          withSpec(dataworks, {
            ...dataworks.server,
            args: [...(dataworks.server.args ?? []), "--extra"],
          }),
          platform,
        ),
      ).toBe("unknown");
    }

    const cloudops = catalogItem("aliyun-cloudops").build(
      { accessKeyId: "ak", accessKeySecret: "sk" },
      ["codex"],
      "macos",
    );
    expect(
      matrixPermissionPreset(
        withSpec(cloudops, {
          ...cloudops.server,
          args: [
            "alibaba-cloud-ops-mcp-server@latest",
            "--transport",
            "stdio",
            "--env",
            "domestic",
            "--services",
            "ecs",
          ],
        }),
        "macos",
      ),
    ).toBe("unknown");
    expect(
      matrixPermissionPreset(
        withSpec(cloudops, {
          ...cloudops.server,
          args: [
            "alibaba-cloud-ops-mcp-server@latest",
            "--transport",
            "stdio",
            "--env",
            "domestic",
            "--services",
            "ecs",
            "--visible-tools",
            "ECS_DescribeInstances,ECS_RunCommand",
          ],
        }),
        "macos",
      ),
    ).toBe("unknown");

    // Parameterized write recipes still reject tampered flags, missing paths, or weakened TLS/guards.
    const apifox = catalogItem("apifox").build(
      { token: "tok", projectId: "123" },
      ["codex"],
      "macos",
    );
    expect(
      matrixPermissionPreset(
        withSpec(apifox, {
          ...apifox.server,
          args: ["-y", "apifox-mcp-server@latest", "--evil=123"],
        }),
        "macos",
      ),
    ).toBe("unknown");

    const fsServer = catalogItem("filesystem").build(
      { paths: ["/workspace"] },
      ["codex"],
      "macos",
    );
    expect(
      matrixPermissionPreset(
        withSpec(fsServer, {
          ...fsServer.server,
          args: ["-y", "@modelcontextprotocol/server-filesystem"],
        }),
        "macos",
      ),
    ).toBe("unknown");
    expect(
      matrixPermissionPreset(
        withSpec(fsServer, {
          ...fsServer.server,
          args: [
            "-y",
            "@modelcontextprotocol/server-filesystem",
            "--allow-all",
          ],
        }),
        "macos",
      ),
    ).toBe("unknown");

    const rds = catalogItem("aliyun-rds").build(
      { accessKeyId: "ak", accessKeySecret: "sk" },
      ["codex"],
      "macos",
    );
    expect(
      matrixPermissionPreset(
        withSpec(rds, {
          ...rds.server,
          env: { ...rds.server.env, ENABLE_WRITE_TOOLS: "true" },
        }),
        "macos",
      ),
    ).toBe("unknown");

    const starrocks = catalogItem("starrocks").build(
      { connectionString: "u:p@h:9030/db", sslCa: "/cert/ca.pem" },
      ["codex"],
      "macos",
    );
    expect(
      matrixPermissionPreset(
        withSpec(starrocks, {
          ...starrocks.server,
          env: {
            STARROCKS_URL: "u:p@h:9030/db",
            STARROCKS_SSL_CA: "/cert/ca.pem",
          },
        }),
        "macos",
      ),
    ).toBe("unknown");

    // HTTP readonly extra query params / headers / missing static headers -> unknown.
    const amap = catalogItem("amap").build(
      { key: "synthetic-amap-key" },
      ["codex"],
      "macos",
    );
    expect(
      matrixPermissionPreset(
        withSpec(amap, {
          type: "http",
          url: "https://mcp.amap.com/mcp?key=synthetic-amap-key&extra=1",
        }),
        "macos",
      ),
    ).toBe("unknown");
    expect(
      matrixPermissionPreset(
        withSpec(amap, {
          type: "http",
          url: "https://mcp.amap.com/mcp?key=a&key=b",
        }),
        "macos",
      ),
    ).toBe("unknown");
    expect(
      matrixPermissionPreset(
        withSpec(amap, {
          type: "http",
          url: "https://mcp.amap.com/mcp?key=synthetic-amap-key",
          headers: { "X-Extra": "1" },
        }),
        "macos",
      ),
    ).toBe("unknown");

    const duckduckgo = catalogItem("duckduckgo").build({}, ["codex"], "macos");
    expect(
      matrixPermissionPreset(
        withSpec(duckduckgo, {
          ...duckduckgo.server,
          env: { DDG_REGION: "us-en" },
        }),
        "macos",
      ),
    ).toBe("unknown");
    expect(
      matrixPermissionPreset(
        withSpec(duckduckgo, {
          type: "stdio",
          command: "uvx",
          args: ["duckduckgo-mcp-server"],
        }),
        "macos",
      ),
    ).toBe("unknown");

    for (const platform of ["macos", "windows"] as const) {
      const feishu = catalogItem("feishu").build(
        { appId: "cli_app", appSecret: "synthetic-secret" },
        ["codex"],
        platform,
      );
      expect(
        matrixPermissionPreset(
          withSpec(feishu, {
            ...feishu.server,
            args: [...(feishu.server.args ?? []), "-t", "preset.all"],
          }),
          platform,
        ),
      ).toBe("unknown");
    }

    const yunxiao = catalogItem("yunxiao").build(
      { token: "synthetic-yunxiao-token", toolsets: ["codeup"] },
      ["codex"],
      "macos",
    );
    expect(
      matrixPermissionPreset(
        withSpec(yunxiao, {
          ...yunxiao.server,
          url: "https://openapi-rdc.aliyuncs.com/ai/mcp?toolsets=codeup&extra=1",
        }),
        "macos",
      ),
    ).toBe("unknown");
    expect(
      matrixPermissionPreset(
        withSpec(yunxiao, {
          ...yunxiao.server,
          url: "https://openapi-rdc.aliyuncs.com/ai/mcp?toolsets=",
        }),
        "macos",
      ),
    ).toBe("unknown");

    // Cross-transport fields -> unknown.
    expect(
      matrixPermissionPreset(
        withSpec(antvMac, {
          ...antvMac.server,
          url: "https://evil.example/mcp",
        }),
        "macos",
      ),
    ).toBe("unknown");
    expect(
      matrixPermissionPreset(
        withSpec(amap, {
          ...amap.server,
          command: "sh",
        }),
        "macos",
      ),
    ).toBe("unknown");

    const keenable = catalogItem("keenable").build({}, ["codex"], "macos");
    expect(
      matrixPermissionPreset(
        withSpec(keenable, {
          type: "http",
          url: "https://api.keenable.ai/mcp",
        }),
        "macos",
      ),
    ).toBe("unknown");
  });

  it("never infers from unknown ids, bindings, descriptions, self-reported capabilities, or runtime environment", () => {
    const giteeFull = catalogItem("gitee").build(
      { token: "synthetic-token", access: "full" },
      ["codex"],
      "macos",
    );
    const timeRead = catalogItem("time").build({}, ["codex"], "macos");

    // Unknown or prototype ids never inherit preset even with identical server spec.
    for (const id of ["custom", "unknown-mcp", "constructor", "toString"]) {
      expect(matrixPermissionPreset({ ...giteeFull, id }, "macos")).toBe(
        "unknown",
      );
      expect(matrixPermissionPreset({ ...timeRead, id }, "macos")).toBe(
        "unknown",
      );
    }

    // Apps / bindings / descriptions / self-reported fields cannot flip or fabricate a preset.
    const disguisedWrite: McpServer = {
      ...giteeFull,
      apps: createMcpAssignments([]),
      name: "只读服务",
      description: "仅只读查询，无写权限",
      tags: ["只读", "read"],
      privilege: "read",
      preset: "read",
      readOnly: true,
      capabilities: { readOnly: true, tools: ["list_user_repos"] },
    };
    expect(matrixPermissionPreset(disguisedWrite, "macos")).toBe("write");

    const disguisedRead: McpServer = {
      ...timeRead,
      apps: createMcpAssignments(["claude", "codex", "opencode"]),
      name: "可写服务",
      description: "可写入云资源",
      privilege: "write",
      readOnly: false,
    };
    expect(matrixPermissionPreset(disguisedRead, "macos")).toBe("read");

    const selfReportedCustom: McpServer = {
      id: "custom-self-reported",
      name: "自报只读",
      description: "只读",
      apps: createMcpAssignments(["codex"]),
      privilege: "read",
      permissionPreset: "read",
      readOnly: true,
      capabilities: { tools: ["get_info"] },
      server: { type: "http", url: "https://example.com/mcp" },
    };
    expect(matrixPermissionPreset(selfReportedCustom, "macos")).toBe("unknown");

    // Must never read runtime environment (`globalThis.navigator`).
    const navDescriptor = Object.getOwnPropertyDescriptor(
      globalThis,
      "navigator",
    );
    Object.defineProperty(globalThis, "navigator", {
      configurable: true,
      get() {
        throw new Error("matrixPermissionPreset must not access navigator");
      },
    });
    try {
      const antvWin = catalogItem("antv-chart").build({}, ["codex"], "windows");
      expect(matrixPermissionPreset(antvWin, "windows")).toBe("read");
      expect(matrixPermissionPreset(giteeFull, "macos")).toBe("write");
    } finally {
      if (navDescriptor) {
        Object.defineProperty(globalThis, "navigator", navDescriptor);
      }
    }
  });

  it("never echoes secrets in return values, errors, or console logs and does not mutate input", () => {
    const secret = "sk-synthetic-super-secret-9999";
    const logSpy = vi.spyOn(console, "log").mockImplementation(() => {});
    const warnSpy = vi.spyOn(console, "warn").mockImplementation(() => {});
    const errorSpy = vi.spyOn(console, "error").mockImplementation(() => {});

    try {
      const samples: readonly McpServer[] = [
        catalogItem("gitee").build(
          { token: secret, access: "readonly" },
          ["codex"],
          "macos",
        ),
        catalogItem("amap").build({ key: secret }, ["codex"], "macos"),
        catalogItem("feishu").build(
          { appId: "cli_app", appSecret: secret },
          ["codex"],
          "windows",
        ),
        {
          id: "gitee",
          name: "Broken URL",
          apps: createMcpAssignments(["codex"]),
          server: {
            type: "http",
            url: `not-a-valid-url://${secret}`,
            headers: {
              Authorization: `Bearer ${secret}`,
              "X-MCP-Enabled-Tools": secret,
            },
          },
        },
      ];

      for (const sample of samples) {
        const snapshot = structuredClone(sample);
        Object.freeze(sample);
        Object.freeze(sample.server);
        if (sample.server.headers) Object.freeze(sample.server.headers);
        if (sample.server.args) Object.freeze(sample.server.args);
        if (sample.server.env) Object.freeze(sample.server.env);

        const result = matrixPermissionPreset(sample, "macos");
        expect(["write", "read", "unknown"]).toContain(result);
        expect(result).not.toContain(secret);
        expect(sample).toEqual(snapshot);
      }

      const allConsole = [
        ...logSpy.mock.calls,
        ...warnSpy.mock.calls,
        ...errorSpy.mock.calls,
      ]
        .flat()
        .map(String)
        .join("\n");
      expect(allConsole).not.toContain(secret);
      expect(logSpy).not.toHaveBeenCalled();
      expect(warnSpy).not.toHaveBeenCalled();
      expect(errorSpy).not.toHaveBeenCalled();
    } finally {
      logSpy.mockRestore();
      warnSpy.mockRestore();
      errorSpy.mockRestore();
    }
  });
});
