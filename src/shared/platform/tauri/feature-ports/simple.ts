import { invoke } from "@tauri-apps/api/core";
import { initialRead } from "./initialRead";

import type { FeaturePorts } from "../../../features/ports";
import { parseFirstUseGuideState } from "../../../features/first-use-guide";
import {
  parseObservedInstalledSkills,
  parseObservedUnmanagedSkills,
} from "../../../features/skills";
import {
  MCP_IMPORT_SOURCES,
  REMOTE_MCP_PROBE_CATEGORIES,
  isValidMcpPreconfiguredTargets,
  type McpImportReport,
  type McpImportSourceId,
  type McpServersMap,
  type RemoteMcpProbeCategory,
  type RemoteMcpProbeResult,
} from "../../../features/mcp";

async function writeConfig(
  ...args: Parameters<typeof import("./configWrites").writeConfig>
) {
  return (await import("./configWrites")).writeConfig(...args);
}

function isMcpImportSource(value: unknown): value is McpImportSourceId {
  return MCP_IMPORT_SOURCES.some((source) => source.id === value);
}

function isRemoteMcpProbeCategory(
  value: unknown,
): value is RemoteMcpProbeCategory {
  return (
    typeof value === "string" &&
    (REMOTE_MCP_PROBE_CATEGORIES as readonly string[]).includes(value)
  );
}

function parseRemoteMcpProbeResult(value: unknown): RemoteMcpProbeResult {
  if (!value || typeof value !== "object" || Array.isArray(value)) {
    throw new Error("远程 MCP 握手结果无效");
  }
  const record = value as Record<string, unknown>;
  const expectedKeys = [
    "category",
    "ok",
    "latencyMs",
    "httpStatus",
    "message",
    "serverName",
    "serverVersion",
    "protocolVersion",
    "verifiedAtMs",
    "plaintextHttp",
  ];
  if (
    Object.keys(record).length !== expectedKeys.length ||
    !expectedKeys.every((key) =>
      Object.prototype.hasOwnProperty.call(record, key),
    ) ||
    !isRemoteMcpProbeCategory(record.category) ||
    typeof record.ok !== "boolean" ||
    typeof record.message !== "string" ||
    typeof record.plaintextHttp !== "boolean" ||
    typeof record.verifiedAtMs !== "number" ||
    !Number.isSafeInteger(record.verifiedAtMs) ||
    record.verifiedAtMs < 0 ||
    (record.latencyMs !== null &&
      (typeof record.latencyMs !== "number" ||
        !Number.isFinite(record.latencyMs) ||
        record.latencyMs < 0)) ||
    (record.httpStatus !== null &&
      (typeof record.httpStatus !== "number" ||
        !Number.isInteger(record.httpStatus))) ||
    (record.serverName !== null && typeof record.serverName !== "string") ||
    (record.serverVersion !== null &&
      typeof record.serverVersion !== "string") ||
    (record.protocolVersion !== null &&
      typeof record.protocolVersion !== "string")
  ) {
    throw new Error("远程 MCP 握手结果格式无效");
  }
  return {
    category: record.category,
    ok: record.ok,
    latencyMs: record.latencyMs,
    httpStatus: record.httpStatus,
    message: record.message,
    serverName: record.serverName,
    serverVersion: record.serverVersion,
    protocolVersion: record.protocolVersion,
    verifiedAtMs: record.verifiedAtMs,
    plaintextHttp: record.plaintextHttp,
  };
}

function validateImportSources(sources: McpImportSourceId[]): void {
  if (
    !sources.length ||
    sources.length > MCP_IMPORT_SOURCES.length ||
    new Set(sources).size !== sources.length ||
    !sources.every(isMcpImportSource)
  ) {
    throw new Error("请选择有效且不重复的 MCP 导入来源");
  }
}

