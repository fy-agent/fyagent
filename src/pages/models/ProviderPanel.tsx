import type { AppMode } from "../../domain/configuration/types/proxy";
import type { ClaudeQuickSetupOutcome } from "../../shared/features/claude-quick-setup";
import {
  lazy,
  Suspense,
  useCallback,
  useEffect,
  useRef,
  useState,
  useSyncExternalStore,
} from "react";
import { useLocation, useNavigate } from "react-router-dom";
import { useQueryClient } from "@tanstack/react-query";
import {
  API_PROTOCOL_LABELS,
  defaultApiProtocol,
  isToolOnlyApi,
  providerApiCredentialError,
  type ApiProtocol,
} from "../../domain/configuration/providerApi";
import { InlineModelProbeButton } from "../../shared/features/controls/InlineModelProbeButton";
import {
  ProviderApiFields,
  type ProviderApiFormFill,
} from "../../shared/features/controls/ProviderApiFields";
import {
  appendAgentReturnToPath,
  agentReturnDescriptorFromManagementSearch,
} from "../../shared/features/agent-navigation";
import type {
  ChangeJobSnapshot,
  ChangePlan,
  ChangePlanErrorCode,
} from "../../shared/features/change-plans";
import { isChangeSnapshotId } from "../../shared/features/change-snapshots";
import { formatSnapshotAppLabel } from "../../shared/features/change-snapshots-ui/formatters";
import {
  getUndoEpochSnapshot,
  subscribeUndoEpoch,
} from "../../shared/features/change-snapshots-ui/invalidateAfterUndo";
import { notifyUndoableChange } from "../../shared/features/change-snapshots-ui/undoToastStore";
import { useFeatures } from "../../shared/features/provider";
import {
  featureKeys,
  markFirstUseGuideCompleted,
  useProviderSummary,
} from "../../shared/features/queries";
import type {
  CodexProviderMutationWarning,
  ModelWriteTarget,
  ProviderAppId,
  ProviderQuickSetupRequest,
} from "../../shared/features/types";
import { Button } from "../../shared/ui/Button";
import {
  Badge,
  Checkbox,
  InlineNotice,
  Input,
  SecretInput,
  Spinner,
} from "../../shared/ui/primitives";
import { CatalogDetail } from "../../shared/ui/catalog";
import { FieldFeedback, focusControl, type Notice } from "./feedback";
import {
  buildQuickSetupRequest,
  CLAUDE_EXPLICIT_V1_WARNING,
  claudeBaseUrlHasExplicitV1Path,
  invalidBaseUrlMessage,
  isHttpUrl,
  QUICK_SETUP_PROVIDER_IDS,
  validateQuickSetup,
  type QuickSetupErrors,
} from "./quickSetup";
import { GroupedModelChips, ModelVendorIcon } from "./modelChips";
import { ModelConnectivityTest } from "./ModelConnectivityTest";
import {
  ModelsPanelHeader,
  NoticeView,
  useModelsDraftCommit,
} from "./modelsShared";
import { XaiSubscriptionSection } from "./XaiSubscriptionSection";
import { CodexSavePlanWorkspace, hasUnconfirmedAuthority } from "./apply";
import { hasElevatedPlanRisk } from "./apply/planRisk";
import {
  changePlanErrorCode,
  isActiveJobStatus,
  isCredentialChangePlanErrorCode,
  type CredentialChangePlanErrorCode,
} from "../../shared/features/change-plans-ui/changePlanErrors";
import {
  describeChangePlanCredentialError,
  type CredentialErrorActionKind,
} from "../../shared/features/change-plans-ui/view-model";
import { extractTargetReceipt } from "../../shared/features/write-receipts";
import { addUniqueModelIds } from "./workBuddyModels";
import {
  buildProviderQuickSetupWriteRequest,
  describeReceiptOutcome,
  type BlockedWriteRecord,
  type WriteOutcomeView,
} from "./writeReceipts";
import {
  reconcileTargetAuthority,
  type TargetReconciliationResult,
} from "./writeReconcile";

const ProviderModesPanel = lazy(() =>
  import("./ProviderModesPanel").then((module) => ({
    default: module.ProviderModesPanel,
  })),
);

const WARNING_COPY: Record<CodexProviderMutationWarning, string> = {
  CODEX_WEBSOCKET_NON_GPT_MODEL:
    "当前模型可能与此连接方式不兼容，请确认后使用。",
  CODEX_WEBSOCKET_PROXY_MAY_BE_UNSUPPORTED:
    "当前网络代理可能影响连接，请确认后使用。",
};

function sanitizeWarningCodes(
  ...groups: ReadonlyArray<readonly string[] | undefined>
): CodexProviderMutationWarning[] {
  return [
    ...new Set(
      groups
        .flatMap((group) => group ?? [])
        .filter((code): code is CodexProviderMutationWarning =>
          Object.prototype.hasOwnProperty.call(WARNING_COPY, code),
        ),
    ),
  ];
}

const PROVIDER_LABELS: Readonly<Record<ProviderAppId, string>> = {
  claude: "Claude Code",
  codex: "Codex",
  grokbuild: "Grok Build",
};

const PROVIDER_DEFAULT_NAMES: Readonly<Record<ProviderAppId, string>> = {
  claude: "FyAgent Claude",
  codex: "FyAgent Codex",
  grokbuild: "FyAgent Grok Build",
};

