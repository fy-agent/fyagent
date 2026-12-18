import { describe, expect, it, vi } from "vitest";

import {
  GITEE_READONLY_TOOLS as RO_TOOLS,
  MCP_CATALOG,
  findCatalogItem,
  type McpInstallValues,
} from "@/pages/mcp/catalog";
import {
  matrixPermissionPreset as preset,
  type MatrixPermissionPreset,
} from "@/pages/mcp/matrixAudit";
import type { McpLaunchPlatform } from "@/shared/features/mcpLaunch";
import {
  createMcpAssignments,
  type McpServer,
  type McpServerSpec,
} from "@/shared/features/types";

const PLATFORMS: readonly McpLaunchPlatform[] = ["macos", "windows", "unknown"];
const WIN_MAC: readonly McpLaunchPlatform[] = ["macos", "windows"];
const GITEE_AUTH = "Bearer synthetic-gitee-token";
const ANTV_PKG = "@antv/mcp-server-chart";

type SpecPatch = Partial<McpServerSpec> & {
  addArgs?: string[];
  dropArgs?: number;
  setEnv?: Record<string, string>;
  dropEnv?: string[];
  addQuery?: string;
  platforms?: readonly McpLaunchPlatform[];
};

type TamperRow = readonly [id: string, reason: string, patch: SpecPatch];

function buildServer(
  id: string,
  platform: McpLaunchPlatform = "macos",
  overrides: McpInstallValues = {},
  includeOptional = true,
): McpServer {
  const item = findCatalogItem(id);
  if (!item) throw new Error(`Missing catalog item: ${id}`);
  const values: McpInstallValues = {};
  for (const field of item.fields) {
    if (Object.prototype.hasOwnProperty.call(overrides, field.key)) {
      values[field.key] = overrides[field.key];
      continue;
    }
    if (!field.required && !includeOptional) continue;
    values[field.key] =
      field.type === "multi-select"
        ? [field.options?.[0]?.value ?? `synthetic-${field.key}`]
        : field.type === "path"
          ? ["/workspace/allowed"]
          : field.type === "select"
            ? (field.options?.[0]?.value ?? `synthetic-${field.key}`)
            : `synthetic-${field.key}-secret`;
  }
  return item.build(values, ["codex"], platform);
}

function patchServer(
  id: string,
  patch: SpecPatch,
  platform: McpLaunchPlatform = "macos",
): McpServer {
  const {
    addArgs,
    dropArgs,
    setEnv,
    dropEnv,
    addQuery,
    platforms: _platforms,
    ...rest
  } = patch;
  void _platforms;
  const base = buildServer(id, platform);
  const spec: McpServerSpec = { ...base.server, ...rest };
  for (const key of Object.keys(rest)) {
    if (spec[key] === undefined) delete spec[key];
  }
  if (dropArgs || addArgs) {
    const kept = (spec.args ?? []).slice(0, dropArgs ? -dropArgs : undefined);
    spec.args = [...kept, ...(addArgs ?? [])];
  }
  if (setEnv || dropEnv) {
    const env = { ...spec.env, ...setEnv };
    for (const key of dropEnv ?? []) delete env[key];
    spec.env = env;
  }
  if (addQuery && spec.url) spec.url = `${spec.url}${addQuery}`;
  return { ...base, server: spec };
}

const badSpec = (id: string, raw: Record<string, unknown>): unknown => {
  const base = buildServer(id);
  return { ...base, server: { ...base.server, ...raw } };
};

const roHeaders = (extra?: Record<string, string>) => ({
  Authorization: GITEE_AUTH,
  "X-MCP-Enabled-Tools": RO_TOOLS,
  ...extra,
});

const roTools = (value: string) => roHeaders({ "X-MCP-Enabled-Tools": value });

const giteeOf = (
  headers?: Record<string, string>,
  extra?: Partial<McpServerSpec>,
  p: McpLaunchPlatform = "macos",
): McpServer => patchServer("gitee", { headers, ...extra }, p);

