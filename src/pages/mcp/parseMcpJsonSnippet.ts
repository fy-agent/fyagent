import { UserFacingError } from "../../shared/features/helpers";
import type { McpServerSpec } from "../../shared/features/types";

export interface ParsedMcpJsonSnippet {
  id?: string;
  name?: string;
  spec: McpServerSpec;
  /** Own fields that the quick form cannot show for this transport. */
  extraKeys: string[];
  totalServers: number;
}

// The quick form renders and owns exactly these fields per transport.
const QUICK_STDIO_FIELDS: readonly string[] = [
  "type",
  "command",
  "args",
  "cwd",
  "env",
];
const QUICK_REMOTE_FIELDS: readonly string[] = ["type", "url", "headers"];

export function inferMcpQuickTransport(
  spec: McpServerSpec,
): "stdio" | "http" | "sse" {
  const explicit = parseExplicitTransport(spec.type);
  if (explicit) return explicit;
  if (
    typeof spec.type === "string" &&
    spec.type.trim().toLowerCase() === "remote"
  ) {
    return "http";
  }
  if (spec.type === undefined) {
    const hasUrl = typeof spec.url === "string" && spec.url.trim().length > 0;
    const hasCommand =
      typeof spec.command === "string"
        ? spec.command.trim().length > 0
        : spec.command !== undefined;
    if (hasUrl && !hasCommand) return "http";
  }
  return "stdio";
}

function quickFields(spec: McpServerSpec): readonly string[] {
  return inferMcpQuickTransport(spec) === "stdio"
    ? QUICK_STDIO_FIELDS
    : QUICK_REMOTE_FIELDS;
}

/** Own fields, in source order, that quick mode would hide or drop. */
export function findMcpExtraKeys(spec: McpServerSpec): string[] {
  const allowed = quickFields(spec);
  return Object.keys(spec).filter(
    (key) => spec[key] !== undefined && !allowed.includes(key),
  );
}

/** Keep only the fields the quick form shows for the spec's transport. */
export function pickMcpQuickFields(spec: McpServerSpec): McpServerSpec {
  const allowed = quickFields(spec);
  const result: McpServerSpec = {};
  for (const key of Object.keys(spec)) {
    if (spec[key] !== undefined && allowed.includes(key)) {
      result[key] = spec[key];
    }
  }
  return result;
}

function isPlainObject(value: unknown): value is Record<string, unknown> {
  return Boolean(value) && typeof value === "object" && !Array.isArray(value);
}

function isScalar(value: unknown) {
  return (
    (typeof value === "string" && !value.includes("\0")) ||
    Number.isFinite(value) ||
    typeof value === "boolean"
  );
}

