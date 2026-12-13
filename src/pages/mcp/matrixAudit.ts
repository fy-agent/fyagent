import type { McpLaunchPlatform } from "../../shared/features/mcpLaunch";
import type { McpServer, McpServerSpec } from "../../shared/features/types";
import {
  GITEE_READONLY_TOOLS,
  buildCatalogTemplateSpec,
  findCatalogItem,
  type McpCatalogItem,
  type McpInstallField,
  type McpInstallValues,
} from "./catalog";

export type MatrixPermissionPreset = "write" | "read" | "unknown";

type ResolvedPreset = Exclude<MatrixPermissionPreset, "unknown">;

type ArgSlot =
  | { readonly kind: "static"; readonly value: string }
  | {
      readonly kind: "dynamic";
      readonly prefix: string;
      readonly suffix: string;
    };

type ArgsMatcher =
  | { readonly kind: "fixed"; readonly slots: readonly ArgSlot[] }
  | {
      readonly kind: "variadic";
      readonly prefixArgs: readonly string[];
      readonly suffixArgs: readonly string[];
      readonly minMiddle: number;
    };

interface StdioVariant {
  readonly type: "stdio";
  readonly preset: ResolvedPreset;
  readonly command: string;
  readonly args: ArgsMatcher;
  readonly staticEnv: ReadonlyMap<string, string>;
  readonly dynamicEnvKeys: ReadonlySet<string>;
  readonly cwd: string | undefined;
  readonly allowedSpecKeys: ReadonlySet<string>;
}

interface RemoteVariant {
  readonly type: "http" | "sse";
  readonly preset: ResolvedPreset;
  readonly origin: string;
  readonly pathname: string;
  readonly staticQuery: ReadonlyMap<string, string>;
  readonly dynamicQueryKeys: ReadonlySet<string>;
  readonly staticHeaders: ReadonlyMap<string, string>;
  readonly dynamicHeaderKeys: ReadonlySet<string>;
  readonly allowedSpecKeys: ReadonlySet<string>;
}

type CompiledVariant = StdioVariant | RemoteVariant;

interface PresetMode {
  readonly preset: ResolvedPreset;
  readonly selectOverrides: Readonly<Record<string, string>>;
}

const HTTP_HEADER_NAME_RE = /^[!#$%&'*+\-.^_`|~0-9A-Za-z]+$/u;
const GITEE_ENABLED_TOOLS_HEADER = "x-mcp-enabled-tools";
const MAX_OPTIONAL_FIELDS = 4;

const variantCache = new WeakMap<
  McpCatalogItem,
  Map<McpLaunchPlatform, readonly CompiledVariant[]>
>();

function isPlainRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === "object" && value !== null && !Array.isArray(value);
}

function sentinel(tag: "a" | "z" | "y", index: number): string {
  return `${tag}${index}tpl${index}${tag}`;
}

function buildSentinelPairValues(
  fields: readonly McpInstallField[],
  enabledOptionalKeys: ReadonlySet<string>,
  selectOverrides: Readonly<Record<string, string>>,
): {
  valuesA: McpInstallValues;
  valuesB: McpInstallValues;
  sentinelPairs: ReadonlyArray<readonly [string, string]>;
} {
  const valuesA: McpInstallValues = {};
  const valuesB: McpInstallValues = {};
  const sentinelPairs: Array<readonly [string, string]> = [];

  for (const [index, field] of fields.entries()) {
    if (Object.prototype.hasOwnProperty.call(selectOverrides, field.key)) {
      const value = selectOverrides[field.key];
      valuesA[field.key] = value;
      valuesB[field.key] = value;
      continue;
    }

    if (!field.required && !enabledOptionalKeys.has(field.key)) {
      const empty =
        field.type === "multi-select" || field.type === "path" ? [] : "";
      valuesA[field.key] = empty;
      valuesB[field.key] = empty;
      continue;
    }

    const sA = sentinel("a", index);
    const sB = sentinel("z", index);
    sentinelPairs.push([sA, sB]);

    if (field.type === "multi-select") {
      valuesA[field.key] = [sA];
      valuesB[field.key] = [sB];
      continue;
    }

    if (field.type === "path") {
      valuesA[field.key] = [sA];
      valuesB[field.key] = [sB, sentinel("y", index)];
      continue;
    }

    if (field.type === "select") {
      const selected = field.options?.[0]?.value ?? sA;
      valuesA[field.key] = selected;
      valuesB[field.key] = selected;
      continue;
    }

    valuesA[field.key] = sA;
    valuesB[field.key] = sB;
  }

  return { valuesA, valuesB, sentinelPairs };
}