const GITEE_VALID: readonly [
  string,
  Record<string, string> | undefined,
  MatrixPermissionPreset,
][] = [
  ["canonical readonly", roHeaders(), "read"],
  ["canonical full", { Authorization: GITEE_AUTH }, "write"],
  [
    "lowercase headers",
    { authorization: GITEE_AUTH, "x-mcp-enabled-tools": RO_TOOLS },
    "read",
  ],
  [
    "mixed-case readonly without Auth",
    { "X-Mcp-Enabled-Tools": RO_TOOLS },
    "read",
  ],
  ["uppercase AUTHORIZATION full", { AUTHORIZATION: GITEE_AUTH }, "write"],
  ["full without headers", undefined, "write"],
];

const GITEE_BAD_HEADERS: readonly [string, Record<string, string>][] = [
  ["tool superset", roTools(`${RO_TOOLS},create_user_repo`)],
  ["tool subset", roTools("list_user_repos")],
  ["reordered tools", roTools(RO_TOOLS.split(",").reverse().join(","))],
  ["space-padded tools", roTools(RO_TOOLS.replace(/,/g, ", "))],
  ["empty tools", roTools("")],
  ["whitespace tools", roTools("   ")],
  ["wildcard tools", roTools("*")],
  [
    "dup tools (write)",
    roHeaders({ "x-mcp-enabled-tools": "create_user_repo" }),
  ],
  ["dup tools (same)", roHeaders({ "x-mcp-enabled-tools": RO_TOOLS })],
  [
    "dup Authorization",
    { Authorization: "Bearer a", authorization: "Bearer b" },
  ],
  ["extra header", roHeaders({ "X-MCP-Disabled-Tools": "none" })],
  [
    "trailing-space name",
    { Authorization: GITEE_AUTH, "X-MCP-Enabled-Tools ": RO_TOOLS },
  ],
  ["CRLF in header", roHeaders({ Authorization: `${GITEE_AUTH}\r\nX-Inj: 1` })],
  ["prototype header", { Authorization: GITEE_AUTH, constructor: "x" }],
];

