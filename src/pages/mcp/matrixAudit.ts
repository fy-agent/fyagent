import type { McpLaunchPlatform } from "../../shared/features/mcpLaunch";
import type { McpServer, McpServerSpec } from "../../shared/features/types";
import {
  GITEE_READONLY_TOOLS,
  buildCatalogTemplateSpec,
  findCatalogItem,
  type McpCatalogItem,
  type McpInstallValues,
} from "./catalog";

export type MatrixPermissionPreset = "write" | "read" | "unknown";

type ResolvedPreset = Exclude<MatrixPermissionPreset, "unknown">;
type SpecType = "stdio" | "http" | "sse";

const SLOT = "__fyagent_tpl_slot__";
const PATH_SLOT = "__fyagent_tpl_path__";
const HEADER_NAME_RE = /^[!#$%&'*+\-.^_`|~0-9A-Za-z]+$/u;
const URL_AUTHORITY_RE = /^[^/:]+:\/\/[^/@]+(?:\/|$)/u;
const URL_TRAVERSAL_RE = /\\|\/\.{1,2}(?:\/|$)/u;
const GITEE_TOOLS_HEADER = "x-mcp-enabled-tools";
const STDIO_KEYS = new Set(["type", "command", "args", "env", "cwd"]);
const REMOTE_KEYS = new Set(["type", "url", "headers"]);
const PLATFORMS = new Set<unknown>(["macos", "windows", "unknown"]);
const MAX_OPTIONAL_FIELDS = 4;

const isRecord = (v: unknown): v is Record<string, unknown> =>
  typeof v === "object" && v !== null && !Array.isArray(v);

const parseSpecType = (raw: unknown): SpecType | null =>
  raw === undefined || raw === "stdio"
    ? "stdio"
    : raw === "http" || raw === "sse"
      ? raw
      : null;

const hasOnlyKeys = (
  record: Record<string, unknown>,
  allowed: ReadonlySet<string>,
): boolean =>
  Object.entries(record).every(
    ([key, value]) => value === undefined || allowed.has(key),
  );

function parseMap(raw: unknown, asHeaders = false): Map<string, string> | null {
  if (raw === undefined) return new Map();
  const entries =
    raw instanceof URLSearchParams
      ? raw.entries()
      : isRecord(raw)
        ? Object.entries(raw)
        : null;
  if (!entries) return null;

  const map = new Map<string, string>();
  for (const [rawKey, value] of entries) {
    if (typeof value !== "string") return null;
    if (asHeaders && (/[\r\n]/u.test(value) || !HEADER_NAME_RE.test(rawKey))) {
      return null;
    }
    const key = asHeaders ? rawKey.toLowerCase() : rawKey;
    if (map.has(key)) return null;
    map.set(key, value);
  }
  return map;
}

function matchesMap(
  actual: ReadonlyMap<string, string> | null,
  template: ReadonlyMap<string, string> | null,
): boolean {
  if (!actual || !template) return false;
  for (const key of actual.keys()) {
    if (!template.has(key)) return false;
  }
  for (const [key, tplVal] of template) {
    const val = actual.get(key);
    const dynamic = tplVal.includes(SLOT) || tplVal.includes(PATH_SLOT);
    if (dynamic ? val !== undefined && val.trim() === "" : val !== tplVal) {
      return false;
    }
  }
  return true;
}

function matchesArg(actual: string, tpl: string): boolean {
  if (tpl.includes(PATH_SLOT)) return false;
  const idx = tpl.indexOf(SLOT);
  if (idx < 0) return actual === tpl;
  if (tpl.lastIndexOf(SLOT) !== idx) return false;
  const prefix = tpl.slice(0, idx);
  const suffix = tpl.slice(idx + SLOT.length);
  return (
    actual.startsWith(prefix) &&
    actual.endsWith(suffix) &&
    actual.slice(prefix.length, actual.length - suffix.length).trim() !== ""
  );
}

function matchesArgs(
  actual: readonly string[],
  tplArgs: readonly string[],
): boolean {
  const pathIdx = tplArgs.indexOf(PATH_SLOT);
  if (pathIdx < 0) {
    return (
      actual.length === tplArgs.length &&
      tplArgs.every((tpl, i) => matchesArg(actual[i], tpl))
    );
  }
  if (
    tplArgs.lastIndexOf(PATH_SLOT) !== pathIdx ||
    actual.length < tplArgs.length
  ) {
    return false;
  }
  const tail = actual.length - (tplArgs.length - pathIdx - 1);
  return (
    tplArgs.slice(0, pathIdx).every((tpl, i) => matchesArg(actual[i], tpl)) &&
    tplArgs
      .slice(pathIdx + 1)
      .every((tpl, i) => matchesArg(actual[tail + i], tpl)) &&
    actual
      .slice(pathIdx, tail)
      .every((arg) => arg.trim() !== "" && !arg.startsWith("-"))
  );
}

function matchesStdio(
  spec: Record<string, unknown>,
  tpl: McpServerSpec,
): boolean {
  const args = spec.args ?? [];
  return (
    Boolean(tpl.command) &&
    spec.command === tpl.command &&
    spec.cwd === tpl.cwd &&
    Array.isArray(args) &&
    args.every((arg): arg is string => typeof arg === "string") &&
    matchesArgs(args, tpl.args ?? []) &&
    matchesMap(parseMap(spec.env), parseMap(tpl.env))
  );
}

function matchesRemote(
  spec: Record<string, unknown>,
  tpl: McpServerSpec,
  itemId: string,
  preset: ResolvedPreset,
): boolean {
  const rawUrl = spec.url;
  if (
    typeof rawUrl !== "string" ||
    typeof tpl.url !== "string" ||
    rawUrl !== rawUrl.trim() ||
    /[\r\n\t#]/u.test(rawUrl)
  ) {
    return false;
  }
  const qIdx = rawUrl.indexOf("?");
  const base = qIdx >= 0 ? rawUrl.slice(0, qIdx) : rawUrl;
  if (!URL_AUTHORITY_RE.test(base) || URL_TRAVERSAL_RE.test(base)) return false;

  const actualUrl = new URL(rawUrl);
  const tplUrl = new URL(tpl.url);
  if (
    actualUrl.origin !== tplUrl.origin ||
    actualUrl.pathname !== tplUrl.pathname
  ) {
    return false;
  }

  const tplQuery = parseMap(tplUrl.searchParams);
  const rawQuery = qIdx >= 0 ? rawUrl.slice(qIdx + 1) : null;
  if (
    !tplQuery ||
    (rawQuery !== null &&
      (tplQuery.size === 0 ||
        rawQuery.split("&").some((seg) => seg.indexOf("=") <= 0))) ||
    !matchesMap(parseMap(actualUrl.searchParams), tplQuery)
  ) {
    return false;
  }

  const tplHeaders = parseMap(tpl.headers, true);
  if (
    !tplHeaders ||
    (itemId === "gitee" &&
      tplHeaders.get(GITEE_TOOLS_HEADER) !==
        (preset === "read" ? GITEE_READONLY_TOOLS : undefined))
  ) {
    return false;
  }
  return matchesMap(parseMap(spec.headers, true), tplHeaders);
}

function buildTemplate(
  item: McpCatalogItem,
  platform: McpLaunchPlatform,
  fixed: Readonly<Record<string, string>>,
  optionalMask: number,
): McpServerSpec {
  const overrides: McpInstallValues = {};
  let optBit = 0;
  for (const field of item.fields) {
    if (Object.prototype.hasOwnProperty.call(fixed, field.key)) {
      overrides[field.key] = fixed[field.key];
    } else if (!field.required && (optionalMask & (1 << optBit++)) === 0) {
      overrides[field.key] =
        field.type === "multi-select" || field.type === "path" ? [] : "";
    } else if (field.type === "path") {
      overrides[field.key] = [PATH_SLOT];
    } else if (field.type === "multi-select") {
      overrides[field.key] = [SLOT];
    } else if (field.type !== "select") {
      overrides[field.key] = SLOT;
    }
  }
  return buildCatalogTemplateSpec(item, platform, overrides);
}

/**
 * Projects an installed MCP server onto its curated catalog permission preset.
 * Purely classifies unmodified catalog recipes; never grants permissions,
 * reads runtime state, or infers capabilities from bindings or metadata.
 */
export function matrixPermissionPreset(
  server: McpServer,
  platform: McpLaunchPlatform,
): MatrixPermissionPreset {
  if (
    !isRecord(server) ||
    typeof server.id !== "string" ||
    !isRecord(server.server) ||
    !PLATFORMS.has(platform)
  ) {
    return "unknown";
  }

  const item = findCatalogItem(server.id);
  const actualType = parseSpecType(server.server.type);
  if (!item || !item.installable || !actualType) return "unknown";

  const modes: ReadonlyArray<
    readonly [ResolvedPreset, Readonly<Record<string, string>>]
  > =
    item.id === "gitee"
      ? [
          ["read", { access: "readonly" }],
          ["write", { access: "full" }],
        ]
      : item.privilege === "read"
        ? [["read", {}]]
        : item.privilege === "write" || item.privilege === "cloud"
          ? [["write", {}]]
          : [];

  for (const [preset, fixed] of modes) {
    const optionalCount = item.fields.filter(
      (f) => !f.required && !Object.prototype.hasOwnProperty.call(fixed, f.key),
    ).length;
    if (optionalCount > MAX_OPTIONAL_FIELDS) return "unknown";

    for (let mask = 0; mask < 1 << optionalCount; mask += 1) {
      try {
        const tpl = buildTemplate(item, platform, fixed, mask);
        const tplType = parseSpecType(tpl.type);
        const keys = tplType === "stdio" ? STDIO_KEYS : REMOTE_KEYS;
        if (
          actualType !== tplType ||
          !hasOnlyKeys(server.server, keys) ||
          !hasOnlyKeys(tpl, keys)
        ) {
          continue;
        }
        const matched =
          tplType === "stdio"
            ? matchesStdio(server.server, tpl)
            : matchesRemote(server.server, tpl, item.id, preset);
        if (matched) return preset;
      } catch {
        // Fail closed for invalid URLs or recipes that cannot build templates cleanly.
      }
    }
  }

  return "unknown";
}
