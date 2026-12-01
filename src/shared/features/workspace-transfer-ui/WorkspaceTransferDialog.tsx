import { useQuery, useQueryClient } from "@tanstack/react-query";
import { useEffect, useId, useRef, useState } from "react";

import { useFeatures } from "../provider";
import { featureKeys } from "../queries";
import { CopyablePath } from "../controls/CopyablePath";
import { PROMPT_APP_IDS } from "../types";
import type {
  RemotePathMapping,
  RemotePushApplyResult,
  RemotePushPreviewResult,
  RemotePushRequest,
  SessionProjectionMode,
  SshConnectionTestResult,
  SshHostEntry,
  SshPushProfile,
  WorkspacePackExportOptions,
  WorkspacePackExportOutcome,
  WorkspacePackExportPreview,
  WorkspacePackImportOutcome,
  WorkspacePackImportPreview,
  WslSyncRequest,
} from "../workspace-transfer";
import { Button } from "../../ui/Button";
import { Dialog } from "../../ui/Dialog";
import type { DialogOriginRef } from "../../ui/dialogOrigin";
import { FeatureTabPanel, FeatureTabs } from "../../ui/FeatureTabs";
import {
  Badge,
  Checkbox,
  InlineNotice,
  Input,
  Spinner,
} from "../../ui/primitives";
import "./workspace-transfer.css";

type TransferTab = "export" | "import" | "ssh" | "wsl";

const TRANSFER_TABS: ReadonlyArray<{ id: TransferTab; label: string }> = [
  { id: "export", label: "导出换机包" },
  { id: "import", label: "导入换机包" },
  { id: "ssh", label: "推送到 SSH" },
  { id: "wsl", label: "同步到 WSL" },
];

type ImportFlags = {
  importModels: boolean;
  importCustomTemplates: boolean;
  importMcp: boolean;
  importPrompts: boolean;
  importSkills: boolean;
  importSessions: boolean;
};

const IMPORT_CATEGORY_META: ReadonlyArray<{
  key: keyof ImportFlags;
  label: string;
  unit: string;
  countOf: (counts: WorkspacePackImportPreview["manifest"]["counts"]) => number;
}> = [
  {
    key: "importModels",
    label: "模型配置",
    unit: "端",
    countOf: (counts) => counts.models,
  },
  {
    key: "importCustomTemplates",
    label: "自定义模板",
    unit: "个",
    countOf: (counts) => counts.customTemplates,
  },
  {
    key: "importMcp",
    label: "MCP 服务",
    unit: "项",
    countOf: (counts) => counts.mcpServers,
  },
  {
    key: "importPrompts",
    label: "全局提示词",
    unit: "条",
    countOf: (counts) => counts.prompts,
  },
  {
    key: "importSkills",
    label: "Skills",
    unit: "个",
    countOf: (counts) => counts.skills,
  },
  {
    key: "importSessions",
    label: "历史会话",
    unit: "条",
    countOf: (counts) => counts.sessionsIncluded,
  },
];

function flagsForImportPreview(
  counts: WorkspacePackImportPreview["manifest"]["counts"],
): ImportFlags {
  return {
    importModels: counts.models > 0,
    importCustomTemplates: counts.customTemplates > 0,
    importMcp: counts.mcpServers > 0,
    importPrompts: counts.prompts > 0,
    importSkills: counts.skills > 0,
    importSessions: counts.sessionsIncluded > 0,
  };
}

interface PathMappingFormState {
  homeRoot: string;
  claudeDir: string;
  codexDir: string;
  opencodeDir: string;
  ompDir: string;
}

function emptyPathMappingForm(): PathMappingFormState {
  return {
    homeRoot: "",
    claudeDir: "",
    codexDir: "",
    opencodeDir: "",
    ompDir: "",
  };
}

function toOptionalPathMapping(
  form: PathMappingFormState,
): RemotePathMapping | null {
  const mapping: RemotePathMapping = {};
  if (form.homeRoot.trim()) mapping.homeRoot = form.homeRoot.trim();
  if (form.claudeDir.trim()) mapping.claudeDir = form.claudeDir.trim();
  if (form.codexDir.trim()) mapping.codexDir = form.codexDir.trim();
  if (form.opencodeDir.trim()) mapping.opencodeDir = form.opencodeDir.trim();
  if (form.ompDir.trim()) mapping.ompDir = form.ompDir.trim();
  return Object.keys(mapping).length > 0 ? mapping : null;
}

function PathMappingFields({
  value,
  onChange,
  idPrefix,
}: {
  value: PathMappingFormState;
  onChange: (next: PathMappingFormState) => void;
  idPrefix: string;
}) {
  return (
    <details className="fy-transfer-mapping-details">
      <summary>自定义目录映射（选填，留空默认使用 $HOME 标准目录）</summary>
      <div className="fy-transfer-grid fy-transfer-mapping-body">
        <label className="fy-transfer-field">
          <span>目标根目录</span>
          <Input
            id={`${idPrefix}-home-root`}
            value={value.homeRoot}
            onChange={(e) => onChange({ ...value, homeRoot: e.target.value })}
            placeholder="留空默认 ~，如 ~/work-env"
          />
        </label>
        <label className="fy-transfer-field">
          <span>Claude 目录</span>
          <Input
            id={`${idPrefix}-claude-dir`}
            value={value.claudeDir}
            onChange={(e) => onChange({ ...value, claudeDir: e.target.value })}
            placeholder=".claude"
          />
        </label>
        <label className="fy-transfer-field">
          <span>Codex 目录</span>
          <Input
            id={`${idPrefix}-codex-dir`}
            value={value.codexDir}
            onChange={(e) => onChange({ ...value, codexDir: e.target.value })}
            placeholder=".codex"
          />
        </label>
        <label className="fy-transfer-field">
          <span>OpenCode 目录</span>
          <Input
            id={`${idPrefix}-opencode-dir`}
            value={value.opencodeDir}
            onChange={(e) =>
              onChange({ ...value, opencodeDir: e.target.value })
            }
            placeholder=".config/opencode"
          />
        </label>
        <label className="fy-transfer-field">
          <span>omp 目录</span>
          <Input
            id={`${idPrefix}-omp-dir`}
            value={value.ompDir}
            onChange={(e) => onChange({ ...value, ompDir: e.target.value })}
            placeholder=".omp/agent"
          />
        </label>
      </div>
    </details>
  );
}

