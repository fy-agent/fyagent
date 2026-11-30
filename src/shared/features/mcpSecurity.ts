export const REDACTED_SECRET = "••••••";

const SENSITIVE_QUERY_KEYS = new Set([
  "key",
  "ak",
  "api_key",
  "apikey",
  "api-key",
  "token",
  "access_token",
  "access-token",
  "secret",
  "secretkey",
  "secret_key",
  "secret-key",
  "password",
  "authorization",
  "proxy-authorization",
  "cookie",
  "auth",
  "pat",
  "sas",
  "client_secret",
  "client-secret",
  "app_secret",
  "app-secret",
]);

const SENSITIVE_ARG_FLAGS = new Set([
  "-s",
  "--secret",
  "--app-secret",
  "--client-secret",
  "--token",
  "--api-key",
  "--apikey",
  "--key",
  "--password",
  "--passwd",
  "--passphrase",
  "--pat",
  "--access-token",
  "--authorization",
]);

function containsCredential(value: string): boolean {
  return (
    /\b(?:sk[-_]|gh[pousr]_|github_pat_|eyJ)[A-Za-z0-9_.-]+/.test(value) ||
    /\bBearer\s+/i.test(value)
  );
}

function normalizeFlag(value: string): string {
  return value.trim().replace(/[_-]/g, "").toLowerCase();
}

function decodeUrlPart(value: string): string {
  return new URLSearchParams(`v=${value.replace(/&/g, "%26")}`).get("v") ?? "";
}

function isSensitiveHeaderName(name: string): boolean {
  const normalized = normalizeFlag(name);
  return (
    isSensitiveQueryKey(name) ||
    /^(?:proxy)?authorization$|^(?:set)?cookie$|^auth$|^xauth/.test(normalized)
  );
}

export function isSensitiveQueryKey(key: string): boolean {
  return (
    [...SENSITIVE_QUERY_KEYS].some(
      (candidate) => normalizeFlag(candidate) === normalizeFlag(key),
    ) ||
    /[_-](?:pass|pwd|creds|pat)$/i.test(key.trim()) ||
    /(?:token|key|passphrase|sig|signature|hmac)$/.test(normalizeFlag(key)) ||
    /(?:secret|password|passwd|credential|privatekey|bearertoken|signature)/.test(
      normalizeFlag(key),
    )
  );
}

export function isSensitiveArgFlag(flag: string): boolean {
  return (
    SENSITIVE_ARG_FLAGS.has(flag.trim().toLowerCase()) ||
    (flag.startsWith("--") && isSensitiveHeaderName(flag.slice(2)))
  );
}

