import type { McpAssignments } from "./assignments";
import { MCP_TARGET_IDS, type McpTargetId } from "./directory";

export function isValidMcpPreconfiguredTargets(
  value: unknown,
): value is McpTargetId[] | undefined {
  return (
    value === undefined ||
    (Array.isArray(value) &&
      value.length <= MCP_TARGET_IDS.length &&
      new Set(value).size === value.length &&
      value.every((id) => MCP_TARGET_IDS.includes(id)))
  );
}

export interface McpServerSpec extends Record<string, unknown> {
  type?: "stdio" | "http" | "sse";
  command?: string;
  args?: string[];
  env?: Record<string, string>;
  cwd?: string;
  url?: string;
  headers?: Record<string, string>;
}

export interface McpServer extends Record<string, unknown> {
  id: string;
  name: string;
  server: McpServerSpec;
  apps: McpAssignments;
  preconfiguredTargets?: McpTargetId[];
  description?: string;
  tags?: string[];
  homepage?: string;
  docs?: string;
  source?: string;
  /** Native import identities, independent of assignment flags and catalogue metadata. */
  sources?: McpImportSourceId[];
}

export type McpServersMap = Record<string, McpServer>;

export const MCP_IMPORT_SOURCES = [
  { id: "claude", label: "Claude Code" },
  { id: "codex", label: "Codex" },
  { id: "gemini", label: "Gemini" },
  { id: "grokbuild", label: "Grok Build" },
  { id: "opencode", label: "OpenCode" },
  { id: "hermes", label: "Hermes" },
  { id: "workbuddy", label: "WorkBuddy" },
  { id: "qoderwork", label: "QoderWork" },
  { id: "trae-work", label: "TRAE Work" },
] as const;

export type McpImportSourceId = (typeof MCP_IMPORT_SOURCES)[number]["id"];

export interface McpImportSourceResult {
  source: McpImportSourceId;
  added: number;
  assignmentChanged: number;
  unchanged: number;
  disabledSkipped: number;
  failureCode: "source_failed" | null;
}

export interface McpProjectionFailure {
  target: McpImportSourceId;
  /** null represents a failure of the target's complete collection. */
  serverId: string | null;
  reason: "invalid_config" | "io_failed" | "projection_failed";
}

export interface McpImportReport {
  contractVersion: 1;
  sources: McpImportSourceResult[];
  projectionFailed: number;
  projectionFailures: McpProjectionFailure[];
}

export const REMOTE_MCP_PROBE_CATEGORIES = [
  "handshake_ok",
  "auth_required",
  "protocol_mismatch",
  "timeout",
  "network_error",
] as const;

export type RemoteMcpProbeCategory =
  (typeof REMOTE_MCP_PROBE_CATEGORIES)[number];

export interface RemoteMcpProbeResult {
  category: RemoteMcpProbeCategory;
  ok: boolean;
  latencyMs: number | null;
  httpStatus: number | null;
  message: string;
  serverName: string | null;
  serverVersion: string | null;
  protocolVersion: string | null;
  verifiedAtMs: number;
  plaintextHttp: boolean;
}