function formatBytes(bytes: number): string {
  if (bytes < 1024) return `${bytes} B`;
  if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(1)} KiB`;
  return `${(bytes / (1024 * 1024)).toFixed(2)} MiB`;
}

function defaultExportOptions(): WorkspacePackExportOptions {
  return {
    includeModels: true,
    includeCustomTemplates: true,
    includeMcp: true,
    includePrompts: true,
    includeSkills: true,
    includeSessions: true,
    includeApiKeys: false,
    sessionMode: "full_dialogue",
    sessionMaxAgeDays: 90,
    sessionMaxCount: 200,
  };
}

function useTransferPreview<Request>(context: string | null) {
  const generation = useRef(0);
  const [state, setState] = useState<
    | { status: "pending"; token: number }
    | { status: "failed"; error: string }
    | { status: "ready"; request: Request; result: RemotePushPreviewResult }
    | null
  >(null);
  const [previousContext, setPreviousContext] = useState(context);

  // A refreshed WSL list may select a different default without a form edit.
  if (context !== previousContext) {
    setPreviousContext(context);
    setState(null);
  }

  const invalidate = () => {
    setState(null);
  };

  const preview = async (
    request: Request,
    load: (request: Request) => Promise<RemotePushPreviewResult>,
    fallbackError: string,
  ) => {
    const token = ++generation.current;
    setState({ status: "pending", token });
    let settled: NonNullable<typeof state>;
    try {
      const result = await load(request);
      settled = { status: "ready", request, result };
    } catch (err) {
      settled = {
        status: "failed",
        error: err instanceof Error ? err.message : fallbackError,
      };
    }
    setState((current) =>
      current?.status === "pending" && current.token === token
        ? settled
        : current,
    );
  };

  return {
    accepted: state?.status === "ready" ? state : null,
    error: state?.status === "failed" ? state.error : null,
    pending: state?.status === "pending",
    invalidate,
    preview,
  };
}

export function WorkspaceTransferDialog({
  open,
  originRef,
  onOpenChange,
}: {
  open: boolean;
  originRef?: DialogOriginRef;
  onOpenChange: (open: boolean) => void;
}) {
  const { ports } = useFeatures();
  const queryClient = useQueryClient();
  const tabsId = useId();
  const [tab, setTab] = useState<TransferTab>("export");

  // ── Export state ──
  const [exportOptions, setExportOptions] =
    useState<WorkspacePackExportOptions>(defaultExportOptions);
  const [exportPassphrase, setExportPassphrase] = useState("");
  const [exportPreview, setExportPreview] =
    useState<WorkspacePackExportPreview | null>(null);
  const [exportEstimating, setExportEstimating] = useState(false);
  const [exportOutcome, setExportOutcome] =
    useState<WorkspacePackExportOutcome | null>(null);
  const [exportCancelled, setExportCancelled] = useState(false);
  const [exportBusy, setExportBusy] = useState(false);
  const [exportError, setExportError] = useState<string | null>(null);
  const exportEstimateTokenRef = useRef(0);

  // ── Import state ──
  const [importPath, setImportPath] = useState<string | null>(null);
  const [importPassphrase, setImportPassphrase] = useState("");
  const [importPreview, setImportPreview] =
    useState<WorkspacePackImportPreview | null>(null);
  const [importFlags, setImportFlags] = useState<ImportFlags>({
    importModels: true,
    importCustomTemplates: true,
    importMcp: true,
    importPrompts: true,
    importSkills: true,
    importSessions: true,
  });
  const [importOutcome, setImportOutcome] =
    useState<WorkspacePackImportOutcome | null>(null);
  const [importBusy, setImportBusy] = useState(false);
  const [importError, setImportError] = useState<string | null>(null);
  const importInspectTokenRef = useRef(0);

  // ── SSH push state ──
  const sshHostsQuery = useQuery({
    queryKey: featureKeys.sshHosts,
    queryFn: () => ports.workspaceTransfer.listSshHosts(),
    enabled: open && tab === "ssh",
  });
  const sshProfilesQuery = useQuery({
    queryKey: featureKeys.sshPushProfiles,
    queryFn: () => ports.workspaceTransfer.listSshPushProfiles(),
    enabled: open && tab === "ssh",
  });
  const [sshHost, setSshHost] = useState("");
  const [sshUser, setSshUser] = useState("");
  const [sshPort, setSshPort] = useState("");
  const [sshIdentityFile, setSshIdentityFile] = useState("");
  const [sshPathMapping, setSshPathMapping] =
    useState<PathMappingFormState>(emptyPathMappingForm);
  const [activeProfileId, setActiveProfileId] = useState<string | null>(null);
  const [saveProfileOpen, setSaveProfileOpen] = useState(false);
  const [profileName, setProfileName] = useState("");
  const [profileSaving, setProfileSaving] = useState(false);
  const [sshSelection, setSshSelection] = useState({
    includeModels: true,
    includeMcp: true,
    includePrompts: true,
    includeSkills: true,
  });
  const [sshTestResult, setSshTestResult] =
    useState<SshConnectionTestResult | null>(null);
  const [sshOutcome, setSshOutcome] = useState<RemotePushApplyResult | null>(
    null,
  );
  const [sshActionBusy, setSshBusy] = useState(false);
  const [sshActionError, setSshError] = useState<string | null>(null);

  // ── WSL sync state ──
  const wslDistrosQuery = useQuery({
    queryKey: featureKeys.wslDistros,
    queryFn: () => ports.workspaceTransfer.listWslDistros(),
    enabled: open && tab === "wsl",
  });
  const [wslDistroInput, setWslDistroInput] = useState("");
  const [wslPathMapping, setWslPathMapping] =
    useState<PathMappingFormState>(emptyPathMappingForm);
  const [wslSelection, setWslSelection] = useState({
    includeModels: true,
    includeMcp: true,
    includePrompts: true,
    includeSkills: true,
  });
  const [wslOutcome, setWslOutcome] = useState<RemotePushApplyResult | null>(
    null,
  );
  const [wslActionBusy, setWslBusy] = useState(false);
  const [wslActionError, setWslError] = useState<string | null>(null);

  const wslStatus = wslDistrosQuery.data;
  const effectiveWslDistro =
    wslDistroInput.trim() ||
    wslStatus?.distros.find((d) => d.isDefault)?.name ||
    wslStatus?.distros[0]?.name ||
    "";

  const sshPlan = useTransferPreview<RemotePushRequest>(open ? "ssh" : null);
  const sshError = sshActionError ?? sshPlan.error;
  const sshPreview = sshPlan.accepted?.result;
  const sshBusy = sshActionBusy || sshPlan.pending;

  const wslPlan = useTransferPreview<WslSyncRequest>(
    open ? effectiveWslDistro : null,
  );
  const wslError = wslActionError ?? wslPlan.error;
  const wslPreview = wslPlan.accepted?.result;
  const wslBusy = wslActionBusy || wslPlan.pending;

  const updateExportOption = <K extends keyof WorkspacePackExportOptions>(
    key: K,
    value: WorkspacePackExportOptions[K],
  ) => {
    setExportOptions((prev) => ({ ...prev, [key]: value }));
    setExportOutcome(null);
    setExportCancelled(false);
    setExportError(null);
  };

  // Auto-estimate pack size in the background whenever export options change.
  useEffect(() => {
    if (!open || tab !== "export") return;
    const token = ++exportEstimateTokenRef.current;
    let active = true;
    const timer = window.setTimeout(() => {
      setExportEstimating(true);
      void ports.workspaceTransfer
        .previewExport(exportOptions)
        .then((result) => {
          if (active && token === exportEstimateTokenRef.current) {
            setExportPreview(result);
          }
        })
        .catch(() => {
          if (active && token === exportEstimateTokenRef.current) {
            setExportPreview(null);
          }
        })
        .finally(() => {
          if (active && token === exportEstimateTokenRef.current) {
            setExportEstimating(false);
          }
        });
    }, 80);
    return () => {
      active = false;
      window.clearTimeout(timer);
    };
  }, [open, tab, exportOptions, ports.workspaceTransfer]);

  const handleRunExport = async () => {
    if (exportOptions.includeApiKeys && exportPassphrase.trim().length < 6) {
      setExportOutcome(null);
      setExportCancelled(false);
      setExportError("包含 API Key 导出时请设置至少 6 位加密口令。");
      return;
    }
    setExportBusy(true);
    setExportOutcome(null);
    setExportCancelled(false);
    setExportError(null);
    try {
      const today = new Date().toISOString().slice(0, 10);
      const targetPath = await ports.workspaceTransfer.pickExportPath(
        `fyagent-${today}.fyagent-pack`,
      );
      if (!targetPath) {
        setExportCancelled(true);
        return;
      }
      const outcome = await ports.workspaceTransfer.exportPack({
        targetPath,
        options: exportOptions,
        passphrase: exportOptions.includeApiKeys
          ? exportPassphrase.trim()
          : null,
      });
      setExportOutcome(outcome);
      setExportPassphrase("");
    } catch (err) {
      setExportError(
        err instanceof Error ? err.message : "导出换机包失败，请检查保存路径。",
      );
    } finally {
      setExportBusy(false);
    }
  };

  const inspectFile = async (
    path: string,
    passphrase?: string,
    options?: { clearPrevious?: boolean },
  ) => {
    const token = ++importInspectTokenRef.current;
    const clearPrevious = options?.clearPrevious ?? true;
    setImportBusy(true);
    setImportError(null);
    setImportOutcome(null);
    if (clearPrevious) {
      setImportPath(null);
      setImportPreview(null);
    }
    try {
      const preview = await ports.workspaceTransfer.inspectPack({
        path,
        passphrase: passphrase?.trim() || null,
      });
      if (token !== importInspectTokenRef.current) return;
      setImportPath(path);
      setImportPreview(preview);
      if (clearPrevious) {
        setImportFlags(flagsForImportPreview(preview.manifest.counts));
      }
    } catch (err) {
      if (token !== importInspectTokenRef.current) return;
      if (clearPrevious) {
        setImportPath(null);
        setImportPreview(null);
      }
      setImportError(
        err instanceof Error ? err.message : "无法读取或校验该换机包。",
      );
    } finally {
      if (token === importInspectTokenRef.current) {
        setImportBusy(false);
      }
    }
  };

  const handlePickImportFile = async () => {
    setImportError(null);
    try {
      const path = await ports.workspaceTransfer.pickImportFile();
      if (!path) return;
      setImportPassphrase("");
      await inspectFile(path, undefined, { clearPrevious: true });
    } catch (err) {
      setImportError(
        err instanceof Error ? err.message : "打开换机包文件失败。",
      );
    }
  };

  const selectedImportCategoryCount = importPreview
    ? IMPORT_CATEGORY_META.filter(
        (cat) =>
          cat.countOf(importPreview.manifest.counts) > 0 &&
          importFlags[cat.key],
      ).length
    : 0;

  const hasAnyImportableItem = importPreview
    ? IMPORT_CATEGORY_META.some(
        (cat) => cat.countOf(importPreview.manifest.counts) > 0,
      )
    : false;

  const handleApplyImport = async () => {
    if (!importPath || !importPreview || selectedImportCategoryCount === 0) {
      return;
    }
    setImportBusy(true);
    setImportError(null);
    const effectiveFlags: ImportFlags = {
      importModels:
        importPreview.manifest.counts.models > 0 && importFlags.importModels,
      importCustomTemplates:
        importPreview.manifest.counts.customTemplates > 0 &&
        importFlags.importCustomTemplates,
      importMcp:
        importPreview.manifest.counts.mcpServers > 0 && importFlags.importMcp,
      importPrompts:
        importPreview.manifest.counts.prompts > 0 && importFlags.importPrompts,
      importSkills:
        importPreview.manifest.counts.skills > 0 && importFlags.importSkills,
      importSessions:
        importPreview.manifest.counts.sessionsIncluded > 0 &&
        importFlags.importSessions,
    };
    try {
      const outcome = await ports.workspaceTransfer.applyImport({
        path: importPath,
        passphrase: importPassphrase.trim() || null,
        ...effectiveFlags,
      });
      setImportOutcome(outcome);
      setImportPassphrase("");
      await Promise.all([
        queryClient.invalidateQueries({
          queryKey: featureKeys.modelHealthOverview,
        }),
        queryClient.invalidateQueries({
          queryKey: featureKeys.customGatewayTemplates,
        }),
        queryClient.invalidateQueries({
          queryKey: featureKeys.providerSummary("codex"),
        }),
        queryClient.invalidateQueries({
          queryKey: featureKeys.providerSummary("claude"),
        }),
        queryClient.invalidateQueries({
          queryKey: featureKeys.providerSummary("grokbuild"),
        }),
        queryClient.invalidateQueries({
          queryKey: featureKeys.workbuddyStatus,
        }),
        queryClient.invalidateQueries({
          queryKey: featureKeys.workbuddyModelIds,
        }),
        queryClient.invalidateQueries({
          queryKey: featureKeys.openCodeModelSnapshot,
        }),
        queryClient.invalidateQueries({ queryKey: featureKeys.ompConfig }),
        queryClient.invalidateQueries({
          queryKey: featureKeys.codexReloadStatus,
        }),
        queryClient.invalidateQueries({ queryKey: featureKeys.mcp }),
        queryClient.invalidateQueries({ queryKey: featureKeys.skills }),
        ...PROMPT_APP_IDS.flatMap((app) => [
          queryClient.invalidateQueries({
            queryKey: featureKeys.prompts(app),
          }),
          queryClient.invalidateQueries({
            queryKey: featureKeys.promptLiveFile(app),
          }),
        ]),
      ]);
    } catch (err) {
      setImportError(
        err instanceof Error ? err.message : "导入迁移包失败，原配置未改动。",
      );
    } finally {
      setImportBusy(false);
    }
  };

  const buildValidatedSshTarget = () => {
    const trimmedPort = sshPort.trim();
    let port: number | null = null;
    if (trimmedPort) {
      if (!/^\d+$/.test(trimmedPort)) {
        return {
          ok: false as const,
          error: "SSH 端口必须为 1–65535 之间的正整数。",
        };
      }
      const parsedPort = Number(trimmedPort);
      if (
        !Number.isInteger(parsedPort) ||
        parsedPort < 1 ||
        parsedPort > 65535
      ) {
        return {
          ok: false as const,
          error: "SSH 端口必须为 1–65535 之间的正整数。",
        };
      }
      port = parsedPort;
    }
    return {
      ok: true as const,
      target: {
        host: sshHost.trim(),
        user: sshUser.trim() || null,
        port,
        identityFile: sshIdentityFile.trim() || null,
      },
    };
  };

  const resetSshTransientState = () => {
    setSshTestResult(null);
    sshPlan.invalidate();
    setSshOutcome(null);
    setSshError(null);
  };

  const applyHostEntry = (entry: SshHostEntry) => {
    setActiveProfileId(null);
    setSshHost(entry.alias);
    setSshUser(entry.user ?? "");
    setSshPort(entry.port ? String(entry.port) : "");
    setSshIdentityFile(entry.identityFile ?? "");
    setSshPathMapping(emptyPathMappingForm());
    resetSshTransientState();
  };

  const applySavedProfile = (profile: SshPushProfile) => {
    setActiveProfileId(profile.id);
    setProfileName(profile.name);
    setSshHost(profile.host);
    setSshUser(profile.user ?? "");
    setSshPort(profile.port ? String(profile.port) : "");
    setSshIdentityFile(profile.identityFile ?? "");
    setSshPathMapping({
      homeRoot: profile.pathMapping.homeRoot ?? "",
      claudeDir: profile.pathMapping.claudeDir ?? "",
      codexDir: profile.pathMapping.codexDir ?? "",
      opencodeDir: profile.pathMapping.opencodeDir ?? "",
      ompDir: profile.pathMapping.ompDir ?? "",
    });
    resetSshTransientState();
  };

  const handleSaveProfile = async () => {
    if (!sshHost.trim()) {
      setSshError("请先填写 SSH 主机名再保存常用主机。");
      return;
    }
    const validated = buildValidatedSshTarget();
    if (!validated.ok) {
      setSshError(validated.error);
      return;
    }
    const trimmedName = profileName.trim() || sshHost.trim();
    setProfileSaving(true);
    setSshError(null);
    try {
      const saved = await ports.workspaceTransfer.saveSshPushProfile({
        ...(activeProfileId ? { id: activeProfileId } : {}),
        name: trimmedName,
        host: validated.target.host,
        user: validated.target.user,
        port: validated.target.port,
        identityFile: validated.target.identityFile,
        pathMapping: toOptionalPathMapping(sshPathMapping),
      });
      setActiveProfileId(saved.id);
      setSaveProfileOpen(false);
      await queryClient.invalidateQueries({
        queryKey: featureKeys.sshPushProfiles,
      });
    } catch (err) {
      setSshError(
        err instanceof Error ? err.message : "保存常用 SSH 主机失败。",
      );
    } finally {
      setProfileSaving(false);
    }
  };

  const handleDeleteProfile = async (profile: SshPushProfile) => {
    setProfileSaving(true);
    setSshError(null);
    try {
      await ports.workspaceTransfer.deleteSshPushProfile(profile.id);
      if (activeProfileId === profile.id) {
        setActiveProfileId(null);
      }
      await queryClient.invalidateQueries({
        queryKey: featureKeys.sshPushProfiles,
      });
    } catch (err) {
      setSshError(
        err instanceof Error ? err.message : "删除常用 SSH 主机失败。",
      );
    } finally {
      setProfileSaving(false);
    }
  };

  const handleTestSsh = async () => {
    if (!sshHost.trim()) {
      setSshError("请先选择或填写 SSH 主机名。");
      return;
    }
    const validated = buildValidatedSshTarget();
    if (!validated.ok) {
      setSshError(validated.error);
      return;
    }
    setSshBusy(true);
    setSshError(null);
    try {
      const result = await ports.workspaceTransfer.testSshTarget(
        validated.target,
      );
      setSshTestResult(result);
    } catch (err) {
      setSshError(err instanceof Error ? err.message : "测试 SSH 连接失败。");
    } finally {
      setSshBusy(false);
    }
  };

  const handlePreviewSsh = async () => {
    if (!sshHost.trim()) {
      setSshError("请先选择或填写 SSH 主机名。");
      return;
    }
    const validated = buildValidatedSshTarget();
    if (!validated.ok) {
      setSshError(validated.error);
      return;
    }
    setSshError(null);
    setSshOutcome(null);
    const pathMapping = toOptionalPathMapping(sshPathMapping);
    await sshPlan.preview(
      {
        target: validated.target,
        selection: { ...sshSelection },
        ...(pathMapping ? { pathMapping } : {}),
      },
      (request) => ports.workspaceTransfer.previewSshPush(request),
      "生成远端推送清单失败。",
    );
  };

  const handleApplySsh = async () => {
    if (!sshPlan.accepted) return;
    setSshBusy(true);
    setSshError(null);
    try {
      const outcome = await ports.workspaceTransfer.applySshPush(
        sshPlan.accepted.request,
      );
      setSshOutcome(outcome);
    } catch (err) {
      setSshError(err instanceof Error ? err.message : "远程配置推送失败。");
    } finally {
      setSshBusy(false);
    }
  };

  const resetWslTransientState = () => {
    wslPlan.invalidate();
    setWslOutcome(null);
    setWslError(null);
  };

  const handlePreviewWsl = async () => {
    if (!effectiveWslDistro) {
      setWslError("请先选择或填写目标 WSL 发行版名称。");
      return;
    }
    setWslError(null);
    setWslOutcome(null);
    const pathMapping = toOptionalPathMapping(wslPathMapping);
    await wslPlan.preview(
      {
        distro: effectiveWslDistro,
        selection: { ...wslSelection },
        ...(pathMapping ? { pathMapping } : {}),
      },
      (request) => ports.workspaceTransfer.previewWslSync(request),
      "生成 WSL 同步清单失败。",
    );
  };

  const handleApplyWsl = async () => {
    if (!wslPlan.accepted) return;
    setWslBusy(true);
    setWslError(null);
    try {
      const outcome = await ports.workspaceTransfer.applyWslSync(
        wslPlan.accepted.request,
      );
      setWslOutcome(outcome);
    } catch (err) {
      setWslError(err instanceof Error ? err.message : "同步到 WSL 失败。");
    } finally {
      setWslBusy(false);
    }
  };

  const handleClose = () => {
    setExportPassphrase("");
    setImportPassphrase("");
    onOpenChange(false);
  };

  const budgetWarning =
    exportPreview !== null &&
    exportPreview.breakdown.estimatedCompressedBytes >=
      exportPreview.breakdown.softWarningBytes;

  return (
    <Dialog
      open={open}
      size="wide"
      originRef={originRef}
      onOpenChange={(next) => {
        if (!next) {
          setExportPassphrase("");
          setImportPassphrase("");
        }
        onOpenChange(next);
      }}
      title="环境迁移与同步"
      description="打包换机包带到新电脑，或直接同步配置到 SSH 远端主机与 WSL。"
      actions={
        <>
          <Button onClick={handleClose}>关闭</Button>
          {tab === "export" ? (
            <Button
              className="fy-control-button-primary"
              disabled={exportBusy}
              onClick={() => void handleRunExport()}
            >
              {exportBusy ? "正在打包…" : "导出换机包"}
            </Button>
          ) : tab === "import" ? (
            <Button
              className="fy-control-button-primary"
              disabled={
                importBusy ||
                !importPreview ||
                selectedImportCategoryCount === 0
              }
              onClick={() => void handleApplyImport()}
            >
              {importBusy ? "正在导入…" : "确认导入所选内容"}
            </Button>
          ) : tab === "ssh" ? (
            sshPreview && !sshOutcome ? (
              <>
                <Button
                  disabled={sshBusy}
                  onClick={() => {
                    sshPlan.invalidate();
                    setSshOutcome(null);
                  }}
                >
                  返回修改
                </Button>
                <Button
                  className="fy-control-button-primary"
                  disabled={sshBusy || sshPreview.files.length === 0}
                  onClick={() => void handleApplySsh()}
                >
                  {sshBusy ? "正在推送…" : "确认推送配置文件"}
                </Button>
              </>
            ) : (
              <Button
                className="fy-control-button-primary"
                disabled={sshBusy}
                onClick={() => void handlePreviewSsh()}
              >
                {sshBusy ? "正在探测…" : "预览远端推送清单"}
              </Button>
            )
          ) : wslPreview && !wslOutcome ? (
            <>
              <Button
                disabled={wslBusy}
                onClick={() => {
                  wslPlan.invalidate();
                  setWslOutcome(null);
                }}
              >
                返回修改
              </Button>
              <Button
                className="fy-control-button-primary"
                disabled={
                  wslBusy ||
                  wslPreview.files.length === 0 ||
                  wslStatus?.supported === false
                }
                onClick={() => void handleApplyWsl()}
              >
                {wslBusy ? "正在同步…" : "确认同步到 WSL"}
              </Button>
            </>
          ) : (
            <Button
              className="fy-control-button-primary"
              disabled={wslBusy || wslStatus?.supported === false}
              onClick={() => void handlePreviewWsl()}
            >
              {wslBusy ? "正在探测…" : "预览 WSL 同步清单"}
            </Button>
          )}
        </>
      }
    >
      <div className="fy-transfer-body">
        <FeatureTabs
          id={tabsId}
          label="迁移与推送模式"
          options={TRANSFER_TABS}
          value={tab}
          onChange={setTab}
        />

        <FeatureTabPanel
          tabsId={tabsId}
          value="export"
          active={tab === "export"}
          layout="flow"
        >
          <div className="fy-transfer-body">
            {exportError ? (
              <InlineNotice tone="error">{exportError}</InlineNotice>
            ) : null}

            {exportCancelled ? (
              <InlineNotice tone="info">
                已取消保存，本次未生成文件。
              </InlineNotice>
            ) : null}

            {exportOutcome ? (
              <section
                className="fy-transfer-outcome"
                role="status"
                aria-live="polite"
                aria-label="换机包导出结果"
              >
                <div className="fy-transfer-outcome-header">
                  <strong>
                    换机包已导出 ·{" "}
                    {exportOutcome.path.split(/[\\/]/).pop() ??
                      exportOutcome.path}
                  </strong>
                  <Badge tone="accent">
                    {formatBytes(exportOutcome.compressedBytes)}
                  </Badge>
                </div>
                <CopyablePath label="保存位置" value={exportOutcome.path} />
                <div className="fy-transfer-outcome-summary">
                  包含 {exportOutcome.counts.models} 端模型、
                  {exportOutcome.counts.prompts} 条提示词、
                  {exportOutcome.counts.skills} 个 Skills、
                  {exportOutcome.counts.mcpServers} 项 MCP、
                  {exportOutcome.counts.sessionsIncluded} 条会话
                </div>
                {exportOutcome.warnings.map((w, idx) => (
                  <InlineNotice key={`exp-w-${idx}`} tone="warning">
                    {w}
                  </InlineNotice>
                ))}
              </section>
            ) : null}

            <div className="fy-transfer-card">
              <strong>1. 选择要打包的内容</strong>
              <div className="fy-transfer-checks">
                <label className="fy-transfer-check-row">
                  <Checkbox
                    checked={exportOptions.includeModels}
                    onCheckedChange={(v) =>
                      updateExportOption("includeModels", Boolean(v))
                    }
                    label="各端模型配置"
                  />
                  <span>各端模型配置</span>
                </label>
                <label className="fy-transfer-check-row">
                  <Checkbox
                    checked={exportOptions.includeCustomTemplates}
                    onCheckedChange={(v) =>
                      updateExportOption("includeCustomTemplates", Boolean(v))
                    }
                    label="自定义模板"
                  />
                  <span>自定义模板</span>
                </label>
                <label className="fy-transfer-check-row">
                  <Checkbox
                    checked={exportOptions.includeMcp}
                    onCheckedChange={(v) =>
                      updateExportOption("includeMcp", Boolean(v))
                    }
                    label="MCP 服务"
                  />
                  <span>MCP 服务</span>
                </label>
                <label className="fy-transfer-check-row">
                  <Checkbox
                    checked={exportOptions.includePrompts}
                    onCheckedChange={(v) =>
                      updateExportOption("includePrompts", Boolean(v))
                    }
                    label="全局提示词"
                  />
                  <span>全局提示词</span>
                </label>
                <label className="fy-transfer-check-row">
                  <Checkbox
                    checked={exportOptions.includeSkills}
                    onCheckedChange={(v) =>
                      updateExportOption("includeSkills", Boolean(v))
                    }
                    label="Skills"
                  />
                  <span>Skills</span>
                </label>
                <label className="fy-transfer-check-row">
                  <Checkbox
                    checked={exportOptions.includeSessions}
                    onCheckedChange={(v) =>
                      updateExportOption("includeSessions", Boolean(v))
                    }
                    label="历史会话"
                  />
                  <span>历史会话</span>
                </label>
              </div>
            </div>

            {exportOptions.includeSessions ? (
              <div className="fy-transfer-card">
                <strong>2. 历史会话范围</strong>
                <div className="fy-transfer-chip-row">
                  {(
                    [
                      ["full_dialogue", "完整对话"],
                      ["compact_context", "仅保留最近 6 轮（更小）"],
                    ] as ReadonlyArray<[SessionProjectionMode, string]>
                  ).map(([mode, label]) => (
                    <Button
                      key={mode}
                      className={
                        exportOptions.sessionMode === mode
                          ? "fy-control-button-primary"
                          : undefined
                      }
                      onClick={() => updateExportOption("sessionMode", mode)}
                    >
                      {label}
                    </Button>
                  ))}
                </div>
                <div className="fy-transfer-chip-row">
                  <span>时间范围：</span>
                  {(
                    [
                      [30, "最近 30 天"],
                      [90, "最近 90 天"],
                      [null, "全部时间"],
                    ] as ReadonlyArray<[number | null, string]>
                  ).map(([days, label]) => (
                    <Button
                      key={String(days)}
                      className={
                        (exportOptions.sessionMaxAgeDays ?? null) === days
                          ? "fy-control-button-primary"
                          : undefined
                      }
                      onClick={() =>
                        updateExportOption("sessionMaxAgeDays", days)
                      }
                    >
                      {label}
                    </Button>
                  ))}
                </div>
              </div>
            ) : null}

            <div className="fy-transfer-card">
              <label className="fy-transfer-check-row">
                <Checkbox
                  checked={exportOptions.includeApiKeys}
                  onCheckedChange={(v) =>
                    updateExportOption("includeApiKeys", Boolean(v))
                  }
                  label="包含 API Key（设置口令加密，官方登录账号不导出）"
                />
                <strong>
                  包含 API Key（设置口令加密，官方登录账号不导出）
                </strong>
              </label>
              {exportOptions.includeApiKeys ? (
                <label className="fy-transfer-field">
                  <span>设置加密口令（至少 6 位，导入新电脑时需输入）</span>
                  <Input
                    type="password"
                    value={exportPassphrase}
                    onChange={(e) => {
                      setExportPassphrase(e.target.value);
                      setExportError(null);
                    }}
                    placeholder="输入不少于 6 位的加密口令"
                    autoComplete="new-password"
                  />
                </label>
              ) : null}
            </div>

            {exportBusy ? (
              <div className="fy-transfer-loading">
                <Spinner label="正在打包换机包" />
                <span>正在打包换机包…</span>
              </div>
            ) : exportPreview ? (
              <section
                className="fy-transfer-budget"
                aria-label="预计换机包体积"
              >
                <div className="fy-transfer-budget-header">
                  <strong>
                    预计体积：
                    {formatBytes(
                      exportPreview.breakdown.estimatedCompressedBytes,
                    )}
                    {exportEstimating ? "（更新中…）" : ""}
                  </strong>
                  {budgetWarning ? (
                    <Badge tone="warning">接近 100 MiB 上限</Badge>
                  ) : null}
                </div>
                <div className="fy-transfer-stats">
                  <span>模型：{exportPreview.counts.models} 端</span>
                  <span>模板：{exportPreview.counts.customTemplates} 个</span>
                  <span>MCP：{exportPreview.counts.mcpServers} 项</span>
                  <span>提示词：{exportPreview.counts.prompts} 条</span>
                  <span>Skills：{exportPreview.counts.skills} 个</span>
                  <span>会话：{exportPreview.counts.sessionsIncluded} 条</span>
                </div>
                {exportPreview.warnings.map((w, idx) => (
                  <InlineNotice key={idx} tone="warning">
                    {w}
                  </InlineNotice>
                ))}
              </section>
            ) : null}
          </div>
        </FeatureTabPanel>

        <FeatureTabPanel
          tabsId={tabsId}
          value="import"
          active={tab === "import"}
          layout="flow"
        >
          <div className="fy-transfer-body">
            {importError ? (
              <InlineNotice tone="error">{importError}</InlineNotice>
            ) : null}

            {importOutcome ? (
              <section
                className="fy-transfer-outcome"
                role="status"
                aria-live="polite"
                aria-label="换机包导入结果"
              >
                <strong>导入完成</strong>
                <div className="fy-transfer-outcome-summary">
                  模型写入 {importOutcome.modelsApplied} 端（跳过{" "}
                  {importOutcome.modelsSkipped} 端）、模板{" "}
                  {importOutcome.templatesImported} 个、MCP{" "}
                  {importOutcome.mcpImported} 项、提示词{" "}
                  {importOutcome.promptsImported} 条、Skills{" "}
                  {importOutcome.skillsImported} 个、会话{" "}
                  {importOutcome.sessionsArchived} 条。
                </div>
                {importOutcome.sessionArchiveDir ? (
                  <CopyablePath
                    label="会话档案位置"
                    value={importOutcome.sessionArchiveDir}
                  />
                ) : null}
                {importOutcome.nativeSessionPackagePath ? (
                  <CopyablePath
                    label="会话还原包"
                    value={importOutcome.nativeSessionPackagePath}
                  />
                ) : null}
                {importOutcome.warnings.map((w, idx) => (
                  <InlineNotice key={`imp-w-${idx}`} tone="warning">
                    {w}
                  </InlineNotice>
                ))}
              </section>
            ) : null}

            <div className="fy-transfer-card">
              <div className="fy-transfer-field-row">
                <Button
                  disabled={importBusy}
                  onClick={() => void handlePickImportFile()}
                >
                  选择 .fyagent-pack 换机包
                </Button>
                {importPath ? <code>{importPath}</code> : null}
              </div>

              {importPreview ? (
                <>
                  <div className="fy-transfer-stats">
                    <span>
                      来源：{importPreview.manifest.platform} · v
                      {importPreview.manifest.appVersion}
                    </span>
                    <span>
                      包体积：
                      {formatBytes(importPreview.manifest.compressedBytes)}
                    </span>
                    <span>模型：{importPreview.manifest.counts.models} 端</span>
                    <span>
                      模板：{importPreview.manifest.counts.customTemplates} 个
                    </span>
                    <span>
                      MCP：{importPreview.manifest.counts.mcpServers} 项
                    </span>
                    <span>
                      提示词：{importPreview.manifest.counts.prompts} 条
                    </span>
                    <span>
                      Skills：{importPreview.manifest.counts.skills} 个
                    </span>
                    <span>
                      会话：{importPreview.manifest.counts.sessionsIncluded} 条
                    </span>
                  </div>

                  {importPreview.secretsLocked ? (
                    <div className="fy-transfer-field-row">
                      <label className="fy-transfer-field">
                        <span>该换机包包含加密 API Key，请输入口令解锁</span>
                        <Input
                          type="password"
                          value={importPassphrase}
                          onChange={(e) => {
                            setImportPassphrase(e.target.value);
                            setImportError(null);
                          }}
                          placeholder="输入导出时设置的加密口令"
                          autoComplete="off"
                        />
                      </label>
                      <Button
                        disabled={importBusy || !importPassphrase.trim()}
                        onClick={() =>
                          importPath &&
                          void inspectFile(importPath, importPassphrase, {
                            clearPrevious: false,
                          })
                        }
                      >
                        解锁加密密钥
                      </Button>
                    </div>
                  ) : importPreview.manifest.hasEncryptedSecrets ? (
                    <InlineNotice tone="info">
                      已解锁 {importPreview.decryptedApiKeyTargets.length}{" "}
                      端加密 API Key，导入时将自动写入生效。
                    </InlineNotice>
                  ) : null}

                  <div className="fy-transfer-checks">
                    {IMPORT_CATEGORY_META.map((cat) => {
                      const count = cat.countOf(importPreview.manifest.counts);
                      const isEmpty = count === 0;
                      const labelText = isEmpty
                        ? `${cat.label}（0 项）`
                        : `${cat.label}（${count} ${cat.unit}）`;
                      return (
                        <label
                          key={cat.key}
                          className={
                            isEmpty
                              ? "fy-transfer-check-row fy-transfer-check-row-empty"
                              : "fy-transfer-check-row"
                          }
                        >
                          <Checkbox
                            checked={!isEmpty && importFlags[cat.key]}
                            disabled={isEmpty}
                            onCheckedChange={(v) =>
                              setImportFlags((prev) => ({
                                ...prev,
                                [cat.key]: Boolean(v),
                              }))
                            }
                            label={labelText}
                          />
                          <span>{labelText}</span>
                        </label>
                      );
                    })}
                  </div>

                  {!hasAnyImportableItem ? (
                    <InlineNotice tone="warning">
                      该换机包不包含可导入的配置项。
                    </InlineNotice>
                  ) : selectedImportCategoryCount === 0 ? (
                    <InlineNotice tone="info">
                      请至少勾选一项要导入的内容。
                    </InlineNotice>
                  ) : null}
                </>
              ) : (
                <InlineNotice tone="info">
                  选择之前导出的 <code>.fyagent-pack</code>{" "}
                  文件，打开后可勾选要恢复的内容。
                </InlineNotice>
              )}
            </div>

            {importBusy ? (
              <div className="fy-transfer-loading">
                <Spinner label="正在处理换机包" />
                <span>正在读取或写入配置…</span>
              </div>
            ) : null}
            {importPreview?.warnings.map((w, idx) => (
              <InlineNotice key={idx} tone="warning">
                {w}
              </InlineNotice>
            ))}
          </div>
        </FeatureTabPanel>

        <FeatureTabPanel
          tabsId={tabsId}
          value="ssh"
          active={tab === "ssh"}
          layout="flow"
        >
          <div className="fy-transfer-body">
            <InlineNotice tone="info">
              免远端安装模式：无需在远程机器安装
              FyAgent，本机直接生成就绪配置文件并通过 SSH
              免密推送，覆盖前自动备份至 <code>~/.fyagent-remote-backups/</code>
              。
            </InlineNotice>

            <div className="fy-transfer-card">
              <strong>1. 选择或填写 SSH 远程主机</strong>
              {sshProfilesQuery.data && sshProfilesQuery.data.length > 0 ? (
                <div className="fy-transfer-chip-row">
                  <span>常用主机：</span>
                  {sshProfilesQuery.data.map((profile) => (
                    <span key={profile.id} className="fy-transfer-profile-chip">
                      <Button
                        className={
                          activeProfileId === profile.id
                            ? "fy-control-button-primary"
                            : undefined
                        }
                        onClick={() => applySavedProfile(profile)}
                      >
                        {profile.name} ({profile.host})
                      </Button>
                      <Button
                        disabled={profileSaving}
                        aria-label={`删除常用主机 ${profile.name}`}
                        onClick={() => void handleDeleteProfile(profile)}
                      >
                        删除
                      </Button>
                    </span>
                  ))}
                </div>
              ) : null}
              {sshHostsQuery.data && sshHostsQuery.data.length > 0 ? (
                <div className="fy-transfer-chip-row">
                  <span>~/.ssh/config 发现：</span>
                  {sshHostsQuery.data.map((entry) => (
                    <Button
                      key={entry.alias}
                      className={
                        !activeProfileId && sshHost === entry.alias
                          ? "fy-control-button-primary"
                          : undefined
                      }
                      onClick={() => applyHostEntry(entry)}
                    >
                      {entry.alias}
                      {entry.hostName ? ` (${entry.hostName})` : ""}
                    </Button>
                  ))}
                </div>
              ) : null}

              <div className="fy-transfer-grid">
                <label className="fy-transfer-field">
                  <span>SSH 主机别名 / IP</span>
                  <Input
                    value={sshHost}
                    onChange={(e) => {
                      setSshHost(e.target.value);
                      resetSshTransientState();
                    }}
                    placeholder="例如 dev-box 或 10.0.0.12"
                  />
                </label>
                <label className="fy-transfer-field">
                  <span>用户名（别名已配置可留空）</span>
                  <Input
                    value={sshUser}
                    onChange={(e) => {
                      setSshUser(e.target.value);
                      resetSshTransientState();
                    }}
                    placeholder="例如 dev 或 alice"
                  />
                </label>
                <label className="fy-transfer-field">
                  <span>端口（默认 22）</span>
                  <Input
                    value={sshPort}
                    onChange={(e) => {
                      setSshPort(e.target.value);
                      resetSshTransientState();
                    }}
                    placeholder="22"
                  />
                </label>
                <label className="fy-transfer-field">
                  <span>私钥路径（选填，默认复用 ssh-agent）</span>
                  <Input
                    value={sshIdentityFile}
                    onChange={(e) => {
                      setSshIdentityFile(e.target.value);
                      resetSshTransientState();
                    }}
                    placeholder="~/.ssh/id_ed25519"
                  />
                </label>
              </div>
              <PathMappingFields
                idPrefix="ssh-map"
                value={sshPathMapping}
                onChange={(next) => {
                  setSshPathMapping(next);
                  resetSshTransientState();
                }}
              />
              <div className="fy-transfer-chip-row">
                <Button disabled={sshBusy} onClick={() => void handleTestSsh()}>
                  测试 SSH 连通性
                </Button>
                <Button
                  disabled={sshBusy || profileSaving}
                  onClick={() => {
                    setProfileName((prev) => prev || sshHost.trim());
                    setSaveProfileOpen((openForm) => !openForm);
                  }}
                >
                  {saveProfileOpen ? "取消保存" : "存为常用主机"}
                </Button>
                {sshTestResult ? (
                  <Badge tone={sshTestResult.ok ? "accent" : "warning"}>
                    {sshTestResult.ok
                      ? `已连通${sshTestResult.remoteHome ? ` · ${sshTestResult.remoteHome}` : ""}`
                      : sshTestResult.message}
                  </Badge>
                ) : null}
              </div>
              {saveProfileOpen ? (
                <div className="fy-transfer-field-row">
                  <label className="fy-transfer-field">
                    <span>
                      常用主机名称（仅存连接信息与目录映射，不保存密钥）
                    </span>
                    <Input
                      value={profileName}
                      onChange={(e) => setProfileName(e.target.value)}
                      placeholder="例如 GPU 开发机"
                    />
                  </label>
                  <Button
                    className="fy-control-button-primary"
                    disabled={profileSaving}
                    onClick={() => void handleSaveProfile()}
                  >
                    {profileSaving ? "正在保存…" : "保存主机档案"}
                  </Button>
                </div>
              ) : null}
            </div>

            <div className="fy-transfer-card">
              <strong>2. 勾选要推送的配置文件</strong>
              <div className="fy-transfer-checks">
                {(
                  [
                    [
                      "includeModels",
                      "CLI 模型配置 (Claude / Codex / OpenCode / omp)",
                    ],
                    ["includeMcp", "MCP 清单"],
                    [
                      "includePrompts",
                      "全局提示词与人格文件 (CLAUDE.md / AGENTS.md / GEMINI.md / SOUL.md)",
                    ],
                    ["includeSkills", "Skills 纯文本目录"],
                  ] as const
                ).map(([key, label]) => (
                  <label key={key} className="fy-transfer-check-row">
                    <Checkbox
                      checked={sshSelection[key]}
                      onCheckedChange={(v) => {
                        setSshSelection((prev) => ({
                          ...prev,
                          [key]: Boolean(v),
                        }));
                        sshPlan.invalidate();
                        setSshOutcome(null);
                      }}
                      label={label}
                    />
                    <span>{label}</span>
                  </label>
                ))}
              </div>
            </div>

            {sshBusy ? (
              <div className="fy-transfer-loading">
                <Spinner label="正在与远端 SSH 通信" />
                <span>正在处理远端配置文件…</span>
              </div>
            ) : null}
            {sshError ? (
              <InlineNotice tone="error">{sshError}</InlineNotice>
            ) : null}

            {sshPreview && !sshOutcome ? (
              <section
                className="fy-transfer-card"
                aria-label="远端待推送文件预览"
              >
                <div className="fy-transfer-budget-header">
                  <strong>
                    目标 {sshPreview.destination} · 共 {sshPreview.files.length}{" "}
                    个文件（{formatBytes(sshPreview.totalBytes)}）
                  </strong>
                  <Badge tone={sshPreview.reachable ? "accent" : "warning"}>
                    {sshPreview.reachable ? "已探测远端状态" : "未连通预览"}
                  </Badge>
                </div>
                <ul className="fy-transfer-file-list">
                  {sshPreview.files.map((file) => (
                    <li key={file.remotePath} className="fy-transfer-file-row">
                      <span className="fy-transfer-file-path">
                        <code>{file.remotePath}</code>
                        <Badge
                          tone={file.action === "update" ? "warning" : "accent"}
                        >
                          {file.action === "update"
                            ? "备份后更新"
                            : file.action === "create"
                              ? "新建"
                              : "待写入"}
                        </Badge>
                        {file.containsSecret ? (
                          <Badge tone="neutral">chmod {file.mode}</Badge>
                        ) : null}
                        {file.summary ? (
                          <span className="fy-transfer-file-summary">
                            {file.summary}
                          </span>
                        ) : null}
                      </span>
                      <span>{formatBytes(file.bytes)}</span>
                    </li>
                  ))}
                </ul>
                {sshPreview.warnings.map((w, idx) => (
                  <InlineNotice key={idx} tone="warning">
                    {w}
                  </InlineNotice>
                ))}
              </section>
            ) : null}

            {sshOutcome ? (
              <section className="fy-transfer-card" aria-label="SSH 推送结果">
                <InlineNotice tone={sshOutcome.ok ? "info" : "warning"}>
                  {sshOutcome.ok ? "推送已完成" : "部分文件推送失败"} ·
                  远端备份目录：<code>{sshOutcome.backupDir}</code>
                </InlineNotice>
                <ul className="fy-transfer-file-list">
                  {sshOutcome.outcomes.map((item) => (
                    <li key={item.remotePath} className="fy-transfer-file-row">
                      <span className="fy-transfer-file-path">
                        <Badge tone={item.ok ? "accent" : "warning"}>
                          {item.ok ? "已生效" : "失败"}
                        </Badge>
                        <code>{item.remotePath}</code>
                      </span>
                      <span>{item.message}</span>
                    </li>
                  ))}
                </ul>
                {sshOutcome.warnings.map((w, idx) => (
                  <InlineNotice key={`ssh-w-${idx}`} tone="warning">
                    {w}
                  </InlineNotice>
                ))}
              </section>
            ) : null}
          </div>
        </FeatureTabPanel>

        <FeatureTabPanel
          tabsId={tabsId}
          value="wsl"
          active={tab === "wsl"}
          layout="flow"
        >
          <div className="fy-transfer-body">
            {wslStatus?.supported === false ? (
              <InlineNotice tone="info">
                {wslStatus.message ||
                  "WSL 同步仅在 Windows 电脑可用；在 macOS 上请使用「打包迁移包」或「推送到 SSH 远端」。"}
              </InlineNotice>
            ) : (
              <>
                <InlineNotice tone="info">
                  手动同步模式：将本机已接管的 CLI 模型、MCP、提示词与 Skills
                  安全同步至所选 WSL 发行版，覆盖前自动备份至{" "}
                  <code>~/.fyagent-wsl-backups/</code>
                  ；未接管软件（如 TRAE/QoderWork）及官方 OAuth 登录不会同步。
                </InlineNotice>

                <div className="fy-transfer-card">
                  <strong>1. 选择目标 WSL 发行版</strong>
                  {wslDistrosQuery.isLoading ? (
                    <div className="fy-transfer-loading">
                      <Spinner label="正在检测 WSL 发行版" />
                      <span>正在检测本机 WSL 发行版…</span>
                    </div>
                  ) : wslStatus?.distros && wslStatus.distros.length > 0 ? (
                    <div className="fy-transfer-chip-row">
                      <span>已安装发行版：</span>
                      {wslStatus.distros.map((distro) => (
                        <Button
                          key={distro.name}
                          className={
                            effectiveWslDistro === distro.name
                              ? "fy-control-button-primary"
                              : undefined
                          }
                          onClick={() => {
                            setWslDistroInput(distro.name);
                            resetWslTransientState();
                          }}
                        >
                          {distro.name} ({distro.state} · WSL {distro.version}
                          {distro.isDefault ? " · 默认" : ""})
                        </Button>
                      ))}
                    </div>
                  ) : wslStatus?.message ? (
                    <InlineNotice tone="warning">
                      {wslStatus.message}
                    </InlineNotice>
                  ) : null}

                  <div className="fy-transfer-field-row">
                    <label className="fy-transfer-field">
                      <span>发行版名称</span>
                      <Input
                        value={wslDistroInput}
                        onChange={(e) => {
                          setWslDistroInput(e.target.value);
                          resetWslTransientState();
                        }}
                        placeholder={
                          effectiveWslDistro || "输入已安装的发行版名称"
                        }
                      />
                    </label>
                    <Button
                      disabled={wslDistrosQuery.isFetching || wslBusy}
                      onClick={() => void wslDistrosQuery.refetch()}
                    >
                      刷新发行版列表
                    </Button>
                  </div>

                  <PathMappingFields
                    idPrefix="wsl-map"
                    value={wslPathMapping}
                    onChange={(next) => {
                      setWslPathMapping(next);
                      resetWslTransientState();
                    }}
                  />
                </div>

                <div className="fy-transfer-card">
                  <strong>2. 勾选要同步到 WSL 的配置文件</strong>
                  <div className="fy-transfer-checks">
                    {(
                      [
                        [
                          "includeModels",
                          "CLI 模型配置 (Claude / Codex / OpenCode / omp)",
                        ],
                        ["includeMcp", "MCP 清单（自动适配 POSIX 命令）"],
                        [
                          "includePrompts",
                          "全局提示词与人格文件 (CLAUDE.md / AGENTS.md / GEMINI.md / SOUL.md)",
                        ],
                        ["includeSkills", "Skills 纯文本目录"],
                      ] as const
                    ).map(([key, label]) => (
                      <label key={key} className="fy-transfer-check-row">
                        <Checkbox
                          checked={wslSelection[key]}
                          onCheckedChange={(v) => {
                            setWslSelection((prev) => ({
                              ...prev,
                              [key]: Boolean(v),
                            }));
                            resetWslTransientState();
                          }}
                          label={label}
                        />
                        <span>{label}</span>
                      </label>
                    ))}
                  </div>
                </div>

                {wslBusy ? (
                  <div className="fy-transfer-loading">
                    <Spinner label="正在与 WSL 通信" />
                    <span>正在探测或同步 WSL 配置文件…</span>
                  </div>
                ) : null}
                {wslError ? (
                  <InlineNotice tone="error">{wslError}</InlineNotice>
                ) : null}

                {wslPreview && !wslOutcome ? (
                  <section
                    className="fy-transfer-card"
                    aria-label="WSL 待同步文件预览"
                  >
                    <div className="fy-transfer-budget-header">
                      <strong>
                        目标 {wslPreview.destination} · 共{" "}
                        {wslPreview.files.length} 个文件（
                        {formatBytes(wslPreview.totalBytes)}）
                      </strong>
                      <Badge tone={wslPreview.reachable ? "accent" : "warning"}>
                        {wslPreview.reachable ? "已探测 WSL 状态" : "离线预览"}
                      </Badge>
                    </div>
                    <ul className="fy-transfer-file-list">
                      {wslPreview.files.map((file) => (
                        <li
                          key={file.remotePath}
                          className="fy-transfer-file-row"
                        >
                          <span className="fy-transfer-file-path">
                            <code>{file.remotePath}</code>
                            <Badge
                              tone={
                                file.action === "update" ? "warning" : "accent"
                              }
                            >
                              {file.action === "update"
                                ? "备份后更新"
                                : file.action === "create"
                                  ? "新建"
                                  : "待写入"}
                            </Badge>
                            {file.containsSecret ? (
                              <Badge tone="neutral">chmod {file.mode}</Badge>
                            ) : null}
                            {file.summary ? (
                              <span className="fy-transfer-file-summary">
                                {file.summary}
                              </span>
                            ) : null}
                          </span>
                          <span>{formatBytes(file.bytes)}</span>
                        </li>
                      ))}
                    </ul>
                    {wslPreview.warnings.map((w, idx) => (
                      <InlineNotice key={idx} tone="warning">
                        {w}
                      </InlineNotice>
                    ))}
                  </section>
                ) : null}

                {wslOutcome ? (
                  <section
                    className="fy-transfer-card"
                    aria-label="WSL 同步结果"
                  >
                    <InlineNotice tone={wslOutcome.ok ? "info" : "warning"}>
                      {wslOutcome.ok
                        ? "WSL 同步已完成"
                        : "部分文件同步失败（已自动回滚）"}{" "}
                      · 备份目录：<code>{wslOutcome.backupDir}</code>
                    </InlineNotice>
                    <ul className="fy-transfer-file-list">
                      {wslOutcome.outcomes.map((item) => (
                        <li
                          key={item.remotePath}
                          className="fy-transfer-file-row"
                        >
                          <span className="fy-transfer-file-path">
                            <Badge tone={item.ok ? "accent" : "warning"}>
                              {item.ok ? "已生效" : "失败"}
                            </Badge>
                            <code>{item.remotePath}</code>
                          </span>
                          <span>{item.message}</span>
                        </li>
                      ))}
                    </ul>
                    {wslOutcome.warnings.map((w, idx) => (
                      <InlineNotice key={`wsl-w-${idx}`} tone="warning">
                        {w}
                      </InlineNotice>
                    ))}
                  </section>
                ) : null}
              </>
            )}
          </div>
        </FeatureTabPanel>
      </div>
    </Dialog>
  );
}