function compileDynamicArgSlot(
  valA: string,
  valB: string,
  sentinelPairs: ReadonlyArray<readonly [string, string]>,
): ArgSlot | null {
  for (const [sA, sB] of sentinelPairs) {
    const idx = valA.indexOf(sA);
    if (idx < 0) continue;
    const prefix = valA.slice(0, idx);
    const suffix = valA.slice(idx + sA.length);
    if (valB === `${prefix}${sB}${suffix}`) {
      return { kind: "dynamic", prefix, suffix };
    }
  }
  return null;
}

function compileArgsMatcher(
  argsA: readonly string[],
  argsB: readonly string[],
  sentinelPairs: ReadonlyArray<readonly [string, string]>,
): ArgsMatcher | null {
  if (argsA.length === argsB.length) {
    const slots: ArgSlot[] = [];
    for (let i = 0; i < argsA.length; i += 1) {
      if (argsA[i] === argsB[i]) {
        slots.push({ kind: "static", value: argsA[i] });
        continue;
      }
      const dynamic = compileDynamicArgSlot(argsA[i], argsB[i], sentinelPairs);
      if (!dynamic) return null;
      slots.push(dynamic);
    }
    return { kind: "fixed", slots };
  }

  if (argsB.length > argsA.length) {
    let prefixLen = 0;
    while (prefixLen < argsA.length && argsA[prefixLen] === argsB[prefixLen]) {
      prefixLen += 1;
    }
    let suffixLen = 0;
    while (
      suffixLen < argsA.length - prefixLen &&
      argsA[argsA.length - 1 - suffixLen] ===
        argsB[argsB.length - 1 - suffixLen]
    ) {
      suffixLen += 1;
    }
    const minMiddle = argsA.length - prefixLen - suffixLen;
    if (minMiddle < 1) return null;
    const middleA = argsA.slice(prefixLen, argsA.length - suffixLen);
    const knownSentinels = new Set(sentinelPairs.map(([sA]) => sA));
    if (!middleA.every((value) => knownSentinels.has(value))) {
      return null;
    }
    return {
      kind: "variadic",
      prefixArgs: argsA.slice(0, prefixLen),
      suffixArgs: suffixLen > 0 ? argsA.slice(argsA.length - suffixLen) : [],
      minMiddle,
    };
  }

  return null;
}

function partitionRecord(
  recordA: Readonly<Record<string, string>> | undefined,
  recordB: Readonly<Record<string, string>> | undefined,
  lowercaseKeys: boolean,
): {
  staticEntries: Map<string, string>;
  dynamicKeys: Set<string>;
} | null {
  const mapA = new Map<string, string>();
  const mapB = new Map<string, string>();

  for (const [rawKey, value] of Object.entries(recordA ?? {})) {
    const key = lowercaseKeys ? rawKey.toLowerCase() : rawKey;
    if (mapA.has(key)) return null;
    mapA.set(key, value);
  }
  for (const [rawKey, value] of Object.entries(recordB ?? {})) {
    const key = lowercaseKeys ? rawKey.toLowerCase() : rawKey;
    if (mapB.has(key)) return null;
    mapB.set(key, value);
  }

  if (mapA.size !== mapB.size) return null;

  const staticEntries = new Map<string, string>();
  const dynamicKeys = new Set<string>();
  for (const [key, valA] of mapA) {
    if (!mapB.has(key)) return null;
    const valB = mapB.get(key);
    if (valA === valB) {
      staticEntries.set(key, valA);
    } else {
      dynamicKeys.add(key);
    }
  }
  return { staticEntries, dynamicKeys };
}

