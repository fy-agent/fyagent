import { UserFacingError } from "../../shared/features/helpers";
import type { McpServerSpec } from "../../shared/features/types";

export interface ParsedMcpJsonSnippet {
  id?: string;
  name?: string;
  spec: McpServerSpec;
  totalServers: number;
}

function isPlainObject(value: unknown): value is Record<string, unknown> {
  return Boolean(value) && typeof value === "object" && !Array.isArray(value);
}

function toStringRecord(
  value: unknown,
  fieldName: string,
): Record<string, string> | undefined {
  if (value === undefined || value === null) return undefined;
  if (!isPlainObject(value)) {
    throw new UserFacingError(`${fieldName} 必须是键值对对象。`);
  }
  const entries: Array<readonly [string, string]> = [];
  for (const [key, item] of Object.entries(value)) {
    if (
      typeof item !== "string" &&
      typeof item !== "number" &&
      typeof item !== "boolean"
    ) {
      throw new UserFacingError(
        `${fieldName} 中「${key}」的值格式无效，仅支持字符串、数字或布尔值。`,
      );
    }
    entries.push([key, String(item)] as const);
  }
  return entries.length > 0 ? Object.fromEntries(entries) : undefined;
}

function toStringArray(
  value: unknown,
  fieldName: string,
): string[] | undefined {
  if (value === undefined || value === null) return undefined;
  if (!Array.isArray(value)) {
    throw new UserFacingError(`${fieldName} 必须是数组格式。`);
  }
  const items: string[] = [];
  for (const [index, item] of value.entries()) {
    if (
      typeof item !== "string" &&
      typeof item !== "number" &&
      typeof item !== "boolean"
    ) {
      throw new UserFacingError(
        `${fieldName} 第 ${index + 1} 项格式无效，仅支持字符串、数字或布尔值。`,
      );
    }
    items.push(String(item));
  }
  return items.length > 0 ? items : undefined;
}

function parseExplicitTransport(
  value: unknown,
): "stdio" | "http" | "sse" | null {
  if (typeof value !== "string") return null;
  const lower = value.trim().toLowerCase();
  if (lower === "sse") return "sse";
  if (
    lower === "http" ||
    lower === "streamable-http" ||
    lower === "streamablehttp" ||
    lower === "streamable_http"
  ) {
    return "http";
  }
  if (lower === "stdio" || lower === "local") return "stdio";
  return null;
}

function normalizeTransport(
  rawType: unknown,
  rawTransport: unknown,
  hasUrl: boolean,
  hasCommand: boolean,
): "stdio" | "http" | "sse" {
  const explicit =
    parseExplicitTransport(rawType) ?? parseExplicitTransport(rawTransport);
  if (explicit) return explicit;
  if (
    typeof rawType === "string" &&
    rawType.trim().toLowerCase() === "remote"
  ) {
    return "http";
  }
  if (hasUrl && !hasCommand) return "http";
  return "stdio";
}

export function assertHttpOrHttpsUrl(
  rawUrl: string,
  errorPrefix = "连接地址",
): void {
  let parsed: URL;
  try {
    parsed = new URL(rawUrl);
  } catch {
    throw new UserFacingError(`${errorPrefix}格式无效。`);
  }
  if (parsed.protocol !== "http:" && parsed.protocol !== "https:") {
    throw new UserFacingError(
      `${errorPrefix}仅支持 http:// 或 https:// 协议。`,
    );
  }
}

function isCommandArray(value: unknown): boolean {
  return (
    Array.isArray(value) &&
    value.length > 0 &&
    typeof value[0] === "string" &&
    value[0].trim().length > 0
  );
}

function looksLikeServerSpec(record: Record<string, unknown>): boolean {
  return (
    typeof record.command === "string" ||
    isCommandArray(record.command) ||
    typeof record.url === "string" ||
    typeof record.serverUrl === "string" ||
    typeof record.httpUrl === "string" ||
    Array.isArray(record.args)
  );
}

function slugifyId(name: string): string {
  const cleaned = name
    .trim()
    .toLowerCase()
    .replace(/[^a-z0-9._-]+/g, "-")
    .replace(/^-+|-+$/g, "");
  return cleaned || name.trim();
}