export function ProviderPanel({
  app,
  active,
  writesBlocked,
  blockedRecord,
  onBlockWrites,
  onRecoverWrites,
  initialForm,
}: {
  app: ProviderAppId;
  active: boolean;
  writesBlocked: boolean;
  blockedRecord?: BlockedWriteRecord;
  onBlockWrites: (
    app: ProviderAppId,
    record?: Omit<BlockedWriteRecord, "target">,
  ) => void;
  onRecoverWrites: (app: ProviderAppId) => void;
  initialForm?: ProviderApiFormFill;
}) {
  const navigate = useNavigate();
  const { search } = useLocation();
  const { ports } = useFeatures();
  const summaryQuery = useProviderSummary(app, active);
  const queryClient = useQueryClient();
  const refreshProviderModes = useCallback(async () => {
    if (app === "grokbuild") return;
    await Promise.all(
      [
        featureKeys.providerMode(app),
        featureKeys.providerStack(app),
        featureKeys.providerList(app),
      ].map((queryKey) => queryClient.invalidateQueries({ queryKey })),
    );
  }, [app, queryClient]);
  const [modeView, setModeView] = useState<AppMode>("direct");
  const [name, setName] = useState(
    initialForm?.name ?? PROVIDER_DEFAULT_NAMES[app],
  );
  const [baseUrl, setBaseUrl] = useState(initialForm?.connection.baseUrl ?? "");
  const [apiKey, setApiKeyState] = useState("");
  const apiKeyRef = useRef("");
  const [modelId, setModelId] = useState(initialForm?.connection.modelId ?? "");
  const [protocol, setProtocol] = useState<ApiProtocol>(
    initialForm?.connection.protocol ?? defaultApiProtocol(app),
  );
  const [requiresFreshKey, setRequiresFreshKey] = useState(
    Boolean(initialForm),
  );
  const [committedState, setCommittedState] = useState<{
    snapshot: {
      name: string;
      baseUrl: string;
      modelId: string;
      protocol: ApiProtocol;
      imageExtension: boolean;
      websockets: boolean;
    } | null;
    undoEpoch: number;
  }>(() => ({
    snapshot: initialForm
      ? null
      : {
          name: PROVIDER_DEFAULT_NAMES[app],
          baseUrl: "",
          modelId: "",
          protocol: defaultApiProtocol(app),
          imageExtension: false,
          websockets: false,
        },
    undoEpoch: getUndoEpochSnapshot(),
  }));
  const setCommittedSnapshot = useCallback(
    (
      snapshot: {
        name: string;
        baseUrl: string;
        modelId: string;
        protocol: ApiProtocol;
        imageExtension: boolean;
        websockets: boolean;
      } | null,
    ) => {
      setCommittedState({ snapshot, undoEpoch: getUndoEpochSnapshot() });
    },
    [],
  );
  const [fetchedModelIds, setFetchedModelIds] = useState<string[]>([]);
  const [ownedByById, setOwnedByById] = useState<Record<string, string>>({});
  const [fetchBusy, setFetchBusy] = useState(false);
  const [probeBusy, setProbeBusy] = useState(false);
  const [imageExtension, setImageExtension] = useState(false);
  const [websockets, setWebsockets] = useState(false);
  const [errors, setErrors] = useState<QuickSetupErrors>({});
  const [busy, setBusy] = useState(false);
  const [subscriptionBusy, setSubscriptionBusy] = useState(false);
  const [notice, setNotice] = useState<Notice | null>(null);
  const [warningCodes, setWarningCodes] = useState<
    CodexProviderMutationWarning[]
  >([]);
  const [codexSaveRequest, setCodexSaveRequest] =
    useState<ProviderQuickSetupRequest | null>(null);
  const [codexWriteTargets, setCodexWriteTargets] = useState<
    readonly ModelWriteTarget[]
  >([]);
  const [codexSavePlan, setCodexSavePlan] = useState<ChangePlan | null>(null);
  const [codexAutoJob, setCodexAutoJob] = useState<ChangeJobSnapshot | null>(
    null,
  );
  const [codexSavePreviewError, setCodexSavePreviewError] = useState<{
    code: ChangePlanErrorCode;
    message?: string;
  } | null>(null);
  const [saveCredentialError, setSaveCredentialError] =
    useState<CredentialChangePlanErrorCode | null>(null);
  const [saveFeedbackFocusTick, setSaveFeedbackFocusTick] = useState(0);
  const writeLock = useRef(false);
  const [directOutcomeView, setDirectOutcomeView] =
    useState<WriteOutcomeView | null>(null);
  const [showDirectDetails, setShowDirectDetails] = useState(false);
  const [recheckFeedback, setRecheckFeedback] =
    useState<TargetReconciliationResult | null>(null);
  const [claudeOutcome, setClaudeOutcome] =
    useState<ClaudeQuickSetupOutcome | null>(null);
  const previewGeneration = useRef(0);
  const draftScopeEpochRef = useRef(0);
  const submittedScopeKeyRef = useRef("");
  const activeRef = useRef(active);
  const submittedRevisionRef = useRef(0);
  const submittedSnapshotRef = useRef<{
    name: string;
    baseUrl: string;
    modelId: string;
    protocol: ApiProtocol;
    imageExtension: boolean;
    websockets: boolean;
  } | null>(null);
  const mountedRef = useRef(true);
  const undoEpoch = useSyncExternalStore(
    subscribeUndoEpoch,
    getUndoEpochSnapshot,
    getUndoEpochSnapshot,
  );
  const saveFeedbackRef = useRef<HTMLDivElement>(null);
  const nameInputRef = useRef<HTMLInputElement>(null);
  const baseUrlInputRef = useRef<HTMLInputElement>(null);
  const apiKeyInputRef = useRef<HTMLInputElement>(null);
  const modelIdInputRef = useRef<HTMLInputElement>(null);
  const draftCommit = useModelsDraftCommit(Boolean(initialForm));
  const providerId = QUICK_SETUP_PROVIDER_IDS[app];
  const currentScopeKey = useCallback(
    () => `${app}:${providerId}:${draftScopeEpochRef.current}`,
    [app, providerId],
  );
  const openAuthConnections = useCallback(() => {
    const descriptor = agentReturnDescriptorFromManagementSearch(search);
    const path =
      app === "codex" ? "/auth?consumer=codex&view=connections" : "/auth";
    navigate(descriptor ? appendAgentReturnToPath(path, descriptor) : path);
  }, [app, navigate, search]);
  const presentCredentialError = useCallback(
    (code: CredentialChangePlanErrorCode) => {
      setSaveCredentialError(code);
      setNotice(null);
      if (code === "missing_api_key") {
        setErrors((current) => ({
          ...current,
          apiKey: "尚未填写 API Key，请补充后再保存。",
        }));
        focusControl(apiKeyInputRef.current);
        return;
      }
      setSaveFeedbackFocusTick((tick) => tick + 1);
    },
    [],
  );
  useEffect(() => {
    if (saveFeedbackFocusTick === 0 || saveCredentialError === null) return;
    focusControl(saveFeedbackRef.current);
  }, [saveFeedbackFocusTick, saveCredentialError]);
  const restoredAfterUndo =
    undoEpoch > committedState.undoEpoch &&
    !summaryQuery.isFetching &&
    summaryQuery.data !== undefined;
  const committedSnapshot = restoredAfterUndo
    ? summaryQuery.data.providers[providerId]?.connection
      ? {
          name: summaryQuery.data.providers[providerId].name,
          baseUrl: summaryQuery.data.providers[providerId].connection.baseUrl,
          modelId: summaryQuery.data.providers[providerId].connection.modelId,
          protocol: summaryQuery.data.providers[providerId].connection.protocol,
          imageExtension: false,
          websockets: false,
        }
      : {
          name: PROVIDER_DEFAULT_NAMES[app],
          baseUrl: "",
          modelId: "",
          protocol: defaultApiProtocol(app),
          imageExtension: false,
          websockets: false,
        }
    : committedState.snapshot;
  const hasUnsavedDraft =
    committedSnapshot === null ||
    apiKey !== "" ||
    name !== committedSnapshot.name ||
    baseUrl !== committedSnapshot.baseUrl ||
    modelId !== committedSnapshot.modelId ||
    protocol !== committedSnapshot.protocol ||
    imageExtension !== committedSnapshot.imageExtension ||
    websockets !== committedSnapshot.websockets;

  const clearPendingDirectWrite = () => {
    setSaveCredentialError(null);
    if (!codexAutoJob && (codexSaveRequest || codexSavePlan || codexSavePreviewError)) {
      setCodexSaveRequest(null);
      setCodexWriteTargets([]);
      setCodexSavePlan(null);
      setCodexSavePreviewError(null);
      writeLock.current = false;
    }
    if (!writesBlocked) {
      setDirectOutcomeView(null);
      setShowDirectDetails(false);
    }
  };

  const setApiKey = (value: string) => {
    apiKeyRef.current = value;
    setApiKeyState(value);
    setErrors((current) =>
      current.apiKey ? { ...current, apiKey: undefined } : current,
    );
    clearPendingDirectWrite();
    draftCommit.markDirty();
  };
  const clearApiKey = () => {
    apiKeyRef.current = "";
    if (mountedRef.current) setApiKeyState("");
  };

  useEffect(() => {
    mountedRef.current = true;
    return () => {
      mountedRef.current = false;
      apiKeyRef.current = "";
    };
  }, []);

  const { resetVersion: draftVersion } = draftCommit;
  useEffect(() => {
    activeRef.current = active;
    previewGeneration.current += 1;
  }, [active, draftVersion]);

  const providerExists = Boolean(summaryQuery.data?.providers[providerId]);
  const currentId = summaryQuery.data?.currentId ?? "";
  const savedConnection = summaryQuery.data?.providers[providerId]?.connection;
  const canRetainCodexCredential =
    app === "codex" &&
    !requiresFreshKey &&
    savedConnection !== undefined &&
    savedConnection.baseUrl === baseUrl.trim() &&
    savedConnection.protocol === protocol;

  const restrictedPlan = isToolOnlyApi(baseUrl, apiKey);
  const fillApiForm = (value: ProviderApiFormFill) => {
    draftScopeEpochRef.current += 1;
    setRequiresFreshKey(true);
    setName(value.name);
    setBaseUrl(value.connection.baseUrl);
    setModelId(value.connection.modelId);
    setProtocol(value.connection.protocol);
    clearApiKey();
    setFetchedModelIds([]);
    setOwnedByById({});
    setImageExtension(false);
    setWebsockets(false);
    setErrors({});
    setNotice(null);
    setSaveCredentialError(null);
    setClaudeOutcome(null);
    setWarningCodes([]);
    setCodexSaveRequest(null);
    setCodexWriteTargets([]);
    setCodexSavePlan(null);
    setCodexAutoJob(null);
    setCodexSavePreviewError(null);
    clearPendingDirectWrite();
    draftCommit.markDirty();
  };

  const fetchProviderModels = async () => {
    if (fetchBusy || busy || writesBlocked || restrictedPlan) return;
    if (!isHttpUrl(baseUrl.trim())) {
      setErrors((current) => ({
        ...current,
        baseUrl: invalidBaseUrlMessage(app),
      }));
      baseUrlInputRef.current?.focus();
      return;
    }
    if (!apiKeyRef.current.trim()) {
      setErrors((current) => ({ ...current, apiKey: "请输入 API Key" }));
      apiKeyInputRef.current?.focus();
      return;
    }
    const credentialError = providerApiCredentialError(
      baseUrl,
      apiKeyRef.current,
      protocol,
    );
    if (credentialError) {
      setErrors((current) => ({ ...current, apiKey: credentialError }));
      return;
    }
    setFetchBusy(true);
    setErrors((current) => ({
      ...current,
      baseUrl: undefined,
      apiKey: undefined,
    }));
    try {
      const models = await ports.providers.fetchModels(
        baseUrl.trim(),
        apiKeyRef.current.trim(),
      );
      if (!mountedRef.current) return;
      const ids = models.map((model) => model.id);
      const nextOwned: Record<string, string> = {};
      for (const model of models) {
        if (model.ownedBy) nextOwned[model.id] = model.ownedBy;
      }
      setOwnedByById((current) => ({ ...current, ...nextOwned }));
      setFetchedModelIds((current) => addUniqueModelIds(current, ids));
    } catch {
      if (mountedRef.current) {
        setNotice({
          tone: "error",
          title: "模型读取失败",
          description: "请检查地址、凭据和服务状态后重试。",
        });
      }
    } finally {
      if (mountedRef.current) setFetchBusy(false);
    }
  };

  const selectableModelIds = addUniqueModelIds(
    fetchedModelIds,
    modelId ? [modelId] : [],
  );

  const prepareModelProbe = () => {
    if (restrictedPlan) return false;
    const credentialError = providerApiCredentialError(
      baseUrl,
      apiKeyRef.current,
      protocol,
    );
    if (credentialError) {
      setErrors((current) => ({ ...current, apiKey: credentialError }));
      return false;
    }
    if (!isHttpUrl(baseUrl.trim())) {
      setErrors((current) => ({
        ...current,
        baseUrl: invalidBaseUrlMessage(app),
      }));
      baseUrlInputRef.current?.focus();
      return false;
    }
    if (!apiKeyRef.current.trim()) {
      setErrors((current) => ({ ...current, apiKey: "请输入 API Key" }));
      apiKeyInputRef.current?.focus();
      return false;
    }
    setErrors((current) => ({
      ...current,
      baseUrl: undefined,
      apiKey: undefined,
    }));
    return true;
  };

  const requestSave = () => {
    if (
      writeLock.current ||
      subscriptionBusy ||
      writesBlocked ||
      !hasUnsavedDraft
    )
      return;
    const validated = validateQuickSetup(
      {
        name,
        baseUrl,
        apiKey: apiKeyRef.current,
        modelId,
        protocol,
      },
      app,
      canRetainCodexCredential,
    );
    if (!validated.ok) {
      setErrors(validated.errors);
      const firstInvalidField = (
        ["name", "baseUrl", "apiKey", "modelId"] as const
      ).find((field) => validated.errors[field]);
      const fieldRefs = {
        name: nameInputRef,
        baseUrl: baseUrlInputRef,
        apiKey: apiKeyInputRef,
        modelId: modelIdInputRef,
      };
      if (firstInvalidField) fieldRefs[firstInvalidField].current?.focus();
      return;
    }
    setErrors({});
    setSaveCredentialError(null);
    const targets = summaryQuery.data?.writeTargets ?? [];
    if (app !== "claude" && targets.length === 0) return;
    const request = buildQuickSetupRequest(
      app,
      validated.value,
      app === "codex" ? { imageExtension, websockets } : undefined,
    );
    const revision = draftCommit.captureRevision();
    const scopeKey = currentScopeKey();
    submittedScopeKeyRef.current = scopeKey;
    submittedSnapshotRef.current = {
      name,
      baseUrl,
      modelId,
      protocol,
      imageExtension,
      websockets,
    };
    if (app === "codex") {
      setCodexWriteTargets(targets);
      void submit(request, revision, scopeKey);
    } else if (app === "claude") {
      void saveClaude(request, revision, scopeKey);
    } else {
      void submit(request, revision, scopeKey);
    }
  };

  const saveClaude = async (
    request: ProviderQuickSetupRequest,
    revision: number,
    submittedScopeKey: string,
  ) => {
    if (writeLock.current || writesBlocked) return;
    writeLock.current = true;
    setBusy(true);
    setNotice(null);
    setSaveCredentialError(null);
    setClaudeOutcome(null);
    const generation = previewGeneration.current;
    let preview: Awaited<
      ReturnType<typeof ports.providers.previewClaudeQuickSetup>
    >;
    try {
      preview = await ports.providers.previewClaudeQuickSetup(request);
    } catch {
      writeLock.current = false;
      if (mountedRef.current) setBusy(false);
      if (
        mountedRef.current &&
        activeRef.current &&
        generation === previewGeneration.current &&
        draftCommit.isCurrentRevision(revision)
      ) {
        setNotice({
          tone: "error",
          title: "无法读取保存范围",
          description: "草稿和凭据已保留，请重试。",
        });
      }
      return;
    }
    if (
      !mountedRef.current ||
      !activeRef.current ||
      generation !== previewGeneration.current ||
      !draftCommit.isCurrentRevision(revision)
    ) {
      writeLock.current = false;
      if (mountedRef.current) setBusy(false);
      return;
    }
    let rereadAttempted = false;
    try {
      const outcome = await ports.providers.applyClaudeQuickSetupPreview({
        previewId: preview.previewId,
      });
      // The keyed panel may unmount on target switch while ModelsPage lives.
      // Preserve uncertain write authority in that parent before UI admission.
      if (outcome.overall === "unknown" || outcome.overall === "partial")
        onBlockWrites(app);
      if (outcome.providerState === "applied") {
        markFirstUseGuideCompleted(queryClient, ports);
      }
      let refreshed: Awaited<ReturnType<typeof summaryQuery.refetch>> | null =
        null;
      try {
        refreshed = await summaryQuery.refetch();
        void refreshProviderModes();
      } catch {
        refreshed = null;
      } finally {
        rereadAttempted = true;
      }
      const rereadData =
        refreshed !== null && !refreshed.isError ? refreshed.data : undefined;
      const rereadSucceeded = rereadData !== undefined;
      const activeIdConfirmed =
        rereadSucceeded && rereadData.currentId === providerId;
      if (
        ((outcome.overall === "applied" &&
          (!rereadSucceeded || activeIdConfirmed)) ||
          outcome.overall === "partial") &&
        isChangeSnapshotId(outcome.snapshotId)
      ) {
        notifyUndoableChange({
          snapshotId: outcome.snapshotId,
          summary: "保存 Claude Code 模型配置",
          apps: ["claude"],
        });
      }
      if (!mountedRef.current) return;
      setClaudeOutcome(outcome);
      if (
        outcome.overall === "applied" &&
        outcome.providerState === "applied" &&
        activeIdConfirmed &&
        currentScopeKey() === submittedScopeKey &&
        draftCommit.isCurrentRevision(revision)
      ) {
        draftCommit.commitRevision(revision);
        if (submittedSnapshotRef.current) {
          setCommittedSnapshot(submittedSnapshotRef.current);
        }
        setErrors({});
        clearApiKey();
      }
      const notices: Record<ClaudeQuickSetupOutcome["overall"], Notice> = {
        applied:
          rereadSucceeded && !activeIdConfirmed
            ? {
                tone: "warning",
                title: "模型设置已保存，待确认",
                description: "请刷新状态后确认当前配置。",
              }
            : {
                tone: "info",
                title: "模型设置已保存并设为当前配置",
                description:
                  "两个文件的结果已分别确认。请在 Claude 中刷新或新建会话后查看更改。",
              },
        partial: {
          tone: "warning",
          title: "模型条目已保存，部分文件未完成",
          description: "请分别检查文件结果，模型条目会保留。",
        },
        stale: {
          tone: "warning",
          title: "保存范围已变化，未写入",
          description: "草稿和凭据已保留，请重试。",
        },
        rolledBack: {
          tone: "error",
          title: "未能保存设置，已还原之前的状态",
          description: "草稿和凭据已保留，请重试。",
        },
        unknown: {
          tone: "error",
          title: "无法确认当前设置",
          description: "已暂停继续保存。请分别检查文件结果。",
        },
      };
      setNotice(notices[outcome.overall]);
    } catch {
      onBlockWrites(app);
      if (mountedRef.current) {
        setClaudeOutcome({
          contractVersion: 1,
          overall: "unknown",
          providerState: "unknown",
          files: [
            { target: "claude_settings", state: "unknown" },
            { target: "claude_mcp", state: "unknown" },
          ],
        });
        setNotice({
          tone: "error",
          title: "无法确认当前设置",
          description: "已暂停继续保存。请分别检查文件结果。",
        });
      }
    } finally {
      if (!rereadAttempted) {
        try {
          await summaryQuery.refetch();
          void refreshProviderModes();
        } catch {
          /* The native outcome remains authoritative. */
        }
      }
      writeLock.current = false;
      if (mountedRef.current) setBusy(false);
    }
  };

  const handleRecheckDirect = async () => {
    if (busy) return;
    setBusy(true);
    setRecheckFeedback(null);
    try {
      const result = await reconcileTargetAuthority(
        ports,
        queryClient,
        app,
        blockedRecord,
      );
      if (!mountedRef.current) return;
      if (result.ok) {
        writeLock.current = false;
        onRecoverWrites(app);
        setDirectOutcomeView(null);
        setShowDirectDetails(false);
        setNotice(null);
      } else {
        setRecheckFeedback(result);
      }
    } finally {
      if (mountedRef.current) setBusy(false);
    }
  };

  const handleConfirmDivergentDirect = async () => {
    if (busy) return;
    setBusy(true);
    try {
      const reread = await summaryQuery.refetch();
      if (!mountedRef.current) return;
      if (
        !reread.isError &&
        reread.data &&
        reread.data.live?.state !== "unreadable"
      ) {
        writeLock.current = false;
        onRecoverWrites(app);
        setRecheckFeedback(null);
        setDirectOutcomeView(null);
        setShowDirectDetails(false);
        setNotice(null);
      }
    } finally {
      if (mountedRef.current) setBusy(false);
    }
  };

  const submit = async (
    request: ProviderQuickSetupRequest,
    submittedRevision: number,
    submittedScopeKey: string,
  ) => {
    if (writeLock.current || writesBlocked) return;
    writeLock.current = true;
    setBusy(true);
    setErrors({});
    setNotice(null);
    setSaveCredentialError(null);
    setDirectOutcomeView(null);
    setShowDirectDetails(false);
    setRecheckFeedback(null);
    setWarningCodes([]);
    if (app === "codex") {
      submittedRevisionRef.current = submittedRevision;
      submittedScopeKeyRef.current = submittedScopeKey;
      setCodexSavePreviewError(null);
      setCodexAutoJob(null);
      let nextPlan: ChangePlan;
      try {
        nextPlan =
          await ports.changePlans.createCodexProviderUpsertPlan(request);
      } catch (cause) {
        const code = changePlanErrorCode(cause);
        writeLock.current = false;
        if (mountedRef.current) {
          setBusy(false);
          if (isCredentialChangePlanErrorCode(code)) {
            setCodexSaveRequest(null);
            setCodexSavePlan(null);
            setCodexSavePreviewError(null);
            presentCredentialError(code);
          } else {
            setCodexSaveRequest(request);
            setCodexSavePlan(null);
            setCodexSavePreviewError({ code });
          }
        }
        return;
      }
      if (!mountedRef.current) {
        writeLock.current = false;
        return;
      }
      setWarningCodes(
        sanitizeWarningCodes(nextPlan.risks.map((risk) => risk.code)),
      );
      if (nextPlan.status === "ready" && !hasElevatedPlanRisk(nextPlan)) {
        let outcome: Awaited<
          ReturnType<typeof ports.changePlans.applyChangePlan>
        >;
        try {
          outcome = await ports.changePlans.applyChangePlan({
            planId: nextPlan.planId,
            planDigest: nextPlan.planDigest,
          });
        } catch (applyCause) {
          // Admission is unknown after applyChangePlan throws; preserve writes block AND draft/API key.
          onBlockWrites(app);
          if (mountedRef.current) {
            setCodexSaveRequest(request);
            setCodexSavePlan(nextPlan);
            setCodexSavePreviewError({
              code: changePlanErrorCode(applyCause),
            });
            setNotice({
              tone: "error",
              title: "无法确认当前设置",
              description:
                "为避免覆盖现有设置，已暂停继续保存。请重新打开页面并检查当前配置。",
            });
            setBusy(false);
          }
          return;
        }
        if (outcome.kind === "rejected") {
          writeLock.current = false;
          if (mountedRef.current) {
            setBusy(false);
            if (isCredentialChangePlanErrorCode(outcome.errorCode)) {
              setCodexSaveRequest(null);
              setCodexSavePlan(null);
              setCodexSavePreviewError(null);
              presentCredentialError(outcome.errorCode);
            } else {
              setCodexSaveRequest(request);
              setCodexSavePlan(nextPlan);
              setCodexSavePreviewError({ code: outcome.errorCode });
            }
          }
          return;
        }
        let finalJob = outcome.job;
        try {
          finalJob = await ports.changePlans.getChangeJob(outcome.job.jobId);
        } catch {
          // Retain the admitted job snapshot when status readback fails.
        }
        const unconfirmed = hasUnconfirmedAuthority(finalJob);
        if (unconfirmed) {
          onBlockWrites(app);
        }
        if (!mountedRef.current) {
          if (isActiveJobStatus(finalJob.status)) {
            onBlockWrites(app);
          } else if (
            !unconfirmed &&
            (finalJob.status === "succeeded" || finalJob.status === "warning")
          ) {
            markFirstUseGuideCompleted(queryClient, ports);
            if (isChangeSnapshotId(finalJob.snapshotId)) {
              notifyUndoableChange({
                snapshotId: finalJob.snapshotId,
                summary: "保存 Codex 模型配置",
                apps: ["codex"],
              });
            }
          }
          void queryClient.invalidateQueries({
            queryKey: featureKeys.providerSummary(app),
          });
          void refreshProviderModes();
          return;
        }
        const consumedPlan: ChangePlan = { ...nextPlan, status: "consumed" };
        if (!isActiveJobStatus(finalJob.status)) {
          if (finalJob.status === "succeeded" && !unconfirmed) {
            setBusy(false);
            handleCodexSaveTerminal(finalJob);
            return;
          }
          setCodexSaveRequest(request);
          setCodexSavePlan(consumedPlan);
          setCodexAutoJob(finalJob);
          setBusy(false);
          return;
        }
        setCodexSaveRequest(request);
        setCodexSavePlan(consumedPlan);
        setCodexAutoJob(finalJob);
        setBusy(false);
        return;
      }
      setCodexSaveRequest(request);
      setCodexSavePlan(nextPlan);
      setBusy(false);
      return;
    }

    let authorityRereadAttempted = false;
    let keepWriteLock = false;
    // Always mint a fresh operationId for each new or retried user submission
    const directWrite = buildProviderQuickSetupWriteRequest(app);
    try {
      const applyResult = await ports.providers.applyQuickSetupWithResult(
        request,
        app,
        directWrite,
      );
      if (applyResult.receipt && applyResult.receipt.outcome !== "confirmed") {
        const view = describeReceiptOutcome(applyResult.receipt, {
          targetLabel: PROVIDER_LABELS[app],
        });
        if (view.blocksWrites) {
          keepWriteLock = true;
          onBlockWrites(app, {
            outcome:
              view.outcome === "rollback_failed"
                ? "rollback_failed"
                : "unknown",
            stage: applyResult.receipt.stage,
            reason: applyResult.receipt.reason,
            beforeRevision: applyResult.receipt.beforeRevision,
            paths: (summaryQuery.data?.writeTargets ?? []).map(
              (item) => item.path,
            ),
          });
        }
        if (mountedRef.current) {
          setDirectOutcomeView(view);
          setShowDirectDetails(false);
          setNotice(view.notice);
        }
        return;
      }
      markFirstUseGuideCompleted(queryClient, ports);
      let refreshed: Awaited<ReturnType<typeof summaryQuery.refetch>> | null =
        null;
      try {
        refreshed = await summaryQuery.refetch();
      } catch {
        refreshed = null;
      } finally {
        authorityRereadAttempted = true;
      }
      const activeIdConfirmed =
        refreshed !== null &&
        !refreshed.isError &&
        refreshed.data?.currentId === providerId;
      if (activeIdConfirmed && isChangeSnapshotId(applyResult.snapshotId)) {
        notifyUndoableChange({
          snapshotId: applyResult.snapshotId,
          summary: `保存 ${formatSnapshotAppLabel(app)} 模型配置`,
          apps: [app],
        });
      }
      if (!mountedRef.current) return;
      setDirectOutcomeView(null);
      const warnings = sanitizeWarningCodes(applyResult.warningCodes);
      setWarningCodes(warnings);
      const hasPartialWarning = applyResult.value.warnings.length > 0;
      if (!activeIdConfirmed) {
        setNotice({
          tone: "warning",
          title: "模型设置已保存，待确认",
          description: "请刷新状态后确认当前配置。",
        });
      } else {
        if (
          currentScopeKey() === submittedScopeKey &&
          draftCommit.isCurrentRevision(submittedRevision)
        ) {
          draftCommit.commitRevision(submittedRevision);
          if (submittedSnapshotRef.current) {
            setCommittedSnapshot(submittedSnapshotRef.current);
          }
          setErrors({});
          clearApiKey();
        }
        setNotice({
          tone: warnings.length || hasPartialWarning ? "warning" : "info",
          title: "模型设置已保存并设为当前配置",
          description: hasPartialWarning
            ? "保存完成，但部分设置仍需确认。"
            : app === "grokbuild"
              ? "保存完成，请在 Grok Build 中检查是否已采用新配置。"
              : "请在应用中刷新或新建会话后查看更改。",
        });
      }
    } catch (error) {
      const receipt = extractTargetReceipt(error);
      const legacyRollbackConfirmed =
        receipt === null &&
        typeof error === "object" &&
        error !== null &&
        "code" in error &&
        error.code === "APPLY_FAILED_ROLLED_BACK";
      const view = describeReceiptOutcome(receipt, {
        targetLabel: PROVIDER_LABELS[app],
        ...(legacyRollbackConfirmed
          ? { legacyOutcome: "rollback_verified" as const }
          : {}),
      });
      if (view.blocksWrites) {
        keepWriteLock = true;
        onBlockWrites(app, {
          outcome:
            view.outcome === "rollback_failed" ? "rollback_failed" : "unknown",
          ...(receipt?.stage ? { stage: receipt.stage } : {}),
          ...(receipt?.reason ? { reason: receipt.reason } : {}),
          beforeRevision: receipt?.beforeRevision ?? "unversioned",
          paths: (summaryQuery.data?.writeTargets ?? []).map(
            (item) => item.path,
          ),
        });
      }
      if (mountedRef.current) {
        setDirectOutcomeView(view);
        setShowDirectDetails(false);
        setNotice(view.notice);
      }
    } finally {
      if (!authorityRereadAttempted) {
        try {
          await summaryQuery.refetch();
        } catch {
          /* Preserve parsed write outcome if reread fails. */
        }
      }
      if (mountedRef.current) setBusy(false);
      if (!keepWriteLock) writeLock.current = false;
    }
  };

  const handleCodexSaveDismiss = useCallback(() => {
    setCodexSaveRequest(null);
    setCodexWriteTargets([]);
    setCodexSavePlan(null);
    setCodexAutoJob(null);
    setCodexSavePreviewError(null);
    writeLock.current = false;
    if (mountedRef.current) setBusy(false);
  }, []);

  const handleCodexSavePlanChange = useCallback((plan: ChangePlan | null) => {
    setCodexSavePlan(plan);
    if (plan) {
      setCodexSavePreviewError(null);
      setWarningCodes(
        sanitizeWarningCodes(plan.risks.map((risk) => risk.code)),
      );
    }
  }, []);

  const handleCodexSaveTerminal = useCallback(
    (job: ChangeJobSnapshot) => {
      const submittedRevision = submittedRevisionRef.current;
      const submittedScopeKey = submittedScopeKeyRef.current;
      const unconfirmed = hasUnconfirmedAuthority(job);
      if (unconfirmed) {
        writeLock.current = true;
        onBlockWrites(app);
      }
      const applied =
        !unconfirmed &&
        (job.status === "succeeded" || job.status === "warning");
      void (async () => {
        let refreshed: Awaited<ReturnType<typeof summaryQuery.refetch>> | null;
        try {
          refreshed = await summaryQuery.refetch();
          void refreshProviderModes();
        } catch {
          refreshed = null;
        }
        if (!mountedRef.current) return;
        const activeIdConfirmed =
          refreshed !== null &&
          !refreshed.isError &&
          refreshed.data?.currentId === providerId;
        const liveDescription = job.liveConfigChanged
          ? "重启或新建会话后即可使用新的设置。"
          : "请在应用中刷新或新建会话后查看更改。";
        if (unconfirmed) {
          setNotice({
            tone: "error",
            title: "无法确认当前设置",
            description:
              "为避免覆盖现有设置，已暂停继续保存。请重新打开页面并检查当前配置。",
          });
          return;
        }
        writeLock.current = false;
        if (job.status === "failed" || job.status === "cancelled") {
          setNotice({
            tone: "error",
            title:
              job.resultCode === "writer_failed_baseline_restored"
                ? "未能保存设置，已还原之前的状态"
                : "未能保存设置",
            description: "请检查输入后重试。",
          });
          return;
        }
        if (!applied) return;
        markFirstUseGuideCompleted(queryClient, ports);
        if (!activeIdConfirmed) {
          setNotice({
            tone: "warning",
            title: "模型设置已保存，待确认",
            description: `${liveDescription} 请刷新状态后确认当前配置。`,
          });
          return;
        }
        if (isChangeSnapshotId(job.snapshotId)) {
          notifyUndoableChange({
            snapshotId: job.snapshotId,
            summary: "保存 Codex 模型配置",
            apps: ["codex"],
          });
        }
        if (
          currentScopeKey() === submittedScopeKey &&
          draftCommit.isCurrentRevision(submittedRevision)
        ) {
          draftCommit.commitRevision(submittedRevision);
          if (submittedSnapshotRef.current) {
            setCommittedSnapshot(submittedSnapshotRef.current);
          }
          setErrors({});
          setRequiresFreshKey(false);
          clearApiKey();
        }
        setNotice({
          tone: job.status === "warning" ? "warning" : "info",
          title: "模型设置已保存并设为当前配置",
          description:
            job.status === "warning"
              ? `${liveDescription} 部分设置仍需确认。`
              : liveDescription,
        });
      })();
    },
    [
      app,
      currentScopeKey,
      draftCommit,
      onBlockWrites,
      ports,
      providerId,
      queryClient,
      setCommittedSnapshot,
      summaryQuery,
      refreshProviderModes,
    ],
  );

  const label = PROVIDER_LABELS[app];
  const queryUnavailable = summaryQuery.isError;
  const queryPending = summaryQuery.isLoading;
  const credentialErrorPresentation =
    describeChangePlanCredentialError(saveCredentialError);
  const handleCredentialAction = (kind: CredentialErrorActionKind) => {
    if (codexSavePlan || codexSaveRequest) {
      handleCodexSaveDismiss();
    }
    switch (kind) {
      case "open_auth":
      case "retry_credential":
        openAuthConnections();
        break;
      case "focus_configuration":
        focusControl(baseUrlInputRef.current);
        break;
      case "focus_api_key":
        focusControl(apiKeyInputRef.current);
        break;
      case "recheck_credential":
        requestSave();
        break;
    }
  };
  const hasSaveFeedback = Boolean(
    credentialErrorPresentation ||
      notice ||
      directOutcomeView ||
      claudeOutcome ||
      warningCodes.length > 0,
  );

  return (
    <CatalogDetail
      className="fy-models-config-panel"
      ariaLabel={`${label} 模型配置`}
    >
      <ModelsPanelHeader
        title={label}
        summary={
          app === "claude" || app === "codex"
            ? "管理已保存供应商或快速直连配置，切换后立即生效。"
            : "填写服务地址、API Key 与模型 ID，保存后检查是否已采用。"
        }
      />
      {(app === "claude" || app === "codex") && (
        <Suspense fallback={<Spinner label="正在读取连接模式" />}>
          <ProviderModesPanel
            app={app}
            active={active}
            disabled={
              busy ||
              subscriptionBusy ||
              writesBlocked ||
              Boolean(codexSaveRequest || codexSavePlan)
            }
            view={modeView}
            onViewChange={setModeView}
            onConfigChanged={() => {
              setErrors({});
            }}
          />
        </Suspense>
      )}
      <div className="fy-models-direct-content" hidden={modeView !== "direct"}>
        {queryPending && <Spinner label={`正在读取 ${label} 配置`} />}
        {queryUnavailable && (
          <InlineNotice tone="error">
            暂时无法读取当前配置，请稍后重试。
          </InlineNotice>
        )}
        {!queryUnavailable &&
          !queryPending &&
          (() => {
            const savedModelId =
              summaryQuery.data?.providers[providerId]?.modelId ??
              savedConnection?.modelId;
            const activeProviderName = currentId
              ? summaryQuery.data?.providers[currentId]?.name
              : undefined;
            const statusLabel = savedModelId
              ? `已配置 · ${savedModelId}`
              : providerExists
                ? "已配置，保存将更新"
                : activeProviderName
                  ? `当前方案 · ${activeProviderName}`
                  : currentId
                    ? "已启用其他方案"
                    : "尚未配置";
            return (
              <div
                className="fy-models-status-grid"
                data-testid={active ? "provider-status" : undefined}
              >
                <div className="fy-models-status-item">
                  <span>当前配置</span>
                  <strong>{statusLabel}</strong>
                </div>
                {providerExists && savedModelId ? (
                  <div className="fy-models-status-item">
                    <span>快速测速</span>
                    <InlineModelProbeButton
                      target={app}
                      providerId={providerId}
                      modelId={savedModelId}
                      configRevision={`${summaryQuery.dataUpdatedAt}:${savedConnection?.baseUrl ?? ""}:${savedConnection?.protocol ?? ""}:${savedConnection?.modelId ?? ""}`}
                      disabled={busy || fetchBusy || probeBusy}
                    />
                  </div>
                ) : null}
                {app === "codex" && summaryQuery.data ? (
                  <div
                    className="fy-models-status-item fy-models-source-entry"
                    style={{ margin: 0 }}
                  >
                    <span>官方账号</span>
                    <Button
                      onClick={() => {
                        const descriptor =
                          agentReturnDescriptorFromManagementSearch(search);
                        const path = "/auth?consumer=codex&view=connections";
                        navigate(
                          descriptor
                            ? appendAgentReturnToPath(path, descriptor)
                            : path,
                        );
                      }}
                    >
                      管理 Codex 账号与认证
                    </Button>
                  </div>
                ) : null}
              </div>
            );
          })()}

        {app === "codex" && summaryQuery.data ? (
          <CodexSavePlanWorkspace
            key={codexSavePlan?.planId ?? "codex-save-preview"}
            active={active}
            initialJob={codexAutoJob}
            writeTargets={codexWriteTargets}
            request={codexSaveRequest}
            plan={codexSavePlan}
            previewError={codexSavePreviewError}
            onApplyError={(code) => {
              if (isCredentialChangePlanErrorCode(code)) {
                handleCodexSaveDismiss();
                presentCredentialError(code);
              }
            }}
            onCredentialAction={handleCredentialAction}
            onPlanChange={handleCodexSavePlanChange}
            onTerminal={handleCodexSaveTerminal}
            onDismiss={handleCodexSaveDismiss}
          />
        ) : null}

        <section
          className="fy-models-section"
          aria-label={`${label} 快速直连配置`}
        >
          <div className="fy-models-collapsible-header fy-models-config-heading">
            <div>
              <h3 className="fy-models-section-title">快速直连配置</h3>
              <p className="fy-models-muted">
                直接填写服务地址、API Key 和模型 ID，保存并设为当前配置。
              </p>
            </div>
            <div className="fy-models-commit" data-testid="models-commit">
              {hasUnsavedDraft ? <Badge tone="warning">待保存</Badge> : null}
              <Button
                className="fy-control-button-primary fy-models-commit-button"
                disabled={
                  busy ||
                  subscriptionBusy ||
                  probeBusy ||
                  writesBlocked ||
                  queryPending ||
                  queryUnavailable ||
                  !hasUnsavedDraft ||
                  Boolean(codexSaveRequest || codexSavePlan) ||
                  (app !== "claude" &&
                    (summaryQuery.data?.writeTargets.length ?? 0) === 0)
                }
                onClick={requestSave}
              >
                {busy
                  ? "配置中…"
                  : writesBlocked
                    ? "暂时无法确认当前设置"
                    : "保存并设为当前配置"}
              </Button>
            </div>
          </div>

          {hasSaveFeedback ? (
            <div
              ref={saveFeedbackRef}
              tabIndex={-1}
              className="fy-models-save-feedback"
              data-testid="models-save-feedback"
              aria-live={
                credentialErrorPresentation || notice?.tone === "error"
                  ? "assertive"
                  : "polite"
              }
              aria-atomic="true"
            >
              {credentialErrorPresentation ? (
                <InlineNotice tone="error">
                  <div className="fy-models-save-feedback-body">
                    <strong>{credentialErrorPresentation.title}</strong>
                    <p>{credentialErrorPresentation.description}</p>
                    <div className="fy-models-actions">
                      {credentialErrorPresentation.action.kind !==
                      "recheck_credential" ? (
                        <Button
                          disabled={busy}
                          onClick={() =>
                            handleCredentialAction(
                              credentialErrorPresentation.action.kind,
                            )
                          }
                        >
                          {credentialErrorPresentation.action.label}
                        </Button>
                      ) : null}
                      <Button
                        className="fy-control-button-primary"
                        disabled={busy || writesBlocked}
                        onClick={requestSave}
                      >
                        {credentialErrorPresentation.retryLabel}
                      </Button>
                    </div>
                  </div>
                </InlineNotice>
              ) : null}
              <NoticeView notice={notice} />
              {directOutcomeView && (
                <div data-testid="provider-write-outcome">
                  <div className="fy-models-actions">
                    <Badge tone={directOutcomeView.badgeTone}>
                      {directOutcomeView.badgeLabel}
                    </Badge>
                    {directOutcomeView.outcome === "not_written" ? (
                      <>
                        <Button
                          disabled={busy}
                          onClick={() => setShowDirectDetails((prev) => !prev)}
                        >
                          {showDirectDetails ? "收起设置信息" : "检查设置"}
                        </Button>
                        {directOutcomeView.canRetryFresh && !writesBlocked ? (
                          <Button
                            className="fy-control-button-primary"
                            disabled={busy}
                            onClick={requestSave}
                          >
                            重试
                          </Button>
                        ) : (
                          <Button
                            disabled={busy}
                            onClick={() => void handleRecheckDirect()}
                          >
                            重新检查
                          </Button>
                        )}
                      </>
                    ) : directOutcomeView.outcome === "rollback_verified" ? (
                      <>
                        <Button
                          disabled={busy}
                          onClick={() => setShowDirectDetails((prev) => !prev)}
                        >
                          {showDirectDetails ? "收起详情" : "查看详情"}
                        </Button>
                        {!writesBlocked ? (
                          <Button
                            className="fy-control-button-primary"
                            disabled={busy}
                            onClick={requestSave}
                          >
                            重试
                          </Button>
                        ) : null}
                      </>
                    ) : directOutcomeView.outcome === "rollback_failed" ? (
                      <>
                        <Button
                          disabled={busy}
                          onClick={() => setShowDirectDetails((prev) => !prev)}
                        >
                          {showDirectDetails
                            ? "收起受影响文件"
                            : "查看受影响文件"}
                        </Button>
                        <Button
                          className="fy-control-button-primary"
                          disabled={busy}
                          onClick={() => void handleRecheckDirect()}
                        >
                          重新检查
                        </Button>
                      </>
                    ) : (
                      <Button
                        className="fy-control-button-primary"
                        disabled={busy}
                        onClick={() => void handleRecheckDirect()}
                      >
                        重新检查
                      </Button>
                    )}
                  </div>
                  {recheckFeedback && !recheckFeedback.ok ? (
                    <InlineNotice tone="warning">
                      <p>{recheckFeedback.message}</p>
                      {recheckFeedback.requiresExplicitConfirm ? (
                        <div className="fy-models-actions">
                          <Button
                            disabled={busy}
                            onClick={() => void handleConfirmDivergentDirect()}
                          >
                            我已核对文件，解除限制
                          </Button>
                        </div>
                      ) : null}
                    </InlineNotice>
                  ) : null}
                  {showDirectDetails ? (
                    <InlineNotice tone="info">
                      {directOutcomeView.stageLabel
                        ? `中断阶段：${directOutcomeView.stageLabel}。`
                        : null}
                      {(summaryQuery.data?.writeTargets.length ?? 0) > 0 ? (
                        <>
                          涉及文件：
                          {summaryQuery
                            .data!.writeTargets.map((item) => item.path)
                            .join("、")}
                          。
                        </>
                      ) : null}
                    </InlineNotice>
                  ) : null}
                </div>
              )}
              {claudeOutcome && (
                <ul aria-label="Claude 文件保存结果">
                  {claudeOutcome.files.map((file) => (
                    <li key={file.target}>
                      {file.target === "claude_settings"
                        ? "settings.json"
                        : ".claude.json"}
                      ：
                      {
                        {
                          applied: "已写入",
                          unchanged: "保持不变",
                          rolledBack: "未完成，已保留或还原此前内容",
                          conflict: "存在外部改动，未覆盖",
                          notAttempted: "未写入",
                          unknown: "待确认",
                        }[file.state]
                      }
                    </li>
                  ))}
                </ul>
              )}
              {warningCodes.length > 0 && (
                <InlineNotice tone="warning">
                  <strong>Codex 使用提示</strong>
                  <ul className="fy-models-warning-list">
                    {warningCodes.map((code) => (
                      <li key={code}>{WARNING_COPY[code]}</li>
                    ))}
                  </ul>
                </InlineNotice>
              )}
            </div>
          ) : null}

          <div className="fy-models-form">
            <ProviderApiFields
              app={app}
              baseUrl={baseUrl}
              protocol={protocol}
              saved={Object.values(summaryQuery.data?.providers ?? {})}
              disabled={
                busy ||
                fetchBusy ||
                probeBusy ||
                writesBlocked ||
                Boolean(codexSaveRequest || codexSavePlan)
              }
              error={errors.protocol}
              onFill={fillApiForm}
              onProtocolChange={(next) => {
                setProtocol(next);
                if (next !== "responses") {
                  setImageExtension(false);
                  setWebsockets(false);
                }
                clearPendingDirectWrite();
                draftCommit.markDirty();
              }}
            />
            <div className="fy-control-field">
              <label htmlFor={`${app}-quick-setup-name`}>配置名称</label>
              <Input
                ref={nameInputRef}
                disabled={writesBlocked}
                id={`${app}-quick-setup-name`}
                name={`${app}-quick-setup-name`}
                value={name}
                onChange={(event) => {
                  setName(event.target.value);
                  setErrors((current) =>
                    current.name ? { ...current, name: undefined } : current,
                  );
                  clearPendingDirectWrite();
                  draftCommit.markDirty();
                }}
                aria-invalid={Boolean(errors.name)}
                aria-describedby={
                  errors.name ? `${app}-quick-setup-name-error` : undefined
                }
              />
              {errors.name && (
                <span
                  id={`${app}-quick-setup-name-error`}
                  className="fy-control-field-error"
                  role="alert"
                >
                  {errors.name}
                </span>
              )}
            </div>
            <div className="fy-control-field">
              <label htmlFor={`${app}-quick-setup-base-url`}>服务地址</label>
              <Input
                ref={baseUrlInputRef}
                disabled={writesBlocked}
                id={`${app}-quick-setup-base-url`}
                name={`${app}-quick-setup-base-url`}
                type="url"
                value={baseUrl}
                onChange={(event) => {
                  setBaseUrl(event.target.value);
                  setErrors((current) =>
                    current.baseUrl
                      ? { ...current, baseUrl: undefined }
                      : current,
                  );
                  clearPendingDirectWrite();
                  draftCommit.markDirty();
                }}
                placeholder={
                  app === "claude"
                    ? "https://gateway.example"
                    : "https://gateway.example/v1"
                }
                autoComplete="off"
                spellCheck={false}
                aria-invalid={Boolean(errors.baseUrl)}
                aria-describedby={
                  [
                    errors.baseUrl ? `${app}-quick-setup-base-url-error` : null,
                    app === "claude" && claudeBaseUrlHasExplicitV1Path(baseUrl)
                      ? `${app}-quick-setup-base-url-v1-warning`
                      : null,
                  ]
                    .filter(Boolean)
                    .join(" ") || undefined
                }
              />
              {errors.baseUrl && (
                <span
                  id={`${app}-quick-setup-base-url-error`}
                  className="fy-control-field-error"
                  role="alert"
                >
                  {errors.baseUrl}
                </span>
              )}
              {app === "claude" && claudeBaseUrlHasExplicitV1Path(baseUrl) ? (
                <FieldFeedback
                  id={`${app}-quick-setup-base-url-v1-warning`}
                  notice={{
                    tone: "warning",
                    title: CLAUDE_EXPLICIT_V1_WARNING,
                  }}
                />
              ) : null}
            </div>
            <div className="fy-control-field">
              <label htmlFor={`${app}-quick-setup-api-key`}>API Key</label>
              {canRetainCodexCredential && (
                <p className="fy-models-muted">
                  留空保留已保存的 API Key，填写新值会替换它。
                </p>
              )}
              <SecretInput
                ref={apiKeyInputRef}
                disabled={writesBlocked}
                id={`${app}-quick-setup-api-key`}
                name={`${app}-quick-setup-api-key`}
                value={apiKey}
                onChange={(event) => setApiKey(event.target.value)}
                autoComplete="off"
                spellCheck={false}
                aria-invalid={Boolean(errors.apiKey)}
                aria-describedby={
                  errors.apiKey ? `${app}-quick-setup-api-key-error` : undefined
                }
                revealLabel="显示 API Key"
                hideLabel="隐藏 API Key"
              />
              {app === "codex" ? (
                <p className="fy-models-secret-warning" data-tone="neutral">
                  本地配置文件与备份包内含明文密钥，请勿分享这些文件。
                </p>
              ) : null}
              {errors.apiKey && (
                <span
                  id={`${app}-quick-setup-api-key-error`}
                  className="fy-control-field-error"
                  role="alert"
                >
                  {errors.apiKey}
                </span>
              )}
            </div>
            <div className="fy-control-field">
              <label htmlFor={`${app}-quick-setup-model-id`}>模型 ID</label>
              <div className="fy-models-id-with-icon">
                <ModelVendorIcon modelId={modelId} />
                <Input
                  ref={modelIdInputRef}
                  disabled={writesBlocked}
                  id={`${app}-quick-setup-model-id`}
                  name={`${app}-quick-setup-model-id`}
                  value={modelId}
                  onChange={(event) => {
                    setModelId(event.target.value);
                    setErrors((current) =>
                      current.modelId
                        ? { ...current, modelId: undefined }
                        : current,
                    );
                    clearPendingDirectWrite();
                    draftCommit.markDirty();
                  }}
                  autoComplete="off"
                  spellCheck={false}
                  aria-invalid={Boolean(errors.modelId)}
                  aria-describedby={
                    errors.modelId
                      ? `${app}-quick-setup-model-id-error`
                      : undefined
                  }
                />
              </div>
              {errors.modelId && (
                <span
                  id={`${app}-quick-setup-model-id-error`}
                  className="fy-control-field-error"
                  role="alert"
                >
                  {errors.modelId}
                </span>
              )}
            </div>
            <div className="fy-models-form-wide">
              <div className="fy-models-actions">
                <ModelConnectivityTest
                  searchId={`${app}-probe-search`}
                  modelIds={selectableModelIds}
                  defaultModelId={modelId}
                  targetLabel={label}
                  protocolLabel={API_PROTOCOL_LABELS[protocol]}
                  ownedByById={ownedByById}
                  disabled={
                    busy || fetchBusy || writesBlocked || restrictedPlan
                  }
                  resetVersion={draftCommit.resetVersion}
                  onPrepare={prepareModelProbe}
                  onBusyChange={setProbeBusy}
                  onStatus={(requestId) =>
                    ports.providers.getModelProbeStatus(requestId)
                  }
                  onCancel={(requestId) =>
                    ports.providers.cancelModelProbe(requestId)
                  }
                  onProbe={(selectedModelId, requestId) =>
                    ports.providers.checkModel({
                      requestId,
                      app,
                      baseUrl: baseUrl.trim(),
                      apiKey: apiKeyRef.current.trim(),
                      modelId: selectedModelId,
                      protocol,
                      ...(app === "codex"
                        ? { codexImageExtension: imageExtension }
                        : {}),
                    })
                  }
                />
                <Button
                  disabled={
                    busy ||
                    fetchBusy ||
                    probeBusy ||
                    writesBlocked ||
                    restrictedPlan
                  }
                  onClick={() => void fetchProviderModels()}
                >
                  {fetchBusy ? "读取中…" : "拉取模型"}
                </Button>
              </div>
            </div>
            {restrictedPlan && (
              <div className="fy-models-form-wide">
                <InlineNotice tone="info">
                  此套餐请在允许的目标编程工具中验证；本页不发送模型拉取或测试请求。
                </InlineNotice>
              </div>
            )}
            <div className="fy-models-form-wide">
              <GroupedModelChips
                ids={selectableModelIds}
                selectedId={modelId}
                onSelect={(id) => {
                  setModelId(id);
                  clearPendingDirectWrite();
                  draftCommit.markDirty();
                }}
                removable
                removeDisabled={busy || fetchBusy || probeBusy}
                ownedByById={ownedByById}
                onRemove={(id) => {
                  setFetchedModelIds((current) =>
                    current.filter((item) => item !== id),
                  );
                  if (modelId === id) {
                    setModelId("");
                    clearPendingDirectWrite();
                    draftCommit.markDirty();
                  }
                }}
                emptyLabel="尚未拉取模型。可点击拉取，或手动填入模型 ID。"
              />
            </div>
            {app === "codex" && (
              <div
                className="fy-models-codex-features"
                data-testid="codex-features"
              >
                <div className="fy-models-checkbox-row">
                  <Checkbox
                    disabled={protocol !== "responses"}
                    checked={imageExtension}
                    onCheckedChange={(checked) => {
                      setImageExtension(checked);
                      draftCommit.markDirty();
                    }}
                    label="启用内置生图扩展"
                  />
                  <span>启用内置生图扩展</span>
                </div>
                <div className="fy-models-checkbox-row">
                  <Checkbox
                    disabled={protocol !== "responses"}
                    checked={websockets}
                    onCheckedChange={(checked) => {
                      setWebsockets(checked);
                      draftCommit.markDirty();
                    }}
                    label="启用 WebSocket 传输"
                  />
                  <span>启用 WebSocket 传输</span>
                </div>
              </div>
            )}
          </div>
        </section>

        {app === "claude" || app === "codex" || app === "grokbuild" ? (
          <XaiSubscriptionSection
            key={app}
            app={app}
            active={active}
            collapsible
            defaultExpanded={false}
            disabled={
              busy ||
              fetchBusy ||
              probeBusy ||
              subscriptionBusy ||
              writesBlocked ||
              Boolean(codexSaveRequest || codexSavePlan)
            }
            writeTargets={summaryQuery.data?.writeTargets ?? []}
            recoveryDisabled={
              busy ||
              fetchBusy ||
              probeBusy ||
              subscriptionBusy ||
              Boolean(codexSaveRequest || codexSavePlan)
            }
            onBeginRecovery={() => {
              if (
                writeLock.current ||
                busy ||
                fetchBusy ||
                probeBusy ||
                codexSaveRequest ||
                codexSavePlan
              )
                return false;
              writeLock.current = true;
              setSubscriptionBusy(true);
              return true;
            }}
            onRecoveryConfirmed={() => onRecoverWrites(app)}
            onBeginWrite={() => {
              if (writeLock.current || writesBlocked) return false;
              writeLock.current = true;
              setSubscriptionBusy(true);
              return true;
            }}
            onEndWrite={() => {
              writeLock.current = false;
              void refreshProviderModes();
              if (mountedRef.current) setSubscriptionBusy(false);
            }}
            onUnconfirmed={() => onBlockWrites(app)}
          />
        ) : null}
      </div>
    </CatalogDetail>
  );
}