function parseMcpImportReport(
  value: unknown,
  sources: McpImportSourceId[],
): McpImportReport {
  if (!value || typeof value !== "object" || Array.isArray(value))
    throw new Error("MCP 导入结果无效");
  const report = value as Record<string, unknown>;
  if (
    report.contractVersion !== 1 ||
    Object.keys(report).length !== 4 ||
    typeof report.projectionFailed !== "number" ||
    !Number.isSafeInteger(report.projectionFailed) ||
    report.projectionFailed < 0 ||
    !Array.isArray(report.projectionFailures) ||
    report.projectionFailed !== report.projectionFailures.length ||
    !Array.isArray(report.sources) ||
    report.sources.length !== sources.length
  )
    throw new Error("MCP 导入结果无效");
  const counts = ["added", "assignmentChanged", "unchanged", "disabledSkipped"];
  for (const [index, raw] of report.sources.entries()) {
    if (!raw || typeof raw !== "object" || Array.isArray(raw))
      throw new Error("MCP 导入结果无效");
    const row = raw as Record<string, unknown>;
    if (
      Object.keys(row).length !== 6 ||
      row.source !== sources[index] ||
      (row.failureCode !== null && row.failureCode !== "source_failed") ||
      !counts.every(
        (key) =>
          typeof row[key] === "number" &&
          Number.isSafeInteger(row[key]) &&
          (row[key] as number) >= 0,
      ) ||
      (row.failureCode !== null && counts.some((key) => row[key] !== 0))
    )
      throw new Error("MCP 导入结果无效");
  }
  for (const raw of report.projectionFailures) {
    if (!raw || typeof raw !== "object" || Array.isArray(raw))
      throw new Error("MCP 导入结果无效");
    const failure = raw as Record<string, unknown>;
    if (
      Object.keys(failure).length !== 3 ||
      !isMcpImportSource(failure.target) ||
      !report.sources.some(
        (source) =>
          source.source === failure.target && source.failureCode === null,
      ) ||
      (failure.serverId !== null &&
        (typeof failure.serverId !== "string" || !failure.serverId.trim())) ||
      !["invalid_config", "io_failed", "projection_failed"].includes(
        failure.reason as string,
      )
    )
      throw new Error("MCP 导入结果无效");
  }
  return value as McpImportReport;
}

function parseMcpSourceMetadata(value: McpServersMap): McpServersMap {
  for (const server of Object.values(value)) {
    if (!isValidMcpPreconfiguredTargets(server.preconfiguredTargets))
      throw new Error("无法核对预配置，请刷新后重试");
    if (
      server.sources !== undefined &&
      (!Array.isArray(server.sources) ||
        !server.sources.every(isMcpImportSource) ||
        new Set(server.sources).size !== server.sources.length)
    )
      throw new Error("MCP 来源记录无效");
  }
  return value;
}

function validateExternalUrl(url: string): void {
  let parsed: URL;
  try {
    parsed = new URL(url);
  } catch {
    throw new Error("外部链接无效");
  }
  if (parsed.protocol !== "http:" && parsed.protocol !== "https:") {
    throw new Error("只允许打开 HTTP(S) 链接");
  }
}

export function createSimpleFeaturePorts(): Pick<
  FeaturePorts,
  "skills" | "mcp" | "settings"