export function mcpUrlSearchToken(url: string): string {
  try {
    const parsed = new URL(url);
    return `${parsed.origin}${parsed.pathname}`;
  } catch {
    return url.split(/[?#]/, 1)[0] ?? url;
  }
}

const MAX_NESTED_URL_DEPTH = 4;

function inspectParameterList(paramList: string, depth: number): boolean {
  for (const entry of paramList.split("&")) {
    const eq = entry.indexOf("=");
    if (eq <= 0) continue;
    const key = decodeUrlPart(entry.slice(0, eq));
    const rawVal = entry.slice(eq + 1);
    if (rawVal === REDACTED_SECRET) continue;
    if (isSensitiveHeaderName(key)) return true;
    const decodedVal = decodeUrlPart(rawVal);
    if (decodedVal !== rawVal || /[?&#=]|\/\/|^\//.test(decodedVal)) {
      if (hasEmbeddedSensitiveUrl(decodedVal, depth + 1)) return true;
    }
  }
  return false;
}

function hasEmbeddedSensitiveUrl(value: string, depth = 0): boolean {
  if (depth >= MAX_NESTED_URL_DEPTH) return true;
  let current = value;
  for (let round = 0; ; round += 1) {
    if (containsCredential(current)) return true;
    if (/\/\/[^/?#]*@/.test(current)) return true;

    const hashIdx = current.indexOf("#");
    const beforeHash = hashIdx >= 0 ? current.slice(0, hashIdx) : current;
    const hashPart = hashIdx >= 0 ? current.slice(hashIdx + 1) : null;

    const queryIdx = beforeHash.indexOf("?");
    if (queryIdx >= 0) {
      if (inspectParameterList(beforeHash.slice(queryIdx + 1), depth)) {
        return true;
      }
    } else if (beforeHash.includes("=")) {
      if (inspectParameterList(beforeHash, depth)) {
        return true;
      }
    }

    if (hashPart !== null && hashPart.length > 0) {
      const firstEq = hashPart.indexOf("=");
      const firstQ = hashPart.indexOf("?");
      const hashParams =
        firstQ >= 0 && (firstEq < 0 || firstQ < firstEq)
          ? hashPart.slice(firstQ + 1)
          : hashPart;
      if (inspectParameterList(hashParams, depth)) {
        return true;
      }
    }

    const decoded = decodeUrlPart(current);
    if (decoded === current) return false;
    if (round >= MAX_NESTED_URL_DEPTH) return true;
    current = decoded;
  }
}

function redactMcpUrlParameters(value: string): string {
  return value.replace(
    /([?&#])([^=?&#]+)=([^&#]*)/g,
    (pair, separator: string, key: string, parameter: string) =>
      isSensitiveHeaderName(decodeUrlPart(key)) ||
      hasEmbeddedSensitiveUrl(decodeUrlPart(parameter))
        ? `${separator}${key}=${REDACTED_SECRET}`
        : pair,
  );
}

function redactMcpFragmentToken(token: string): string {
  const eq = token.indexOf("=");
  const q = token.indexOf("?");
  if (q >= 0 && (eq < 0 || q < eq)) {
    const prefix = token.slice(0, q);
    const rest = token.slice(q + 1);
    const safePrefix = hasEmbeddedSensitiveUrl(decodeUrlPart(prefix), 0)
      ? REDACTED_SECRET
      : prefix;
    return `${safePrefix}?${redactMcpFragmentToken(rest)}`;
  }
  if (eq > 0) {
    const key = token.slice(0, eq);
    const value = token.slice(eq + 1);
    const decodedKey = decodeUrlPart(key);
    if (hasEmbeddedSensitiveUrl(decodedKey, 0)) {
      return REDACTED_SECRET;
    }
    if (value === REDACTED_SECRET) return token;
    return isSensitiveHeaderName(decodedKey) ||
      hasEmbeddedSensitiveUrl(decodeUrlPart(value), 0)
      ? `${key}=${REDACTED_SECRET}`
      : token;
  }
  return hasEmbeddedSensitiveUrl(decodeUrlPart(token), 0)
    ? REDACTED_SECRET
    : token;
}

function redactMcpFragment(hash: string): string {
  if (!hash || hash === "#") return hash;
  return `#${hash.slice(1).split("&").map(redactMcpFragmentToken).join("&")}`;
}

export function redactMcpUrl(url: string): string {
  try {
    const parsed = new URL(url);
    const pairs = [...parsed.searchParams.entries()];
    const path = parsed.pathname
      .split("/")
      .map((segment) =>
        hasEmbeddedSensitiveUrl(decodeUrlPart(segment))
          ? REDACTED_SECRET
          : segment,
      )
      .join("/");
    const fragment = redactMcpFragment(parsed.hash);
    if (pairs.length === 0) {
      return `${parsed.origin}${path}${fragment}`;
    }
    const query = pairs
      .map(([key, value]) => {
        if (hasEmbeddedSensitiveUrl(key)) return REDACTED_SECRET;
        const encodedValue =
          isSensitiveHeaderName(key) || hasEmbeddedSensitiveUrl(value)
            ? REDACTED_SECRET
            : encodeURIComponent(value);
        return `${encodeURIComponent(key)}=${encodedValue}`;
      })
      .join("&");
    return `${parsed.origin}${path}?${query}${fragment}`;
  } catch {
    const masked = redactMcpUrlParameters(url.replace(/(\/\/)[^/?#]*@/g, "$1"));
    return containsCredential(decodeUrlPart(masked)) ? REDACTED_SECRET : masked;
  }
}

export function redactMcpArgs(args: readonly string[]): string[] {
  const redacted: string[] = [];
  for (let index = 0; index < args.length; index += 1) {
    const argument = args[index];
    const headerPrefix = argument.startsWith("--header=")
      ? "--header="
      : argument.startsWith("-H")
        ? "-H"
        : "";
    const header = /^\s*([^:=]+)\s*([:=])/.exec(
      argument.slice(headerPrefix.length),
    );
    if (header && isSensitiveHeaderName(header[1])) {
      redacted.push(
        `${headerPrefix}${header[1]}${header[2]}${REDACTED_SECRET}`,
      );
      continue;
    }
    const separator = argument.indexOf("=");
    if (
      separator > 0 &&
      (isSensitiveArgFlag(argument.slice(0, separator)) ||
        isSensitiveQueryKey(argument.slice(0, separator)))
    ) {
      redacted.push(`${argument.slice(0, separator)}=${REDACTED_SECRET}`);
      continue;
    }
    if (
      /^(?:sk[-_]|gh[pousr]_|github_pat_|eyJ)[A-Za-z0-9_.-]+/.test(argument) ||
      /\bBearer\s+/i.test(argument)
    ) {
      redacted.push(REDACTED_SECRET);
      continue;
    }
    if (argument.includes("://")) {
      redacted.push(redactMcpUrl(argument));
      continue;
    }
    redacted.push(argument);
    if (isSensitiveArgFlag(argument) && index + 1 < args.length) {
      redacted.push(REDACTED_SECRET);
      index += 1;
    }
  }
  return redacted;
}

function normalizeStdioCommand(
  command: string | undefined,
  args: readonly string[],
): string {
  if (command === "cmd" && args.includes("npx")) return "npx";
  return command ?? "";
}

function extractLaunchPackage(
  command: string | undefined,
  args: readonly string[],
): string {
  if (command === "uvx") return args[0] ?? "";
  const skipIndex = args.indexOf("-y");
  if (skipIndex >= 0) return args[skipIndex + 1] ?? "";
  return args.find((argument) => argument.startsWith("@")) ?? args[0] ?? "";
}

export function mcpRecipeIdentity(spec: {
  type?: string;
  command?: string;
  args?: string[];
  url?: string;
}): string {
  const type =
    spec.type === "http" || spec.type === "sse" ? spec.type : "stdio";
  if (type !== "stdio") {
    return JSON.stringify({
      type,
      url: spec.url ? mcpUrlSearchToken(spec.url) : "",
    });
  }
  const args = spec.args ?? [];
  return JSON.stringify({
    type: "stdio",
    command: normalizeStdioCommand(spec.command, args),
    packageName: extractLaunchPackage(spec.command, args),
  });
}

export function redactMcpHeaders(
  headers: Record<string, string>,
): Record<string, string> {
  return Object.fromEntries(
    Object.entries(headers).map(([name, value]) => [
      name,
      isSensitiveHeaderName(name) ? REDACTED_SECRET : value,
    ]),
  );
}