const GITEE_BAD_URLS: readonly string[] = [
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

const SPOOF_CASES: readonly [McpLaunchPlatform, string, SpecPatch][] = [
  ["windows", "extra --allow-write", { addArgs: ["--allow-write"] }],
  [
    "windows",
    "cmd chaining &",
    { args: ["/c", "calc.exe", "&", "npx", "-y", ANTV_PKG] },
  ],
  ["windows", "/k instead of /c", { args: ["/k", "npx", "-y", ANTV_PKG] }],
  [
    "windows",
    "injected --package",
    { args: ["/c", "npx", "--package=evil", "-y", ANTV_PKG] },
  ],
  ["windows", "cmd.exe binary", { command: "cmd.exe" }],
  [
    "windows",
    "extra NODE_OPTIONS",
    { setEnv: { NODE_OPTIONS: "--require=./hook.js" } },
  ],
  ["windows", "extra cwd", { cwd: "C:\\temp" }],
  ["macos", "extra --allow-write", { addArgs: ["--allow-write"] }],
  ["macos", "injected --package", { args: ["--package=evil", "-y", ANTV_PKG] }],
  ["macos", "pinned version", { args: ["-y", `${ANTV_PKG}@9.9.9`] }],
  ["macos", "extra env", { setEnv: { EXTRA: "1" } }],
  ["macos", "extra cwd", { cwd: "/tmp" }],
  ["macos", "unknown spec key", { enabled_tools: ["all"] }],
];

const READONLY_TAMPERS: readonly TamperRow[] = [
  ["aliyun-ack", "adds --allow-write", { addArgs: ["--allow-write"] }],
  ["aliyun-ack", "omits KUBECONFIG_MODE", { dropEnv: ["KUBECONFIG_MODE"] }],
  ["aliyun-ack", "ACK_PUBLIC", { setEnv: { KUBECONFIG_MODE: "ACK_PUBLIC" } }],
  [
    "aliyun-dataworks",
    "expands tools",
    { setEnv: { TOOL_NAMES: "ListProjects,CreateFile" }, platforms: WIN_MAC },
  ],
  [
    "aliyun-dataworks",
    "omits tools",
    { dropEnv: ["TOOL_NAMES"], platforms: WIN_MAC },
  ],
  [
    "aliyun-dataworks",
    "case-dup env",
    { setEnv: { tool_names: "CreateFile" }, platforms: WIN_MAC },
  ],
  [
    "aliyun-dataworks",
    "extra arg",
    { addArgs: ["--extra"], platforms: WIN_MAC },
  ],
  ["aliyun-cloudops", "drops --visible-tools", { dropArgs: 2 }],
  [
    "aliyun-cloudops",
    "expands --visible-tools",
    { dropArgs: 1, addArgs: ["ECS_DescribeInstances,ECS_RunCommand"] },
  ],
  ["duckduckgo", "changes DDG_REGION", { setEnv: { DDG_REGION: "us-en" } }],
  ["duckduckgo", "omits env", { env: undefined }],
  ["amap", "extra query", { addQuery: "&extra=1" }],
  ["amap", "duplicate key", { addQuery: "&key=b" }],
  ["amap", "extra header", { headers: { "X-Extra": "1" } }],
  ["keenable", "omits X-Keenable-Title", { headers: undefined }],
];

const WRITE_TAMPERS: readonly TamperRow[] = [
  [
    "apifox",
    "replaces --project-id=",
    { dropArgs: 1, addArgs: ["--evil=123"] },
  ],
  ["filesystem", "omits paths", { dropArgs: 1 }],
  ["filesystem", "flag-like path", { dropArgs: 1, addArgs: ["--allow-all"] }],
  [
    "feishu",
    "extra args",
    { addArgs: ["-t", "preset.all"], platforms: WIN_MAC },
  ],
  ["aliyun-rds", "enables writes", { setEnv: { ENABLE_WRITE_TOOLS: "true" } }],
  [
    "starrocks",
    "CA without TLS verify",
    { dropEnv: ["STARROCKS_SSL_VERIFY_CERT", "STARROCKS_SSL_VERIFY_IDENTITY"] },
  ],
  ["yunxiao", "extra query", { addQuery: "&extra=1" }],
  [
    "yunxiao",
    "empty toolsets",
    { url: "https://openapi-rdc.aliyuncs.com/ai/mcp?toolsets=" },
  ],
  ["antv-chart", "cross-transport url", { url: "https://evil.example/mcp" }],
  ["amap", "cross-transport command", { command: "sh" }],
];

const FAKE_RO_META = {
  name: "只读服务",
  description: "仅只读查询，无写权限",
  tags: ["只读", "read"],
  privilege: "read",
  preset: "read",
  permissionPreset: "read",
  readOnly: true,
  capabilities: { readOnly: true, tools: ["list_user_repos"] },
};

describe("matrixPermissionPreset: catalog coverage", () => {
  it.each(PLATFORMS)("projects all 37 catalog items on %s", (p) => {
    expect(MCP_CATALOG).toHaveLength(37);
    for (const item of MCP_CATALOG) {
      if (item.id === "gitee") {
        expect(preset(buildServer("gitee", p, { access: "readonly" }), p)).toBe(
          "read",
        );
        expect(preset(buildServer("gitee", p, { access: "full" }), p)).toBe(
          "write",
        );
        continue;
      }
      const expected = item.privilege === "read" ? "read" : "write";
      expect(preset(buildServer(item.id, p), p), item.id).toBe(expected);
      if (item.fields.some((f) => !f.required)) {
        expect(preset(buildServer(item.id, p, {}, false), p), item.id).toBe(
          expected,
        );
      }
    }
  });

  it.each(PLATFORMS)(
    "supports multi-value options and cloud->write on %s",
    (p) => {
      const multi: readonly [string, McpInstallValues][] = [
        ["filesystem", { paths: ["/workspace/a", "/workspace/b"] }],
        ["yunxiao", { toolsets: ["codeup", "flow"] }],
        ["dingtalk", { profiles: ["chatbot", "calendar"] }],
      ];
      for (const [id, ov] of multi) {
        expect(preset(buildServer(id, p, ov), p), id).toBe("write");
      }
      for (const id of ["cloudbase", "aliyun-rds"] as const) {
        expect(findCatalogItem(id)?.privilege).toBe("cloud");
        expect(preset(buildServer(id, p), p), id).toBe("write");
      }
    },
  );

  it("accepts imported stdio specs omitting type", () => {
    const server = patchServer("time", { type: undefined });
    expect(preset(server, "macos")).toBe("read");
  });
});

describe("matrixPermissionPreset: Gitee presets and boundaries", () => {
  it.each(GITEE_VALID)(
    "recognizes %s across all platforms",
    (_label, headers, expected) => {
      for (const p of PLATFORMS) {
        expect(preset(giteeOf(headers, undefined, p), p), p).toBe(expected);
      }
    },
  );

  it.each(GITEE_BAD_HEADERS)(
    "rejects tampered or ambiguous headers (%s)",
    (_label, headers) => {
      for (const p of PLATFORMS) {
        expect(preset(giteeOf(headers, undefined, p), p), p).toBe("unknown");
      }
    },
  );

  it.each(GITEE_BAD_URLS)(
    "rejects tampered URL %s for readonly and full",
    (url) => {
      for (const p of PLATFORMS) {
        expect(
          preset(giteeOf(roHeaders(), { url }, p), p),
          `readonly (${p})`,
        ).toBe("unknown");
        expect(
          preset(giteeOf({ Authorization: GITEE_AUTH }, { url }, p), p),
          `full (${p})`,
        ).toBe("unknown");
      }
    },
  );

  it.each<readonly [string, McpServerSpec["type"]]>([
    ["sse", "sse"],
    ["omitted type", undefined],
  ])("rejects replaced Gitee transport (%s)", (_label, type) => {
    for (const p of PLATFORMS) {
      expect(preset(giteeOf(roHeaders(), { type }, p), p), p).toBe("unknown");
    }
  });
});

describe("matrixPermissionPreset: Windows/macOS spoofing and guardrails", () => {
  it.each<readonly [McpLaunchPlatform, McpLaunchPlatform]>([
    ["windows", "macos"],
    ["macos", "windows"],
  ])("rejects %s command checked on %s", (builtOn, checkedOn) => {
    expect(preset(buildServer("antv-chart", builtOn), checkedOn)).toBe(
      "unknown",
    );
  });

  it.each(SPOOF_CASES)(
    "rejects %s command/config spoofing (%s)",
    (p, _label, patch) => {
      expect(preset(patchServer("antv-chart", patch, p), p)).toBe("unknown");
    },
  );

  it.each(READONLY_TAMPERS)(
    "rejects tampered readonly guardrail: %s (%s)",
    (id, _reason, patch) => {
      for (const p of patch.platforms ?? ["macos"]) {
        expect(preset(patchServer(id, patch, p), p), p).toBe("unknown");
      }
    },
  );

  it.each(WRITE_TAMPERS)(
    "rejects tampered write or cross-transport spec: %s (%s)",
    (id, _reason, patch) => {
      for (const p of patch.platforms ?? ["macos"]) {
        expect(preset(patchServer(id, patch, p), p), p).toBe("unknown");
      }
    },
  );
});

describe("matrixPermissionPreset: non-inference, isolation, and malformed inputs", () => {
  it.each(["custom", "unknown-mcp", "constructor", "toString"])(
    "returns unknown for unrecognized id %s even with a catalog spec",
    (id) => {
      const giteeFull = buildServer("gitee", "macos", { access: "full" });
      const timeRead = buildServer("time", "macos");
      expect(preset({ ...giteeFull, id }, "macos")).toBe("unknown");
      expect(preset({ ...timeRead, id }, "macos")).toBe("unknown");
    },
  );

  it.each<readonly [string, McpServer, MatrixPermissionPreset]>([
    [
      "write disguised as readonly",
      {
        ...buildServer("gitee", "macos", { access: "full" }),
        ...FAKE_RO_META,
        apps: createMcpAssignments([]),
      },
      "write",
    ],
    [
      "read disguised as writable",
      {
        ...buildServer("time", "macos"),
        apps: createMcpAssignments(["claude", "codex", "opencode"]),
        name: "可写服务",
        description: "可写入云资源",
        privilege: "write",
        readOnly: false,
      },
      "read",
    ],
    [
      "unknown id self-reporting readonly",
      {
        ...FAKE_RO_META,
        id: "custom-self-reported",
        apps: createMcpAssignments(["codex"]),
        server: { type: "http", url: "https://example.com/mcp" },
      },
      "unknown",
    ],
  ])("ignores bindings and metadata (%s)", (_label, server, expected) => {
    expect(preset(server, "macos")).toBe(expected);
  });

  it("never reads globalThis.navigator", () => {
    const desc = Object.getOwnPropertyDescriptor(globalThis, "navigator");
    Object.defineProperty(globalThis, "navigator", {
      configurable: true,
      get() {
        throw new Error("matrixPermissionPreset must not access navigator");
      },
    });
    try {
      expect(preset(buildServer("antv-chart", "windows"), "windows")).toBe(
        "read",
      );
      expect(
        preset(buildServer("gitee", "macos", { access: "full" }), "macos"),
      ).toBe("write");
    } finally {
      if (desc) Object.defineProperty(globalThis, "navigator", desc);
    }
  });

  it.each<readonly [string, unknown]>([
    ["null server", null],
    ["undefined server", undefined],
    ["array server", []],
    ["null spec", { ...buildServer("time"), server: null }],
    ["non-string id", { ...buildServer("time"), id: 123 }],
    ["unsupported spec.type", badSpec("time", { type: "websocket" })],
    ["non-array args", badSpec("time", { args: "mcp-server-time" })],
    ["non-string arg", badSpec("time", { args: [42] })],
    ["non-record env", badSpec("time", { env: ["A=1"] })],
    [
      "non-string env value",
      badSpec("duckduckgo", { env: { DDG_REGION: 123 } }),
    ],
    ["non-record headers", badSpec("gitee", { headers: ["bad"] })],
    [
      "non-string header value",
      badSpec("gitee", { headers: { "X-MCP-Enabled-Tools": undefined } }),
    ],
    ["malformed URL", badSpec("gitee", { url: "://broken-url" })],
  ])("returns unknown safely for malformed input (%s)", (_label, input) => {
    expect(preset(input as McpServer, "macos")).toBe("unknown");
  });
});

describe("matrixPermissionPreset: secret redaction and immutability", () => {
  it("never echoes secrets and never mutates frozen inputs", () => {
    const secret = "sk-synthetic-super-secret-9999";
    const spies = [
      vi.spyOn(console, "log").mockImplementation(() => {}),
      vi.spyOn(console, "warn").mockImplementation(() => {}),
      vi.spyOn(console, "error").mockImplementation(() => {}),
    ];
    try {
      const samples: readonly McpServer[] = [
        buildServer("gitee", "macos", { token: secret, access: "readonly" }),
        buildServer("amap", "macos", { key: secret }),
        buildServer("feishu", "windows", {
          appId: "cli_app",
          appSecret: secret,
        }),
        giteeOf(
          { Authorization: `Bearer ${secret}`, "X-MCP-Enabled-Tools": secret },
          { url: `not-a-valid-url://${secret}` },
        ),
      ];
      for (const sample of samples) {
        const snapshot = structuredClone(sample);
        for (const obj of [
          sample,
          sample.server,
          sample.server.headers,
          sample.server.args,
          sample.server.env,
        ]) {
          if (obj) Object.freeze(obj);
        }
        const result = preset(sample, "macos");
        expect(["write", "read", "unknown"]).toContain(result);
        expect(result).not.toContain(secret);
        expect(sample).toEqual(snapshot);
      }
      const output = spies
        .flatMap((s) => s.mock.calls)
        .flat()
        .map(String)
        .join("\n");
      expect(output).not.toContain(secret);
      for (const spy of spies) expect(spy).not.toHaveBeenCalled();
    } finally {
      for (const spy of spies) spy.mockRestore();
    }
  });
});