function compileVariant(
  item: McpCatalogItem,
  specA: McpServerSpec,
  specB: McpServerSpec,
  sentinelPairs: ReadonlyArray<readonly [string, string]>,
  preset: ResolvedPreset,
): CompiledVariant | null {
  const typeA =
    specA.type === "http" || specA.type === "sse" ? specA.type : "stdio";
  const typeB =
    specB.type === "http" || specB.type === "sse" ? specB.type : "stdio";
  if (typeA !== typeB) return null;

  if (typeA === "stdio") {
    if (
      typeof specA.command !== "string" ||
      specA.command.length === 0 ||
      specA.command !== specB.command
    ) {
      return null;
    }
    const argsA = specA.args ?? [];
    const argsB = specB.args ?? [];
    const args = compileArgsMatcher(argsA, argsB, sentinelPairs);
    if (!args) return null;
    const env = partitionRecord(specA.env, specB.env, false);
    if (!env) return null;
    if (specA.cwd !== specB.cwd) return null;
    const allowedSpecKeys = new Set(["type", "command", "args", "env"]);
    if (specA.cwd !== undefined) allowedSpecKeys.add("cwd");
    return {
      type: "stdio",
      preset,
      command: specA.command,
      args,
      staticEnv: env.staticEntries,
      dynamicEnvKeys: env.dynamicKeys,
      cwd: specA.cwd,
      allowedSpecKeys,
    };
  }

  if (typeof specA.url !== "string" || typeof specB.url !== "string") {
    return null;
  }
  let urlA: URL;
  let urlB: URL;
  try {
    urlA = new URL(specA.url);
    urlB = new URL(specB.url);
  } catch {
    return null;
  }
  if (urlA.origin !== urlB.origin || urlA.pathname !== urlB.pathname) {
    return null;
  }

  const queryRecordA: Record<string, string> = {};
  const queryRecordB: Record<string, string> = {};
  for (const [key, value] of urlA.searchParams.entries()) {
    if (Object.prototype.hasOwnProperty.call(queryRecordA, key)) return null;
    queryRecordA[key] = value;
  }
  for (const [key, value] of urlB.searchParams.entries()) {
    if (Object.prototype.hasOwnProperty.call(queryRecordB, key)) return null;
    queryRecordB[key] = value;
  }
  const query = partitionRecord(queryRecordA, queryRecordB, false);
  if (!query) return null;

  const headers = partitionRecord(specA.headers, specB.headers, true);
  if (!headers) return null;

  if (item.id === "gitee") {
    if (
      preset === "read" &&
      headers.staticEntries.get(GITEE_ENABLED_TOOLS_HEADER) !==
        GITEE_READONLY_TOOLS
    ) {
      return null;
    }
    if (
      preset === "write" &&
      (headers.staticEntries.has(GITEE_ENABLED_TOOLS_HEADER) ||
        headers.dynamicKeys.has(GITEE_ENABLED_TOOLS_HEADER))
    ) {
      return null;
    }
  }

  return {
    type: typeA,
    preset,
    origin: urlA.origin,
    pathname: urlA.pathname,
    staticQuery: query.staticEntries,
    dynamicQueryKeys: query.dynamicKeys,
    staticHeaders: headers.staticEntries,
    dynamicHeaderKeys: headers.dynamicKeys,
    allowedSpecKeys: new Set(["type", "url", "headers"]),
  };
}

function presetModesFor(item: McpCatalogItem): readonly PresetMode[] {
  if (item.id === "gitee") {
    return [
      { preset: "read", selectOverrides: { access: "readonly" } },
      { preset: "write", selectOverrides: { access: "full" } },
    ];
  }
  if (item.privilege === "read") {
    return [{ preset: "read", selectOverrides: {} }];
  }
  if (item.privilege === "write" || item.privilege === "cloud") {
    return [{ preset: "write", selectOverrides: {} }];
  }
  return [];
}

function getCompiledVariants(
  item: McpCatalogItem,
  platform: McpLaunchPlatform,
): readonly CompiledVariant[] {
  let byPlatform = variantCache.get(item);
  const cached = byPlatform?.get(platform);
  if (cached) return cached;

  const modes = presetModesFor(item);
  const optionalFields = item.fields.filter((field) => !field.required);
  if (modes.length === 0 || optionalFields.length > MAX_OPTIONAL_FIELDS) {
    return [];
  }

  const variants: CompiledVariant[] = [];
  const subsetCount = 1 << optionalFields.length;

  for (const mode of modes) {
    for (let mask = 0; mask < subsetCount; mask += 1) {
      const enabledOptionalKeys = new Set<string>();
      for (let bit = 0; bit < optionalFields.length; bit += 1) {
        if ((mask & (1 << bit)) !== 0) {
          enabledOptionalKeys.add(optionalFields[bit].key);
        }
      }
      const { valuesA, valuesB, sentinelPairs } = buildSentinelPairValues(
        item.fields,
        enabledOptionalKeys,
        mode.selectOverrides,
      );
      try {
        const specA = buildCatalogTemplateSpec(item, platform, valuesA);
        const specB = buildCatalogTemplateSpec(item, platform, valuesB);
        const compiled = compileVariant(
          item,
          specA,
          specB,
          sentinelPairs,
          mode.preset,
        );
        if (compiled) variants.push(compiled);
      } catch {
        // Fail closed for any recipe variant that cannot build templates cleanly.
      }
    }
  }

  if (!byPlatform) {
    byPlatform = new Map();
    variantCache.set(item, byPlatform);
  }
  byPlatform.set(platform, variants);
  return variants;
}

