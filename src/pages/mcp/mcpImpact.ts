import type { McpServerSpec } from "../../shared/features/types";

// A command, path or argument can itself contain a credential. Never derive
// preview text from arbitrary executables or rely on recognising secret flags.
const LAUNCHER =
  /^(?:cmd|node|npx|npm|bun|bunx|deno|uv|uvx|python3?|pipx|docker|java|sh|bash|pwsh)(?:\.exe|\.cmd)?$/i;

function countRecordEntries(value: unknown): number {
  if (!value || typeof value !== "object" || Array.isArray(value)) {
    return value !== undefined && value !== null ? 1 : 0;
  }
  return Object.keys(value).length;
}

function countListEntries(value: unknown): number {
  if (Array.isArray(value)) return value.length;
  return value !== undefined && value !== null ? 1 : 0;
}

export function mcpImpact(spec: McpServerSpec): string {
  const file = spec.command?.split(/[\\/]/).pop();
  let destination = file && LAUNCHER.test(file) ? file : "自定义程序（已隐藏）";
  let hidden =
    countRecordEntries(spec.env) +
    countRecordEntries(spec.headers) +
    countRecordEntries(spec.env_http_headers) +
    countListEntries(spec.args) +
    countListEntries(spec.env_vars) +
    (spec.bearer_token_env_var !== undefined &&
    spec.bearer_token_env_var !== null &&
    spec.bearer_token_env_var !== ""
      ? 1
      : 0) +
    (spec.http_headers_helper !== undefined &&
    spec.http_headers_helper !== null &&
    spec.http_headers_helper !== ""
      ? 1
      : 0);
  if (spec.url) {
    try {
      const url = new URL(spec.url);
      destination = url.hostname || "远程主机（已隐藏）";
      hidden +=
        url.searchParams.size +
        [url.username, url.password, url.hash].filter(Boolean).length;
    } catch {
      destination = "远程主机（已隐藏）";
    }
  }
  return `${destination} · 敏感字段 ${hidden} 项`;
}