function readOptionalUrlCandidate(value: unknown): string | undefined {
  if (value === undefined || value === null) return undefined;
  if (typeof value !== "string") {
    throw new UserFacingError("JSON 中的连接地址（url）必须是字符串。");
  }
  const trimmed = value.trim();
  return trimmed ? trimmed : undefined;
}

function normalizeServerSpec(raw: Record<string, unknown>): McpServerSpec {
  const rawUrl =
    readOptionalUrlCandidate(raw.url) ??
    readOptionalUrlCandidate(raw.serverUrl) ??
    readOptionalUrlCandidate(raw.httpUrl) ??
    "";

  let rawCommand = "";
  let commandTailArgs: string[] | undefined;
  if (Array.isArray(raw.command)) {
    const commandTokens = toStringArray(raw.command, "command");
    if (commandTokens && commandTokens.length > 0) {
      rawCommand = commandTokens[0].trim();
      if (commandTokens.length > 1) {
        commandTailArgs = commandTokens.slice(1);
      }
    }
  } else if (raw.command !== undefined && raw.command !== null) {
    if (typeof raw.command !== "string") {
      throw new UserFacingError(
        "JSON 中的启动命令（command）必须是字符串或字符串数组。",
      );
    }
    rawCommand = raw.command.trim();
  }

  const transport = normalizeTransport(
    raw.type,
    raw.transport,
    Boolean(rawUrl),
    Boolean(rawCommand),
  );

  const spec: McpServerSpec = { ...raw, type: transport };
  delete spec.serverUrl;
  delete spec.httpUrl;
  delete spec.transport;
  delete spec.http_headers;
  delete spec.environment;

  if (transport === "stdio") {
    if (!rawCommand) {
      throw new UserFacingError("未在 JSON 中找到启动命令（command）。");
    }
    spec.command = rawCommand;
    const explicitArgs = toStringArray(raw.args, "args");
    const args = commandTailArgs
      ? explicitArgs
        ? [...commandTailArgs, ...explicitArgs]
        : commandTailArgs
      : explicitArgs;
    if (args) spec.args = args;
    else delete spec.args;
    if (raw.cwd !== undefined && raw.cwd !== null) {
      if (typeof raw.cwd !== "string") {
        throw new UserFacingError("cwd 必须是字符串。");
      }
      if (raw.cwd.trim()) spec.cwd = raw.cwd.trim();
      else delete spec.cwd;
    } else {
      delete spec.cwd;
    }
    const opencodeEnv = toStringRecord(raw.environment, "environment");
    const directEnv = toStringRecord(raw.env, "env");
    const env =
      directEnv && opencodeEnv
        ? { ...opencodeEnv, ...directEnv }
        : (directEnv ?? opencodeEnv);
    if (env) spec.env = env;
    else delete spec.env;
    delete spec.url;
    delete spec.headers;
    return spec;
  }

  if (!rawUrl) {
    throw new UserFacingError("未在 JSON 中找到远程连接地址（url）。");
  }
  assertHttpOrHttpsUrl(rawUrl, "JSON 中的连接地址");
  spec.url = rawUrl;
  const legacyHeaders = toStringRecord(raw.headers, "headers");
  const httpHeaders = toStringRecord(raw.http_headers, "http_headers");
  const headers =
    httpHeaders && legacyHeaders
      ? { ...legacyHeaders, ...httpHeaders }
      : (httpHeaders ?? legacyHeaders);
  if (headers) spec.headers = headers;
  else delete spec.headers;
  delete spec.command;
  delete spec.args;
  delete spec.cwd;
  delete spec.env;
  return spec;
}

function stripMarkdownCodeFence(input: string): string {
  const trimmed = input.trim();
  if (!trimmed.startsWith("```")) return trimmed;
  const openMatch = trimmed.match(/^```[a-zA-Z0-9_-]*[ \t]*(?:\r?\n|$)/);
  if (!openMatch) return trimmed;
  const rest = trimmed.slice(openMatch[0].length);
  const closeMatch = rest.match(/(?:\r?\n)?```$/);
  if (!closeMatch) return trimmed;
  return rest.slice(0, rest.length - closeMatch[0].length).trim();
}