function hasOnlyAllowedSpecKeys(
  spec: Record<string, unknown>,
  allowedSpecKeys: ReadonlySet<string>,
): boolean {
  for (const [key, value] of Object.entries(spec)) {
    if (value === undefined) continue;
    if (!allowedSpecKeys.has(key)) return false;
  }
  return true;
}

function matchesArgs(
  actualArgs: readonly string[],
  matcher: ArgsMatcher,
): boolean {
  if (matcher.kind === "fixed") {
    if (actualArgs.length !== matcher.slots.length) return false;
    for (let i = 0; i < matcher.slots.length; i += 1) {
      const slot = matcher.slots[i];
      const arg = actualArgs[i];
      if (slot.kind === "static") {
        if (arg !== slot.value) return false;
        continue;
      }
      if (!arg.startsWith(slot.prefix) || !arg.endsWith(slot.suffix)) {
        return false;
      }
      const middle = arg.slice(
        slot.prefix.length,
        arg.length - slot.suffix.length,
      );
      if (middle.trim().length === 0) return false;
    }
    return true;
  }

  const { prefixArgs, suffixArgs, minMiddle } = matcher;
  if (actualArgs.length < prefixArgs.length + suffixArgs.length + minMiddle) {
    return false;
  }
  for (let i = 0; i < prefixArgs.length; i += 1) {
    if (actualArgs[i] !== prefixArgs[i]) return false;
  }
  for (let i = 0; i < suffixArgs.length; i += 1) {
    if (actualArgs[actualArgs.length - suffixArgs.length + i] !== suffixArgs[i])
      return false;
  }
  const middleEnd = actualArgs.length - suffixArgs.length;
  for (let i = prefixArgs.length; i < middleEnd; i += 1) {
    const arg = actualArgs[i];
    if (arg.trim().length === 0 || arg.startsWith("-")) return false;
  }
  return true;
}

function matchesEnv(
  rawEnv: unknown,
  staticEnv: ReadonlyMap<string, string>,
  dynamicEnvKeys: ReadonlySet<string>,
): boolean {
  const actualEnv = new Map<string, string>();
  if (rawEnv !== undefined) {
    if (!isPlainRecord(rawEnv)) return false;
    for (const [key, value] of Object.entries(rawEnv)) {
      if (typeof value !== "string") return false;
      actualEnv.set(key, value);
    }
  }

  for (const [key, value] of actualEnv) {
    if (staticEnv.has(key)) {
      if (value !== staticEnv.get(key)) return false;
      continue;
    }
    if (dynamicEnvKeys.has(key)) {
      if (value.trim().length === 0) return false;
      continue;
    }
    return false;
  }

  for (const [key, expected] of staticEnv) {
    if (actualEnv.get(key) !== expected) return false;
  }

  return true;
}

