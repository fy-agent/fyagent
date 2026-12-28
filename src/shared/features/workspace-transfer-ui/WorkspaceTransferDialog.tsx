import { useQuery, useQueryClient } from "@tanstack/react-query";
import { useCallback, useEffect, useId, useRef, useState } from "react";

import { useFeatures } from "../provider";
import { featureKeys } from "../queries";
import { detectRuntime } from "../../platform/runtime";
import { PROMPT_APP_IDS } from "../types";
import {
  classifyWorkspacePackExportError,
  ensureWorkspacePackExtension,
  normalizeExportPathKey,
  normalizeWorkspacePackDefaultName,
  parseWorkspacePackExportOutcome,
  type PackSectionCounts,
  type RemotePathMapping,
  type RemotePushApplyResult,
  type RemotePushPreviewResult,
  type RemotePushRequest,
  type SessionProjectionMode,
  type SshConnectionTestResult,
  type SshHostEntry,
  type SshPushProfile,
  type WorkspacePackExportOptions,
  type WorkspacePackExportOutcome,
  type WorkspacePackExportPreview,
  type WorkspacePackImportOutcome,
  type WorkspacePackImportPreview,
  type WslSyncRequest,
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
  { id: "export", label: "导出迁移包" },
  { id: "import", label: "导入迁移包" },
  { id: "ssh", label: "推送到 SSH 远端" },
  { id: "wsl", label: "同步到 WSL" },
];

type ExportRunState =
  | { kind: "idle" }
  | { kind: "picking" }
  | { kind: "exporting" }
  | {
      kind: "confirm_overwrite";
      displayFileName: string;
      suggestedFileName: string;
    }
  | { kind: "succeeded"; outcome: WorkspacePackExportOutcome }
  | { kind: "cancelled" }
  | { kind: "failed"; message: string }
  | { kind: "unknown"; targetPath: string; fileName: string };

type ImportBusyState =
  | false
  | "picking"
  | "inspecting"
  | "unlocking"
  | "applying";

type ImportFlagKey =
  | "importModels"
  | "importCustomTemplates"
  | "importMcp"
  | "importPrompts"
  | "importSkills"
  | "importSessions";

interface ImportCategoryDescriptor {
  readonly key: ImportFlagKey;
  readonly label: string;
  readonly summaryLabel: string;
  readonly unit: string;
  readonly getCount: (preview: WorkspacePackImportPreview) => number;
}

const IMPORT_CATEGORIES: ReadonlyArray<ImportCategoryDescriptor> = [
  {
    key: "importModels",
    label: "导入模型配置",
    summaryLabel: "模型",
    unit: "端",
    getCount: (preview) => preview.manifest.counts.models,
  },
  {
    key: "importCustomTemplates",
    label: "导入自定义模板",
    summaryLabel: "自定义模板",
    unit: "个",
    getCount: (preview) => preview.manifest.counts.customTemplates,
  },
  {
    key: "importMcp",
    label: "导入 MCP 清单",
    summaryLabel: "MCP",
    unit: "项",
    getCount: (preview) => preview.manifest.counts.mcpServers,
  },
  {
    key: "importPrompts",
    label: "导入全局提示词",
    summaryLabel: "提示词",
    unit: "条",
    getCount: (preview) => preview.manifest.counts.prompts,
  },
  {
    key: "importSkills",
    label: "导入 Skills",
    summaryLabel: "Skills",
    unit: "个",
    getCount: (preview) => preview.manifest.counts.skills,
  },
  {
    key: "importSessions",
    label: "导入历史会话",
    summaryLabel: "历史会话",
    unit: "条",
    getCount: (preview) => preview.manifest.counts.sessionsIncluded,
  },
];

const EXPORT_PREVIEW_DEBOUNCE_MS = 100;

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

function extractFileName(filePath: string): string {
  const trimmed = filePath.trim();
  const segments = trimmed.split(/[\\/]/).filter(Boolean);
  return segments[segments.length - 1] ?? trimmed;
}

function formatPackCountsSummary(
  counts: PackSectionCounts,
  strictSessionCount?: number,
): string {
  const parts: string[] = [];
  if (counts.models > 0) parts.push(`模型 ${counts.models} 端`);
  if (counts.customTemplates > 0) {
    parts.push(`自定义模板 ${counts.customTemplates} 个`);
  }
  if (counts.mcpServers > 0) parts.push(`MCP ${counts.mcpServers} 项`);
  if (counts.prompts > 0) parts.push(`提示词 ${counts.prompts} 条`);
  if (counts.skills > 0) parts.push(`Skills ${counts.skills} 个`);
  if (counts.sessionsIncluded > 0) {
    const strictNote =
      typeof strictSessionCount === "number" && strictSessionCount > 0
        ? `（原生可还原 ${strictSessionCount} 条）`
        : "";
    parts.push(`历史会话 ${counts.sessionsIncluded} 条${strictNote}`);
  }
  return parts.join(" · ");
}

function initialImportFlagsForPreview(
  preview: WorkspacePackImportPreview,
): Record<ImportFlagKey, boolean> {
  return {
    importModels: preview.manifest.counts.models > 0,
    importCustomTemplates: preview.manifest.counts.customTemplates > 0,
    importMcp: preview.manifest.counts.mcpServers > 0,
    importPrompts: preview.manifest.counts.prompts > 0,
    importSkills: preview.manifest.counts.skills > 0,
    importSessions: preview.manifest.counts.sessionsIncluded > 0,
  };
}

function clampImportFlagsToPreview(
  flags: Record<ImportFlagKey, boolean>,
  preview: WorkspacePackImportPreview,
): Record<ImportFlagKey, boolean> {
  return {
    importModels: preview.manifest.counts.models > 0 && flags.importModels,
    importCustomTemplates:
      preview.manifest.counts.customTemplates > 0 &&
      flags.importCustomTemplates,
    importMcp: preview.manifest.counts.mcpServers > 0 && flags.importMcp,
    importPrompts: preview.manifest.counts.prompts > 0 && flags.importPrompts,
    importSkills: preview.manifest.counts.skills > 0 && flags.importSkills,
    importSessions:
      preview.manifest.counts.sessionsIncluded > 0 && flags.importSessions,
  };
}