function stripTrailingCommas(json: string): string {
  let out = "";
  let inString = false;
  let escaped = false;
  for (let i = 0; i < json.length; i += 1) {
    const ch = json[i];
    if (inString) {
      out += ch;
      if (escaped) {
        escaped = false;
      } else if (ch === "\\") {
        escaped = true;
      } else if (ch === '"') {
        inString = false;
      }
      continue;
    }
    if (ch === '"') {
      inString = true;
      out += ch;
      continue;
    }
    if (ch === ",") {
      let lookahead = i + 1;
      while (
        lookahead < json.length &&
        (json[lookahead] === " " ||
          json[lookahead] === "\t" ||
          json[lookahead] === "\r" ||
          json[lookahead] === "\n")
      ) {
        lookahead += 1;
      }
      if (json[lookahead] === "}" || json[lookahead] === "]") {
        continue;
      }
    }
    out += ch;
  }
  return out;
}

function parseJsonOrFragment(input: string): unknown {
  const cleaned = stripMarkdownCodeFence(input);
  if (!cleaned) {
    throw new UserFacingError("请先粘贴 MCP JSON 配置片段。");
  }
  const withoutInnerTrailingCommas = stripTrailingCommas(cleaned);
  const withoutTrailingComma = withoutInnerTrailingCommas.replace(/,\s*$/, "");
  // Try direct JSON parse before wrapping as `{ ... }` so trailing-comma objects
  // like `{ "command": "npx" },` and `{ "mcpServers": { ... } },` parse cleanly.
  for (const candidate of new Set([
    cleaned,
    withoutInnerTrailingCommas,
    withoutTrailingComma,
  ])) {
    try {
      return JSON.parse(candidate);
    } catch {
      // Try next normalization.
    }
  }
  try {
    return JSON.parse(`{${withoutTrailingComma}}`);
  } catch {
    throw new UserFacingError("JSON 格式无效，请检查括号与引号后重试。");
  }
}

export function parseMcpJsonSnippet(input: string): ParsedMcpJsonSnippet {
  const parsed = parseJsonOrFragment(input);
  if (!isPlainObject(parsed)) {
    throw new UserFacingError("请粘贴 JSON 对象格式的服务配置。");
  }

  // Case 1: Standard Claude/Cursor `{ "mcpServers": ... }`, VS Code `{ "servers": ... }`,
  // or OpenCode `{ "mcp": ... }` wrapper objects.
  for (const wrapperKey of ["mcpServers", "servers", "mcp"] as const) {
    if (wrapperKey in parsed) {
      const servers = parsed[wrapperKey];
      if (!isPlainObject(servers)) {
        if (wrapperKey === "mcpServers") {
          throw new UserFacingError(
            "mcpServers 必须是包含服务名称的 JSON 对象。",
          );
        }
        continue;
      }
      const entries = Object.entries(servers).filter(
        ([, value]) => isPlainObject(value) && looksLikeServerSpec(value),
      ) as Array<[string, Record<string, unknown>]>;
      if (entries.length === 0) {
        if (wrapperKey === "mcpServers") {
          throw new UserFacingError("mcpServers 中未找到有效的服务配置。");
        }
        // Allow a single named entry literally keyed "servers" or "mcp" to fall through.
        if (looksLikeServerSpec(servers)) {
          continue;
        }
        throw new UserFacingError(`${wrapperKey} 中未找到有效的服务配置。`);
      }
      const [key, rawSpec] = entries[0];
      return {
        id: slugifyId(key),
        name: key.trim(),
        spec: normalizeServerSpec(rawSpec),
        totalServers: entries.length,
      };
    }
  }

  // Case 2: Bare single server spec { "command": "...", ... } or { "url": "..." }
  if (looksLikeServerSpec(parsed)) {
    return {
      spec: normalizeServerSpec(parsed),
      totalServers: 1,
    };
  }

  // Case 3: Named entry object { "<name>": { "command": ... } }
  const namedEntries = Object.entries(parsed).filter(
    ([, value]) => isPlainObject(value) && looksLikeServerSpec(value),
  ) as Array<[string, Record<string, unknown>]>;
  if (namedEntries.length > 0) {
    const [key, rawSpec] = namedEntries[0];
    return {
      id: slugifyId(key),
      name: key.trim(),
      spec: normalizeServerSpec(rawSpec),
      totalServers: namedEntries.length,
    };
  }

  throw new UserFacingError(
    "未识别到 MCP 服务字段，请粘贴包含 mcpServers、servers、mcp、command 或 url 的 JSON。",
  );
}