function matchesRemoteUrl(rawUrl: unknown, variant: RemoteVariant): boolean {
  if (typeof rawUrl !== "string" || rawUrl.length === 0) return false;
  if (rawUrl !== rawUrl.trim() || /[\r\n\t]/u.test(rawUrl)) return false;
  if (rawUrl.includes("#")) return false;

  let parsed: URL;
  try {
    parsed = new URL(rawUrl);
  } catch {
    return false;
  }
  if (
    parsed.origin !== variant.origin ||
    parsed.pathname !== variant.pathname
  ) {
    return false;
  }
  if (parsed.username !== "" || parsed.password !== "") return false;

  const queryIndex = rawUrl.indexOf("?");
  const rawBase = queryIndex >= 0 ? rawUrl.slice(0, queryIndex) : rawUrl;
  const schemeSep = rawBase.indexOf("://");
  if (schemeSep < 0) return false;
  const authorityStart = schemeSep + 3;
  const pathStart = rawBase.indexOf("/", authorityStart);
  const authority =
    pathStart >= 0
      ? rawBase.slice(authorityStart, pathStart)
      : rawBase.slice(authorityStart);
  if (authority.includes("@")) return false;
  if (/\\|\/\.{1,2}(?:\/|$)/u.test(rawBase)) return false;

  const allowsQuery =
    variant.staticQuery.size > 0 || variant.dynamicQueryKeys.size > 0;
  if (!allowsQuery) {
    return queryIndex < 0;
  }

  const seenQuery = new Map<string, string>();
  if (queryIndex >= 0) {
    const rawQuery = rawUrl.slice(queryIndex + 1);
    if (rawQuery.length === 0) return false;
    for (const segment of rawQuery.split("&")) {
      if (segment.length === 0 || segment.indexOf("=") <= 0) return false;
    }
    for (const [key, value] of parsed.searchParams.entries()) {
      if (seenQuery.has(key)) return false;
      if (variant.staticQuery.has(key)) {
        if (value !== variant.staticQuery.get(key)) return false;
      } else if (variant.dynamicQueryKeys.has(key)) {
        if (value.trim().length === 0) return false;
      } else {
        return false;
      }
      seenQuery.set(key, value);
    }
  }

  for (const [key, expected] of variant.staticQuery) {
    if (seenQuery.get(key) !== expected) return false;
  }

  return true;
}

function matchesHeaders(
  rawHeaders: unknown,
  staticHeaders: ReadonlyMap<string, string>,
  dynamicHeaderKeys: ReadonlySet<string>,
): boolean {
  const actualHeaders = new Map<string, string>();
  if (rawHeaders !== undefined) {
    if (!isPlainRecord(rawHeaders)) return false;
    for (const [rawName, value] of Object.entries(rawHeaders)) {
      if (typeof value !== "string" || /[\r\n]/u.test(value)) return false;
      if (!HTTP_HEADER_NAME_RE.test(rawName)) return false;
      const normalized = rawName.toLowerCase();
      if (actualHeaders.has(normalized)) return false;
      actualHeaders.set(normalized, value);
    }
  }

  for (const [key, value] of actualHeaders) {
    if (staticHeaders.has(key)) {
      if (value !== staticHeaders.get(key)) return false;
      continue;
    }
    if (dynamicHeaderKeys.has(key)) {
      if (value.trim().length === 0) return false;
      continue;
    }
    return false;
  }

  for (const [key, expected] of staticHeaders) {
    if (actualHeaders.get(key) !== expected) return false;
  }

  return true;
}

function matchesVariant(
  spec: Record<string, unknown>,
  actualType: "stdio" | "http" | "sse",
  variant: CompiledVariant,
): boolean {
  if (actualType !== variant.type) return false;
  if (!hasOnlyAllowedSpecKeys(spec, variant.allowedSpecKeys)) return false;

  if (variant.type === "stdio") {
    if (typeof spec.command !== "string" || spec.command !== variant.command) {
      return false;
    }
    if (spec.cwd !== variant.cwd) return false;
    if (spec.args !== undefined && !Array.isArray(spec.args)) return false;
    const actualArgs = (spec.args ?? []) as unknown[];
    if (!actualArgs.every((arg): arg is string => typeof arg === "string")) {
      return false;
    }
    if (!matchesArgs(actualArgs, variant.args)) return false;
    return matchesEnv(spec.env, variant.staticEnv, variant.dynamicEnvKeys);
  }

  if (!matchesRemoteUrl(spec.url, variant)) return false;
  return matchesHeaders(
    spec.headers,
    variant.staticHeaders,
    variant.dynamicHeaderKeys,
  );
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
    !isPlainRecord(server) ||
    typeof server.id !== "string" ||
    !isPlainRecord(server.server)
  ) {
    return "unknown";
  }

  const item = findCatalogItem(server.id);
  if (!item || !item.installable || !item.privilege) {
    return "unknown";
  }

  const spec = server.server;
  const rawType = spec.type;
  if (
    rawType !== undefined &&
    rawType !== "stdio" &&
    rawType !== "http" &&
    rawType !== "sse"
  ) {
    return "unknown";
  }
  const actualType: "stdio" | "http" | "sse" = rawType ?? "stdio";

  const variants = getCompiledVariants(item, platform);
  for (const variant of variants) {
    if (matchesVariant(spec, actualType, variant)) {
      return variant.preset;
    }
  }

  return "unknown";
}