function toStringRecord(
  value: unknown,
  fieldName: string,
): Record<string, string> | undefined {
  if (value === undefined) return undefined;
  if (!isPlainObject(value)) {
    throw new UserFacingError(`${fieldName} 必须是键值对对象。`);
  }
  const entries: Array<readonly [string, string]> = [];
  for (const [key, item] of Object.entries(value)) {
    if (!key.trim() || key.includes("\0") || !isScalar(item)) {
      throw new UserFacingError(
        `${fieldName} 中第 ${entries.length + 1} 项的值格式无效，仅支持字符串、数字或布尔值。`,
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
  if (value === undefined) return undefined;
  if (!Array.isArray(value)) {
    throw new UserFacingError(`${fieldName} 必须是数组格式。`);
  }
  const items: string[] = [];
  for (const [index, item] of value.entries()) {
    if (!isScalar(item)) {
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
  const type = parseExplicitTransport(rawType);
  const transport = parseExplicitTransport(rawTransport);
  const remote =
    typeof rawType === "string" && rawType.trim().toLowerCase() === "remote";
  if (
    (rawType !== undefined && !type && !remote) ||
    (rawTransport !== undefined && !transport) ||
    (type && transport && type !== transport) ||
    (remote && transport === "stdio")
  ) {
    throw new UserFacingError("传输类型无效，请检查 type 和 transport。");
  }
  const result = type ?? transport ?? (remote || hasUrl ? "http" : "stdio");
  if ((result === "stdio" && hasUrl) || (result !== "stdio" && hasCommand)) {
    throw new UserFacingError(
      "请为每个服务只填写启动命令或远程地址，并检查传输类型。",
    );
  }
  return result;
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
  if (value === undefined) return undefined;
  if (typeof value !== "string") {
    throw new UserFacingError("JSON 中的连接地址（url）必须是字符串。");
  }
  const trimmed = value.trim();
  return trimmed ? trimmed : undefined;
}

function normalizeServerSpec(raw: Record<string, unknown>): McpServerSpec {
  const urls = [raw.url, raw.serverUrl, raw.httpUrl]
    .map(readOptionalUrlCandidate)
    .filter(Boolean);
  if (new Set(urls).size > 1)
    throw new UserFacingError("同一服务有多个不同的连接地址，请只保留一个。");
  const rawUrl = urls[0] ?? "";

  let rawCommand = "";
  let commandTailArgs: string[] | undefined;
  if (Array.isArray(raw.command)) {
    if (!isCommandArray(raw.command))
      throw new UserFacingError("请在 command 数组的第一项填写启动命令。");
    const commandTokens = toStringArray(raw.command, "command");
    if (commandTokens && commandTokens.length > 0) {
      rawCommand = commandTokens[0].trim();
      if (commandTokens.length > 1) {
        commandTailArgs = commandTokens.slice(1);
      }
    }
  } else if (raw.command !== undefined) {
    if (typeof raw.command !== "string") {
      throw new UserFacingError(
        "JSON 中的启动命令（command）必须是字符串或字符串数组。",
      );
    }
    rawCommand = raw.command.trim();
  }

  if (rawCommand.includes("\0") || rawUrl.includes("\0"))
    throw new UserFacingError("启动命令或连接地址包含无效字符。");
  const transport = normalizeTransport(
    raw.type,
    raw.transport,
    Boolean(rawUrl),
    Boolean(rawCommand),
  );

  const explicitArgs = toStringArray(raw.args, "args");
  const opencodeEnv = toStringRecord(raw.environment, "environment");
  const directEnv = toStringRecord(raw.env, "env");
  const legacyHeaders = toStringRecord(raw.headers, "headers");
  const httpHeaders = toStringRecord(raw.http_headers, "http_headers");
  if (transport !== "stdio" && explicitArgs)
    throw new UserFacingError("远程服务不支持启动参数，请检查 args。");
  if (raw.cwd !== undefined && typeof raw.cwd !== "string")
    throw new UserFacingError("cwd 必须是字符串。");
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
    const args = commandTailArgs
      ? explicitArgs
        ? [...commandTailArgs, ...explicitArgs]
        : commandTailArgs
      : explicitArgs;
    if (args) spec.args = args;
    else delete spec.args;
    if (raw.cwd?.trim()) spec.cwd = raw.cwd.trim();
    else delete spec.cwd;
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

// JSON.parse keeps only the last repeated key. Inspect the already-valid JSON
// tokens as well, so escaped equivalents and nested objects are checked by scope.
function rejectDuplicateKeys(json: string) {
  const scopes: Set<string>[] = [];
  for (const [token, key] of json.matchAll(/("(?:[^"\\]|\\.)*")\s*:?|[{}]/g)) {
    if (token === "{") scopes.push(new Set());
    else if (token === "}") scopes.pop();
    else if (token.endsWith(":")) {
      const name: string = JSON.parse(key);
      const scope = scopes[scopes.length - 1];
      if (scope.has(name))
        throw new UserFacingError("有重名的服务或字段，请检查后重试。");
      scope.add(name);
    }
  }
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
    `{${withoutTrailingComma}}`,
  ])) {
    let parsed: unknown;
    try {
      parsed = JSON.parse(candidate);
    } catch {
      continue;
    }
    rejectDuplicateKeys(candidate);
    return parsed;
  }
  throw new UserFacingError("JSON 格式无效，请检查括号与引号后重试。");
}

function namedServers(entries: [string, unknown][]): ParsedMcpJsonSnippet[] {
  if (!entries.length) throw new UserFacingError("未找到有效的 MCP 服务配置。");
  const ids = new Set<string>();
  return entries.map(([key, value]) => {
    const id = slugifyId(key);
    if (!id || !isPlainObject(value) || !looksLikeServerSpec(value)) {
      throw new UserFacingError("请检查每个服务的名称、启动命令或连接地址。");
    }
    if (ids.has(id) || ["__proto__", "constructor", "prototype"].includes(id)) {
      throw new UserFacingError("服务名称重复或不可用，请更名后重试。");
    }
    ids.add(id);
    const spec = normalizeServerSpec(value);
    return {
      id,
      name: key.trim(),
      spec,
      extraKeys: findMcpExtraKeys(spec),
      totalServers: entries.length,
    };
  });
}

export function parseMcpJsonSnippets(input: string): ParsedMcpJsonSnippet[] {
  const parsed = parseJsonOrFragment(input);
  if (!isPlainObject(parsed)) {
    throw new UserFacingError("请粘贴 JSON 对象格式的服务配置。");
  }
  if (looksLikeServerSpec(parsed)) {
    if (Object.prototype.hasOwnProperty.call(parsed, "mcpServers"))
      throw new UserFacingError("请分开粘贴单个服务和服务列表。");
    const spec = normalizeServerSpec(parsed);
    return [{ spec, extraKeys: findMcpExtraKeys(spec), totalServers: 1 }];
  }
  const wrappers = ["mcpServers", "servers", "mcp"].filter((key) =>
    Object.prototype.hasOwnProperty.call(parsed, key),
  );
  if (wrappers.length > 1)
    throw new UserFacingError("请一次粘贴一个服务列表。");
  if (!wrappers.length) return namedServers(Object.entries(parsed));
  const wrapper = wrappers[0];
  const servers = parsed[wrapper];
  if (!isPlainObject(servers))
    throw new UserFacingError("请用 JSON 对象填写服务列表。");
  if (wrapper === "mcpServers") return namedServers(Object.entries(servers));
  if (looksLikeServerSpec(servers)) return namedServers(Object.entries(parsed));
  return namedServers(
    Object.entries(servers).filter(
      ([key, value]) =>
        !(
          (key === "meta" || key === "_meta") &&
          isPlainObject(value) &&
          !looksLikeServerSpec(value)
        ),
    ),
  );
}

export function parseMcpJsonSnippet(input: string): ParsedMcpJsonSnippet {
  const parsed = parseMcpJsonSnippets(input);
  if (parsed.length !== 1)
    throw new UserFacingError("请在粘贴区选择要添加的服务。");
  return parsed[0];
}