function relockImportPreview(
  preview: WorkspacePackImportPreview | null,
): WorkspacePackImportPreview | null {
  if (
    !preview?.manifest.hasEncryptedSecrets ||
    (preview.secretsLocked && preview.decryptedApiKeyTargets.length === 0)
  )
    return preview;
  return { ...preview, secretsLocked: true, decryptedApiKeyTargets: [] };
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
  const pendingRef = useRef(false);
  const pendingContextRef = useRef<string | null>(null);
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
    pendingRef.current = false;
    setState(null);
  };

  const preview = async (
    request: Request,
    load: (request: Request) => Promise<RemotePushPreviewResult>,
    fallbackError: string,
  ) => {
    if (pendingRef.current && pendingContextRef.current === context) return;
    pendingRef.current = true;
    pendingContextRef.current = context;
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
    } finally {
      if (generation.current === token) {
        pendingRef.current = false;
      }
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
  const [prevOpen, setPrevOpen] = useState(open);
  if (open !== prevOpen) {
    setPrevOpen(open);
    if (open) {
      setTab("export");
    }
  }
  const runtime = detectRuntime();

  // ── Export state ──
  const [exportOptions, setExportOptions] =
    useState<WorkspacePackExportOptions>(defaultExportOptions);
  const [exportPassphrase, setExportPassphrase] = useState("");
  const [exportPreviewState, setExportPreviewState] = useState<{
    key: string;
    result: WorkspacePackExportPreview | null;
    error: string | null;
  } | null>(null);
  const [exportPreviewTick, setExportPreviewTick] = useState(0);
  const [exportRun, setExportRun] = useState<ExportRunState>({ kind: "idle" });
  const [unresolvedExports, setUnresolvedExports] = useState<
    Record<
      string,
      {
        readonly key: string;
        readonly targetPath: string;
        readonly fileName: string;
        readonly inspectFailed?: boolean;
      }
    >
  >({});
  const [exportInFlight, setExportInFlight] = useState(false);
  const [copyPathState, setCopyPathState] = useState<
    "idle" | "copied" | "failed"
  >("idle");
  const mountedRef = useRef(true);
  const exportRunIdRef = useRef(0);
  const exportInFlightRef = useRef(false);
  const previewInFlightRef = useRef(false);
  const previewPendingRef = useRef<{
    key: string;
    options: WorkspacePackExportOptions;
  } | null>(null);
  const previewLatestWantedKeyRef = useRef<string | null>(null);
  const copyFeedbackTimerRef = useRef<number | null>(null);
  const exportFeedbackRef = useRef<HTMLDivElement | null>(null);

  // ── Import state ──
  const [importPath, setImportPath] = useState<string | null>(null);
  const [importInspectingPath, setImportInspectingPath] = useState<
    string | null
  >(null);
  const [importPassphrase, setImportPassphrase] = useState("");
  const [importPreview, setImportPreview] =
    useState<WorkspacePackImportPreview | null>(null);
  const [importFlags, setImportFlags] = useState<
    Record<ImportFlagKey, boolean>
  >({
    importModels: true,
    importCustomTemplates: true,
    importMcp: true,
    importPrompts: true,
    importSkills: true,
    importSessions: true,
  });
  const [importOutcome, setImportOutcome] =
    useState<WorkspacePackImportOutcome | null>(null);
  const [importBusy, setImportBusy] = useState<ImportBusyState>(false);
  const [importError, setImportError] = useState<string | null>(null);
  const importInspectGenerationRef = useRef(0);
  const importBusyRef = useRef<ImportBusyState>(false);
  const importPassphraseInputRef = useRef<HTMLInputElement>(null);
  // Clearing the in-memory passphrase revokes any unlock derived from it. Keep
  // the verified pack and selections so a retry only needs the passphrase.
  const clearImportPassphrase = useCallback(() => {
    setImportPassphrase("");
    setImportPreview((current) => relockImportPreview(current));
    if (importBusyRef.current === "unlocking") {
      importInspectGenerationRef.current += 1;
      importBusyRef.current = false;
      setImportBusy(false);
    }
  }, []);

  const wasOpenRef = useRef(open);
  useEffect(() => {
    if (wasOpenRef.current && !open) {
      setExportPassphrase("");
      clearImportPassphrase();
      setExportRun((current) =>
        current.kind === "confirm_overwrite" ? { kind: "idle" } : current,
      );
    }
    wasOpenRef.current = open;
  }, [open, clearImportPassphrase]);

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
  const [sshHostKeyConfirmed, setSshHostKeyConfirmed] = useState(false);
  const [sshOutcome, setSshOutcome] = useState<RemotePushApplyResult | null>(
    null,
  );
  const [sshActionBusy, setSshBusy] = useState(false);
  const [sshActionError, setSshError] = useState<string | null>(null);
  const sshProfileLockRef = useRef(false);
  const sshTestLockRef = useRef(false);
  const sshApplyLockRef = useRef(false);

  // ── WSL sync state ──
  const wslDistrosQuery = useQuery({
    queryKey: featureKeys.wslDistros,
    queryFn: () => ports.workspaceTransfer.listWslDistros(),
    enabled: open && (tab === "wsl" || runtime.platform !== "windows"),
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
  const wslApplyLockRef = useRef(false);

  const wslStatus = wslDistrosQuery.data;
  const wslSupported =
    wslStatus !== undefined
      ? wslStatus.supported
      : !(runtime.isNative && runtime.platform !== "windows");
  const visibleTabs = wslSupported
    ? TRANSFER_TABS
    : TRANSFER_TABS.filter((item) => item.id !== "wsl");
  const effectiveTab: TransferTab =
    !wslSupported && tab === "wsl" ? "export" : tab;
  const effectiveWslDistro =
    wslDistroInput.trim() ||
    wslStatus?.distros.find((d) => d.isDefault)?.name ||
    wslStatus?.distros[0]?.name ||
    "";

  const sshPlan = useTransferPreview<RemotePushRequest>(open ? "ssh" : null);
  const sshError = sshActionError ?? sshPlan.error;
  const sshPreview = sshPlan.accepted?.result;
  const sshBusy = sshActionBusy || sshPlan.pending;
  const sshHostKey = sshPreview?.hostKey;
  const sshHostKeyUnknown = sshHostKey?.status === "unknown_first_time";
  const sshHostKeyProbeFailed = sshHostKey?.status === "probe_failed";
  const sshHostKeyFingerprints = sshHostKey?.fingerprints ?? [];
  const sshPushBlockedByHostKey =
    sshHostKeyProbeFailed ||
    (sshHostKeyUnknown &&
      (sshHostKeyFingerprints.length === 0 || !sshHostKeyConfirmed));

  const wslPlan = useTransferPreview<WslSyncRequest>(
    open ? effectiveWslDistro : null,
  );
  const wslError = wslActionError ?? wslPlan.error;
  const wslPreview = wslPlan.accepted?.result;
  const wslBusy = wslActionBusy || wslPlan.pending;

  const hasAnyExportSelection =
    exportOptions.includeModels ||
    exportOptions.includeCustomTemplates ||
    exportOptions.includeMcp ||
    exportOptions.includePrompts ||
    exportOptions.includeSkills ||
    exportOptions.includeSessions;

  const isExportRunning = exportInFlight;

  const exportPreviewKey =
    open && effectiveTab === "export" && hasAnyExportSelection
      ? JSON.stringify([exportOptions, exportPreviewTick])
      : null;

  const exportPreviewLoading =
    exportPreviewKey !== null && exportPreviewState?.key !== exportPreviewKey;
  const exportPreview =
    exportPreviewKey !== null ? (exportPreviewState?.result ?? null) : null;
  const exportPreviewError =
    exportPreviewKey !== null && exportPreviewState?.key === exportPreviewKey
      ? exportPreviewState.error
      : null;

  const kickPreviewLoop = useCallback(async () => {
    if (previewInFlightRef.current) return;
    previewInFlightRef.current = true;
    try {
      while (mountedRef.current) {
        const next = previewPendingRef.current;
        previewPendingRef.current = null;
        if (!next || previewLatestWantedKeyRef.current !== next.key) {
          break;
        }
        try {
          const result = await ports.workspaceTransfer.previewExport(
            next.options,
          );
          if (!mountedRef.current) break;
          if (previewLatestWantedKeyRef.current === next.key) {
            setExportPreviewState({ key: next.key, result, error: null });
          }
        } catch (err: unknown) {
          if (!mountedRef.current) break;
          if (previewLatestWantedKeyRef.current === next.key) {
            const detail =
              err instanceof Error
                ? err.message.trim()
                : typeof err === "string"
                  ? err.trim()
                  : "";
            setExportPreviewState({
              key: next.key,
              result: null,
              error: detail || "计算迁移包大小失败，请重试。",
            });
          }
        }
      }
    } finally {
      previewInFlightRef.current = false;
    }
  }, [ports.workspaceTransfer]);

  useEffect(() => {
    mountedRef.current = true;
    return () => {
      mountedRef.current = false;
      previewPendingRef.current = null;
      if (copyFeedbackTimerRef.current !== null) {
        window.clearTimeout(copyFeedbackTimerRef.current);
      }
    };
  }, []);

  // Automatically calculate estimated pack size with single-flight coalescing.
  useEffect(() => {
    previewLatestWantedKeyRef.current = exportPreviewKey;
    if (!exportPreviewKey) {
      previewPendingRef.current = null;
      return;
    }
    const timer = window.setTimeout(() => {
      if (previewLatestWantedKeyRef.current !== exportPreviewKey) return;
      previewPendingRef.current = {
        key: exportPreviewKey,
        options: exportOptions,
      };
      void kickPreviewLoop();
    }, EXPORT_PREVIEW_DEBOUNCE_MS);

    return () => {
      window.clearTimeout(timer);
    };
  }, [exportPreviewKey, exportOptions, kickPreviewLoop]);

  useEffect(() => {
    if (
      exportRun.kind === "succeeded" ||
      exportRun.kind === "cancelled" ||
      exportRun.kind === "failed" ||
      exportRun.kind === "confirm_overwrite" ||
      exportRun.kind === "unknown"
    ) {
      const target = exportFeedbackRef.current;
      if (target && typeof target.scrollIntoView === "function") {
        target.scrollIntoView({ block: "nearest" });
      }
    }
  }, [exportRun]);

  const unresolvedExportList = Object.values(unresolvedExports);
  const hasUnresolvedExports = unresolvedExportList.length > 0;

  const updateExportOption = <K extends keyof WorkspacePackExportOptions>(
    key: K,
    value: WorkspacePackExportOptions[K],
  ) => {
    if (exportInFlightRef.current) return;
    setExportOptions((prev) => ({ ...prev, [key]: value }));
    setExportRun((current) =>
      current.kind === "unknown" ? current : { kind: "idle" },
    );
    setCopyPathState("idle");
  };

  const handleCopyExportPath = async (targetPath: string) => {
    if (copyFeedbackTimerRef.current !== null) {
      window.clearTimeout(copyFeedbackTimerRef.current);
      copyFeedbackTimerRef.current = null;
    }
    try {
      if (
        typeof navigator === "undefined" ||
        !navigator.clipboard ||
        typeof navigator.clipboard.writeText !== "function"
      ) {
        throw new Error("clipboard unavailable");
      }
      await navigator.clipboard.writeText(targetPath);
      setCopyPathState("copied");
    } catch {
      setCopyPathState("failed");
    }
    copyFeedbackTimerRef.current = window.setTimeout(() => {
      setCopyPathState("idle");
      copyFeedbackTimerRef.current = null;
    }, 2400);
  };

  const recordUnresolvedExport = (targetPath: string) => {
    const finalPath = ensureWorkspacePackExtension(targetPath);
    const key = normalizeExportPathKey(finalPath);
    const fileName = extractFileName(finalPath);
    setUnresolvedExports((prev) => ({
      ...prev,
      [key]: { key, targetPath: finalPath, fileName },
    }));
    setExportRun({ kind: "unknown", targetPath: finalPath, fileName });
  };

  const executeExportToPath = async (
    targetPath: string,
    options: WorkspacePackExportOptions,
    passphrase: string | null,
    runId: number,
  ) => {
    setExportRun({ kind: "exporting" });
    try {
      const rawOutcome = await ports.workspaceTransfer.exportPack({
        targetPath,
        options,
        passphrase,
      });
      if (!mountedRef.current || runId !== exportRunIdRef.current) return;
      const outcome = parseWorkspacePackExportOutcome(rawOutcome);
      if (!outcome) {
        recordUnresolvedExport(targetPath);
        return;
      }
      setExportRun({ kind: "succeeded", outcome });
      setExportPassphrase("");
    } catch (err) {
      if (!mountedRef.current || runId !== exportRunIdRef.current) return;
      const classified = classifyWorkspacePackExportError(err);
      if (
        classified.code === "workspace_pack_overwrite_confirmation_required"
      ) {
        // Never expose raw filesystem paths or bypass native save dialog confirmation.
        // Compute a safe .fyagent-pack filename suggestion so the user re-confirms in native picker.
        const rawName = extractFileName(targetPath);
        const displayFileName = ensureWorkspacePackExtension(rawName);
        const suggestedFileName =
          normalizeWorkspacePackDefaultName(displayFileName);
        setExportRun({
          kind: "confirm_overwrite",
          displayFileName,
          suggestedFileName,
        });
        return;
      }
      if (classified.code === "workspace_pack_export_unknown") {
        recordUnresolvedExport(targetPath);
        return;
      }
      setExportRun({
        kind: "failed",
        message:
          classified.safeValidationMessage ??
          "导出迁移包失败，未能写入目标文件。如果目标位置已有旧迁移包，原文件未受影响。请检查磁盘空间和目录权限后重试。",
      });
    }
  };

  const handleRunExport = async (suggestedName?: string) => {
    if (exportInFlightRef.current || !hasAnyExportSelection) return;
    setCopyPathState("idle");
    // Always clear previous export result immediately so a failed or cancelled run
    // can never be mistaken for a newly succeeded export.
    if (exportOptions.includeApiKeys && exportPassphrase.trim().length < 6) {
      exportRunIdRef.current += 1;
      setExportRun({
        kind: "failed",
        message: "包含 API Key 导出时请设置至少 6 位加密口令。",
      });
      return;
    }
    const runId = ++exportRunIdRef.current;
    exportInFlightRef.current = true;
    setExportInFlight(true);
    setExportRun({ kind: "picking" });
    try {
      const today = new Date().toISOString().slice(0, 10);
      const defaultFileName = normalizeWorkspacePackDefaultName(
        suggestedName ?? `fyagent-${today}.fyagent-pack`,
      );
      const targetPath =
        await ports.workspaceTransfer.pickExportPath(defaultFileName);
      if (!mountedRef.current || runId !== exportRunIdRef.current) return;
      if (!targetPath) {
        setExportRun(
          hasUnresolvedExports
            ? {
                kind: "unknown",
                targetPath: unresolvedExportList[0]!.targetPath,
                fileName: unresolvedExportList[0]!.fileName,
              }
            : { kind: "cancelled" },
        );
        return;
      }
      const pickedKey = normalizeExportPathKey(targetPath);
      const existingUnresolved = unresolvedExports[pickedKey];
      if (existingUnresolved) {
        setExportRun({
          kind: "unknown",
          targetPath: existingUnresolved.targetPath,
          fileName: existingUnresolved.fileName,
        });
        return;
      }
      await executeExportToPath(
        targetPath,
        exportOptions,
        exportOptions.includeApiKeys ? exportPassphrase.trim() : null,
        runId,
      );
    } catch {
      if (!mountedRef.current || runId !== exportRunIdRef.current) return;
      setExportRun({
        kind: "failed",
        message: "无法打开保存位置窗口，请重试。",
      });
    } finally {
      if (runId === exportRunIdRef.current) {
        exportInFlightRef.current = false;
        if (mountedRef.current) {
          setExportInFlight(false);
        }
      }
    }
  };

  const handleInspectExportedPath = async (targetPath: string) => {
    if (importBusyRef.current) return;
    const key = normalizeExportPathKey(targetPath);
    const generation = ++importInspectGenerationRef.current;
    importBusyRef.current = "inspecting";
    setTab("import");
    setImportBusy("inspecting");
    setImportInspectingPath(targetPath);
    setImportPath(null);
    setImportPreview(null);
    setImportPassphrase("");
    setImportOutcome(null);
    setImportError(null);
    try {
      const preview = await ports.workspaceTransfer.inspectPack({
        path: targetPath,
        passphrase: null,
      });
      if (generation !== importInspectGenerationRef.current) return;
      setImportPath(preview.path || targetPath);
      setImportPreview(preview);
      setImportFlags(initialImportFlagsForPreview(preview));
      setUnresolvedExports((prev) => {
        const next = { ...prev };
        delete next[key];
        return next;
      });
      setExportRun((current) =>
        current.kind === "unknown" &&
        normalizeExportPathKey(current.targetPath) === key
          ? { kind: "idle" }
          : current,
      );
    } catch {
      if (generation !== importInspectGenerationRef.current) return;
      setImportPath(null);
      setImportPreview(null);
      setImportError(
        "无法读取或校验目标迁移包，请检查该文件或换位置重新导出。",
      );
      setUnresolvedExports((prev) => {
        const existing = prev[key];
        if (!existing) return prev;
        return {
          ...prev,
          [key]: { ...existing, inspectFailed: true },
        };
      });
    } finally {
      if (generation === importInspectGenerationRef.current) {
        importBusyRef.current = false;
        setImportInspectingPath(null);
        setImportBusy(false);
      }
    }
  };

  const handleDismissInspectedUnresolved = (key: string) => {
    setUnresolvedExports((prev) => {
      const next = { ...prev };
      delete next[key];
      return next;
    });
    setExportRun((current) =>
      current.kind === "unknown" &&
      normalizeExportPathKey(current.targetPath) === key
        ? { kind: "idle" }
        : current,
    );
  };

  const handlePickImportFile = async () => {
    if (importBusyRef.current) return;
    importBusyRef.current = "picking";
    setImportBusy("picking");
    let inspectGeneration: number | null = null;
    try {
      const pickedPath = await ports.workspaceTransfer.pickImportFile();
      if (!pickedPath) {
        // User cancelled file selection: keep any previously verified pack A intact.
        return;
      }

      // A new file B was selected: immediately clear/isolate old pack A preview & submittable path.
      inspectGeneration = ++importInspectGenerationRef.current;
      importBusyRef.current = "inspecting";
      setImportBusy("inspecting");
      setImportInspectingPath(pickedPath);
      setImportPath(null);
      setImportPreview(null);
      setImportPassphrase("");
      setImportOutcome(null);
      setImportError(null);

      try {
        const preview = await ports.workspaceTransfer.inspectPack({
          path: pickedPath,
          passphrase: null,
        });
        if (inspectGeneration !== importInspectGenerationRef.current) return;
        const verifiedPath = preview.path || pickedPath;
        setImportPath(verifiedPath);
        setImportPreview(preview);
        setImportFlags(initialImportFlagsForPreview(preview));
      } catch (err) {
        if (inspectGeneration !== importInspectGenerationRef.current) return;
        setImportPath(null);
        setImportPreview(null);
        setImportError(
          err instanceof Error ? err.message : "无法读取或校验该迁移包。",
        );
      }
    } catch (err) {
      setImportError(
        err instanceof Error ? err.message : "打开迁移包文件失败。",
      );
    } finally {
      if (
        inspectGeneration === null ||
        inspectGeneration === importInspectGenerationRef.current
      ) {
        importBusyRef.current = false;
        setImportInspectingPath(null);
        setImportBusy(false);
      }
    }
  };

  const handleUnlockImportPassphrase = async () => {
    if (
      importBusyRef.current ||
      !importPath ||
      !importPreview ||
      !importPassphrase.trim()
    ) {
      return;
    }
    const targetPath = importPath;
    const generation = ++importInspectGenerationRef.current;
    importBusyRef.current = "unlocking";
    setImportBusy("unlocking");
    setImportError(null);
    setImportOutcome(null);
    try {
      const preview = await ports.workspaceTransfer.inspectPack({
        path: targetPath,
        passphrase: importPassphrase.trim(),
      });
      if (generation !== importInspectGenerationRef.current) return;
      setImportPath(preview.path || targetPath);
      setImportPreview(preview);
      setImportFlags((prev) => clampImportFlagsToPreview(prev, preview));
    } catch (err) {
      if (generation !== importInspectGenerationRef.current) return;
      setImportError(
        err instanceof Error ? err.message : "解锁加密密钥失败，请核对口令。",
      );
    } finally {
      if (generation === importInspectGenerationRef.current) {
        importBusyRef.current = false;
        setImportBusy(false);
      }
    }
  };

  const hasImportableContent = importPreview
    ? IMPORT_CATEGORIES.some((category) => category.getCount(importPreview) > 0)
    : false;
  const selectedImportCategoryCount = importPreview
    ? IMPORT_CATEGORIES.filter(
        (category) =>
          category.getCount(importPreview) > 0 && importFlags[category.key],
      ).length
    : 0;
  const canApplyImport =
    !importBusy &&
    !importError &&
    importPreview !== null &&
    importPath !== null &&
    (importPreview.path ? importPath === importPreview.path : true) &&
    selectedImportCategoryCount > 0;

  const handleApplyImport = async () => {
    if (
      importBusyRef.current ||
      !canApplyImport ||
      !importPath ||
      !importPreview
    )
      return;
    importBusyRef.current = "applying";
    setImportBusy("applying");
    setImportError(null);
    try {
      const sanitizedFlags = clampImportFlagsToPreview(
        importFlags,
        importPreview,
      );
      const outcome = await ports.workspaceTransfer.applyImport({
        path: importPath,
        passphrase: importPassphrase.trim() || null,
        ...sanitizedFlags,
      });
      setImportOutcome(outcome);
      clearImportPassphrase();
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
      clearImportPassphrase();
      const detail =
        err instanceof Error
          ? err.message.trim()
          : typeof err === "string"
            ? err.trim()
            : "";
      setImportError(
        detail
          ? `导入未全部完成：${detail}。部分配置可能已写入，请检查或使用备份恢复。`
          : "导入未全部完成，部分配置可能已写入，请检查或使用备份恢复。",
      );
    } finally {
      importBusyRef.current = false;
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
    setSshHostKeyConfirmed(false);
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
    if (sshProfileLockRef.current) return;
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
    sshProfileLockRef.current = true;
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
      sshProfileLockRef.current = false;
      setProfileSaving(false);
    }
  };

  const handleDeleteProfile = async (profile: SshPushProfile) => {
    if (sshProfileLockRef.current) return;
    sshProfileLockRef.current = true;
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
      sshProfileLockRef.current = false;
      setProfileSaving(false);
    }
  };

  const handleTestSsh = async () => {
    if (sshTestLockRef.current || sshApplyLockRef.current) return;
    if (!sshHost.trim()) {
      setSshError("请先选择或填写 SSH 主机名。");
      return;
    }
    const validated = buildValidatedSshTarget();
    if (!validated.ok) {
      setSshError(validated.error);
      return;
    }
    sshTestLockRef.current = true;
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
      sshTestLockRef.current = false;
      setSshBusy(false);
    }
  };

  const handlePreviewSsh = async () => {
    if (sshApplyLockRef.current) return;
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
    setSshHostKeyConfirmed(false);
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
    if (
      sshApplyLockRef.current ||
      sshTestLockRef.current ||
      sshBusy ||
      !sshPlan.accepted ||
      sshPushBlockedByHostKey
    )
      return;
    sshApplyLockRef.current = true;
    setSshBusy(true);
    setSshError(null);
    try {
      const request: RemotePushRequest =
        sshHostKeyUnknown && sshHostKeyFingerprints.length > 0
          ? {
              ...sshPlan.accepted.request,
              hostKeyConfirmation: {
                confirmed: true,
                expectedFingerprints: sshHostKeyFingerprints.map(
                  (fp) => fp.fingerprintSha256,
                ),
              },
            }
          : sshPlan.accepted.request;
      const outcome = await ports.workspaceTransfer.applySshPush(request);
      setSshOutcome(outcome);
      setSshHostKeyConfirmed(false);
    } catch (err) {
      setSshError(err instanceof Error ? err.message : "远程配置推送失败。");
    } finally {
      sshApplyLockRef.current = false;
      setSshBusy(false);
    }
  };

  const resetWslTransientState = () => {
    wslPlan.invalidate();
    setWslOutcome(null);
    setWslError(null);
  };

  const handlePreviewWsl = async () => {
    if (wslApplyLockRef.current) return;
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
    if (wslApplyLockRef.current || wslBusy || !wslPlan.accepted) return;
    wslApplyLockRef.current = true;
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
      wslApplyLockRef.current = false;
      setWslBusy(false);
    }
  };

  const handleClose = () => {
    setExportPassphrase("");
    clearImportPassphrase();
    setExportRun((current) =>
      current.kind === "confirm_overwrite" ? { kind: "idle" } : current,
    );
    onOpenChange(false);
  };

  const budgetPercent = exportPreview
    ? Math.min(
        100,
        Math.round(
          (exportPreview.breakdown.estimatedCompressedBytes /
            exportPreview.breakdown.hardLimitBytes) *
            100,
        ),
      )
    : 0;
  const budgetWarning =
    exportPreview !== null &&
    exportPreview.breakdown.estimatedCompressedBytes >=
      exportPreview.breakdown.softWarningBytes;

  const importSummaryText = importPreview
    ? formatPackCountsSummary(
        importPreview.manifest.counts,
        importPreview.strictSessionCount,
      )
    : "";
  // Never present keys as unlocked unless this session still holds the
  // passphrase that apply will send.
  const effectiveSecretsLocked = importPreview
    ? importPreview.secretsLocked ||
      (importPreview.manifest.hasEncryptedSecrets && !importPassphrase.trim())
    : false;

  return (
    <Dialog
      open={open}
      size="wide"
      originRef={originRef}
      initialFocusRef={
        effectiveTab === "import" && effectiveSecretsLocked && !importBusy
          ? importPassphraseInputRef
          : undefined
      }
      onOpenChange={(next) => {
        if (!next) {
          setExportPassphrase("");
          clearImportPassphrase();
          setExportRun((current) =>
            current.kind === "confirm_overwrite" ? { kind: "idle" } : current,
          );
        }
        onOpenChange(next);
      }}
      title="环境迁移与远程推送"
      description={
        wslSupported
          ? "打包换机迁移包带到新电脑，或直接将配置同步到 SSH 远程主机与 Windows WSL。"
          : "打包换机迁移包带到新电脑，或直接将配置同步到 SSH 远程主机。"
      }
      actions={
        <>
          <Button onClick={handleClose}>关闭</Button>
          {effectiveTab === "export" ? (
            <Button
              className="fy-control-button-primary"
              disabled={
                isExportRunning ||
                !hasAnyExportSelection ||
                exportRun.kind === "confirm_overwrite" ||
                exportRun.kind === "unknown"
              }
              onClick={() => void handleRunExport()}
            >
              {isExportRunning
                ? "正在生成…"
                : exportRun.kind === "unknown"
                  ? "请先核对导出结果"
                  : "生成换机迁移包"}
            </Button>
          ) : effectiveTab === "import" ? (
            importError ? null : (
              <Button
                className="fy-control-button-primary"
                disabled={!canApplyImport}
                onClick={() => void handleApplyImport()}
              >
                {importBusy === "applying" ? "正在导入…" : "确认导入所选内容"}
              </Button>
            )
          ) : effectiveTab === "ssh" ? (
            sshPreview && !sshOutcome ? (
              <>
                <Button
                  disabled={sshBusy}
                  onClick={() => {
                    sshPlan.invalidate();
                    setSshHostKeyConfirmed(false);
                    setSshOutcome(null);
                  }}
                >
                  返回修改
                </Button>
                <Button
                  className="fy-control-button-primary"
                  disabled={
                    sshBusy ||
                    sshPreview.files.length === 0 ||
                    sshPushBlockedByHostKey
                  }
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
          options={visibleTabs}
          value={effectiveTab}
          onChange={setTab}
        />

        <FeatureTabPanel
          tabsId={tabsId}
          value="export"
          active={effectiveTab === "export"}
          layout="flow"
        >
          <div className="fy-transfer-body">
            <div
              ref={exportFeedbackRef}
              className="fy-transfer-status-region"
              role="status"
              aria-live="polite"
              aria-atomic="true"
              data-testid="export-status-live-region"
            >
              {exportRun.kind === "picking" ? (
                <div className="fy-transfer-loading">
                  <span className="fy-control-spinner" aria-hidden="true" />
                  <span>正在选择迁移包保存位置…</span>
                </div>
              ) : exportRun.kind === "exporting" ? (
                <div className="fy-transfer-loading">
                  <span className="fy-control-spinner" aria-hidden="true" />
                  <span>正在生成并保存换机迁移包…</span>
                </div>
              ) : exportRun.kind === "cancelled" ? (
                <div className="fy-control-notice fy-control-notice-info">
                  已取消本次导出，未生成新的迁移包。
                </div>
              ) : exportRun.kind === "confirm_overwrite" ? (
                <section
                  className="fy-transfer-receipt"
                  aria-label="需重新确认保存位置"
                  data-testid="export-overwrite-confirm"
                >
                  <div className="fy-transfer-receipt-header">
                    <div className="fy-transfer-receipt-title">
                      <Badge tone="warning">需重新确认保存位置</Badge>
                      <code className="fy-transfer-receipt-filename">
                        {exportRun.displayFileName}
                      </code>
                    </div>
                  </div>
                  <p className="fy-transfer-receipt-summary">
                    目标位置存在同名迁移包，或打包期间文件状态已变化。请重新在保存面板中确认最终文件名{" "}
                    <code>{exportRun.displayFileName}</code>{" "}
                    后再导出，未确认前不会覆盖现有文件。
                  </p>
                  <div className="fy-transfer-chip-row">
                    <Button
                      disabled={isExportRunning}
                      onClick={() => setExportRun({ kind: "cancelled" })}
                    >
                      取消
                    </Button>
                    <Button
                      className="fy-control-button-primary"
                      disabled={isExportRunning}
                      onClick={() =>
                        void handleRunExport(exportRun.suggestedFileName)
                      }
                    >
                      重新选择并确认保存位置
                    </Button>
                  </div>
                </section>
              ) : exportRun.kind === "unknown" ? (
                <section
                  className="fy-transfer-receipt"
                  aria-label="迁移包导出结果待确认"
                  data-testid="export-unknown-state"
                >
                  <div className="fy-transfer-receipt-header">
                    <div className="fy-transfer-receipt-title">
                      <Badge tone="warning">结果待确认</Badge>
                      <code className="fy-transfer-receipt-filename">
                        {exportRun.fileName}
                      </code>
                    </div>
                  </div>
                  <InlineNotice tone="error">
                    写入后的目录同步或文件核验未完成，当前无法确认迁移包是否完整可用。请勿直接覆盖重试，建议先校验该文件或另选保存位置。
                  </InlineNotice>
                  <details className="fy-transfer-receipt-path" open>
                    <summary>目标位置</summary>
                    <code className="fy-transfer-full-path">
                      {exportRun.targetPath}
                    </code>
                  </details>
                  <div className="fy-transfer-chip-row">
                    <Button
                      disabled={isExportRunning || Boolean(importBusy)}
                      onClick={() =>
                        void handleInspectExportedPath(exportRun.targetPath)
                      }
                    >
                      检查该迁移包
                    </Button>
                    <Button
                      disabled={isExportRunning}
                      onClick={() => void handleRunExport()}
                    >
                      换个位置重新导出
                    </Button>
                    {unresolvedExports[
                      normalizeExportPathKey(exportRun.targetPath)
                    ]?.inspectFailed ? (
                      <Button
                        disabled={isExportRunning}
                        onClick={() =>
                          handleDismissInspectedUnresolved(
                            normalizeExportPathKey(exportRun.targetPath),
                          )
                        }
                      >
                        我已核对损坏文件，解除限制
                      </Button>
                    ) : null}
                  </div>
                </section>
              ) : exportRun.kind === "succeeded" ? (
                <section
                  className="fy-transfer-receipt"
                  aria-label="本次导出结果"
                  data-testid="export-result-receipt"
                >
                  <div className="fy-transfer-receipt-header">
                    <div className="fy-transfer-receipt-title">
                      <Badge tone="accent">已生成迁移包</Badge>
                      <code className="fy-transfer-receipt-filename">
                        {extractFileName(exportRun.outcome.path)}
                      </code>
                      <span className="fy-transfer-receipt-meta">
                        {formatBytes(exportRun.outcome.compressedBytes)}
                      </span>
                    </div>
                    <Button
                      onClick={() =>
                        void handleCopyExportPath(exportRun.outcome.path)
                      }
                    >
                      {copyPathState === "copied"
                        ? "已复制位置"
                        : copyPathState === "failed"
                          ? "复制失败"
                          : "复制保存位置"}
                    </Button>
                  </div>
                  {formatPackCountsSummary(exportRun.outcome.counts) ? (
                    <p className="fy-transfer-receipt-summary">
                      包含：
                      {formatPackCountsSummary(exportRun.outcome.counts)}
                    </p>
                  ) : null}
                  <details className="fy-transfer-receipt-path" open>
                    <summary>保存位置</summary>
                    <code className="fy-transfer-full-path">
                      {exportRun.outcome.path}
                    </code>
                  </details>
                </section>
              ) : null}
            </div>
            {exportRun.kind === "succeeded"
              ? exportRun.outcome.warnings.map((w, idx) => (
                  <InlineNotice key={`exp-w-${idx}`} tone="warning">
                    {w}
                  </InlineNotice>
                ))
              : null}
            {hasUnresolvedExports && exportRun.kind !== "unknown" ? (
              <InlineNotice tone="warning">
                <div>
                  <strong>仍有未核对的导出文件：</strong>
                  <ul>
                    {unresolvedExportList.map((entry) => (
                      <li key={entry.key}>
                        <code>{entry.targetPath}</code>{" "}
                        <Button
                          disabled={isExportRunning || Boolean(importBusy)}
                          onClick={() =>
                            void handleInspectExportedPath(entry.targetPath)
                          }
                        >
                          检查该迁移包
                        </Button>
                      </li>
                    ))}
                  </ul>
                </div>
              </InlineNotice>
            ) : null}
            {exportRun.kind === "failed" ? (
              <InlineNotice tone="error">{exportRun.message}</InlineNotice>
            ) : null}

            <div className="fy-transfer-card">
              <strong>1. 选择要打包的内容</strong>
              <div className="fy-transfer-checks">
                <label className="fy-transfer-check-row">
                  <Checkbox
                    checked={exportOptions.includeModels}
                    disabled={isExportRunning}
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
                    disabled={isExportRunning}
                    onCheckedChange={(v) =>
                      updateExportOption("includeCustomTemplates", Boolean(v))
                    }
                    label="我的自定义模板"
                  />
                  <span>我的自定义模板</span>
                </label>
                <label className="fy-transfer-check-row">
                  <Checkbox
                    checked={exportOptions.includeMcp}
                    disabled={isExportRunning}
                    onCheckedChange={(v) =>
                      updateExportOption("includeMcp", Boolean(v))
                    }
                    label="MCP 服务器清单"
                  />
                  <span>MCP 服务器清单</span>
                </label>
                <label className="fy-transfer-check-row">
                  <Checkbox
                    checked={exportOptions.includePrompts}
                    disabled={isExportRunning}
                    onCheckedChange={(v) =>
                      updateExportOption("includePrompts", Boolean(v))
                    }
                    label="全局提示词规则"
                  />
                  <span>全局提示词规则</span>
                </label>
                <label className="fy-transfer-check-row">
                  <Checkbox
                    checked={exportOptions.includeSkills}
                    disabled={isExportRunning}
                    onCheckedChange={(v) =>
                      updateExportOption("includeSkills", Boolean(v))
                    }
                    label="Skills 技能文件"
                  />
                  <span>Skills 技能文件</span>
                </label>
                <label className="fy-transfer-check-row">
                  <Checkbox
                    checked={exportOptions.includeSessions}
                    disabled={isExportRunning}
                    onCheckedChange={(v) =>
                      updateExportOption("includeSessions", Boolean(v))
                    }
                    label="历史会话记录"
                  />
                  <span>历史会话记录</span>
                </label>
              </div>
              {!hasAnyExportSelection ? (
                <InlineNotice tone="warning">
                  请至少勾选一项要打包的内容。
                </InlineNotice>
              ) : null}
            </div>

            {exportOptions.includeSessions ? (
              <div className="fy-transfer-card">
                <strong>
                  2. 历史会话保留范围（不含工具日志与附件，单包不超过 100 MiB）
                </strong>
                <div className="fy-transfer-chip-row">
                  {(
                    [
                      [
                        "full_dialogue",
                        "完整对话（保留对话问答正文，单条超长内容自动折叠截断）",
                      ],
                      ["compact_context", "仅保留最近 6 轮（含开头目标）"],
                    ] as ReadonlyArray<[SessionProjectionMode, string]>
                  ).map(([mode, label]) => (
                    <Button
                      key={mode}
                      disabled={isExportRunning}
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
                      disabled={isExportRunning}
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
                  disabled={isExportRunning}
                  onCheckedChange={(v) =>
                    updateExportOption("includeApiKeys", Boolean(v))
                  }
                  label="包含 API Key（使用个人口令加密）"
                />
                <strong>
                  包含 API Key（使用个人口令加密，登录态账号不会导出）
                </strong>
              </label>
              <p
                className="fy-transfer-receipt-summary"
                data-testid="export-encryption-boundary"
              >
                加密口令仅保护 API Key
                及敏感连接凭据；模型配置、提示词、Skills、MCP
                清单与历史会话将以未加密压缩方式保存在迁移包内，请勿公开发布或随意分享迁移包文件。
              </p>
              {exportOptions.includeApiKeys ? (
                <label className="fy-transfer-field">
                  <span>设置加密口令（至少 6 位，导入新电脑时需输入）</span>
                  <Input
                    type="password"
                    disabled={isExportRunning}
                    value={exportPassphrase}
                    onChange={(e) => {
                      setExportPassphrase(e.target.value);
                      if (
                        exportRun.kind === "failed" ||
                        exportRun.kind === "confirm_overwrite"
                      ) {
                        setExportRun({ kind: "idle" });
                      }
                    }}
                    placeholder="输入不少于 6 位的迁移口令"
                    autoComplete="new-password"
                  />
                </label>
              ) : null}
            </div>

            {hasAnyExportSelection ? (
              exportPreview ? (
                <section
                  className="fy-transfer-budget"
                  aria-label="预计迁移包大小"
                >
                  <div className="fy-transfer-budget-header">
                    <strong>
                      预计包大小：
                      {formatBytes(
                        exportPreview.breakdown.estimatedCompressedBytes,
                      )}{" "}
                      / 100 MiB 上限
                    </strong>
                    <div className="fy-transfer-chip-row">
                      {exportPreviewLoading ? (
                        <span
                          className="fy-transfer-receipt-meta"
                          role="status"
                        >
                          正在更新…
                        </span>
                      ) : null}
                      <Badge tone={budgetWarning ? "warning" : "accent"}>
                        {budgetWarning ? "接近 100 MiB 上限" : "大小正常"}
                      </Badge>
                    </div>
                  </div>
                  <div className="fy-transfer-meter" aria-hidden="true">
                    <div
                      className="fy-transfer-meter-fill"
                      data-tone={budgetWarning ? "warning" : undefined}
                      style={{ width: `${Math.max(budgetPercent, 2)}%` }}
                    />
                  </div>
                  <div className="fy-transfer-stats">
                    <span>
                      模型配置：{exportPreview.counts.models} 端（
                      {formatBytes(exportPreview.breakdown.modelsBytes)}）
                    </span>
                    <span>
                      自定义模板：{exportPreview.counts.customTemplates} 个
                    </span>
                    <span>
                      MCP：{exportPreview.counts.mcpServers} 项（
                      {formatBytes(exportPreview.breakdown.mcpBytes)}）
                    </span>
                    <span>
                      提示词：{exportPreview.counts.prompts} 条（
                      {formatBytes(exportPreview.breakdown.promptsBytes)}）
                    </span>
                    <span>
                      Skills：{exportPreview.counts.skills} 个（
                      {formatBytes(exportPreview.breakdown.skillsBytes)}）
                    </span>
                    <span>
                      历史会话：{exportPreview.counts.sessionsIncluded} 条（原始{" "}
                      {formatBytes(exportPreview.breakdown.sessionsBytes)}）
                    </span>
                  </div>
                  {exportPreview.warnings.map((w, idx) => (
                    <InlineNotice key={idx} tone="warning">
                      {w}
                    </InlineNotice>
                  ))}
                </section>
              ) : exportPreviewLoading ? (
                <div className="fy-transfer-loading" role="status">
                  <Spinner label="正在计算预计包大小" />
                  <span>正在计算预计包大小…</span>
                </div>
              ) : exportPreviewError ? (
                <InlineNotice tone="error">
                  <div className="fy-transfer-receipt-header">
                    <span>{exportPreviewError}</span>
                    <Button
                      onClick={() => setExportPreviewTick((tick) => tick + 1)}
                    >
                      重新计算
                    </Button>
                  </div>
                </InlineNotice>
              ) : null
            ) : null}
          </div>
        </FeatureTabPanel>

        <FeatureTabPanel
          tabsId={tabsId}
          value="import"
          active={effectiveTab === "import"}
          layout="flow"
        >
          <div className="fy-transfer-body">
            {importOutcome ? (
              <div aria-live="polite" className="fy-transfer-body">
                <InlineNotice tone="info">
                  导入完成：模型写入 {importOutcome.modelsApplied} 端（跳过{" "}
                  {importOutcome.modelsSkipped} 端）、自定义模板{" "}
                  {importOutcome.templatesImported} 个、MCP{" "}
                  {importOutcome.mcpImported} 项、提示词{" "}
                  {importOutcome.promptsImported} 条、Skills{" "}
                  {importOutcome.skillsImported} 个、历史会话{" "}
                  {importOutcome.sessionsArchived} 条。
                  {importOutcome.sessionArchiveDir ? (
                    <>
                      {" "}
                      档案位置：<code>{importOutcome.sessionArchiveDir}</code>
                    </>
                  ) : null}
                  {importOutcome.nativeSessionPackagePath ? (
                    <>
                      {" "}
                      原生还原包：
                      <code>{importOutcome.nativeSessionPackagePath}</code>
                    </>
                  ) : null}
                </InlineNotice>
                {importOutcome.warnings.map((w, idx) => (
                  <InlineNotice key={`imp-w-${idx}`} tone="warning">
                    {w}
                  </InlineNotice>
                ))}
              </div>
            ) : null}

            {importError ? (
              <InlineNotice tone="error">{importError}</InlineNotice>
            ) : null}

            <div className="fy-transfer-card">
              <div className="fy-transfer-field-row">
                <Button
                  disabled={Boolean(importBusy)}
                  onClick={() => void handlePickImportFile()}
                >
                  选择 .fyagent-pack 迁移包
                </Button>
                {importPath ? <code>{importPath}</code> : null}
              </div>

              {importBusy === "inspecting" ? (
                <div
                  className="fy-transfer-loading"
                  role="status"
                  aria-live="polite"
                >
                  <Spinner label="正在读取并校验迁移包" />
                  <span>
                    正在读取并校验{" "}
                    {importInspectingPath
                      ? extractFileName(importInspectingPath)
                      : "迁移包"}
                    …
                  </span>
                </div>
              ) : importPreview ? (
                <>
                  <div className="fy-transfer-stats">
                    <span>来源版本：{importPreview.manifest.appVersion}</span>
                    <span>来源平台：{importPreview.manifest.platform}</span>
                    <span>
                      包大小：
                      {formatBytes(importPreview.manifest.compressedBytes)}
                    </span>
                  </div>

                  <p
                    className="fy-transfer-pack-summary"
                    data-testid="import-pack-summary"
                  >
                    <strong>包内内容：</strong>
                    {importSummaryText || "无可导入项"}
                  </p>

                  {effectiveSecretsLocked ? (
                    <div className="fy-transfer-field-row">
                      <label className="fy-transfer-field">
                        <span>该迁移包包含加密 API Key，请输入口令解锁</span>
                        <Input
                          ref={importPassphraseInputRef}
                          type="password"
                          disabled={Boolean(importBusy)}
                          value={importPassphrase}
                          onChange={(e) => {
                            if (importBusyRef.current === "unlocking") {
                              importInspectGenerationRef.current += 1;
                              importBusyRef.current = false;
                              setImportBusy(false);
                            }
                            setImportPassphrase(e.target.value);
                            setImportPreview((current) =>
                              relockImportPreview(current),
                            );
                            setImportError(null);
                          }}
                          placeholder="输入导出时设置的迁移口令"
                          autoComplete="off"
                        />
                      </label>
                      <Button
                        disabled={
                          Boolean(importBusy) || !importPassphrase.trim()
                        }
                        onClick={() => void handleUnlockImportPassphrase()}
                      >
                        解锁加密密钥
                      </Button>
                    </div>
                  ) : importPreview.manifest.hasEncryptedSecrets ? (
                    <InlineNotice tone="info">
                      已解锁 {importPreview.decryptedApiKeyTargets.length}{" "}
                      端加密 API Key，导入时将自动写入并生效。
                    </InlineNotice>
                  ) : null}

                  <div className="fy-transfer-checks">
                    {IMPORT_CATEGORIES.map((category) => {
                      const count = category.getCount(importPreview);
                      const isEmpty = count === 0;
                      const checked = !isEmpty && importFlags[category.key];
                      return (
                        <label
                          key={category.key}
                          className="fy-transfer-check-row"
                          data-disabled={isEmpty ? "true" : undefined}
                        >
                          <Checkbox
                            checked={checked}
                            disabled={isEmpty || Boolean(importBusy)}
                            onCheckedChange={(v) => {
                              if (isEmpty) return;
                              setImportFlags((prev) => ({
                                ...prev,
                                [category.key]: Boolean(v),
                              }));
                            }}
                            label={category.label}
                          />
                          <span className="fy-transfer-check-label">
                            {category.label}
                          </span>
                          <span className="fy-transfer-check-count">
                            {isEmpty ? "0 项" : `${count} ${category.unit}`}
                          </span>
                        </label>
                      );
                    })}
                  </div>

                  {!hasImportableContent ? (
                    <InlineNotice tone="warning">
                      该迁移包中没有可导入的内容。
                    </InlineNotice>
                  ) : selectedImportCategoryCount === 0 ? (
                    <InlineNotice tone="warning">
                      请至少勾选一项要导入的内容，再确认导入。
                    </InlineNotice>
                  ) : null}
                </>
              ) : (
                <InlineNotice tone="info">
                  选择来自旧电脑的 <code>.fyagent-pack</code>{" "}
                  迁移包，系统会先校验文件完整性，再展示可导入明细。
                </InlineNotice>
              )}
            </div>

            {importBusy === "unlocking" || importBusy === "applying" ? (
              <div
                className="fy-transfer-loading"
                role="status"
                aria-live="polite"
              >
                <Spinner label="正在处理迁移包" />
                <span>
                  {importBusy === "unlocking"
                    ? "正在解锁加密密钥…"
                    : "正在写入所选配置…"}
                </span>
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
          active={effectiveTab === "ssh"}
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
              {sshTestResult?.hostKey?.status === "unknown_first_time" &&
              (sshTestResult.hostKey.fingerprints?.length ?? 0) > 0 ? (
                <div
                  className="fy-transfer-hostkey-box"
                  role="region"
                  aria-label="首次连接主机 SHA-256 指纹"
                >
                  <strong>
                    首次连接，请核对主机 SHA-256 指纹（
                    {sshTestResult.hostKey.lookupHost}）
                  </strong>
                  <ul className="fy-transfer-fingerprint-list">
                    {sshTestResult.hostKey.fingerprints!.map((fp) => (
                      <li
                        key={`${fp.algorithm}-${fp.fingerprintSha256}`}
                        className="fy-transfer-fingerprint-row"
                      >
                        <Badge tone="neutral">{fp.algorithm}</Badge>
                        <code>{fp.fingerprintSha256}</code>
                      </li>
                    ))}
                  </ul>
                  <p className="fy-transfer-hostkey-desc">
                    点击「预览远端推送清单」后勾选确认指纹，即可继续推送配置。
                  </p>
                </div>
              ) : null}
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
                        setSshHostKeyConfirmed(false);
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
                    {sshPreview.reachable
                      ? "已探测远端状态"
                      : sshHostKeyUnknown
                        ? "待确认主机指纹"
                        : sshHostKeyProbeFailed
                          ? "无法核对主机指纹"
                          : "未连通预览"}
                  </Badge>
                </div>
                {sshHostKeyUnknown ? (
                  <div
                    className="fy-transfer-hostkey-box"
                    role="region"
                    aria-label="首次连接主机指纹确认"
                    data-testid="ssh-hostkey-confirmation"
                  >
                    <strong>
                      首次连接，请核对主机 SHA-256 指纹（
                      {sshHostKey?.lookupHost}）
                    </strong>
                    <p className="fy-transfer-hostkey-desc">
                      此主机尚未保存在本机 known_hosts
                      中。请向主机管理员核对下方指纹一致后再继续推送。
                    </p>
                    {sshHostKeyFingerprints.length > 0 ? (
                      <>
                        <ul className="fy-transfer-fingerprint-list">
                          {sshHostKeyFingerprints.map((fp) => (
                            <li
                              key={`${fp.algorithm}-${fp.fingerprintSha256}`}
                              className="fy-transfer-fingerprint-row"
                            >
                              <Badge tone="neutral">{fp.algorithm}</Badge>
                              <code>{fp.fingerprintSha256}</code>
                            </li>
                          ))}
                        </ul>
                        <label className="fy-transfer-check-row">
                          <Checkbox
                            checked={sshHostKeyConfirmed}
                            onCheckedChange={(checked) =>
                              setSshHostKeyConfirmed(Boolean(checked))
                            }
                            label="我已核对并确认以上主机 SHA-256 指纹，继续推送配置"
                          />
                          <span>
                            我已核对并确认以上主机 SHA-256 指纹，继续推送配置
                          </span>
                        </label>
                      </>
                    ) : (
                      <InlineNotice tone="error">
                        未能获取可用的主机 SHA-256 指纹，请返回修改后重新预览。
                      </InlineNotice>
                    )}
                  </div>
                ) : null}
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

        {wslSupported ? (
          <FeatureTabPanel
            tabsId={tabsId}
            value="wsl"
            active={effectiveTab === "wsl"}
            layout="flow"
          >
            <div className="fy-transfer-body">
              {wslStatus?.supported === false ? (
                <InlineNotice tone="info">
                  {wslStatus.message ||
                    "WSL 同步仅在 Windows 电脑可用；在 macOS 上请使用「导出迁移包」或「推送到 SSH 远端」。"}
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
                        <Badge
                          tone={wslPreview.reachable ? "accent" : "warning"}
                        >
                          {wslPreview.reachable
                            ? "已探测 WSL 状态"
                            : "离线预览"}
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
                                  file.action === "update"
                                    ? "warning"
                                    : "accent"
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
        ) : null}
      </div>
    </Dialog>
  );
}