> {
  return {
    skills: {
      getCuratedScenes: async () =>
        (
          await import("../../../features/skill-discovery")
        ).curatedSkillScenesSchema.parse(
          await invoke<unknown>("get_curated_skill_scenes"),
        ),
      previewDiscoverableSkill: async (request) =>
        (
          await import("../../../features/skill-discovery")
        ).skillPreviewSchema.parse(
          await invoke<unknown>("preview_discoverable_skill", { request }),
        ),
      searchSkillsSh: async (query, limit, offset) =>
        (
          await import("../../../features/skill-discovery")
        ).skillsShSearchSchema.parse(
          await invoke<unknown>("search_skills_sh", { query, limit, offset }),
        ),
      getInstalled: async () =>
        parseObservedInstalledSkills(
          await invoke<unknown>("get_installed_skills"),
        ),
      getBackups: () => invoke("get_skill_backups"),
      deleteBackup: (backupId) => invoke("delete_skill_backup", { backupId }),
      install: (skill, currentApp) =>
        invoke("install_skill_unified", { skill, currentApp }),
      uninstall: (id) => invoke("uninstall_skill_unified", { id }),
      restoreBackup: (backupId, currentApp) =>
        invoke("restore_skill_backup", { backupId, currentApp }),
      toggleApp: (id, app, enabled) =>
        invoke("toggle_skill_app", { id, app, enabled }),
      scanUnmanaged: async () =>
        parseObservedUnmanagedSkills(
          await invoke<unknown>("scan_unmanaged_skills"),
        ),
      importFromApps: (imports) =>
        invoke("import_skills_from_apps", { imports }),
      discoverPage: (request) =>
        invoke("discover_available_skills_page", {
          query: request.query,
          repo: request.repo ?? null,
          status: request.status,
          limit: request.limit,
          offset: request.offset,
        }),
      checkUpdates: () => invoke("check_skill_updates"),
      update: (id) => invoke("update_skill", { id }),
      migrateStorage: (target) => invoke("migrate_skill_storage", { target }),
      searchSkillHub: (query, limit, offset, category = "") =>
        invoke("search_skillhub", { query, limit, offset, category }),
      installSkillHub: (slug, currentApp) =>
        invoke("install_skillhub", { slug, currentApp }),
      getRepos: () => invoke("get_skill_repos"),
      addRepo: (repo) => invoke("add_skill_repo", { repo }),
      removeRepo: (owner, name) => invoke("remove_skill_repo", { owner, name }),
      pickZip: () => invoke("open_zip_file_dialog"),
      installFromZip: (filePath, currentApp) =>
        invoke("install_skills_from_zip", { filePath, currentApp }),
    },
    mcp: {
      probeRuntimes: async () => {
        const raw = await invoke<unknown>("probe_mcp_runtimes");
        if (
          !raw ||
          typeof raw !== "object" ||
          !("node" in raw) ||
          !("npx" in raw) ||
          typeof raw.node !== "boolean" ||
          typeof raw.npx !== "boolean"
        )
          throw new Error("暂时无法核对本机环境");
        return { node: raw.node, npx: raw.npx };
      },
      create: async (server) => {
        await writeConfig("mcp.upsert", { server, createOnly: true }, (write) =>
          invoke<unknown>("upsert_mcp_server", {
            server,
            createOnly: true,
            write,
          }),
        );
      },
      getAll: async () =>
        parseMcpSourceMetadata(await invoke<McpServersMap>("get_mcp_servers")),
      upsert: async (server, expected) => {
        await writeConfig("mcp.upsert", { server, expected }, (write) =>
          invoke<unknown>("upsert_mcp_server", { server, expected, write }),
        );
      },
      delete: (id) =>
        writeConfig("mcp.delete", { id }, (write) =>
          invoke<unknown>("delete_mcp_server", { id, write }),
        ),
      toggleApp: (serverId, app, enabled) =>
        invoke("toggle_mcp_app", { serverId, app, enabled }),
      importFromApps: async (selection) => {
        const sources = selection
          ? [...selection]
          : MCP_IMPORT_SOURCES.map((source) => source.id);
        validateImportSources(sources);
        const result =
          selection === undefined
            ? await invoke<unknown>("import_mcp_from_apps")
            : await invoke<unknown>("import_mcp_from_apps", { sources });
        return parseMcpImportReport(result, sources);
      },
      probeRemote: async (id) => {
        if (!id.trim()) throw new Error("无效的 MCP 服务器标识");
        return parseRemoteMcpProbeResult(
          await invoke<unknown>("probe_remote_mcp_server", { id }),
        );
      },
    },
    settings: {
      getAppVersion: async () => {
        const { readAppVersion } = await import("./application");
        return readAppVersion();
      },
      get: () => invoke("get_settings"),
      save: (settings) => invoke("save_settings", { settings }),
      getFirstUseGuideState: async () =>
        parseFirstUseGuideState(
          await initialRead(invoke<unknown>("get_first_use_guide_state")),
        ),
      dismissFirstUseGuide: async () => {
        const state = parseFirstUseGuideState(
          await invoke<unknown>("dismiss_first_use_guide"),
        );
        if (state !== "dismissed")
          throw new Error("First-use guide was not dismissed");
        return state;
      },
      openExternal: async (url) => {
        validateExternalUrl(url);
        await invoke("open_external", { url });
      },
    },
  };
}
